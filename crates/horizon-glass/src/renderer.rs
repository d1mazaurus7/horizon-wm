use std::{
    collections::HashMap,
    ffi::CString,
    path::PathBuf,
    time::{Instant, SystemTime},
};

use fontdue::{Font, FontSettings, Metrics};
use smithay::{
    backend::{
        allocator::Fourcc,
        renderer::{
            element::{memory::MemoryRenderBuffer, Id},
            gles::{ffi, GlesError, GlesRenderer, GlesTexture},
            utils::{DamageBag, DamageSnapshot},
            Offscreen,
        },
    },
    utils::{Buffer, Rectangle, Size, Transform},
};
use tracing::{error, info, warn};

use crate::{
    layout::{PanelLayout, Rect},
    node::GlassPanel,
    theme::M3Theme,
};

const VERTEX_SHADER: &str = r#"#version 100
attribute vec2 a_pos;
varying vec2 v_uv;
void main() {
    v_uv = a_pos * 0.5 + 0.5;
    gl_Position = vec4(a_pos, 0.0, 1.0);
}
"#;

const M3_PANEL_FRAG: &str = include_str!("../shaders/m3_panel.frag");

/// Rendered output for a single Material 3 panel, ready to be turned into Smithay render elements.
pub struct RenderedGlassPanel {
    pub element_id: Id,
    pub glass_texture: GlesTexture,
    pub glass_loc: (f64, f64),
    pub damage_snapshot: DamageSnapshot<i32, Buffer>,
    pub text_buffer: Option<MemoryRenderBuffer>,
    pub text_loc: (f64, f64),
}

struct M3PanelProgram {
    program: ffi::types::GLuint,
    attr_pos: ffi::types::GLint,
    u_panel_pos: ffi::types::GLint,
    u_panel_size: ffi::types::GLint,
    u_render_pos: ffi::types::GLint,
    u_render_size: ffi::types::GLint,
    u_corner_radius: ffi::types::GLint,
    u_fill_color: ffi::types::GLint,
    u_border_color: ffi::types::GLint,
    u_border_width: ffi::types::GLint,
    u_shadow_color: ffi::types::GLint,
    u_shadow_opacity: ffi::types::GLint,
    u_shadow_radius: ffi::types::GLint,
    u_shadow_offset: ffi::types::GLint,
}

struct GlResources {
    fbo: ffi::types::GLuint,
    vbo: ffi::types::GLuint,
    panel_prog: M3PanelProgram,
}

struct TextCacheEntry {
    key: String,
    size: (i32, i32),
    buffer: MemoryRenderBuffer,
}

struct PanelTextureEntry {
    id: Id,
    size: Size<i32, Buffer>,
    texture: GlesTexture,
    damage_bag: DamageBag<i32, Buffer>,
}

struct ShaderHotReloader {
    shader_path: PathBuf,
    last_check: Instant,
    mtime: Option<SystemTime>,
}

impl ShaderHotReloader {
    fn new() -> Self {
        let shader_path = PathBuf::from(concat!(env!("CARGO_MANIFEST_DIR"), "/shaders/m3_panel.frag"));
        let mtime = std::fs::metadata(&shader_path)
            .and_then(|m| m.modified())
            .ok();
        Self {
            shader_path,
            last_check: Instant::now(),
            mtime,
        }
    }

    fn poll_changed(&mut self) -> Option<String> {
        if self.last_check.elapsed().as_millis() < 250 {
            return None;
        }
        self.last_check = Instant::now();
        let current = std::fs::metadata(&self.shader_path)
            .and_then(|m| m.modified())
            .ok();
        if current == self.mtime {
            return None;
        }
        let src = std::fs::read_to_string(&self.shader_path).ok()?;
        self.mtime = current;
        Some(src)
    }
}

/// Material Design 3 SDF panel renderer for `GlesRenderer`.
pub struct GlassRenderer {
    gl_res: Option<GlResources>,
    gl_init_failed: bool,
    shader_reloader: ShaderHotReloader,
    panel_textures: HashMap<String, PanelTextureEntry>,
    text_cache: HashMap<String, TextCacheEntry>,
    glyph_cache: HashMap<(char, u32), (Metrics, Vec<u8>)>,
    font: Option<Font>,
}

impl Default for GlassRenderer {
    fn default() -> Self {
        Self::new()
    }
}

impl GlassRenderer {
    pub fn new() -> Self {
        let font = load_system_font();
        if font.is_none() {
            warn!("horizon-glass: no system TTF font found; panel text will be omitted");
        }
        Self {
            gl_res: None,
            gl_init_failed: false,
            shader_reloader: ShaderHotReloader::new(),
            panel_textures: HashMap::new(),
            text_cache: HashMap::new(),
            glyph_cache: HashMap::new(),
            font,
        }
    }

    /// Measures `(width, height)` in pixels for a text run using the loaded font.
    pub fn measure_text(&self, text: &str, font_size: f32) -> (f32, f32) {
        let Some(ref font) = self.font else {
            return (text.len() as f32 * font_size * 0.6, font_size * 1.2);
        };
        let mut width = 0.0_f32;
        for ch in text.chars() {
            let metrics = font.metrics(ch, font_size);
            width += metrics.advance_width;
        }
        (width.ceil(), (font_size * 1.25).ceil())
    }

    /// Renders each visible [`GlassPanel`] into its offscreen `GlesTexture` with `m3_panel.frag`,
    /// plus rasterized cards, icons, and text.
    pub fn render_panels(
        &mut self,
        renderer: &mut GlesRenderer,
        screen_size: (i32, i32),
        theme: &M3Theme,
        panels: &[(&GlassPanel, &PanelLayout)],
    ) -> Vec<RenderedGlassPanel> {
        if panels.is_empty() || self.gl_init_failed {
            return Vec::new();
        }

        if self.gl_res.is_none() {
            match init_gl_resources(renderer) {
                Ok(res) => self.gl_res = Some(res),
                Err(err) => {
                    error!(error = ?err, "horizon-glass: failed to initialize GLES shaders");
                    self.gl_init_failed = true;
                    return Vec::new();
                }
            }
        } else if let Some(src) = self.shader_reloader.poll_changed() {
            if let Some(ref mut gl_res) = self.gl_res {
                match reload_gl_program(renderer, gl_res, &src) {
                    Ok(()) => info!("horizon-glass: hot-reloaded m3_panel.frag"),
                    Err(err) => error!(error = ?err, "horizon-glass: shader hot-reload failed, keeping previous"),
                }
            }
        }

        let mut panel_outputs = Vec::with_capacity(panels.len());
        for (panel, layout) in panels {
            let shadow_pad = shadow_padding(panel);
            let render_w = (layout.panel_rect.w + shadow_pad * 2.0).ceil().max(1.0) as i32;
            let render_h = (layout.panel_rect.h + shadow_pad * 2.0).ceil().max(1.0) as i32;
            let render_x = (layout.panel_rect.x - shadow_pad).floor();
            let render_y = (layout.panel_rect.y - shadow_pad).floor();

            let tex_size: Size<i32, Buffer> = (render_w, render_h).into();
            let (elem_id, out_tex, damage_snapshot) = match self.panel_textures.get_mut(&panel.id) {
                Some(entry) if entry.size == tex_size => {
                    entry.damage_bag.add([Rectangle::from_size(tex_size)]);
                    (
                        entry.id.clone(),
                        entry.texture.clone(),
                        entry.damage_bag.snapshot(),
                    )
                }
                existing => {
                    let id = existing.map(|e| e.id.clone()).unwrap_or_else(Id::new);
                    match create_linear_texture(renderer, tex_size) {
                        Ok(tex) => {
                            let mut damage_bag = DamageBag::new(1);
                            damage_bag.add([Rectangle::from_size(tex_size)]);
                            let snap = damage_bag.snapshot();
                            self.panel_textures.insert(
                                panel.id.clone(),
                                PanelTextureEntry {
                                    id: id.clone(),
                                    size: tex_size,
                                    texture: tex.clone(),
                                    damage_bag,
                                },
                            );
                            (id, tex, snap)
                        }
                        Err(err) => {
                            error!(error = ?err, panel = %panel.id, "horizon-glass: failed to allocate panel texture");
                            continue;
                        }
                    }
                }
            };

            panel_outputs.push((
                *panel,
                *layout,
                elem_id,
                out_tex,
                damage_snapshot,
                Rect {
                    x: render_x,
                    y: render_y,
                    w: render_w as f32,
                    h: render_h as f32,
                },
            ));
        }

        if panel_outputs.is_empty() {
            return Vec::new();
        }

        let Some(ref gl_res) = self.gl_res else {
            return Vec::new();
        };

        let shadow_rgb = M3Theme::to_f32(theme.shadow);

        let gl_result = renderer.with_context(|gl| unsafe {
            gl.Disable(ffi::BLEND);
            gl.Disable(ffi::SCISSOR_TEST);
            gl.ClearColor(0.0, 0.0, 0.0, 0.0);
            gl.BindFramebuffer(ffi::FRAMEBUFFER, gl_res.fbo);
            gl.BindBuffer(ffi::ARRAY_BUFFER, gl_res.vbo);

            let prog = &gl_res.panel_prog;
            gl.UseProgram(prog.program);
            gl.EnableVertexAttribArray(prog.attr_pos as u32);
            gl.VertexAttribDivisor(prog.attr_pos as u32, 0);
            gl.VertexAttribPointer(
                prog.attr_pos as u32,
                2,
                ffi::FLOAT,
                ffi::FALSE,
                0,
                std::ptr::null(),
            );

            for (panel, layout, _, out_tex, _, render_rect) in &panel_outputs {
                let fill = M3Theme::to_f32(panel.bg_color.unwrap_or(theme.surface_container));
                let border = M3Theme::to_f32(panel.border_color.unwrap_or(theme.outline_variant));

                gl.FramebufferTexture2D(
                    ffi::FRAMEBUFFER,
                    ffi::COLOR_ATTACHMENT0,
                    ffi::TEXTURE_2D,
                    out_tex.tex_id(),
                    0,
                );
                gl.Viewport(0, 0, render_rect.w as i32, render_rect.h as i32);
                gl.Clear(ffi::COLOR_BUFFER_BIT);

                gl.Uniform2f(prog.u_panel_pos, layout.panel_rect.x, layout.panel_rect.y);
                gl.Uniform2f(prog.u_panel_size, layout.panel_rect.w, layout.panel_rect.h);
                gl.Uniform2f(prog.u_render_pos, render_rect.x, render_rect.y);
                gl.Uniform2f(prog.u_render_size, render_rect.w, render_rect.h);

                gl.Uniform1f(prog.u_corner_radius, panel.corner_radius);
                gl.Uniform4f(prog.u_fill_color, fill[0], fill[1], fill[2], fill[3]);
                gl.Uniform4f(prog.u_border_color, border[0], border[1], border[2], border[3]);
                gl.Uniform1f(prog.u_border_width, panel.border_width);
                gl.Uniform3f(prog.u_shadow_color, shadow_rgb[0], shadow_rgb[1], shadow_rgb[2]);
                gl.Uniform1f(prog.u_shadow_opacity, panel.shadow_opacity);
                gl.Uniform1f(prog.u_shadow_radius, panel.shadow_radius);
                gl.Uniform2f(
                    prog.u_shadow_offset,
                    panel.shadow_offset[0],
                    panel.shadow_offset[1],
                );

                gl.DrawArrays(ffi::TRIANGLE_STRIP, 0, 4);
            }

            gl.DisableVertexAttribArray(prog.attr_pos as u32);
            gl.BindBuffer(ffi::ARRAY_BUFFER, 0);
            gl.UseProgram(0);
            gl.BindFramebuffer(ffi::FRAMEBUFFER, 0);
            gl.Viewport(0, 0, screen_size.0.max(1), screen_size.1.max(1));
        });

        if let Err(err) = gl_result {
            error!(error = ?err, "horizon-glass: GLES pass failed");
            return Vec::new();
        }

        let mut results = Vec::with_capacity(panel_outputs.len());
        for (panel, layout, elem_id, out_tex, damage_snapshot, render_rect) in panel_outputs {
            let text_buffer = self.render_panel_text(&panel.id, layout);
            results.push(RenderedGlassPanel {
                element_id: elem_id,
                glass_texture: out_tex,
                glass_loc: (render_rect.x as f64, render_rect.y as f64),
                damage_snapshot,
                text_buffer,
                text_loc: (layout.panel_rect.x as f64, layout.panel_rect.y as f64),
            });
        }

        results
    }

    fn render_panel_text(&mut self, panel_id: &str, layout: &PanelLayout) -> Option<MemoryRenderBuffer> {
        if layout.texts.is_empty() && layout.cards.is_empty() && layout.icons.is_empty() {
            return None;
        }

        let pw = layout.panel_rect.w.ceil().max(1.0) as i32;
        let ph = layout.panel_rect.h.ceil().max(1.0) as i32;
        let key = build_text_cache_key(layout);

        if let Some(entry) = self.text_cache.get(panel_id) {
            if entry.key == key && entry.size == (pw, ph) {
                return Some(entry.buffer.clone());
            }
        }

        let mut rgba = vec![0u8; (pw as usize) * (ph as usize) * 4];

        for card in &layout.cards {
            draw_rounded_card(
                &mut rgba,
                pw,
                ph,
                card.x - layout.panel_rect.x,
                card.y - layout.panel_rect.y,
                card.w,
                card.h,
                card.corner_radius,
                card.bg_color,
                card.border_color,
            );
        }

        for icon in &layout.icons {
            let lx = icon.x - layout.panel_rect.x;
            let ly = icon.y - layout.panel_rect.y;
            if let Some(ref src) = icon.rgba {
                if icon.rgba_size.0 > 0 && icon.rgba_size.1 > 0 {
                    draw_rgba_icon(
                        &mut rgba,
                        pw,
                        ph,
                        lx,
                        ly,
                        icon.size,
                        src,
                        icon.rgba_size.0,
                        icon.rgba_size.1,
                    );
                    continue;
                }
            }
            draw_rounded_card(
                &mut rgba,
                pw,
                ph,
                lx,
                ly,
                icon.size,
                icon.size,
                (icon.size * 0.25).min(10.0),
                icon.fallback_color,
                [0, 0, 0, 0],
            );
            if let Some(ref font) = self.font {
                let mut ch_buf = [0u8; 4];
                let ch_str = icon.fallback_char.encode_utf8(&mut ch_buf);
                let fs = icon.size * 0.52;
                let tw = font.metrics(icon.fallback_char, fs).advance_width.ceil();
                let tx = (lx + (icon.size - tw) * 0.5).round() as i32;
                let ty = (ly + (icon.size - fs * 1.2) * 0.5).round() as i32;
                draw_text_run(
                    font,
                    &mut self.glyph_cache,
                    &mut rgba,
                    pw,
                    ph,
                    tx,
                    ty,
                    ch_str,
                    fs,
                    [255, 255, 255, 245],
                );
            }
        }

        if let Some(ref font) = self.font {
            for run in &layout.texts {
                let local_x = (run.x - layout.panel_rect.x).round() as i32;
                let local_y = (run.y - layout.panel_rect.y).round() as i32;
                draw_text_run(
                    font,
                    &mut self.glyph_cache,
                    &mut rgba,
                    pw,
                    ph,
                    local_x,
                    local_y,
                    &run.text,
                    run.font_size,
                    run.color,
                );
            }
        }

        let buffer = MemoryRenderBuffer::from_slice(
            &rgba,
            Fourcc::Abgr8888,
            (pw, ph),
            1,
            Transform::Normal,
            None,
        );

        self.text_cache.insert(
            panel_id.to_string(),
            TextCacheEntry {
                key,
                size: (pw, ph),
                buffer: buffer.clone(),
            },
        );

        Some(buffer)
    }
}

fn shadow_padding(p: &GlassPanel) -> f32 {
    if p.shadow_opacity <= 0.001 || p.shadow_radius <= 0.001 {
        2.0
    } else {
        p.shadow_radius + p.shadow_offset[0].abs().max(p.shadow_offset[1].abs()) + 4.0
    }
}

fn build_text_cache_key(layout: &PanelLayout) -> String {
    let mut key = String::new();
    for c in &layout.cards {
        key.push_str(&format!(
            "C{:.0},{:.0},{:.0},{:.0},{:.1},{:?},{:?}|",
            c.x - layout.panel_rect.x,
            c.y - layout.panel_rect.y,
            c.w,
            c.h,
            c.corner_radius,
            c.bg_color,
            c.border_color
        ));
    }
    for i in &layout.icons {
        key.push_str(&format!(
            "I{:.0},{:.0},{},{}|",
            i.x - layout.panel_rect.x,
            i.y - layout.panel_rect.y,
            i.fallback_char,
            i.rgba.as_ref().map_or(0, |v| v.len())
        ));
    }
    for t in &layout.texts {
        key.push_str(&format!(
            "{}@{:.1},{:.1}:{:.1}:{:?}|",
            t.text,
            t.x - layout.panel_rect.x,
            t.y - layout.panel_rect.y,
            t.font_size,
            t.color
        ));
    }
    key
}

fn create_linear_texture(
    renderer: &mut GlesRenderer,
    size: Size<i32, Buffer>,
) -> Result<GlesTexture, GlesError> {
    let tex: GlesTexture = renderer.create_buffer(Fourcc::Abgr8888, size)?;
    renderer.with_context(|gl| unsafe {
        gl.ActiveTexture(ffi::TEXTURE0);
        gl.BindTexture(ffi::TEXTURE_2D, tex.tex_id());
        gl.TexParameteri(ffi::TEXTURE_2D, ffi::TEXTURE_MIN_FILTER, ffi::LINEAR as i32);
        gl.TexParameteri(ffi::TEXTURE_2D, ffi::TEXTURE_MAG_FILTER, ffi::LINEAR as i32);
        gl.TexParameteri(ffi::TEXTURE_2D, ffi::TEXTURE_WRAP_S, ffi::CLAMP_TO_EDGE as i32);
        gl.TexParameteri(ffi::TEXTURE_2D, ffi::TEXTURE_WRAP_T, ffi::CLAMP_TO_EDGE as i32);
        gl.BindTexture(ffi::TEXTURE_2D, 0);
    })?;
    Ok(tex)
}

fn build_program(gl: &ffi::Gles2, frag_src: &str) -> Result<M3PanelProgram, GlesError> {
    unsafe {
        let program = link_program(gl, VERTEX_SHADER, frag_src)?;
        Ok(M3PanelProgram {
            program,
            attr_pos: attrib_loc(gl, program, "a_pos"),
            u_panel_pos: uniform_loc(gl, program, "u_panel_pos"),
            u_panel_size: uniform_loc(gl, program, "u_panel_size"),
            u_render_pos: uniform_loc(gl, program, "u_render_pos"),
            u_render_size: uniform_loc(gl, program, "u_render_size"),
            u_corner_radius: uniform_loc(gl, program, "u_corner_radius"),
            u_fill_color: uniform_loc(gl, program, "u_fill_color"),
            u_border_color: uniform_loc(gl, program, "u_border_color"),
            u_border_width: uniform_loc(gl, program, "u_border_width"),
            u_shadow_color: uniform_loc(gl, program, "u_shadow_color"),
            u_shadow_opacity: uniform_loc(gl, program, "u_shadow_opacity"),
            u_shadow_radius: uniform_loc(gl, program, "u_shadow_radius"),
            u_shadow_offset: uniform_loc(gl, program, "u_shadow_offset"),
        })
    }
}

fn reload_gl_program(
    renderer: &mut GlesRenderer,
    gl_res: &mut GlResources,
    frag_src: &str,
) -> Result<(), GlesError> {
    renderer.with_context(|gl| {
        let prog = build_program(gl, frag_src)?;
        unsafe {
            gl.DeleteProgram(gl_res.panel_prog.program);
        }
        gl_res.panel_prog = prog;
        Ok(())
    })?
}

fn init_gl_resources(renderer: &mut GlesRenderer) -> Result<GlResources, GlesError> {
    renderer.with_context(|gl| unsafe {
        let mut fbo = 0;
        gl.GenFramebuffers(1, &mut fbo);

        let quad: [f32; 8] = [-1.0, -1.0, 1.0, -1.0, -1.0, 1.0, 1.0, 1.0];
        let mut vbo = 0;
        gl.GenBuffers(1, &mut vbo);
        gl.BindBuffer(ffi::ARRAY_BUFFER, vbo);
        gl.BufferData(
            ffi::ARRAY_BUFFER,
            std::mem::size_of_val(&quad) as ffi::types::GLsizeiptr,
            quad.as_ptr() as *const _,
            ffi::STATIC_DRAW,
        );
        gl.BindBuffer(ffi::ARRAY_BUFFER, 0);

        let panel_prog = build_program(gl, M3_PANEL_FRAG)?;

        Ok(GlResources {
            fbo,
            vbo,
            panel_prog,
        })
    })?
}

unsafe fn attrib_loc(gl: &ffi::Gles2, program: ffi::types::GLuint, name: &str) -> ffi::types::GLint {
    let cstr = CString::new(name).unwrap();
    gl.GetAttribLocation(program, cstr.as_ptr() as *const _)
}

unsafe fn uniform_loc(gl: &ffi::Gles2, program: ffi::types::GLuint, name: &str) -> ffi::types::GLint {
    let cstr = CString::new(name).unwrap();
    gl.GetUniformLocation(program, cstr.as_ptr() as *const _)
}

unsafe fn compile_shader(
    gl: &ffi::Gles2,
    kind: ffi::types::GLenum,
    src: &str,
) -> Result<ffi::types::GLuint, GlesError> {
    let shader = gl.CreateShader(kind);
    if shader == 0 {
        return Err(GlesError::CreateShaderObject);
    }
    gl.ShaderSource(
        shader,
        1,
        &src.as_ptr() as *const *const u8 as *const *const ffi::types::GLchar,
        &(src.len() as i32) as *const _,
    );
    gl.CompileShader(shader);

    let mut status = ffi::FALSE as i32;
    gl.GetShaderiv(shader, ffi::COMPILE_STATUS, &mut status);
    if status == ffi::FALSE as i32 {
        let mut max_len = 0;
        gl.GetShaderiv(shader, ffi::INFO_LOG_LENGTH, &mut max_len);
        let mut buf = vec![0u8; max_len.max(1) as usize];
        let mut len = 0;
        gl.GetShaderInfoLog(shader, max_len, &mut len, buf.as_mut_ptr() as *mut _);
        buf.truncate(len.max(0) as usize);
        error!(
            log = %String::from_utf8_lossy(&buf),
            "horizon-glass: shader compile error"
        );
        gl.DeleteShader(shader);
        return Err(GlesError::ShaderCompileError);
    }
    Ok(shader)
}

unsafe fn link_program(
    gl: &ffi::Gles2,
    vert_src: &str,
    frag_src: &str,
) -> Result<ffi::types::GLuint, GlesError> {
    let vert = compile_shader(gl, ffi::VERTEX_SHADER, vert_src)?;
    let frag = compile_shader(gl, ffi::FRAGMENT_SHADER, frag_src)?;
    let program = gl.CreateProgram();
    gl.AttachShader(program, vert);
    gl.AttachShader(program, frag);
    gl.LinkProgram(program);
    gl.DetachShader(program, vert);
    gl.DetachShader(program, frag);
    gl.DeleteShader(vert);
    gl.DeleteShader(frag);

    let mut status = ffi::FALSE as i32;
    gl.GetProgramiv(program, ffi::LINK_STATUS, &mut status);
    if status == ffi::FALSE as i32 {
        let mut max_len = 0;
        gl.GetProgramiv(program, ffi::INFO_LOG_LENGTH, &mut max_len);
        let mut buf = vec![0u8; max_len.max(1) as usize];
        let mut len = 0;
        gl.GetProgramInfoLog(program, max_len, &mut len, buf.as_mut_ptr() as *mut _);
        buf.truncate(len.max(0) as usize);
        error!(
            log = %String::from_utf8_lossy(&buf),
            "horizon-glass: program link error"
        );
        gl.DeleteProgram(program);
        return Err(GlesError::ShaderCompileError);
    }
    Ok(program)
}

#[allow(clippy::too_many_arguments)]
#[allow(clippy::too_many_arguments)]
fn draw_text_run(
    font: &Font,
    glyph_cache: &mut HashMap<(char, u32), (Metrics, Vec<u8>)>,
    rgba: &mut [u8],
    buf_w: i32,
    buf_h: i32,
    start_x: i32,
    start_y: i32,
    text: &str,
    font_size: f32,
    color: [u8; 4],
) {
    let baseline_y = start_y as f32 + font_size * 0.92;
    let mut pen_x = start_x as f32;
    let size_key = (font_size * 10.0).round() as u32;

    for ch in text.chars() {
        let (metrics, bitmap) = glyph_cache
            .entry((ch, size_key))
            .or_insert_with(|| font.rasterize(ch, font_size));
        let gx = pen_x.round() as i32 + metrics.xmin;
        let gy = baseline_y.round() as i32 - metrics.height as i32 - metrics.ymin;

        for row in 0..metrics.height {
            let py = gy + row as i32;
            if py < 0 || py >= buf_h {
                continue;
            }
            for col in 0..metrics.width {
                let px = gx + col as i32;
                if px < 0 || px >= buf_w {
                    continue;
                }
                let cov = bitmap[row * metrics.width + col] as f32 / 255.0;
                if cov <= 0.0 {
                    continue;
                }
                let src_a = (color[3] as f32 / 255.0) * cov;
                let idx = ((py as usize) * (buf_w as usize) + (px as usize)) * 4;

                let dst_r = rgba[idx] as f32 / 255.0;
                let dst_g = rgba[idx + 1] as f32 / 255.0;
                let dst_b = rgba[idx + 2] as f32 / 255.0;
                let dst_a = rgba[idx + 3] as f32 / 255.0;

                let out_a = src_a + dst_a * (1.0 - src_a);
                let out_r = (color[0] as f32 / 255.0) * src_a + dst_r * (1.0 - src_a);
                let out_g = (color[1] as f32 / 255.0) * src_a + dst_g * (1.0 - src_a);
                let out_b = (color[2] as f32 / 255.0) * src_a + dst_b * (1.0 - src_a);

                rgba[idx] = (out_r.clamp(0.0, 1.0) * 255.0).round() as u8;
                rgba[idx + 1] = (out_g.clamp(0.0, 1.0) * 255.0).round() as u8;
                rgba[idx + 2] = (out_b.clamp(0.0, 1.0) * 255.0).round() as u8;
                rgba[idx + 3] = (out_a.clamp(0.0, 1.0) * 255.0).round() as u8;
            }
        }
        pen_x += metrics.advance_width;
    }
}

#[allow(clippy::too_many_arguments)]
fn draw_rounded_card(
    rgba: &mut [u8],
    buf_w: i32,
    buf_h: i32,
    x: f32,
    y: f32,
    w: f32,
    h: f32,
    radius: f32,
    bg_color: [u8; 4],
    border_color: [u8; 4],
) {
    if bg_color[3] == 0 && border_color[3] == 0 {
        return;
    }

    let x0 = x.floor().max(0.0) as i32;
    let y0 = y.floor().max(0.0) as i32;
    let x1 = (x + w).ceil().min(buf_w as f32) as i32;
    let y1 = (y + h).ceil().min(buf_h as f32) as i32;
    if x0 >= x1 || y0 >= y1 {
        return;
    }

    let hw = w * 0.5;
    let hh = h * 0.5;
    let r = radius.min(hw).min(hh).max(0.0);
    let cx = x + hw;
    let cy = y + hh;
    let has_border = border_color[3] > 0;
    let opaque_bg = bg_color[3] == 255;

    // Fast-fill bounds for the flat interior (strictly inside corners & AA fringe)
    let inner_x0 = (x + r + 1.5).ceil().max(x0 as f32) as i32;
    let inner_x1 = (x + w - r - 1.5).floor().min(x1 as f32) as i32;
    let flat_y0 = (y + r + 1.5).ceil().max(y0 as f32) as i32;
    let flat_y1 = (y + h - r - 1.5).floor().min(y1 as f32) as i32;
    let mid_x0 = (x + 1.5).ceil().max(x0 as f32) as i32;
    let mid_x1 = (x + w - 1.5).floor().min(x1 as f32) as i32;

    for py in y0..y1 {
        let dy = (py as f32 + 0.5 - cy).abs() - (hh - r);
        let row_base = (py as usize) * (buf_w as usize);

        if opaque_bg && !has_border && py >= flat_y0 && py < flat_y1 && mid_x0 < mid_x1 {
            for px in x0..mid_x0 {
                blend_sdf_pixel(
                    rgba, row_base + px as usize, px, dy, cx, hw, r, bg_color, border_color, has_border,
                );
            }
            for px in mid_x0..mid_x1 {
                let idx = (row_base + px as usize) * 4;
                rgba[idx..idx + 4].copy_from_slice(&bg_color);
            }
            for px in mid_x1..x1 {
                blend_sdf_pixel(
                    rgba, row_base + px as usize, px, dy, cx, hw, r, bg_color, border_color, has_border,
                );
            }
            continue;
        }

        if opaque_bg && !has_border && inner_x0 < inner_x1 && dy <= -1.5 {
            for px in x0..inner_x0 {
                blend_sdf_pixel(
                    rgba, row_base + px as usize, px, dy, cx, hw, r, bg_color, border_color, has_border,
                );
            }
            for px in inner_x0..inner_x1 {
                let idx = (row_base + px as usize) * 4;
                rgba[idx..idx + 4].copy_from_slice(&bg_color);
            }
            for px in inner_x1..x1 {
                blend_sdf_pixel(
                    rgba, row_base + px as usize, px, dy, cx, hw, r, bg_color, border_color, has_border,
                );
            }
            continue;
        }

        for px in x0..x1 {
            blend_sdf_pixel(
                rgba, row_base + px as usize, px, dy, cx, hw, r, bg_color, border_color, has_border,
            );
        }
    }
}

#[inline(always)]
#[allow(clippy::too_many_arguments)]
fn blend_sdf_pixel(
    rgba: &mut [u8],
    pixel_idx: usize,
    px: i32,
    dy: f32,
    cx: f32,
    hw: f32,
    r: f32,
    bg_color: [u8; 4],
    border_color: [u8; 4],
    has_border: bool,
) {
    let dx = (px as f32 + 0.5 - cx).abs() - (hw - r);
    let dist = dx.max(0.0).hypot(dy.max(0.0)) + dx.max(dy).min(0.0) - r;
    let cov = (0.5 - dist).clamp(0.0, 1.0);
    if cov <= 0.0 {
        return;
    }

    let border_t = if has_border && dist > -1.0 {
        (dist + 1.0).clamp(0.0, 1.0)
    } else {
        0.0
    };

    let src_r = (bg_color[0] as f32 * (1.0 - border_t) + border_color[0] as f32 * border_t) / 255.0;
    let src_g = (bg_color[1] as f32 * (1.0 - border_t) + border_color[1] as f32 * border_t) / 255.0;
    let src_b = (bg_color[2] as f32 * (1.0 - border_t) + border_color[2] as f32 * border_t) / 255.0;
    let src_a = ((bg_color[3] as f32 * (1.0 - border_t) + border_color[3] as f32 * border_t) / 255.0) * cov;

    let idx = pixel_idx * 4;
    let dst_r = rgba[idx] as f32 / 255.0;
    let dst_g = rgba[idx + 1] as f32 / 255.0;
    let dst_b = rgba[idx + 2] as f32 / 255.0;
    let dst_a = rgba[idx + 3] as f32 / 255.0;

    let out_a = src_a + dst_a * (1.0 - src_a);
    let out_r = src_r * src_a + dst_r * (1.0 - src_a);
    let out_g = src_g * src_a + dst_g * (1.0 - src_a);
    let out_b = src_b * src_a + dst_b * (1.0 - src_a);

    rgba[idx] = (out_r.clamp(0.0, 1.0) * 255.0).round() as u8;
    rgba[idx + 1] = (out_g.clamp(0.0, 1.0) * 255.0).round() as u8;
    rgba[idx + 2] = (out_b.clamp(0.0, 1.0) * 255.0).round() as u8;
    rgba[idx + 3] = (out_a.clamp(0.0, 1.0) * 255.0).round() as u8;
}

#[allow(clippy::too_many_arguments)]
fn draw_rgba_icon(
    rgba: &mut [u8],
    buf_w: i32,
    buf_h: i32,
    x: f32,
    y: f32,
    size: f32,
    src: &[u8],
    src_w: u32,
    src_h: u32,
) {
    let dst_size = size.round().max(1.0) as i32;
    let x0 = x.round() as i32;
    let y0 = y.round() as i32;
    for dy in 0..dst_size {
        let py = y0 + dy;
        if py < 0 || py >= buf_h {
            continue;
        }
        let sy = ((dy as f32 / dst_size as f32) * src_h as f32) as u32;
        let sy = sy.min(src_h - 1);
        for dx in 0..dst_size {
            let px = x0 + dx;
            if px < 0 || px >= buf_w {
                continue;
            }
            let sx = ((dx as f32 / dst_size as f32) * src_w as f32) as u32;
            let sx = sx.min(src_w - 1);
            let sidx = ((sy * src_w + sx) as usize) * 4;
            if sidx + 3 >= src.len() {
                continue;
            }
            let src_a = src[sidx + 3] as f32 / 255.0;
            if src_a <= 0.0 {
                continue;
            }
            let src_r = src[sidx] as f32 / 255.0;
            let src_g = src[sidx + 1] as f32 / 255.0;
            let src_b = src[sidx + 2] as f32 / 255.0;

            let idx = ((py as usize) * (buf_w as usize) + (px as usize)) * 4;
            let dst_r = rgba[idx] as f32 / 255.0;
            let dst_g = rgba[idx + 1] as f32 / 255.0;
            let dst_b = rgba[idx + 2] as f32 / 255.0;
            let dst_a = rgba[idx + 3] as f32 / 255.0;

            let out_a = src_a + dst_a * (1.0 - src_a);
            let out_r = src_r * src_a + dst_r * (1.0 - src_a);
            let out_g = src_g * src_a + dst_g * (1.0 - src_a);
            let out_b = src_b * src_a + dst_b * (1.0 - src_a);

            rgba[idx] = (out_r.clamp(0.0, 1.0) * 255.0).round() as u8;
            rgba[idx + 1] = (out_g.clamp(0.0, 1.0) * 255.0).round() as u8;
            rgba[idx + 2] = (out_b.clamp(0.0, 1.0) * 255.0).round() as u8;
            rgba[idx + 3] = (out_a.clamp(0.0, 1.0) * 255.0).round() as u8;
        }
    }
}

fn load_system_font() -> Option<Font> {
    if let Ok(out) = std::process::Command::new("fc-match")
        .args(["-f", "%{file}", "sans"])
        .output()
    {
        let path = String::from_utf8_lossy(&out.stdout).trim().to_string();
        if !path.is_empty() {
            if let Ok(bytes) = std::fs::read(&path) {
                if let Ok(font) = Font::from_bytes(bytes, FontSettings::default()) {
                    return Some(font);
                }
            }
        }
    }

    const CANDIDATES: &[&str] = &[
        "/usr/share/fonts/TTF/DejaVuSans.ttf",
        "/usr/share/fonts/truetype/dejavu/DejaVuSans.ttf",
        "/usr/share/fonts/noto/NotoSans-Regular.ttf",
        "/usr/share/fonts/truetype/noto/NotoSans-Regular.ttf",
        "/usr/share/fonts/liberation/LiberationSans-Regular.ttf",
        "/usr/share/fonts/truetype/liberation/LiberationSans-Regular.ttf",
        "/usr/share/fonts/Adwaita/AdwaitaSans-Regular.ttf",
    ];
    for path in CANDIDATES {
        if let Ok(bytes) = std::fs::read(path) {
            if let Ok(font) = Font::from_bytes(bytes, FontSettings::default()) {
                return Some(font);
            }
        }
    }
    None
}
