use smithay::{
    backend::{
        allocator::Fourcc,
        renderer::{
            element::{
                memory::{MemoryRenderBuffer, MemoryRenderBufferRenderElement},
                render_elements,
                solid::SolidColorRenderElement,
                surface::{render_elements_from_surface_tree, WaylandSurfaceRenderElement},
                texture::TextureRenderElement,
                utils::RescaleRenderElement,
                Element, Kind,
            },
            damage::OutputDamageTracker,
            gles::{
                element::PixelShaderElement, GlesPixelProgram, GlesRenderer, GlesTexture, Uniform,
                UniformName, UniformType,
            },
            utils::draw_render_elements,
            Bind, Color32F, ExportMem, Frame, Offscreen, Renderer,
        },
        winit::WinitGraphicsBackend,
    },
    desktop::{layer_map_for_output, PopupManager},
    utils::{Buffer as BufferCoord, Physical, Point, Rectangle, Transform},
    wayland::{
        compositor::{with_surface_tree_downward, SurfaceAttributes, TraversalAction},
        seat::WaylandFocus,
    },
    wayland::shell::wlr_layer::Layer,
};
use tracing::error;

use crate::{
    layout::{self, BorderCacheKey, ShadowCacheKey},
    state::HorizonState,

};

/// Solid dark background color for the compositor.
pub const BACKGROUND_COLOR: [f32; 4] = [0.08, 0.08, 0.11, 1.0];

const CURSOR_WIDTH: usize = 14;
const CURSOR_HEIGHT: usize = 20;

const SHADOW_FRAG: &str = r#"
precision mediump float;
varying vec2 v_coords;
uniform vec2 size;
uniform float alpha;

uniform vec2 u_half_size;
uniform float u_radius;
uniform float u_blur;
uniform vec4 u_color;

float rounded_box_sdf(vec2 p, vec2 b, float r) {
    vec2 q = abs(p) - (b - vec2(r));
    return length(max(q, 0.0)) + min(max(q.x, q.y), 0.0) - r;
}

void main() {
    vec2 p = (v_coords - 0.5) * size;
    float dist = rounded_box_sdf(p, u_half_size, u_radius);
    float cov = 0.0;
    if (u_blur <= 0.01) {
        cov = clamp(0.5 - dist, 0.0, 1.0);
    } else {
        float inner_edge = -min(u_blur * 0.2, 2.0);
        float t = 1.0 - smoothstep(inner_edge, u_blur, dist);
        cov = t * t;
    }
    float a = u_color.a * cov * alpha;
    gl_FragColor = vec4(u_color.rgb * a, a);
}
"#;

const BORDER_FRAG: &str = r#"
precision mediump float;
varying vec2 v_coords;
uniform vec2 size;
uniform float alpha;

uniform vec2 u_half_size;
uniform float u_radius;
uniform float u_border_width;
uniform vec4 u_color;

float rounded_box_sdf(vec2 p, vec2 b, float r) {
    vec2 q = abs(p) - (b - vec2(r));
    return length(max(q, 0.0)) + min(max(q.x, q.y), 0.0) - r;
}

void main() {
    vec2 p = (v_coords - 0.5) * size;
    float dist = rounded_box_sdf(p, u_half_size, u_radius);
    float outer_cov = clamp(0.5 - dist, 0.0, 1.0);
    float inner_cov = clamp(dist + u_border_width + 0.5, 0.0, 1.0);
    float cov = outer_cov * inner_cov;
    float a = u_color.a * cov * alpha;
    gl_FragColor = vec4(u_color.rgb * a, a);
}
"#;

const VISUALIZER_FRAG: &str = r#"
precision mediump float;
varying vec2 v_coords;
uniform vec2 size;
uniform float alpha;

uniform vec2 u_half_size;
uniform float u_radius;
uniform vec4 u_color_base;
uniform vec4 u_color_tip;
uniform vec2 u_dir;

float rounded_box_sdf(vec2 p, vec2 b, float r) {
    vec2 q = abs(p) - (b - vec2(r));
    return length(max(q, 0.0)) + min(max(q.x, q.y), 0.0) - r;
}

void main() {
    vec2 p = (v_coords - 0.5) * size;
    float dist = rounded_box_sdf(p, u_half_size, u_radius);
    float cov = clamp(0.5 - dist, 0.0, 1.0);
    if (cov <= 0.001) discard;
    float t = clamp(dot(v_coords - 0.5, u_dir) + 0.5, 0.0, 1.0);
    vec4 col = mix(u_color_base, u_color_tip, t);
    float a = col.a * cov * alpha;
    gl_FragColor = vec4(col.rgb * a, a);
}
"#;

/// Lazily compiled GPU shader for zero-allocation window drop shadows.
#[derive(Default)]
pub struct ShadowShader {
    program: Option<GlesPixelProgram>,
    failed: bool,
}

impl ShadowShader {
    fn get_or_compile(&mut self, renderer: &mut GlesRenderer) -> Option<&GlesPixelProgram> {
        if self.program.is_none() && !self.failed {
            let uniforms = [
                UniformName::new("u_half_size", UniformType::_2f),
                UniformName::new("u_radius", UniformType::_1f),
                UniformName::new("u_blur", UniformType::_1f),
                UniformName::new("u_color", UniformType::_4f),
            ];
            match renderer.compile_custom_pixel_shader(SHADOW_FRAG, &uniforms) {
                Ok(prog) => self.program = Some(prog),
                Err(err) => {
                    error!(error = %err, "Failed to compile window shadow shader");
                    self.failed = true;
                }
            }
        }
        self.program.as_ref()
    }
}

/// Lazily compiled GPU shader for zero-allocation window SDF borders.
#[derive(Default)]
pub struct BorderShader {
    program: Option<GlesPixelProgram>,
    failed: bool,
}

impl BorderShader {
    fn get_or_compile(&mut self, renderer: &mut GlesRenderer) -> Option<&GlesPixelProgram> {
        if self.program.is_none() && !self.failed {
            let uniforms = [
                UniformName::new("u_half_size", UniformType::_2f),
                UniformName::new("u_radius", UniformType::_1f),
                UniformName::new("u_border_width", UniformType::_1f),
                UniformName::new("u_color", UniformType::_4f),
            ];
            match renderer.compile_custom_pixel_shader(BORDER_FRAG, &uniforms) {
                Ok(prog) => self.program = Some(prog),
                Err(err) => {
                    error!(error = %err, "Failed to compile window border shader");
                    self.failed = true;
                }
            }
        }
        self.program.as_ref()
    }
}

/// Lazily compiled GPU shader for anti-aliased 2D/3D elliptical orbit rings in Overview mode.
const ORBIT_FRAG: &str = r#"
precision mediump float;
varying vec2 v_coords;
uniform vec2 size;
uniform float alpha;

uniform float u_radius;
uniform float u_cos_tilt;
uniform float u_sin_tilt;
uniform float u_fov;
uniform float u_thickness;
uniform vec4 u_color;

void main() {
    vec2 p = (v_coords - 0.5) * size;
    float cos_t = max(u_cos_tilt, 0.08);
    vec2 pf = p / u_fov;
    float rf = u_radius / u_fov;
    float denom = cos_t + pf.y * u_sin_tilt;
    if (denom <= 0.01) {
        gl_FragColor = vec4(0.0);
        return;
    }
    float x0 = (pf.x * cos_t) / denom;
    float z0 = pf.y / denom;
    float r3 = length(vec2(x0, z0));
    float d3_px = abs(r3 - rf) * u_fov;
    float persp = clamp(denom / cos_t, 0.4, 2.0);
    float scale_approx = persp * mix(cos_t, 1.0, abs(x0) / max(r3, 0.0001));
    float dist_px = d3_px * max(scale_approx, 0.12);
    float cov = clamp(1.0 - (dist_px - u_thickness * 0.5), 0.0, 1.0);
    float a = u_color.a * cov * alpha;
    gl_FragColor = vec4(u_color.rgb * a, a);
}
"#;

#[derive(Default)]
pub struct OrbitShader {
    program: Option<GlesPixelProgram>,
    failed: bool,
}

impl OrbitShader {
    fn get_or_compile(&mut self, renderer: &mut GlesRenderer) -> Option<&GlesPixelProgram> {
        if self.program.is_none() && !self.failed {
            let uniforms = [
                UniformName::new("u_radius", UniformType::_1f),
                UniformName::new("u_cos_tilt", UniformType::_1f),
                UniformName::new("u_sin_tilt", UniformType::_1f),
                UniformName::new("u_fov", UniformType::_1f),
                UniformName::new("u_thickness", UniformType::_1f),
                UniformName::new("u_color", UniformType::_4f),
            ];
            match renderer.compile_custom_pixel_shader(ORBIT_FRAG, &uniforms) {
                Ok(prog) => self.program = Some(prog),
                Err(err) => {
                    error!(error = %err, "Failed to compile orbit ring shader");
                    self.failed = true;
                }
            }
        }
        self.program.as_ref()
    }
}

/// Lazily compiled GPU shader for anti-aliased SDF audio visualizer bars with optional gradient.
#[derive(Default)]
pub struct VisualizerShader {
    program: Option<GlesPixelProgram>,
    failed: bool,
}

impl VisualizerShader {
    fn get_or_compile(&mut self, renderer: &mut GlesRenderer) -> Option<&GlesPixelProgram> {
        if self.program.is_none() && !self.failed {
            let uniforms = [
                UniformName::new("u_half_size", UniformType::_2f),
                UniformName::new("u_radius", UniformType::_1f),
                UniformName::new("u_color_base", UniformType::_4f),
                UniformName::new("u_color_tip", UniformType::_4f),
                UniformName::new("u_dir", UniformType::_2f),
            ];
            match renderer.compile_custom_pixel_shader(VISUALIZER_FRAG, &uniforms) {
                Ok(prog) => self.program = Some(prog),
                Err(err) => {
                    error!(error = %err, "Failed to compile audio visualizer shader");
                    self.failed = true;
                }
            }
        }
        self.program.as_ref()
    }
}

render_elements! {
    pub HorizonRenderElement<=GlesRenderer>;
    Cursor = MemoryRenderBufferRenderElement<GlesRenderer>,
    Ui = TextureRenderElement<GlesTexture>,
    Wayland = RescaleRenderElement<WaylandSurfaceRenderElement<GlesRenderer>>,
    WaylandSharp = WaylandSurfaceRenderElement<GlesRenderer>,
    Solid = SolidColorRenderElement,
    Shadow = PixelShaderElement,
}

/// Builds a crisp arrow cursor buffer (white fill with dark outline).
pub fn create_cursor_buffer() -> MemoryRenderBuffer {
    #[rustfmt::skip]
    const SHAPE: [&str; 20] = [
        "X.............",
        "XX............",
        "XOX...........",
        "XOOX..........",
        "XOOOX.........",
        "XOOOOX........",
        "XOOOOOX.......",
        "XOOOOOOX......",
        "XOOOOOOOX.....",
        "XOOOOOOOOX....",
        "XOOOOOOOOOX...",
        "XOOOOXXXXXX...",
        "XOOOX.........",
        "XOXOOX........",
        "XX.XOOX.......",
        "X..XOOX.......",
        "....XOOX......",
        "....XOOX......",
        ".....XX.......",
        "..............",
    ];

    let mut rgba = Vec::with_capacity(CURSOR_WIDTH * CURSOR_HEIGHT * 4);
    for row in SHAPE {
        for ch in row.bytes() {
            match ch {
                b'X' => rgba.extend_from_slice(&[15, 15, 20, 255]),
                b'O' => rgba.extend_from_slice(&[245, 245, 250, 255]),
                _ => rgba.extend_from_slice(&[0, 0, 0, 0]),
            }
        }
    }

    MemoryRenderBuffer::from_slice(
        &rgba,
        Fourcc::Abgr8888,
        (CURSOR_WIDTH as i32, CURSOR_HEIGHT as i32),
        1,
        Transform::Normal,
        None,
    )
}

/// Collects render elements (cursor, UI panels, notifications, layer surfaces, windows, borders) in front-to-back order.
pub fn collect_render_elements(
    renderer: &mut GlesRenderer,
    state: &mut HorizonState,
) -> Vec<HorizonRenderElement> {
    let mut cursor_elements = Vec::new();

    if let Ok(cursor_elem) = MemoryRenderBufferRenderElement::from_buffer(
        renderer,
        Point::<f64, _>::from(state.pointer_location),
        &state.cursor_buffer,
        None,
        None,
        None,
        Kind::Cursor,
    ) {
        cursor_elements.push(HorizonRenderElement::Cursor(cursor_elem));
    }

    let mut scene_elements = Vec::new();

    let notif_positions = state.notifications.card_positions(state.output_size);
    for (item, (nx, ny)) in state.notifications.items.iter().zip(notif_positions) {
        if let Ok(notif_elem) = MemoryRenderBufferRenderElement::from_buffer(
            renderer,
            Point::<f64, _>::from((nx as f64, ny as f64)),
            &item.buffer,
            None,
            None,
            None,
            Kind::Unspecified,
        ) {
            scene_elements.push(HorizonRenderElement::Cursor(notif_elem));
        }
    }

    push_layer_surfaces(renderer, state, &mut scene_elements, Layer::Overlay);
    push_layer_surfaces(renderer, state, &mut scene_elements, Layer::Top);

    let border_width = state.config.border.width.max(0);
    let corner_radius = state.config.corner_radius.max(0);
    let theme = state.ui_runtime.theme();
    let (active_color, inactive_color) = state
        .config
        .border
        .resolve_colors(theme.primary, theme.outline_variant);
    let shadow_enabled = state.config.shadow.enabled;
    let shadow_blur = state.config.shadow.blur.max(0.0);
    let shadow_spread = state.config.shadow.spread.clamp(-64.0, 128.0);
    let shadow_offset = (
        state.config.shadow.offset_x,
        state.config.shadow.offset_y,
    );
    let (active_shadow_color, active_shadow_alpha) =
        state.config.shadow.resolve(true, theme.shadow);
    let (inactive_shadow_color, inactive_shadow_alpha) =
        state.config.shadow.resolve(false, theme.shadow);
    let shadow_program = if shadow_enabled {
        state.shadow_shader.get_or_compile(renderer).cloned()
    } else {
        None
    };
    let border_program = if border_width > 0 {
        state.border_shader.get_or_compile(renderer).cloned()
    } else {
        None
    };
    let active_idx = state.active_window_idx;
    let camera_offset = state.camera_offset;
    let zoom = state.zoom;
    let is_mode_anim = state.mode_anim.is_some();
    let blur_cfg = state.config.blur.clone();

    let mut backdrop_elements = Vec::new();
    push_visualizer_elements(renderer, state, &mut backdrop_elements);
    let blur_factor = if state.config.blur_off_when_active_enabled() {
        state.wallpaper_blur_factor
    } else {
        1.0
    };
    if state.config.blur_wallpaper_enabled() && blur_cfg.strength > 0.01 && blur_factor > 0.002 {
        let mut bg_elements = Vec::new();
        push_layer_surfaces(renderer, state, &mut bg_elements, Layer::Background);
        if !bg_elements.is_empty() {
            if let Some(blurred_bg) = state.wallpaper_blur.blur_elements_with_params(
                renderer,
                state.output_size,
                &bg_elements,
                blur_cfg.strength,
                blur_cfg.offset,
                blur_cfg.dim,
                blur_factor,
            ) {
                backdrop_elements.push(HorizonRenderElement::Ui(blurred_bg));
                if blur_factor < 0.998 {
                    backdrop_elements.extend(bg_elements);
                }
            } else {
                backdrop_elements.extend(bg_elements);
            }
        }
    } else {
        push_layer_surfaces(renderer, state, &mut backdrop_elements, Layer::Background);
    }

    let mut desktop_widget_elements = Vec::new();
    if state.widget_ui_runtime.has_visible_panels()
        && state.output_size.0 > 0
        && state.output_size.1 > 0
    {
        let time_cfg = state.shell_config.widget.resolve_time();
        let cal_cfg = state.shell_config.widget.resolve_calendar();
        let lyrics_cfg = state.shell_config.widget.resolve_lyrics();
        let text_cfg = state.shell_config.widget.resolve_text();
        let rec_cfg = state.shell_config.widget.resolve_recorder();

        let time_blur = time_cfg.enabled
            && time_cfg.background
            && time_cfg.blur
            && time_cfg.blur_strength > 0.01;
        let cal_blur = cal_cfg.enabled
            && cal_cfg.background
            && cal_cfg.blur
            && cal_cfg.blur_strength > 0.01;
        let lyrics_blur = lyrics_cfg.enabled
            && lyrics_cfg.background
            && lyrics_cfg.blur
            && lyrics_cfg.blur_strength > 0.01;
        let text_blur = text_cfg.enabled
            && text_cfg.background
            && text_cfg.blur
            && text_cfg.blur_strength > 0.01;
        let rec_blur = rec_cfg.enabled
            && rec_cfg.background
            && rec_cfg.blur
            && rec_cfg.blur_strength > 0.01;

        let blur_prepared = if time_blur || cal_blur || lyrics_blur || text_blur || rec_blur {
            let mut strength = 0.0_f32;
            if time_blur {
                strength = strength.max(time_cfg.blur_strength);
            }
            if cal_blur {
                strength = strength.max(cal_cfg.blur_strength);
            }
            if lyrics_blur {
                strength = strength.max(lyrics_cfg.blur_strength);
            }
            if text_blur {
                strength = strength.max(text_cfg.blur_strength);
            }
            if rec_blur {
                strength = strength.max(rec_cfg.blur_strength);
            }
            state.widget_blur.prepare_blur(
                renderer,
                state.output_size,
                &backdrop_elements,
                strength,
                blur_cfg.offset,
                blur_cfg.dim,
            )
        } else {
            false
        };

        let rendered_widgets = state.widget_ui_runtime.render(renderer, state.output_size);
        let ctx_id = renderer.context_id();
        for gp in rendered_widgets {
            let (shift, corner_radius, want_panel_blur) = match gp.panel_id.as_str() {
                "widget-calendar" => (
                    (
                        cal_cfg.offset[0] as f64
                            + state.widget_calendar_offset.0
                            + state.widget_calendar_parallax.0,
                        cal_cfg.offset[1] as f64
                            + state.widget_calendar_offset.1
                            + state.widget_calendar_parallax.1,
                    ),
                    cal_cfg.corner_radius,
                    cal_blur,
                ),
                "widget-lyrics" => (
                    (
                        lyrics_cfg.offset[0] as f64
                            + state.widget_lyrics_offset.0
                            + state.widget_lyrics_parallax.0,
                        lyrics_cfg.offset[1] as f64
                            + state.widget_lyrics_offset.1
                            + state.widget_lyrics_parallax.1,
                    ),
                    lyrics_cfg.corner_radius,
                    lyrics_blur,
                ),
                "widget-text" => (
                    (
                        text_cfg.offset[0] as f64
                            + state.widget_text_offset.0
                            + state.widget_text_parallax.0,
                        text_cfg.offset[1] as f64
                            + state.widget_text_offset.1
                            + state.widget_text_parallax.1,
                    ),
                    text_cfg.corner_radius,
                    text_blur,
                ),
                "widget-recorder" => (
                    (
                        rec_cfg.offset[0] as f64
                            + state.widget_recorder_offset.0
                            + state.widget_recorder_parallax.0,
                        rec_cfg.offset[1] as f64
                            + state.widget_recorder_offset.1
                            + state.widget_recorder_parallax.1,
                    ),
                    rec_cfg.corner_radius,
                    rec_blur,
                ),
                _ => (
                    (
                        time_cfg.offset[0] as f64
                            + state.widget_time_offset.0
                            + state.widget_time_parallax.0,
                        time_cfg.offset[1] as f64
                            + state.widget_time_offset.1
                            + state.widget_time_parallax.1,
                    ),
                    time_cfg.corner_radius,
                    time_blur,
                ),
            };

            if let Some(ref text_buf) = gp.text_buffer {
                if let Ok(text_elem) = MemoryRenderBufferRenderElement::from_buffer(
                    renderer,
                    Point::<f64, _>::from((gp.text_loc.0 + shift.0, gp.text_loc.1 + shift.1)),
                    text_buf,
                    None,
                    None,
                    None,
                    Kind::Unspecified,
                ) {
                    desktop_widget_elements.push(HorizonRenderElement::Cursor(text_elem));
                }
            }
            let ui_elem = TextureRenderElement::from_texture_with_damage(
                gp.element_id,
                ctx_id.clone(),
                (gp.ui_loc.0 + shift.0, gp.ui_loc.1 + shift.1),
                gp.ui_texture,
                1,
                Transform::Normal,
                None,
                None,
                None,
                None,
                gp.damage_snapshot,
                Kind::Unspecified,
            );
            desktop_widget_elements.push(HorizonRenderElement::Ui(ui_elem));

            if blur_prepared && want_panel_blur {
                let rect = (
                    gp.panel_rect.x + shift.0 as f32,
                    gp.panel_rect.y + shift.1 as f32,
                    gp.panel_rect.w,
                    gp.panel_rect.h,
                );
                if let Some(blur_elem) = state.widget_blur.crop_rounded_rect(
                    renderer,
                    &gp.panel_id,
                    state.output_size,
                    rect,
                    corner_radius,
                ) {
                    desktop_widget_elements.push(HorizonRenderElement::Ui(blur_elem));
                }
            }
        }
    }

    if state.overview.is_active() {
        let (rings, poses) = state.overview.compute_layout(
            &state.windows,
            active_idx,
            state.output_size,
            camera_offset,
            zoom,
        );
        let open_alpha = state.overview.open_t.clamp(0.0, 1.0) as f32;

        for pose in poses {
            let idx = pose.win_idx;
            let win = &mut state.windows[idx];
            let Some(surface) = win.window.wl_surface() else {
                continue;
            };
            let geo = win.window.geometry();
            let tx = pose.screen_rect.loc.x.round() as i32;
            let ty = pose.screen_rect.loc.y.round() as i32;
            let tw = pose.screen_rect.size.w.round().max(1.0) as i32;
            let th = pose.screen_rect.size.h.round().max(1.0) as i32;
            let geo_w = if geo.size.w > 0 { geo.size.w } else { tw };
            let geo_h = if geo.size.h > 0 { geo.size.h } else { th };
            let sx = pose.screen_rect.size.w / geo_w.max(1) as f64;
            let sy = pose.screen_rect.size.h / geo_h.max(1) as f64;
            let surf_x = tx - geo.loc.x;
            let surf_y = ty - geo.loc.y;
            let alpha = layout::ease_out_cubic(win.anim_open) as f32;

            if let Some(ref program) = border_program {
                if border_width > 0 {
                    let color = if active_idx == Some(idx) {
                        active_color
                    } else {
                        inactive_color
                    };
                    let eff_alpha = (color[3] as f32 / 255.0) * alpha;
                    if eff_alpha > 0.001 {
                        let area = Rectangle::new(
                            (tx - border_width, ty - border_width).into(),
                            ((tw + border_width * 2).max(1), (th + border_width * 2).max(1)).into(),
                        );
                        let half_w = area.size.w as f32 / 2.0;
                        let half_h = area.size.h as f32 / 2.0;
                        let radius = (corner_radius as f32).clamp(0.0, half_w.min(half_h));
                        let key = BorderCacheKey {
                            area,
                            half_w_bits: half_w.to_bits(),
                            half_h_bits: half_h.to_bits(),
                            radius_bits: radius.to_bits(),
                            border_width_bits: (border_width as f32).to_bits(),
                            color,
                            alpha_bits: eff_alpha.to_bits(),
                        };
                        let uniforms = [
                            Uniform::new("u_half_size", (half_w, half_h)),
                            Uniform::new("u_radius", radius),
                            Uniform::new("u_border_width", border_width as f32),
                            Uniform::new(
                                "u_color",
                                (
                                    color[0] as f32 / 255.0,
                                    color[1] as f32 / 255.0,
                                    color[2] as f32 / 255.0,
                                    eff_alpha,
                                ),
                            ),
                        ];
                        match win.border_cache.as_mut() {
                            Some((cached_key, elem)) => {
                                if cached_key.area != area {
                                    elem.resize(area, None);
                                }
                                if cached_key != &key {
                                    elem.update_uniforms(uniforms.to_vec());
                                    *cached_key = key;
                                }
                            }
                            None => {
                                let elem = PixelShaderElement::new(
                                    program.clone(),
                                    area,
                                    None,
                                    1.0,
                                    uniforms.to_vec(),
                                    Kind::Unspecified,
                                );
                                win.border_cache = Some((key, elem));
                            }
                        }
                        if let Some((_, ref elem)) = win.border_cache {
                            scene_elements.push(HorizonRenderElement::Shadow(elem.clone()));
                        }
                    }
                }
            }

            let win_elems: Vec<WaylandSurfaceRenderElement<GlesRenderer>> =
                render_elements_from_surface_tree(
                    renderer,
                    &surface,
                    (surf_x, surf_y),
                    1.0,
                    alpha,
                    Kind::Unspecified,
                );
            if (sx - 1.0).abs() < 1e-4 && (sy - 1.0).abs() < 1e-4 {
                scene_elements.extend(win_elems.into_iter().map(HorizonRenderElement::WaylandSharp));
            } else {
                let scale_2d: smithay::utils::Scale<f64> = (sx, sy).into();
                scene_elements.extend(
                    win_elems
                        .into_iter()
                        .map(|e| {
                            RescaleRenderElement::from_element(e, (tx, ty).into(), scale_2d)
                        })
                        .map(HorizonRenderElement::Wayland),
                );
            }

            if let Some(ref program) = shadow_program {
                let (s_color, s_alpha) = if active_idx == Some(idx) {
                    (active_shadow_color, active_shadow_alpha)
                } else {
                    (inactive_shadow_color, inactive_shadow_alpha)
                };
                let eff_alpha = s_alpha * alpha;
                if eff_alpha > 0.001 {
                    let pad = shadow_padding(shadow_blur, shadow_spread);
                    let area = Rectangle::new(
                        (
                            tx - pad + shadow_offset.0.round() as i32,
                            ty - pad + shadow_offset.1.round() as i32,
                        )
                            .into(),
                        ((tw + pad * 2).max(1), (th + pad * 2).max(1)).into(),
                    );
                    let half_w = (tw as f32 / 2.0 + shadow_spread).max(1.0);
                    let half_h = (th as f32 / 2.0 + shadow_spread).max(1.0);
                    let radius = (corner_radius as f32 + shadow_spread.max(0.0))
                        .clamp(0.0, half_w.min(half_h));
                    let key = ShadowCacheKey {
                        area,
                        half_w_bits: half_w.to_bits(),
                        half_h_bits: half_h.to_bits(),
                        radius_bits: radius.to_bits(),
                        blur_bits: shadow_blur.to_bits(),
                        color: s_color,
                        alpha_bits: eff_alpha.to_bits(),
                    };
                    let uniforms = [
                        Uniform::new("u_half_size", (half_w, half_h)),
                        Uniform::new("u_radius", radius),
                        Uniform::new("u_blur", shadow_blur),
                        Uniform::new(
                            "u_color",
                            (
                                s_color[0] as f32 / 255.0,
                                s_color[1] as f32 / 255.0,
                                s_color[2] as f32 / 255.0,
                                eff_alpha,
                            ),
                        ),
                    ];
                    match win.shadow_cache.as_mut() {
                        Some((cached_key, elem)) => {
                            if cached_key.area != area {
                                elem.resize(area, None);
                            }
                            if cached_key != &key {
                                elem.update_uniforms(uniforms.to_vec());
                                *cached_key = key;
                            }
                        }
                        None => {
                            let elem = PixelShaderElement::new(
                                program.clone(),
                                area,
                                None,
                                1.0,
                                uniforms.to_vec(),
                                Kind::Unspecified,
                            );
                            win.shadow_cache = Some((key, elem));
                        }
                    }
                    if let Some((_, ref elem)) = win.shadow_cache {
                        scene_elements.push(HorizonRenderElement::Shadow(elem.clone()));
                    }
                }
            }
        }

        if open_alpha > 0.01 {
            if let Some(orbit_program) = state.orbit_shader.get_or_compile(renderer).cloned() {
                let (cx, cy) = state.overview.system_center(state.output_size);
                let ring_rgb = [
                    (inactive_color[0] as f32 / 255.0) * 0.45 + 0.55 * 0.78,
                    (inactive_color[1] as f32 / 255.0) * 0.45 + 0.55 * 0.84,
                    (inactive_color[2] as f32 / 255.0) * 0.45 + 0.55 * 0.80,
                ];
                let ring_alpha = 0.72 * open_alpha;
                let cos_tilt = state.overview.tilt.cos() as f32;
                let sin_tilt = state.overview.tilt.sin() as f32;
                let fov = (crate::overview::PERSPECTIVE_FOV * state.overview.zoom) as f32;
                for ring in rings {
                    let max_persp = (fov / (fov - ring.radius as f32 * sin_tilt).max(200.0))
                        .clamp(1.0, 1.75) as f64;
                    let pad = 16.0;
                    let half_extent = (ring.radius * max_persp + pad).ceil();
                    let w = (half_extent * 2.0) as i32;
                    let h = w;
                    let area = Rectangle::new(
                        (
                            (cx - half_extent).round() as i32,
                            (cy - half_extent).round() as i32,
                        )
                            .into(),
                        (w, h).into(),
                    );
                    let elem = PixelShaderElement::new(
                        orbit_program.clone(),
                        area,
                        None,
                        1.0,
                        vec![
                            Uniform::new("u_radius", ring.radius as f32),
                            Uniform::new("u_cos_tilt", cos_tilt),
                            Uniform::new("u_sin_tilt", sin_tilt),
                            Uniform::new("u_fov", fov),
                            Uniform::new("u_thickness", 2.0f32),
                            Uniform::new(
                                "u_color",
                                (ring_rgb[0], ring_rgb[1], ring_rgb[2], ring_alpha),
                            ),
                        ],
                        Kind::Unspecified,
                    );
                    scene_elements.push(HorizonRenderElement::Shadow(elem));
                }
            }
        }
        let overview_blur_factor = state.overview.open_t.clamp(0.0, 1.0) as f32;
        push_layer_surfaces(renderer, state, &mut scene_elements, Layer::Bottom);
        if blur_cfg.strength > 0.01 && overview_blur_factor > 0.002 {
            let mut desktop_all = desktop_widget_elements;
            desktop_all.extend(backdrop_elements);
            if let Some(blurred_desktop) = state.overview_blur.blur_elements_with_params(
                renderer,
                state.output_size,
                &desktop_all,
                blur_cfg.strength,
                blur_cfg.offset,
                blur_cfg.dim,
                overview_blur_factor,
            ) {
                scene_elements.push(HorizonRenderElement::Ui(blurred_desktop));
                if overview_blur_factor < 0.998 {
                    scene_elements.extend(desktop_all);
                }
            } else {
                scene_elements.extend(desktop_all);
            }
        } else {
            scene_elements.extend(desktop_widget_elements);
            scene_elements.extend(backdrop_elements);
        }
    } else {
        let mut below_elements = Vec::new();
        push_layer_surfaces(renderer, state, &mut below_elements, Layer::Bottom);
        below_elements.extend(desktop_widget_elements);
        below_elements.extend(backdrop_elements);

        let output_size = state.output_size;
        let want_window_blur = blur_cfg.enabled
            && blur_cfg.strength > 0.01
            && output_size.0 > 0
            && output_size.1 > 0;
        let mut blur_prepared = false;
        let mut dirty_rects_since_blur: Vec<Rectangle<i32, Physical>> = Vec::new();
        let mut active_blur_ids: Vec<u64> = Vec::new();

        for (idx, win) in state.windows.iter_mut().enumerate() {
        let Some(surface) = win.window.wl_surface() else {
            continue;
        };
        let is_override_redirect = win
            .window
            .x11_surface()
            .is_some_and(|x| x.is_override_redirect());

        let (base_x, base_y) = if win.is_fullscreen {
            (0.0, 0.0)
        } else {
            (
                win.current_rect.loc.x - camera_offset.0,
                win.current_rect.loc.y - camera_offset.1,
            )
        };
        let cam_scale = if win.is_fullscreen { 1.0 } else { zoom };

        let anim_t = if is_override_redirect {
            1.0
        } else if win.is_closing {
            layout::ease_out_cubic(win.anim_close)
        } else {
            layout::ease_out_cubic(win.anim_open)
        };
        let alpha = anim_t as f32;
        let anim_scale = if win.is_fullscreen || is_override_redirect {
            1.0
        } else {
            0.88 + 0.12 * anim_t
        };

        let geo = win.window.geometry();
        let use_anim_size = is_mode_anim && !win.is_fullscreen && !is_override_redirect;
        let win_w = if use_anim_size {
            win.current_rect.size.w.round().max(1.0) as i32
        } else if geo.size.w > 0 {
            geo.size.w
        } else {
            win.current_rect.size.w.round().max(1.0) as i32
        };
        let win_h = if use_anim_size {
            win.current_rect.size.h.round().max(1.0) as i32
        } else if geo.size.h > 0 {
            geo.size.h
        } else {
            win.current_rect.size.h.round().max(1.0) as i32
        };
        let center_x = base_x + win_w as f64 / 2.0;
        let center_y = base_y + win_h as f64 / 2.0;
        let eff_x = (base_x + center_x * (1.0 - anim_scale) / anim_scale).round() as i32;
        let eff_y = (base_y + center_y * (1.0 - anim_scale) / anim_scale).round() as i32;
        let surf_x = eff_x - geo.loc.x;
        let surf_y = eff_y - geo.loc.y;
        let eff_scale = cam_scale * anim_scale;
        let (surf_scale_x, surf_scale_y) = if use_anim_size && geo.size.w > 0 && geo.size.h > 0 {
            (
                win.current_rect.size.w / geo.size.w as f64,
                win.current_rect.size.h / geo.size.h as f64,
            )
        } else {
            (1.0, 1.0)
        };
        let total_sx = eff_scale * surf_scale_x;
        let total_sy = eff_scale * surf_scale_y;
        let surf_origin_x = if (1.0 - total_sx).abs() > 1e-6 {
            (eff_x as f64 * (1.0 - surf_scale_x) * eff_scale / (1.0 - total_sx)).round() as i32
        } else {
            0
        };
        let surf_origin_y = if (1.0 - total_sy).abs() > 1e-6 {
            (eff_y as f64 * (1.0 - surf_scale_y) * eff_scale / (1.0 - total_sy)).round() as i32
        } else {
            0
        };
        let is_sharp = (total_sx - 1.0).abs() < 1e-4 && (total_sy - 1.0).abs() < 1e-4;

        let mut win_layer: Vec<HorizonRenderElement> = Vec::new();

        for (popup, popup_offset) in PopupManager::popups_for_surface(&surface) {
            let popup_elems: Vec<WaylandSurfaceRenderElement<GlesRenderer>> =
                render_elements_from_surface_tree(
                    renderer,
                    popup.wl_surface(),
                    (surf_x + popup_offset.x, surf_y + popup_offset.y),
                    1.0,
                    alpha,
                    Kind::Unspecified,
                );
            if is_sharp {
                win_layer.extend(popup_elems.into_iter().map(HorizonRenderElement::WaylandSharp));
            } else {
                win_layer.extend(
                    popup_elems
                        .into_iter()
                        .map(|e| RescaleRenderElement::from_element(e, (0, 0).into(), eff_scale))
                        .map(HorizonRenderElement::Wayland),
                );
            }
        }

        if let Some(ref program) = border_program {
            if !win.is_fullscreen && !is_override_redirect && border_width > 0 {
                let color = if active_idx == Some(idx) {
                    active_color
                } else {
                    inactive_color
                };
                let eff_alpha = (color[3] as f32 / 255.0) * alpha;
                if eff_alpha > 0.001 {
                    let scaled_w = (win_w + border_width * 2) as f64 * eff_scale;
                    let scaled_h = (win_h + border_width * 2) as f64 * eff_scale;
                    let scaled_x = (eff_x - border_width) as f64 * eff_scale;
                    let scaled_y = (eff_y - border_width) as f64 * eff_scale;
                    let scaled_bw = (border_width as f64 * eff_scale) as f32;
                    let area = Rectangle::new(
                        (scaled_x.round() as i32, scaled_y.round() as i32).into(),
                        (scaled_w.round().max(1.0) as i32, scaled_h.round().max(1.0) as i32).into(),
                    );
                    let half_w = area.size.w as f32 / 2.0;
                    let half_h = area.size.h as f32 / 2.0;
                    let radius =
                        ((corner_radius as f64 * eff_scale) as f32).clamp(0.0, half_w.min(half_h));

                    let key = BorderCacheKey {
                        area,
                        half_w_bits: half_w.to_bits(),
                        half_h_bits: half_h.to_bits(),
                        radius_bits: radius.to_bits(),
                        border_width_bits: scaled_bw.to_bits(),
                        color,
                        alpha_bits: eff_alpha.to_bits(),
                    };

                    let uniforms = [
                        Uniform::new("u_half_size", (half_w, half_h)),
                        Uniform::new("u_radius", radius),
                        Uniform::new("u_border_width", scaled_bw),
                        Uniform::new(
                            "u_color",
                            (
                                color[0] as f32 / 255.0,
                                color[1] as f32 / 255.0,
                                color[2] as f32 / 255.0,
                                eff_alpha,
                            ),
                        ),
                    ];

                    match win.border_cache.as_mut() {
                        Some((cached_key, elem)) => {
                            if cached_key.area != area {
                                elem.resize(area, None);
                            }
                            if cached_key != &key {
                                elem.update_uniforms(uniforms.to_vec());
                                *cached_key = key;
                            }
                        }
                        None => {
                            let elem = PixelShaderElement::new(
                                program.clone(),
                                area,
                                None,
                                1.0,
                                uniforms.to_vec(),
                                Kind::Unspecified,
                            );
                            win.border_cache = Some((key, elem));
                        }
                    }

                    if let Some((_, ref elem)) = win.border_cache {
                        win_layer.push(HorizonRenderElement::Shadow(elem.clone()));
                    }
                }
            }
        }

        let win_elems: Vec<WaylandSurfaceRenderElement<GlesRenderer>> =
            render_elements_from_surface_tree(
                renderer,
                &surface,
                (surf_x, surf_y),
                1.0,
                alpha,
                Kind::Unspecified,
            );
        let geo_w = if geo.size.w > 0 { geo.size.w } else { win_w };
        let geo_h = if geo.size.h > 0 { geo.size.h } else { win_h };
        let win_local_rect = Rectangle::new((eff_x, eff_y).into(), (geo_w, geo_h).into());
        let is_translucent = want_window_blur
            && !is_override_redirect
            && alpha > 0.002
            && window_has_transparency(&win_elems, win_local_rect, alpha);

        if is_sharp {
            win_layer.extend(win_elems.into_iter().map(HorizonRenderElement::WaylandSharp));
        } else {
            let scale_2d: smithay::utils::Scale<f64> = (total_sx, total_sy).into();
            win_layer.extend(
                win_elems
                    .into_iter()
                    .map(|e| {
                        RescaleRenderElement::from_element(
                            e,
                            (surf_origin_x, surf_origin_y).into(),
                            scale_2d,
                        )
                    })
                    .map(HorizonRenderElement::Wayland),
            );
        }

        let scaled_x = eff_x as f64 * eff_scale;
        let scaled_y = eff_y as f64 * eff_scale;
        let scaled_w = win_w as f64 * eff_scale;
        let scaled_h = win_h as f64 * eff_scale;

        if is_translucent
            && scaled_x + scaled_w > 0.0
            && scaled_y + scaled_h > 0.0
            && scaled_x < output_size.0 as f64
            && scaled_y < output_size.1 as f64
        {
            let win_phys_rect = Rectangle::new(
                (scaled_x.floor() as i32, scaled_y.floor() as i32).into(),
                (scaled_w.ceil().max(1.0) as i32, scaled_h.ceil().max(1.0) as i32).into(),
            );
            if !blur_prepared
                || dirty_rects_since_blur
                    .iter()
                    .any(|r| r.overlaps(win_phys_rect))
            {
                blur_prepared = state.window_blur.prepare_blur(
                    renderer,
                    output_size,
                    &below_elements,
                    blur_cfg.strength,
                    blur_cfg.offset,
                    blur_cfg.dim,
                );
                dirty_rects_since_blur.clear();
            }
            if blur_prepared {
                let eff_radius = if win.is_fullscreen {
                    0.0
                } else {
                    ((corner_radius as f64 * eff_scale) as f32)
                        .clamp(0.0, (scaled_w as f32 / 2.0).min(scaled_h as f32 / 2.0))
                };
                let crop_key = format!("win:{}", win.id);
                if let Some(blur_elem) = state.window_blur.crop_rounded_rect_with_alpha(
                    renderer,
                    &crop_key,
                    output_size,
                    (
                        scaled_x as f32,
                        scaled_y as f32,
                        scaled_w as f32,
                        scaled_h as f32,
                    ),
                    eff_radius,
                    alpha,
                ) {
                    win_layer.push(HorizonRenderElement::Ui(blur_elem));
                    active_blur_ids.push(win.id);
                }
            }
        }

        if let Some(ref program) = shadow_program {
            if !win.is_fullscreen && !is_override_redirect {
                let (s_color, s_alpha) = if active_idx == Some(idx) {
                    (active_shadow_color, active_shadow_alpha)
                } else {
                    (inactive_shadow_color, inactive_shadow_alpha)
                };
                let eff_alpha = s_alpha * alpha;
                let has_visible_extent = shadow_blur > 0.01
                    || shadow_spread > 0.01
                    || shadow_offset.0.abs() > 0.1
                    || shadow_offset.1.abs() > 0.1;
                if eff_alpha > 0.001 && has_visible_extent {
                    let scaled_blur = (shadow_blur as f64 * eff_scale) as f32;
                    let scaled_spread = (shadow_spread as f64 * eff_scale) as f32;
                    let pad = shadow_padding(scaled_blur, scaled_spread);
                    let area = Rectangle::new(
                        (
                            (scaled_x - pad as f64 + shadow_offset.0 as f64 * eff_scale).round()
                                as i32,
                            (scaled_y - pad as f64 + shadow_offset.1 as f64 * eff_scale).round()
                                as i32,
                        )
                            .into(),
                        (
                            (scaled_w.round() as i32 + pad * 2).max(1),
                            (scaled_h.round() as i32 + pad * 2).max(1),
                        )
                            .into(),
                    );
                    let half_w = (scaled_w as f32 / 2.0 + scaled_spread).max(1.0);
                    let half_h = (scaled_h as f32 / 2.0 + scaled_spread).max(1.0);
                    let radius = ((corner_radius as f64 * eff_scale) as f32
                        + scaled_spread.max(0.0))
                    .clamp(0.0, half_w.min(half_h));

                    let key = ShadowCacheKey {
                        area,
                        half_w_bits: half_w.to_bits(),
                        half_h_bits: half_h.to_bits(),
                        radius_bits: radius.to_bits(),
                        blur_bits: scaled_blur.to_bits(),
                        color: s_color,
                        alpha_bits: eff_alpha.to_bits(),
                    };

                    let uniforms = [
                        Uniform::new("u_half_size", (half_w, half_h)),
                        Uniform::new("u_radius", radius),
                        Uniform::new("u_blur", scaled_blur),
                        Uniform::new(
                            "u_color",
                            (
                                s_color[0] as f32 / 255.0,
                                s_color[1] as f32 / 255.0,
                                s_color[2] as f32 / 255.0,
                                eff_alpha,
                            ),
                        ),
                    ];

                    match win.shadow_cache.as_mut() {
                        Some((cached_key, elem)) => {
                            if cached_key.area != area {
                                elem.resize(area, None);
                            }
                            if cached_key != &key {
                                elem.update_uniforms(uniforms.to_vec());
                                *cached_key = key;
                            }
                        }
                        None => {
                            let elem = PixelShaderElement::new(
                                program.clone(),
                                area,
                                None,
                                1.0,
                                uniforms.to_vec(),
                                Kind::Unspecified,
                            );
                            win.shadow_cache = Some((key, elem));
                        }
                    }

                    if let Some((_, ref elem)) = win.shadow_cache {
                        win_layer.push(HorizonRenderElement::Shadow(elem.clone()));
                    }
                }
            }
        }

        if blur_prepared {
            let pad = if !win.is_fullscreen && !is_override_redirect && shadow_program.is_some() {
                shadow_padding(
                    (shadow_blur as f64 * eff_scale) as f32,
                    (shadow_spread as f64 * eff_scale) as f32,
                )
            } else {
                border_width
            };
            dirty_rects_since_blur.push(Rectangle::new(
                (
                    (scaled_x.floor() as i32) - pad,
                    (scaled_y.floor() as i32) - pad,
                )
                    .into(),
                (
                    (scaled_w.ceil().max(1.0) as i32) + pad * 2,
                    (scaled_h.ceil().max(1.0) as i32) + pad * 2,
                )
                    .into(),
            ));
        }

        below_elements.splice(0..0, win_layer);
        }

        if state.window_blur.crop_count() > state.windows.len() {
            state.window_blur.retain_crops(|k| {
                k.strip_prefix("win:")
                    .and_then(|id| id.parse::<u64>().ok())
                    .is_some_and(|id| active_blur_ids.contains(&id))
            });
        }

        scene_elements.extend(below_elements);
    }

    let mut wheel_elements = Vec::new();
    let mut ui_elements = Vec::new();
    if state.ui_runtime.has_visible_panels()
        && state.output_size.0 > 0
        && state.output_size.1 > 0
    {
        let rendered_panels = state.ui_runtime.render(renderer, state.output_size);
        let bar_style = state.shell_config.resolve_bar();
        let launcher_style = state.shell_config.resolve_launcher();
        let bar_blur_strength = bar_style.effective_blur_strength(state.config.blur.strength);
        let launcher_blur_strength =
            launcher_style.effective_blur_strength(state.config.blur.strength);

        let need_bar_blur = bar_style.blur_enabled
            && bar_blur_strength > 0.01
            && rendered_panels.iter().any(|gp| gp.panel_id == "top-bar");
        let need_launcher_blur = launcher_style.blur_enabled
            && launcher_blur_strength > 0.01
            && rendered_panels
                .iter()
                .any(|gp| gp.panel_id == "launcher" && !gp.card_rects.is_empty());

        let bar_blur_prepared = if need_bar_blur {
            state.bar_blur.prepare_blur(
                renderer,
                state.output_size,
                &scene_elements,
                bar_blur_strength,
                state.config.blur.offset,
                state.config.blur.dim,
            )
        } else {
            false
        };
        let launcher_blur_prepared = if need_launcher_blur {
            state.launcher_blur.prepare_blur(
                renderer,
                state.output_size,
                &scene_elements,
                launcher_blur_strength,
                state.config.blur.offset,
                state.config.blur.dim,
            )
        } else {
            false
        };

        let ctx_id = renderer.context_id();
        for gp in rendered_panels {
            let is_wheel = gp.panel_id == "wallpaper-wheel";
            let is_bar = gp.panel_id == "top-bar";
            let is_launcher = gp.panel_id == "launcher";
            let target = if is_wheel {
                &mut wheel_elements
            } else {
                &mut ui_elements
            };
            if let Some(ref text_buf) = gp.text_buffer {
                if let Ok(text_elem) = MemoryRenderBufferRenderElement::from_buffer(
                    renderer,
                    Point::<f64, _>::from(gp.text_loc),
                    text_buf,
                    None,
                    None,
                    None,
                    Kind::Unspecified,
                ) {
                    target.push(HorizonRenderElement::Cursor(text_elem));
                }
            }
            let ui_elem = TextureRenderElement::from_texture_with_damage(
                gp.element_id,
                ctx_id.clone(),
                gp.ui_loc,
                gp.ui_texture,
                1,
                Transform::Normal,
                None,
                None,
                None,
                None,
                gp.damage_snapshot,
                Kind::Unspecified,
            );
            target.push(HorizonRenderElement::Ui(ui_elem));

            if is_bar && bar_blur_prepared {
                let rect = (
                    gp.panel_rect.x,
                    gp.panel_rect.y,
                    gp.panel_rect.w,
                    gp.panel_rect.h,
                );
                if let Some(blur_elem) = state.bar_blur.crop_rounded_rect(
                    renderer,
                    "top-bar",
                    state.output_size,
                    rect,
                    bar_style.corner_radius,
                ) {
                    target.push(HorizonRenderElement::Ui(blur_elem));
                }
            } else if is_launcher && launcher_blur_prepared {
                for (idx, (card_rect, card_radius)) in gp.card_rects.iter().enumerate() {
                    let rect = (card_rect.x, card_rect.y, card_rect.w, card_rect.h);
                    if let Some(blur_elem) = state.launcher_blur.crop_rounded_rect(
                        renderer,
                        &format!("launcher:{idx}"),
                        state.output_size,
                        rect,
                        *card_radius,
                    ) {
                        target.push(HorizonRenderElement::Ui(blur_elem));
                    }
                }
            }
        }
    }

    if let Some(region) = state.screenshot.pending_capture.take() {
        capture_screenshot_region(renderer, state, &scene_elements, &ui_elements, region);
    }

    let mut overlay_elements = Vec::new();
    if state.screenshot.active {
        state.screenshot.append_overlay_elements(
            renderer,
            state.output_size,
            &mut overlay_elements,
            HorizonRenderElement::Solid,
            HorizonRenderElement::Cursor,
        );
    }

    let wallpapers_style = state.shell_config.resolve_wallpapers();
    let blur_strength = if state.wallpapers.is_visible() {
        state.wallpapers.blur_strength() * wallpapers_style.effective_blur_strength(1.0)
    } else {
        0.0
    };

    if blur_strength > 0.01 {
        let mut backdrop = Vec::with_capacity(ui_elements.len() + scene_elements.len());
        backdrop.extend(ui_elements);
        backdrop.extend(scene_elements);
        if let Some(blurred_elem) =
            state
                .backdrop_blur
                .blur_elements(renderer, state.output_size, &backdrop, blur_strength)
        {
            let mut elements =
                Vec::with_capacity(cursor_elements.len() + overlay_elements.len() + wheel_elements.len() + 1);
            elements.extend(cursor_elements);
            elements.extend(overlay_elements);
            elements.extend(wheel_elements);
            elements.push(HorizonRenderElement::Ui(blurred_elem));
            return elements;
        }
        let mut elements = Vec::with_capacity(
            cursor_elements.len() + overlay_elements.len() + wheel_elements.len() + backdrop.len(),
        );
        elements.extend(cursor_elements);
        elements.extend(overlay_elements);
        elements.extend(wheel_elements);
        elements.extend(backdrop);
        return elements;
    }

    let mut elements = Vec::with_capacity(
        cursor_elements.len()
            + overlay_elements.len()
            + wheel_elements.len()
            + ui_elements.len()
            + scene_elements.len(),
    );
    elements.extend(cursor_elements);
    elements.extend(overlay_elements);
    elements.extend(wheel_elements);
    elements.extend(ui_elements);
    elements.extend(scene_elements);
    elements
}

fn push_visualizer_elements(
    renderer: &mut GlesRenderer,
    state: &mut HorizonState,
    scene: &mut Vec<HorizonRenderElement>,
) {
    if !state.config.visualizer.enabled {
        state.visualizer_bar_elems.clear();
        state.visualizer_shadow_elems.clear();
        return;
    }

    if state.config.visualizer.style == crate::config::VisualizerStyle::Wave {
        state.visualizer_bar_elems.clear();
        state.visualizer_shadow_elems.clear();
        if let Some(wave_buffers) = state.visualizer.build_wave_buffer(
            &state.config.visualizer,
            &state.config.shadow,
            state.output_size,
            state.ui_runtime.theme(),
        ) {
            if let Ok(elem) = MemoryRenderBufferRenderElement::from_buffer(
                renderer,
                Point::<f64, _>::from(wave_buffers.wave.1),
                &wave_buffers.wave.0,
                None,
                None,
                None,
                Kind::Unspecified,
            ) {
                scene.push(HorizonRenderElement::Cursor(elem));
            }
            if let Some((ref s_buf, s_loc)) = wave_buffers.shadow {
                if let Ok(s_elem) = MemoryRenderBufferRenderElement::from_buffer(
                    renderer,
                    Point::<f64, _>::from(s_loc),
                    s_buf,
                    None,
                    None,
                    None,
                    Kind::Unspecified,
                ) {
                    scene.push(HorizonRenderElement::Cursor(s_elem));
                }
            }
        }
        return;
    }

    let bars_len = state.visualizer.build_bars_into(
        &state.config.visualizer,
        state.config.corner_radius,
        state.output_size,
        state.ui_runtime.theme(),
    ).len();
    if bars_len == 0 {
        state.visualizer_bar_elems.clear();
        state.visualizer_shadow_elems.clear();
        return;
    }
    let Some(program) = state.visualizer_shader.get_or_compile(renderer).cloned() else {
        return;
    };

    let shadow_cfg = &state.config.shadow;
    let shadow_blur = shadow_cfg.blur.max(0.0);
    let shadow_spread = shadow_cfg.spread.clamp(-64.0, 128.0);
    let (shadow_color, shadow_alpha) =
        shadow_cfg.resolve(true, state.ui_runtime.theme().shadow);
    let shadow_visible = state.config.visualizer.shadow
        && shadow_cfg.enabled
        && shadow_alpha > 0.001
        && (shadow_blur > 0.01
            || shadow_spread > 0.01
            || shadow_cfg.offset_x.abs() > 0.1
            || shadow_cfg.offset_y.abs() > 0.1);
    let shadow_program = if shadow_visible {
        state.shadow_shader.get_or_compile(renderer).cloned()
    } else {
        None
    };

    state.visualizer_bar_elems.truncate(bars_len);
    for (idx, bar) in state.visualizer.cached_bars.iter().enumerate() {
        let area = Rectangle::new(
            (bar.x.round() as i32, bar.y.round() as i32).into(),
            (bar.w.round().max(1.0) as i32, bar.h.round().max(1.0) as i32).into(),
        );
        let half_w = area.size.w as f32 * 0.5;
        let half_h = area.size.h as f32 * 0.5;
        let radius = bar.radius.clamp(0.0, half_w.min(half_h));
        let uniforms = vec![
            Uniform::new("u_half_size", (half_w, half_h)),
            Uniform::new("u_radius", radius),
            Uniform::new("u_color_base", bar.color_base),
            Uniform::new("u_color_tip", bar.color_tip),
            Uniform::new("u_dir", (bar.dir[0], bar.dir[1])),
        ];
        if let Some(existing) = state.visualizer_bar_elems.get_mut(idx) {
            existing.resize(area, None);
            existing.update_uniforms(uniforms);
            scene.push(HorizonRenderElement::Shadow(existing.clone()));
        } else {
            let elem = PixelShaderElement::new(
                program.clone(),
                area,
                None,
                1.0,
                uniforms,
                Kind::Unspecified,
            );
            scene.push(HorizonRenderElement::Shadow(elem.clone()));
            state.visualizer_bar_elems.push(elem);
        }
    }

    if let Some(ref s_program) = shadow_program {
        let pad = shadow_padding(shadow_blur, shadow_spread);
        let s_col = (
            shadow_color[0] as f32 / 255.0,
            shadow_color[1] as f32 / 255.0,
            shadow_color[2] as f32 / 255.0,
            shadow_alpha,
        );
        let offset_x = state.config.shadow.offset_x;
        let offset_y = state.config.shadow.offset_y;
        state.visualizer_shadow_elems.truncate(bars_len);
        for (idx, bar) in state.visualizer.cached_bars.iter().enumerate() {
            let s_area = Rectangle::new(
                (
                    (bar.x - pad as f32 + offset_x).round() as i32,
                    (bar.y - pad as f32 + offset_y).round() as i32,
                )
                    .into(),
                (
                    (bar.w.round() as i32 + pad * 2).max(1),
                    (bar.h.round() as i32 + pad * 2).max(1),
                )
                    .into(),
            );
            let s_half_w = (bar.w * 0.5 + shadow_spread).max(1.0);
            let s_half_h = (bar.h * 0.5 + shadow_spread).max(1.0);
            let s_radius = (bar.radius + shadow_spread.max(0.0)).clamp(0.0, s_half_w.min(s_half_h));
            let uniforms = vec![
                Uniform::new("u_half_size", (s_half_w, s_half_h)),
                Uniform::new("u_radius", s_radius),
                Uniform::new("u_blur", shadow_blur),
                Uniform::new("u_color", s_col),
            ];
            if let Some(existing) = state.visualizer_shadow_elems.get_mut(idx) {
                existing.resize(s_area, None);
                existing.update_uniforms(uniforms);
                scene.push(HorizonRenderElement::Shadow(existing.clone()));
            } else {
                let elem = PixelShaderElement::new(
                    s_program.clone(),
                    s_area,
                    None,
                    1.0,
                    uniforms,
                    Kind::Unspecified,
                );
                scene.push(HorizonRenderElement::Shadow(elem.clone()));
                state.visualizer_shadow_elems.push(elem);
            }
        }
    } else {
        state.visualizer_shadow_elems.clear();
    }
}

fn push_layer_surfaces(
    renderer: &mut GlesRenderer,
    state: &HorizonState,
    scene: &mut Vec<HorizonRenderElement>,
    target_layer: Layer,
) {
    let parallax = &state.config.effects.wallpaper_parallax;
    let bg_scale = if target_layer == Layer::Background && parallax.enabled {
        parallax.scale.clamp(1.0, 2.0)
    } else {
        1.0
    };
    let (bg_pre_x, bg_pre_y) = if bg_scale > 1.0 {
        let out_w = state.output_size.0.max(1) as f64;
        let out_h = state.output_size.1.max(1) as f64;
        let margin_x = out_w * (bg_scale - 1.0);
        let margin_y = out_h * (bg_scale - 1.0);
        let target_x = (-margin_x / 2.0 + state.wallpaper_parallax.0).clamp(-margin_x, 0.0);
        let target_y = (-margin_y / 2.0 + state.wallpaper_parallax.1).clamp(-margin_y, 0.0);
        (
            (target_x / bg_scale).round() as i32,
            (target_y / bg_scale).round() as i32,
        )
    } else {
        (0, 0)
    };

    for output in state.space.outputs() {
        let map = layer_map_for_output(output);
        for layer in map.layers_on(target_layer).rev() {
            let loc = map.layer_geometry(layer).map(|g| g.loc).unwrap_or_default();
            let layer_elems: Vec<WaylandSurfaceRenderElement<GlesRenderer>> =
                render_elements_from_surface_tree(
                    renderer,
                    layer.wl_surface(),
                    (loc.x + bg_pre_x, loc.y + bg_pre_y),
                    1.0,
                    1.0,
                    Kind::Unspecified,
                );
            scene.extend(
                layer_elems
                    .into_iter()
                    .map(|e| RescaleRenderElement::from_element(e, (0, 0).into(), bg_scale))
                    .map(HorizonRenderElement::Wayland),
            );
        }
    }
}

fn capture_screenshot_region(
    renderer: &mut GlesRenderer,
    state: &HorizonState,
    scene_elements: &[HorizonRenderElement],
    ui_elements: &[HorizonRenderElement],
    region: Rectangle<i32, smithay::utils::Logical>,
) {
    if state.output_size.0 <= 0 || state.output_size.1 <= 0 {
        return;
    }
    let out_size: smithay::utils::Size<i32, smithay::utils::Physical> = state.output_size.into();
    let tex_size: smithay::utils::Size<i32, BufferCoord> = state.output_size.into();
    let full_damage = Rectangle::from_size(out_size);

    let x = region.loc.x.clamp(0, out_size.w);
    let y = region.loc.y.clamp(0, out_size.h);
    let w = (region.loc.x + region.size.w).clamp(0, out_size.w) - x;
    let h = (region.loc.y + region.size.h).clamp(0, out_size.h) - y;
    if w <= 0 || h <= 0 {
        return;
    }

    let mut tex: GlesTexture =
        match Offscreen::<GlesTexture>::create_buffer(renderer, Fourcc::Abgr8888, tex_size) {
            Ok(t) => t,
            Err(err) => {
                error!(error = %err, "screenshot: failed to allocate offscreen texture");
                return;
            }

};

    let render_res = (|| -> Result<
        smithay::backend::renderer::sync::SyncPoint,
        smithay::backend::renderer::gles::GlesError,
    > {
        let mut target = renderer.bind(&mut tex)?;
        let mut frame = renderer.render(&mut target, out_size, Transform::Normal)?;
        let clear_color = Color32F::new(
            BACKGROUND_COLOR[0],
            BACKGROUND_COLOR[1],
            BACKGROUND_COLOR[2],
            BACKGROUND_COLOR[3],
        );
        frame.clear(clear_color, &[full_damage])?;
        draw_render_elements(&mut frame, 1.0, scene_elements, &[full_damage])?;
        draw_render_elements(&mut frame, 1.0, ui_elements, &[full_damage])?;
        frame.finish()
    })();

    match render_res {
        Ok(sync) => {
            let _ = renderer.wait(&sync);
        }
        Err(err) => {
            error!(error = %err, "screenshot: failed to render scene");
            return;
        }
    }

    let copy_rect = Rectangle::<i32, BufferCoord>::new((x, y).into(), (w, h).into());
    let mapping = match renderer.copy_texture(&tex, copy_rect, Fourcc::Abgr8888) {
        Ok(m) => m,
        Err(err) => {
            error!(error = %err, "screenshot: copy_texture failed");
            return;
        }

};

    let pixels = match renderer.map_texture(&mapping) {
        Ok(slice) => slice.to_vec(),
        Err(err) => {
            error!(error = %err, "screenshot: map_texture failed");
            return;
        }

};

    crate::screenshot::save_and_copy_screenshot(
        pixels,
        w as u32,
        h as u32,
        state.config.screenshot_dir.clone(),
        state.socket_name.clone(),
    );
}


fn shadow_padding(blur: f32, spread: f32) -> i32 {
    (spread.max(0.0) + blur + 2.0).ceil() as i32
}

/// Sends frame callbacks to all mapped windows.
pub fn send_frame_callbacks(state: &HorizonState) {
    let elapsed = state.start_time.elapsed().as_millis() as u32;
    for layer in &state.layer_surfaces {
        send_frames_surface_tree(layer.wl_surface(), elapsed);
    }
    for win in &state.windows {
        if let Some(surface) = win.window.wl_surface() {
            for (popup, _) in PopupManager::popups_for_surface(&surface) {
                send_frames_surface_tree(popup.wl_surface(), elapsed);
            }
            send_frames_surface_tree(&surface, elapsed);
        }
    }
}

/// Renders a single frame to the winit backend and sends frame callbacks to clients.
pub fn render_frame(
    backend: &mut WinitGraphicsBackend<GlesRenderer>,
    damage_tracker: &mut OutputDamageTracker,
    state: &mut HorizonState,
) -> bool {
    let age = backend.buffer_age().unwrap_or(0);
    let clear_color = Color32F::new(
        BACKGROUND_COLOR[0],
        BACKGROUND_COLOR[1],
        BACKGROUND_COLOR[2],
        BACKGROUND_COLOR[3],
    );

    let render_damage = {
        let (renderer, mut framebuffer) = match backend.bind() {
            Ok(res) => res,
            Err(err) => {
                error!(error = %err, "Failed to bind winit framebuffer");
                return false;
            }
        };

        let elements = collect_render_elements(renderer, state);

        match damage_tracker.render_output(renderer, &mut framebuffer, age, &elements, clear_color) {
            Ok(res) => res.damage.filter(|d| !d.is_empty()).cloned(),
            Err(err) => {
                error!(error = %err, "Failed to render frame");
                None
            }
        }
    };

    send_frame_callbacks(state);

    if let Some(damage) = render_damage {
        if let Err(err) = backend.submit(Some(&damage)) {
            error!(error = %err, "Failed to submit frame to winit backend");
            return false;
        }
        return true;
    }

    false
}

fn window_has_transparency(
    win_elems: &[WaylandSurfaceRenderElement<GlesRenderer>],
    win_rect: Rectangle<i32, Physical>,
    alpha: f32,
) -> bool {
    if win_elems.is_empty() || win_rect.size.w <= 0 || win_rect.size.h <= 0 {
        return false;
    }
    if alpha < 0.999 {
        return true;
    }
    let mut remaining = vec![win_rect];
    for elem in win_elems {
        let elem_geo = elem.geometry(1.0.into());
        let opaque = elem.opaque_regions(1.0.into());
        if opaque.is_empty() {
            continue;
        }
        let shifted: Vec<Rectangle<i32, Physical>> = opaque
            .into_iter()
            .map(|mut r| {
                r.loc += elem_geo.loc;
                r
            })
            .collect();
        remaining = Rectangle::subtract_rects_many_in_place(remaining, shifted);
        if remaining.is_empty() {
            return false;
        }
    }
    true
}

fn send_frames_surface_tree(
    surface: &smithay::reexports::wayland_server::protocol::wl_surface::WlSurface,
    time: u32,
) {
    with_surface_tree_downward(
        surface,
        (),
        |_, _, &()| TraversalAction::DoChildren(()),
        |_surf, states, &()| {
            for callback in states
                .cached_state
                .get::<SurfaceAttributes>()
                .current()
                .frame_callbacks
                .drain(..)
            {
                callback.done(time);
            }
        },
        |_, _, &()| true,
    );
}
