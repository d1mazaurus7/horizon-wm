use std::{collections::HashMap, ffi::CString};

use smithay::{
    backend::{
        allocator::Fourcc,
        renderer::{
            element::{texture::TextureRenderElement, Id, Kind},
            gles::{ffi, GlesError, GlesRenderer, GlesTexture},
            utils::{draw_render_elements, DamageBag},
            Bind, Color32F, Frame, Offscreen, Renderer,
        },
    },
    utils::{Buffer as BufferCoord, Physical, Rectangle, Size, Transform},
};
use tracing::error;

use crate::render::{HorizonRenderElement, BACKGROUND_COLOR};

const VERT_SRC: &str = r#"#version 100
attribute vec2 a_pos;
varying vec2 v_uv;
void main() {
    v_uv = a_pos * 0.5 + 0.5;
    gl_Position = vec4(a_pos, 0.0, 1.0);
}
"#;

const KAWASE_DOWN_FRAG: &str = r#"#version 100
precision mediump float;
varying vec2 v_uv;
uniform sampler2D u_tex;
uniform vec2 u_halfpixel;
uniform float u_offset;
void main() {
    vec2 off = u_halfpixel * u_offset;
    vec4 sum = texture2D(u_tex, v_uv) * 4.0;
    sum += texture2D(u_tex, v_uv - off);
    sum += texture2D(u_tex, v_uv + off);
    sum += texture2D(u_tex, v_uv + vec2(off.x, -off.y));
    sum += texture2D(u_tex, v_uv - vec2(off.x, -off.y));
    gl_FragColor = sum / 8.0;
}
"#;

const KAWASE_UP_FRAG: &str = r#"#version 100
precision mediump float;
varying vec2 v_uv;
uniform sampler2D u_tex;
uniform vec2 u_halfpixel;
uniform float u_offset;
uniform float u_dim;
void main() {
    vec2 off = u_halfpixel * u_offset;
    vec4 sum = texture2D(u_tex, v_uv + vec2(-off.x * 2.0, 0.0));
    sum += texture2D(u_tex, v_uv + vec2(-off.x, off.y)) * 2.0;
    sum += texture2D(u_tex, v_uv + vec2(0.0, off.y * 2.0));
    sum += texture2D(u_tex, v_uv + vec2(off.x, off.y)) * 2.0;
    sum += texture2D(u_tex, v_uv + vec2(off.x * 2.0, 0.0));
    sum += texture2D(u_tex, v_uv + vec2(off.x, -off.y)) * 2.0;
    sum += texture2D(u_tex, v_uv + vec2(0.0, -off.y * 2.0));
    sum += texture2D(u_tex, v_uv + vec2(-off.x, -off.y)) * 2.0;
    vec4 col = sum / 12.0;
    col.rgb = mix(col.rgb, vec3(0.03, 0.03, 0.05), u_dim);
    gl_FragColor = vec4(col.rgb, 1.0);
}
"#;

const ROUNDED_CROP_FRAG: &str = r#"#version 100
precision mediump float;
varying vec2 v_uv;
uniform sampler2D u_tex;
uniform vec2 u_screen_size;
uniform vec4 u_rect;
uniform float u_radius;

float rounded_box_sdf(vec2 p, vec2 half_size, float r) {
    vec2 q = abs(p) - (half_size - vec2(r));
    return length(max(q, 0.0)) + min(max(q.x, q.y), 0.0) - r;
}

void main() {
    vec2 half_size = u_rect.zw * 0.5;
    float r = clamp(u_radius, 0.0, min(half_size.x, half_size.y));
    vec2 local_p = (v_uv - 0.5) * u_rect.zw;
    float dist = rounded_box_sdf(local_p, half_size, r);
    float cov = 1.0 - smoothstep(-0.6, 0.6, dist);
    if (cov <= 0.001) discard;
    vec2 screen_uv = (u_rect.xy + v_uv * u_rect.zw) / u_screen_size;
    vec4 col = texture2D(u_tex, clamp(screen_uv, 0.0, 1.0));
    gl_FragColor = vec4(col.rgb * cov, cov);
}
"#;

struct KawaseProgram {
    program: ffi::types::GLuint,
    attr_pos: ffi::types::GLint,
    u_tex: ffi::types::GLint,
    u_halfpixel: ffi::types::GLint,
    u_offset: ffi::types::GLint,
    u_dim: ffi::types::GLint,
}

struct RoundedCropProgram {
    program: ffi::types::GLuint,
    attr_pos: ffi::types::GLint,
    u_tex: ffi::types::GLint,
    u_screen_size: ffi::types::GLint,
    u_rect: ffi::types::GLint,
    u_radius: ffi::types::GLint,
}

struct BlurResources {
    fbo: ffi::types::GLuint,
    vbo: ffi::types::GLuint,
    down: KawaseProgram,
    up: KawaseProgram,
    crop: RoundedCropProgram,
}

struct CropTextureEntry {
    size: (i32, i32),
    tex: GlesTexture,
    elem_id: Id,
    damage_bag: DamageBag<i32, BufferCoord>,
}

struct BlurTextures {
    size: (i32, i32),
    src: GlesTexture,
    pyr1: GlesTexture,
    pyr2: GlesTexture,
    pyr3: GlesTexture,
    out: GlesTexture,
    elem_id: Id,
    damage_bag: DamageBag<i32, BufferCoord>,
}

/// Reusable GPU Dual Kawase backdrop blur pass for full-screen overlays.
pub struct BackdropBlur {
    res: Option<BlurResources>,
    textures: Option<BlurTextures>,
    crops: HashMap<String, CropTextureEntry>,
    init_failed: bool,
}

impl Default for BackdropBlur {
    fn default() -> Self {
        Self::new()
    }
}

impl BackdropBlur {
    pub fn new() -> Self {
        Self {
            res: None,
            textures: None,
            crops: HashMap::new(),
            init_failed: false,
        }
    }

    /// Renders `elements` offscreen, applies Dual Kawase blur scaled by `strength` (`0.0..=1.0`),
    /// and returns a full-screen [`TextureRenderElement`].
    pub fn blur_elements(
        &mut self,
        renderer: &mut GlesRenderer,
        output_size: (i32, i32),
        elements: &[HorizonRenderElement],
        strength: f32,
    ) -> Option<TextureRenderElement<GlesTexture>> {
        let dim = strength.clamp(0.0, 1.0) * 0.22;
        self.blur_elements_with_params(renderer, output_size, elements, strength, 2.4, dim, 1.0)
    }

    /// Renders `elements` offscreen and applies Dual Kawase blur into the internal `out` texture.
    pub fn prepare_blur(
        &mut self,
        renderer: &mut GlesRenderer,
        output_size: (i32, i32),
        elements: &[HorizonRenderElement],
        strength: f32,
        offset_scale: f32,
        dim: f32,
    ) -> bool {
        if self.init_failed || output_size.0 <= 0 || output_size.1 <= 0 {
            return false;
        }

        if self.res.is_none() {
            match init_resources(renderer) {
                Ok(r) => self.res = Some(r),
                Err(err) => {
                    error!(error = ?err, "blur: failed to initialize GLES shaders");
                    self.init_failed = true;
                    return false;
                }
            }
        }

        if self.textures.as_ref().is_none_or(|t| t.size != output_size) {
            match create_textures(renderer, output_size) {
                Ok(t) => self.textures = Some(t),
                Err(err) => {
                    error!(error = ?err, "blur: failed to allocate pyramid textures");
                    return false;
                }
            }
        }

        let Some(texs) = self.textures.as_mut() else {
            return false;
        };
        let out_phys: Size<i32, Physical> = output_size.into();
        let full_damage = Rectangle::from_size(out_phys);

        let render_res = (|| -> Result<
            smithay::backend::renderer::sync::SyncPoint,
            GlesError,
        > {
            let mut target = renderer.bind(&mut texs.src)?;
            let mut frame = renderer.render(&mut target, out_phys, Transform::Normal)?;
            let clear_color = Color32F::new(
                BACKGROUND_COLOR[0],
                BACKGROUND_COLOR[1],
                BACKGROUND_COLOR[2],
                BACKGROUND_COLOR[3],
            );
            frame.clear(clear_color, &[full_damage])?;
            draw_render_elements(&mut frame, 1.0, elements, &[full_damage])?;
            frame.finish()
        })();

        if let Err(err) = render_res {
            error!(error = ?err, "blur: offscreen scene render failed");
            return false;
        }

        let Some(res) = self.res.as_ref() else {
            return false;
        };
        let w0 = output_size.0;
        let h0 = output_size.1;
        let w1 = (w0 / 2).max(1);
        let h1 = (h0 / 2).max(1);
        let w2 = (w0 / 4).max(1);
        let h2 = (h0 / 4).max(1);
        let w3 = (w0 / 8).max(1);
        let h3 = (h0 / 8).max(1);

        let offset = 0.5 + strength.clamp(0.0, 1.0) * offset_scale.max(0.0);
        let final_dim = dim.clamp(0.0, 1.0);

        let gl_res = renderer.with_context(|gl| unsafe {
            gl.Disable(ffi::BLEND);
            gl.Disable(ffi::SCISSOR_TEST);
            gl.BindFramebuffer(ffi::FRAMEBUFFER, res.fbo);
            gl.BindBuffer(ffi::ARRAY_BUFFER, res.vbo);
            gl.ActiveTexture(ffi::TEXTURE0);

            // Downsample: src -> pyr1 -> pyr2 -> pyr3
            gl.UseProgram(res.down.program);
            gl.EnableVertexAttribArray(res.down.attr_pos as u32);
            gl.VertexAttribDivisor(res.down.attr_pos as u32, 0);
            gl.VertexAttribPointer(res.down.attr_pos as u32, 2, ffi::FLOAT, ffi::FALSE, 0, std::ptr::null());
            gl.Uniform1i(res.down.u_tex, 0);
            gl.Uniform1f(res.down.u_offset, offset);

            blit_pass(gl, res.down.u_halfpixel, texs.src.tex_id(), texs.pyr1.tex_id(), w1, h1);
            blit_pass(gl, res.down.u_halfpixel, texs.pyr1.tex_id(), texs.pyr2.tex_id(), w2, h2);
            blit_pass(gl, res.down.u_halfpixel, texs.pyr2.tex_id(), texs.pyr3.tex_id(), w3, h3);
            gl.DisableVertexAttribArray(res.down.attr_pos as u32);

            // Upsample: pyr3 -> pyr2 -> pyr1 -> out
            gl.UseProgram(res.up.program);
            gl.EnableVertexAttribArray(res.up.attr_pos as u32);
            gl.VertexAttribDivisor(res.up.attr_pos as u32, 0);
            gl.VertexAttribPointer(res.up.attr_pos as u32, 2, ffi::FLOAT, ffi::FALSE, 0, std::ptr::null());
            gl.Uniform1i(res.up.u_tex, 0);
            gl.Uniform1f(res.up.u_offset, offset);

            gl.Uniform1f(res.up.u_dim, 0.0);
            blit_pass(gl, res.up.u_halfpixel, texs.pyr3.tex_id(), texs.pyr2.tex_id(), w2, h2);
            blit_pass(gl, res.up.u_halfpixel, texs.pyr2.tex_id(), texs.pyr1.tex_id(), w1, h1);
            gl.Uniform1f(res.up.u_dim, final_dim);
            blit_pass(gl, res.up.u_halfpixel, texs.pyr1.tex_id(), texs.out.tex_id(), w0, h0);

            gl.DisableVertexAttribArray(res.up.attr_pos as u32);
            gl.BindTexture(ffi::TEXTURE_2D, 0);
            gl.BindBuffer(ffi::ARRAY_BUFFER, 0);
            gl.UseProgram(0);
            gl.BindFramebuffer(ffi::FRAMEBUFFER, 0);
            gl.Viewport(0, 0, w0, h0);
        });

        if let Err(err) = gl_res {
            error!(error = ?err, "blur: GLES Kawase pass failed");
            return false;
        }
        true
    }

    /// Crops a rounded rectangle from the most recent `prepare_blur` output into a cached texture.
    pub fn crop_rounded_rect(
        &mut self,
        renderer: &mut GlesRenderer,
        key: &str,
        output_size: (i32, i32),
        rect: (f32, f32, f32, f32),
        corner_radius: f32,
    ) -> Option<TextureRenderElement<GlesTexture>> {
        self.crop_rounded_rect_with_alpha(renderer, key, output_size, rect, corner_radius, 1.0)
    }

    /// Crops a rounded rectangle from the most recent `prepare_blur` output into a cached texture
    /// with the specified opacity multiplier (`0.0..=1.0`).
    pub fn crop_rounded_rect_with_alpha(
        &mut self,
        renderer: &mut GlesRenderer,
        key: &str,
        output_size: (i32, i32),
        rect: (f32, f32, f32, f32),
        corner_radius: f32,
        alpha: f32,
    ) -> Option<TextureRenderElement<GlesTexture>> {
        let cw = rect.2.ceil().max(1.0) as i32;
        let ch = rect.3.ceil().max(1.0) as i32;
        if output_size.0 <= 0 || output_size.1 <= 0 || cw <= 0 || ch <= 0 {
            return None;
        }

        let needs_alloc = self
            .crops
            .get(key)
            .is_none_or(|entry| entry.size != (cw, ch));
        if needs_alloc {
            let buf_size: Size<i32, BufferCoord> = (cw, ch).into();
            let tex: GlesTexture =
                match Offscreen::<GlesTexture>::create_buffer(renderer, Fourcc::Abgr8888, buf_size)
                {
                    Ok(t) => t,
                    Err(err) => {
                        error!(error = ?err, key, "blur: failed to allocate widget crop texture");
                        return None;
                    }
                };
            self.crops.insert(
                key.to_string(),
                CropTextureEntry {
                    size: (cw, ch),
                    tex,
                    elem_id: Id::new(),
                    damage_bag: DamageBag::new(1),
                },
            );
        }

        let res = self.res.as_ref()?;
        let out_tex_id = self.textures.as_ref()?.out.tex_id();
        let entry = self.crops.get_mut(key)?;
        let dst_tex_id = entry.tex.tex_id();

        let gl_res = renderer.with_context(|gl| unsafe {
            gl.Disable(ffi::BLEND);
            gl.Disable(ffi::SCISSOR_TEST);
            gl.BindFramebuffer(ffi::FRAMEBUFFER, res.fbo);
            gl.FramebufferTexture2D(
                ffi::FRAMEBUFFER,
                ffi::COLOR_ATTACHMENT0,
                ffi::TEXTURE_2D,
                dst_tex_id,
                0,
            );
            gl.Viewport(0, 0, cw, ch);
            gl.ClearColor(0.0, 0.0, 0.0, 0.0);
            gl.Clear(ffi::COLOR_BUFFER_BIT);

            gl.BindBuffer(ffi::ARRAY_BUFFER, res.vbo);
            gl.ActiveTexture(ffi::TEXTURE0);
            gl.BindTexture(ffi::TEXTURE_2D, out_tex_id);

            gl.UseProgram(res.crop.program);
            gl.EnableVertexAttribArray(res.crop.attr_pos as u32);
            gl.VertexAttribDivisor(res.crop.attr_pos as u32, 0);
            gl.VertexAttribPointer(
                res.crop.attr_pos as u32,
                2,
                ffi::FLOAT,
                ffi::FALSE,
                0,
                std::ptr::null(),
            );
            gl.Uniform1i(res.crop.u_tex, 0);
            gl.Uniform2f(
                res.crop.u_screen_size,
                output_size.0 as f32,
                output_size.1 as f32,
            );
            gl.Uniform4f(res.crop.u_rect, rect.0, rect.1, cw as f32, ch as f32);
            gl.Uniform1f(res.crop.u_radius, corner_radius.max(0.0));

            gl.DrawArrays(ffi::TRIANGLE_STRIP, 0, 4);

            gl.DisableVertexAttribArray(res.crop.attr_pos as u32);
            gl.BindTexture(ffi::TEXTURE_2D, 0);
            gl.BindBuffer(ffi::ARRAY_BUFFER, 0);
            gl.UseProgram(0);
            gl.BindFramebuffer(ffi::FRAMEBUFFER, 0);
            gl.Viewport(0, 0, output_size.0, output_size.1);
        });

        if let Err(err) = gl_res {
            error!(error = ?err, key, "blur: widget rounded crop failed");
            return None;
        }

        let buf_size: Size<i32, BufferCoord> = (cw, ch).into();
        entry.damage_bag.add([Rectangle::from_size(buf_size)]);
        let snap = entry.damage_bag.snapshot();
        let eff_alpha = alpha.clamp(0.0, 1.0);

        Some(TextureRenderElement::from_texture_with_damage(
            entry.elem_id.clone(),
            renderer.context_id(),
            (rect.0 as f64, rect.1 as f64),
            entry.tex.clone(),
            1,
            Transform::Normal,
            if eff_alpha < 0.999 { Some(eff_alpha) } else { None },
            None,
            None,
            None,
            snap,
            Kind::Unspecified,
        ))
    }

    /// Returns the number of cached crop textures.
    pub fn crop_count(&self) -> usize {
        self.crops.len()
    }

    /// Retains only cached crop textures whose keys satisfy the predicate.
    pub fn retain_crops<F: FnMut(&str) -> bool>(&mut self, mut f: F) {
        self.crops.retain(|k, _| f(k));
    }

    /// Renders `elements` offscreen, applies Dual Kawase blur with custom `offset_scale`, `dim`, and `alpha`,
    /// and returns a full-screen [`TextureRenderElement`].
    pub fn blur_elements_with_params(
        &mut self,
        renderer: &mut GlesRenderer,
        output_size: (i32, i32),
        elements: &[HorizonRenderElement],
        strength: f32,
        offset_scale: f32,
        dim: f32,
        alpha: f32,
    ) -> Option<TextureRenderElement<GlesTexture>> {
        if !self.prepare_blur(renderer, output_size, elements, strength, offset_scale, dim) {
            return None;
        }

        let texs = self.textures.as_mut()?;
        let buf_size: Size<i32, BufferCoord> = output_size.into();
        texs.damage_bag.add([Rectangle::from_size(buf_size)]);
        let snap = texs.damage_bag.snapshot();

        Some(TextureRenderElement::from_texture_with_damage(
            texs.elem_id.clone(),
            renderer.context_id(),
            (0.0, 0.0),
            texs.out.clone(),
            1,
            Transform::Normal,
            Some(alpha.clamp(0.0, 1.0)),
            None,
            None,
            None,
            snap,
            Kind::Unspecified,
        ))
    }
}

unsafe fn blit_pass(
    gl: &ffi::Gles2,
    u_halfpixel: ffi::types::GLint,
    src_tex: ffi::types::GLuint,
    dst_tex: ffi::types::GLuint,
    dst_w: i32,
    dst_h: i32,
) {
    gl.FramebufferTexture2D(
        ffi::FRAMEBUFFER,
        ffi::COLOR_ATTACHMENT0,
        ffi::TEXTURE_2D,
        dst_tex,
        0,
    );
    gl.Viewport(0, 0, dst_w, dst_h);
    gl.Uniform2f(
        u_halfpixel,
        0.5 / dst_w.max(1) as f32,
        0.5 / dst_h.max(1) as f32,
    );
    gl.BindTexture(ffi::TEXTURE_2D, src_tex);
    gl.DrawArrays(ffi::TRIANGLE_STRIP, 0, 4);
}

fn create_linear_tex(renderer: &mut GlesRenderer, size: (i32, i32)) -> Result<GlesTexture, GlesError> {
    let sz: Size<i32, BufferCoord> = (size.0.max(1), size.1.max(1)).into();
    let tex: GlesTexture = Offscreen::<GlesTexture>::create_buffer(renderer, Fourcc::Abgr8888, sz)?;
    renderer.with_context(|gl| unsafe {
        gl.BindTexture(ffi::TEXTURE_2D, tex.tex_id());
        gl.TexParameteri(ffi::TEXTURE_2D, ffi::TEXTURE_MIN_FILTER, ffi::LINEAR as i32);
        gl.TexParameteri(ffi::TEXTURE_2D, ffi::TEXTURE_MAG_FILTER, ffi::LINEAR as i32);
        gl.TexParameteri(ffi::TEXTURE_2D, ffi::TEXTURE_WRAP_S, ffi::CLAMP_TO_EDGE as i32);
        gl.TexParameteri(ffi::TEXTURE_2D, ffi::TEXTURE_WRAP_T, ffi::CLAMP_TO_EDGE as i32);
        gl.BindTexture(ffi::TEXTURE_2D, 0);
    })?;
    Ok(tex)
}

fn create_textures(renderer: &mut GlesRenderer, size: (i32, i32)) -> Result<BlurTextures, GlesError> {
    let src = create_linear_tex(renderer, size)?;
    let pyr1 = create_linear_tex(renderer, ((size.0 / 2).max(1), (size.1 / 2).max(1)))?;
    let pyr2 = create_linear_tex(renderer, ((size.0 / 4).max(1), (size.1 / 4).max(1)))?;
    let pyr3 = create_linear_tex(renderer, ((size.0 / 8).max(1), (size.1 / 8).max(1)))?;
    let out = create_linear_tex(renderer, size)?;
    Ok(BlurTextures {
        size,
        src,
        pyr1,
        pyr2,
        pyr3,
        out,
        elem_id: Id::new(),
        damage_bag: DamageBag::new(1),
    })
}

fn init_resources(renderer: &mut GlesRenderer) -> Result<BlurResources, GlesError> {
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

        let down = build_prog(gl, KAWASE_DOWN_FRAG)?;
        let up = build_prog(gl, KAWASE_UP_FRAG)?;
        let crop = build_crop_prog(gl)?;
        Ok(BlurResources { fbo, vbo, down, up, crop })
    })?
}

unsafe fn build_crop_prog(gl: &ffi::Gles2) -> Result<RoundedCropProgram, GlesError> {
    let vert = compile_shader(gl, ffi::VERTEX_SHADER, VERT_SRC)?;
    let frag = compile_shader(gl, ffi::FRAGMENT_SHADER, ROUNDED_CROP_FRAG)?;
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
        gl.DeleteProgram(program);
        return Err(GlesError::ShaderCompileError);
    }

    Ok(RoundedCropProgram {
        program,
        attr_pos: gl.GetAttribLocation(program, CString::new("a_pos").unwrap().as_ptr()),
        u_tex: gl.GetUniformLocation(program, CString::new("u_tex").unwrap().as_ptr()),
        u_screen_size: gl.GetUniformLocation(program, CString::new("u_screen_size").unwrap().as_ptr()),
        u_rect: gl.GetUniformLocation(program, CString::new("u_rect").unwrap().as_ptr()),
        u_radius: gl.GetUniformLocation(program, CString::new("u_radius").unwrap().as_ptr()),
    })
}

unsafe fn build_prog(gl: &ffi::Gles2, frag_src: &str) -> Result<KawaseProgram, GlesError> {
    let vert = compile_shader(gl, ffi::VERTEX_SHADER, VERT_SRC)?;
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
        gl.DeleteProgram(program);
        return Err(GlesError::ShaderCompileError);
    }

    Ok(KawaseProgram {
        program,
        attr_pos: gl.GetAttribLocation(program, CString::new("a_pos").unwrap().as_ptr()),
        u_tex: gl.GetUniformLocation(program, CString::new("u_tex").unwrap().as_ptr()),
        u_halfpixel: gl.GetUniformLocation(program, CString::new("u_halfpixel").unwrap().as_ptr()),
        u_offset: gl.GetUniformLocation(program, CString::new("u_offset").unwrap().as_ptr()),
        u_dim: gl.GetUniformLocation(program, CString::new("u_dim").unwrap().as_ptr()),
    })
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
        gl.DeleteShader(shader);
        return Err(GlesError::ShaderCompileError);
    }
    Ok(shader)
}
