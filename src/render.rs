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
                Kind,
            },
            damage::OutputDamageTracker,
            gles::{GlesRenderer, GlesTexture},
            utils::draw_render_elements,
            Bind, Color32F, ExportMem, Frame, ImportAll, ImportMem, Offscreen, Renderer,
            RendererSuper,
        },
        winit::WinitGraphicsBackend,
    },
    desktop::{layer_map_for_output, PopupManager},
    utils::{Buffer as BufferCoord, Point, Rectangle, Transform},
    wayland::{
        compositor::{with_surface_tree_downward, SurfaceAttributes, TraversalAction},
        seat::WaylandFocus,
    },
    wayland::shell::wlr_layer::Layer,
};
use tracing::error;

use crate::{
    layout::{self, BorderCacheKey},
    state::HorizonState,

};

/// Solid dark background color for the compositor.
pub const BACKGROUND_COLOR: [f32; 4] = [0.08, 0.08, 0.11, 1.0];

const CURSOR_WIDTH: usize = 14;
const CURSOR_HEIGHT: usize = 20;

render_elements! {
    pub HorizonRenderElement<R> where R: ImportAll + ImportMem;
    Cursor = MemoryRenderBufferRenderElement<R>,
    Ui = TextureRenderElement<<R as RendererSuper>::TextureId>,
    Border = RescaleRenderElement<MemoryRenderBufferRenderElement<R>>,
    Wayland = RescaleRenderElement<WaylandSurfaceRenderElement<R>>,
    WaylandSharp = WaylandSurfaceRenderElement<R>,
    Solid = SolidColorRenderElement,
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
) -> Vec<HorizonRenderElement<GlesRenderer>> {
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
    let active_idx = state.active_window_idx;
    let camera_offset = state.camera_offset;
    let zoom = state.zoom;

    for (idx, win) in state.windows.iter_mut().enumerate().rev() {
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
        let cam_scale = if win.is_fullscreen { 1.0 } else { zoom
};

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
        let win_w = if geo.size.w > 0 {
            geo.size.w
        } else {
            win.current_rect.size.w.round().max(1.0) as i32
        };
        let win_h = if geo.size.h > 0 {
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
        let is_sharp = (eff_scale - 1.0).abs() < 1e-4;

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
                scene_elements.extend(popup_elems.into_iter().map(HorizonRenderElement::WaylandSharp));
            } else {
                scene_elements.extend(
                    popup_elems
                        .into_iter()
                        .map(|e| RescaleRenderElement::from_element(e, (0, 0).into(), eff_scale))
                        .map(HorizonRenderElement::Wayland),
                );
            }
        }

        if !win.is_fullscreen && !is_override_redirect && border_width > 0 {
            let color = if active_idx == Some(idx) {
                active_color
            } else {
                inactive_color

};
            let key = BorderCacheKey {
                win_size: (win_w, win_h),
                border_width,
                corner_radius,
                color,

};
            let needs_rebuild = win
                .border_cache
                .as_ref()
                .map(|(k, _)| k != &key)
                .unwrap_or(true);
            if needs_rebuild {
                let buf = create_border_buffer(win_w, win_h, border_width, corner_radius, color);
                win.border_cache = Some((key, buf));
            }
            if let Some((_, ref border_buf)) = win.border_cache {
                if let Ok(border_elem) = MemoryRenderBufferRenderElement::from_buffer(
                    renderer,
                    Point::<f64, _>::from((
                        (eff_x - border_width) as f64,
                        (eff_y - border_width) as f64,
                    )),
                    border_buf,
                    Some(alpha),
                    None,
                    None,
                    Kind::Unspecified,
                ) {
                    if is_sharp {
                        scene_elements.push(HorizonRenderElement::Cursor(border_elem));
                    } else {
                        scene_elements.push(HorizonRenderElement::Border(
                            RescaleRenderElement::from_element(
                                border_elem,
                                (0, 0).into(),
                                eff_scale,
                            ),
                        ));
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
        if is_sharp {
            scene_elements.extend(win_elems.into_iter().map(HorizonRenderElement::WaylandSharp));
        } else {
            scene_elements.extend(
                win_elems
                    .into_iter()
                    .map(|e| RescaleRenderElement::from_element(e, (0, 0).into(), eff_scale))
                    .map(HorizonRenderElement::Wayland),
            );
        }
    }

    push_layer_surfaces(renderer, state, &mut scene_elements, Layer::Bottom);
    push_layer_surfaces(renderer, state, &mut scene_elements, Layer::Background);

    let mut ui_elements = Vec::new();
    if state.ui_runtime.has_visible_panels()
        && state.output_size.0 > 0
        && state.output_size.1 > 0
    {
        let rendered_panels = state.ui_runtime.render(renderer, state.output_size);
        let ctx_id = renderer.context_id();
        for gp in rendered_panels {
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
                    ui_elements.push(HorizonRenderElement::Cursor(text_elem));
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
            ui_elements.push(HorizonRenderElement::Ui(ui_elem));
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

    let mut elements = Vec::with_capacity(
        cursor_elements.len()
            + overlay_elements.len()
            + ui_elements.len()
            + scene_elements.len(),
    );
    elements.extend(cursor_elements);
    elements.extend(overlay_elements);
    elements.extend(ui_elements);
    elements.extend(scene_elements);
    elements
}

fn push_layer_surfaces(
    renderer: &mut GlesRenderer,
    state: &HorizonState,
    scene: &mut Vec<HorizonRenderElement<GlesRenderer>>,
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
    scene_elements: &[HorizonRenderElement<GlesRenderer>],
    ui_elements: &[HorizonRenderElement<GlesRenderer>],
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


fn create_border_buffer(
    win_w: i32,
    win_h: i32,
    border_w: i32,
    corner_radius: i32,
    color: [u8; 4],
) -> MemoryRenderBuffer {
    let total_w = (win_w + border_w * 2) as usize;
    let total_h = (win_h + border_w * 2) as usize;
    let mut rgba = vec![0u8; total_w * total_h * 4];

    let half_w = total_w as f32 / 2.0;
    let half_h = total_h as f32 / 2.0;
    let r = (corner_radius as f32).min(half_w).min(half_h);
    let bw = border_w as f32;

    let margin = (border_w + corner_radius + 2) as usize;
    for y in 0..total_h {
        let in_y_band = y < margin || y + margin >= total_h;
        let py = y as f32 + 0.5 - half_h;
        for x in 0..total_w {
            if !in_y_band && x >= margin && x + margin < total_w {
                continue;
            }
            let px = x as f32 + 0.5 - half_w;
            let qx = px.abs() - (half_w - r);
            let qy = py.abs() - (half_h - r);
            let dist = qx.max(0.0).hypot(qy.max(0.0)) + qx.max(qy).min(0.0) - r;

            let outer_cov = (0.5 - dist).clamp(0.0, 1.0);
            let inner_cov = (dist + bw + 0.5).clamp(0.0, 1.0);
            let cov = outer_cov * inner_cov;

            if cov > 0.0 {
                let idx = (y * total_w + x) * 4;
                rgba[idx] = color[0];
                rgba[idx + 1] = color[1];
                rgba[idx + 2] = color[2];
                rgba[idx + 3] = (color[3] as f32 * cov).round() as u8;
            }
        }
    }

    MemoryRenderBuffer::from_slice(
        &rgba,
        Fourcc::Abgr8888,
        (total_w as i32, total_h as i32),
        1,
        Transform::Normal,
        None,
    )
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
