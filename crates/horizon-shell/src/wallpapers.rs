use horizon_ui::{Anchor, M3Theme, UiNode, UiPanel};
use serde::{Deserialize, Serialize};

/// Visible slot descriptor in the wallpaper wheel (`offset` in `-3..=3`, `0` = nearest center).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct WallpaperSlotSpec {
    pub offset: i32,
    pub name: String,
    pub is_video: bool,
}

/// Input parameters passed from `horizon-wm` to `horizon-shell` to build the half-circle wallpaper wheel.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct WallpaperWheelSpec {
    pub screen_size: (i32, i32),
    pub total_count: usize,
    pub wheel_frac: f32,
    pub open_progress: f32,
    #[serde(default = "default_opacity")]
    pub opacity: f32,
    pub active_border: [u8; 4],
    pub inactive_border: [u8; 4],
    pub border_width: f32,
    pub corner_radius: f32,
    pub slots: Vec<WallpaperSlotSpec>,
    pub theme: M3Theme,
}

fn default_opacity() -> f32 {
    1.0
}

fn scale_alpha(mut color: [u8; 4], opacity: f32) -> [u8; 4] {
    color[3] = ((color[3] as f32 / 255.0) * opacity.clamp(0.0, 1.0) * 255.0)
        .round()
        .clamp(0.0, 255.0) as u8;
    color
}

/// Builds the bottom-anchored half-circle wallpaper wheel [`UiPanel`].
pub fn build_wallpaper_wheel(spec: &WallpaperWheelSpec) -> UiPanel {
    let shell_opacity = spec.opacity.clamp(0.0, 1.0);
    if spec.slots.is_empty() {
        return UiPanel::new("wallpaper-wheel")
            .anchor(Anchor::Bottom)
            .margin(28.0)
            .width(280.0)
            .height(48.0)
            .corner_radius(spec.corner_radius.max(12.0))
            .bg_color(scale_alpha(spec.theme.surface_container, shell_opacity))
            .border_color(scale_alpha(spec.active_border, shell_opacity))
            .border_width(spec.border_width.max(1.0))
            .shadow(0.32 * shell_opacity, 16.0, [0.0, 6.0])
            .child(
                UiNode::row()
                    .padding_x(20.0)
                    .padding_y(10.0)
                    .child(UiNode::spacer())
                    .child(
                        UiNode::text("No wallpapers found")
                            .font_size(14.0)
                            .color(spec.theme.on_surface),
                    )
                    .child(UiNode::spacer()),
            );
    }

    let sw = spec.screen_size.0.max(320) as f32;
    let sh = spec.screen_size.1.max(240) as f32;
    let scale = (sw / 1360.0).min(sh / 760.0).clamp(0.5, 1.15);

    let w0 = 300.0 * scale;
    let h0 = 169.0 * scale;
    let radius = 720.0 * scale;
    let top_pad = (spec.border_width + 12.0).max(14.0);

    let panel_w = (sw - 16.0).min(1380.0 * scale).ceil();
    let panel_h = (h0 + 340.0 * scale + top_pad * 2.0).min(sh * 0.68).ceil();

    let cx = panel_w * 0.5;
    let slide_y = (1.0 - spec.open_progress.clamp(0.0, 1.0)) * 180.0 * scale;
    let cy = top_pad + h0 * 0.5 + radius + slide_y;

    let mut positioned: Vec<(f32, &WallpaperSlotSpec)> = spec
        .slots
        .iter()
        .map(|s| (s.offset as f32 - spec.wheel_frac, s))
        .collect();
    // Draw back-to-front so the focused center card sits on top.
    positioned.sort_by(|a, b| {
        b.0.abs()
            .partial_cmp(&a.0.abs())
            .unwrap_or(std::cmp::Ordering::Equal)
    });

    // Cumulative non-overlapping horizontal offsets along the arc (with >= 18px gap).
    let knots = [0.0_f32, 263.5 * scale, 443.0 * scale, 584.0 * scale, 712.0 * scale];

    let mut row = UiNode::row();
    for (t, slot) in positioned {
        let abs_t = t.abs();
        if abs_t > 3.6 {
            continue;
        }
        let idx_lo = (abs_t.floor() as usize).min(3);
        let frac = (abs_t - idx_lo as f32).clamp(0.0, 1.0);
        let x_mag = knots[idx_lo] + (knots[idx_lo + 1] - knots[idx_lo]) * frac;
        let x_off = x_mag * t.signum();

        let sin_theta = (x_off / radius).clamp(-0.98, 0.98);
        let cos_theta = (1.0 - sin_theta * sin_theta).sqrt();

        let size_factor = 0.32 + 0.68 / (1.0 + 1.15 * abs_t * abs_t);
        let cw = w0 * size_factor;
        let ch = h0 * size_factor;

        let card_cx = cx + x_off;
        let card_cy = cy - radius * cos_theta;
        let x = card_cx - cw * 0.5;
        let y = card_cy - ch * 0.5;

        let is_focused = abs_t < 0.45;
        let border_color = if is_focused {
            spec.active_border
        } else {
            spec.inactive_border
        };

        let dim = if is_focused {
            0.0
        } else {
            (abs_t * 0.14).clamp(0.06, 0.44)
        };
        let edge_fade = (1.0 - (abs_t - 1.8).max(0.0) * 0.28).clamp(0.25, 1.0);
        let opacity = edge_fade * spec.open_progress.clamp(0.0, 1.0) * shell_opacity;

        let card = UiNode::image_card(x, y, cw, ch)
            .corner_radius(spec.corner_radius * size_factor.max(0.65))
            .border_width(spec.border_width)
            .bg_color(spec.theme.surface_container_high)
            .border_color(border_color)
            .dim(dim)
            .opacity(opacity)
            .interactive_id(format!("slot:{}", slot.offset));
        row = row.child(card);
    }

    UiPanel::new("wallpaper-wheel")
        .anchor(Anchor::Bottom)
        .margin(0.0)
        .width(panel_w)
        .height(panel_h)
        .corner_radius(0.0)
        .bg_color([0, 0, 0, 0])
        .border_color([0, 0, 0, 0])
        .border_width(0.0)
        .shadow(0.0, 0.0, [0.0, 0.0])
        .child(row)
}
