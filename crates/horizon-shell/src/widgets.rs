use horizon_ui::{Anchor, M3Theme, UiNode, UiPanel};
use serde::{Deserialize, Serialize};

/// Screen alignment anchor for desktop widgets (`center_in`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum WidgetAnchor {
    Center,
    Right,
    Left,
    Bottom,
    Top,
    #[serde(alias = "top-left", alias = "top_left")]
    TopLeft,
    #[serde(alias = "top-right", alias = "top_right")]
    TopRight,
    #[serde(alias = "bottom-left", alias = "bottom_left")]
    BottomLeft,
    #[serde(alias = "bottom-right", alias = "bottom_right")]
    BottomRight,
}

impl From<WidgetAnchor> for Anchor {
    fn from(value: WidgetAnchor) -> Self {
        match value {
            WidgetAnchor::Center => Anchor::Center,
            WidgetAnchor::Right => Anchor::Right,
            WidgetAnchor::Left => Anchor::Left,
            WidgetAnchor::Bottom => Anchor::Bottom,
            WidgetAnchor::Top => Anchor::Top,
            WidgetAnchor::TopLeft => Anchor::TopLeft,
            WidgetAnchor::TopRight => Anchor::TopRight,
            WidgetAnchor::BottomLeft => Anchor::BottomLeft,
            WidgetAnchor::BottomRight => Anchor::BottomRight,
        }
    }
}

/// Specification for the `time` desktop widget passed from `horizon-wm`.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TimeWidgetSpec {
    pub enabled: bool,
    pub time_text: String,
    pub width: f32,
    pub height: f32,
    pub font_size: f32,
    pub text_color: [u8; 4],
    pub background: bool,
    pub bg_color: [u8; 4],
    pub border_color: [u8; 4],
    pub border_width: f32,
    pub corner_radius: f32,
    pub shadow: bool,
    pub center_in: WidgetAnchor,
    pub margin: f32,
}

/// Specification for the `calendar` desktop widget passed from `horizon-wm`.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CalendarWidgetSpec {
    pub enabled: bool,
    pub year: i32,
    pub month: u32,
    pub day: u32,
    pub month_label: String,
    pub width: f32,
    pub height: f32,
    pub font_size: f32,
    pub text_color: [u8; 4],
    pub muted_color: [u8; 4],
    pub accent_color: [u8; 4],
    pub accent_text_color: [u8; 4],
    pub background: bool,
    pub bg_color: [u8; 4],
    pub border_color: [u8; 4],
    pub border_width: f32,
    pub corner_radius: f32,
    pub shadow: bool,
    pub center_in: WidgetAnchor,
    pub margin: f32,
}

/// Specification for the `lyrics` desktop widget passed from `horizon-wm`.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct LyricsWidgetSpec {
    pub enabled: bool,
    #[serde(default)]
    pub playing: bool,
    #[serde(default)]
    pub words: Vec<String>,
    #[serde(default)]
    pub active_word_idx: usize,
    #[serde(default)]
    pub active_word_progress: u8,
    pub width: f32,
    pub height: f32,
    pub font_size: f32,
    pub text_color: [u8; 4],
    #[serde(default)]
    pub muted_color: [u8; 4],
    pub background: bool,
    pub bg_color: [u8; 4],
    pub border_color: [u8; 4],
    pub border_width: f32,
    pub corner_radius: f32,
    pub shadow: bool,
    pub center_in: WidgetAnchor,
    pub margin: f32,
}

/// Specification for the `text` desktop widget passed from `horizon-wm`.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TextWidgetSpec {
    pub enabled: bool,
    pub text: String,
    pub width: f32,
    pub height: f32,
    pub font_size: f32,
    pub text_color: [u8; 4],
    pub background: bool,
    pub bg_color: [u8; 4],
    pub border_color: [u8; 4],
    pub border_width: f32,
    pub corner_radius: f32,
    pub shadow: bool,
    pub center_in: WidgetAnchor,
    pub margin: f32,
}

/// Specification for the `recorder` desktop widget passed from `horizon-wm`.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RecorderWidgetSpec {
    pub enabled: bool,
    #[serde(default)]
    pub recording: bool,
    #[serde(default)]
    pub paused: bool,
    pub width: f32,
    pub height: f32,
    pub text_color: [u8; 4],
    #[serde(default)]
    pub accent_color: [u8; 4],
    #[serde(default)]
    pub stop_color: [u8; 4],
    pub background: bool,
    pub bg_color: [u8; 4],
    pub border_color: [u8; 4],
    pub border_width: f32,
    pub corner_radius: f32,
    pub shadow: bool,
    pub center_in: WidgetAnchor,
    pub margin: f32,
}

/// Input specification for building all enabled desktop widgets in `horizon-shell`.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct WidgetsSpec {
    pub time: Option<TimeWidgetSpec>,
    #[serde(default)]
    pub calendar: Option<CalendarWidgetSpec>,
    #[serde(default)]
    pub lyrics: Option<LyricsWidgetSpec>,
    #[serde(default)]
    pub text: Option<TextWidgetSpec>,
    #[serde(default)]
    pub recorder: Option<RecorderWidgetSpec>,
    pub theme: M3Theme,
}

fn apply_widget_panel_style(
    mut panel: UiPanel,
    background: bool,
    corner_radius: f32,
    bg_color: [u8; 4],
    border_color: [u8; 4],
    border_width: f32,
    shadow: bool,
) -> UiPanel {
    if background {
        panel = panel
            .corner_radius(corner_radius)
            .bg_color(bg_color)
            .border_color(border_color)
            .border_width(border_width);
        if shadow {
            panel = panel.shadow(0.28, 14.0, [0.0, 4.0]);
        } else {
            panel = panel.shadow(0.0, 0.0, [0.0, 0.0]);
        }
    } else {
        panel = panel
            .corner_radius(0.0)
            .bg_color([0, 0, 0, 0])
            .border_color([0, 0, 0, 0])
            .border_width(0.0)
            .shadow(0.0, 0.0, [0.0, 0.0]);
    }
    panel
}

#[allow(clippy::too_many_arguments)]
fn build_centered_text_widget(
    id: &str,
    text: &str,
    width: f32,
    height: f32,
    font_size: f32,
    text_color: [u8; 4],
    background: bool,
    bg_color: [u8; 4],
    border_color: [u8; 4],
    border_width: f32,
    corner_radius: f32,
    shadow: bool,
    center_in: WidgetAnchor,
    margin: f32,
) -> UiPanel {
    let panel = UiPanel::new(id)
        .anchor(center_in.into())
        .margin(margin)
        .width(width)
        .height(height)
        .child(
            UiNode::column()
                .child(UiNode::spacer())
                .child(
                    UiNode::row()
                        .child(UiNode::spacer())
                        .child(UiNode::text(text).font_size(font_size).color(text_color))
                        .child(UiNode::spacer()),
                )
                .child(UiNode::spacer()),
        );

    apply_widget_panel_style(
        panel,
        background,
        corner_radius,
        bg_color,
        border_color,
        border_width,
        shadow,
    )
}

/// Builds the desktop `time` widget [`UiPanel`].
pub fn build_time_widget(spec: &TimeWidgetSpec) -> UiPanel {
    build_centered_text_widget(
        "widget-time",
        &spec.time_text,
        spec.width,
        spec.height,
        spec.font_size,
        spec.text_color,
        spec.background,
        spec.bg_color,
        spec.border_color,
        spec.border_width,
        spec.corner_radius,
        spec.shadow,
        spec.center_in,
        spec.margin,
    )
}

fn lerp_rgba(a: [u8; 4], b: [u8; 4], t_u8: u8) -> [u8; 4] {
    let t = t_u8 as f32 / 255.0;
    [
        (a[0] as f32 + (b[0] as f32 - a[0] as f32) * t).round().clamp(0.0, 255.0) as u8,
        (a[1] as f32 + (b[1] as f32 - a[1] as f32) * t).round().clamp(0.0, 255.0) as u8,
        (a[2] as f32 + (b[2] as f32 - a[2] as f32) * t).round().clamp(0.0, 255.0) as u8,
        (a[3] as f32 + (b[3] as f32 - a[3] as f32) * t).round().clamp(0.0, 255.0) as u8,
    ]
}

fn dist_to_segment(px: f32, py: f32, ax: f32, ay: f32, bx: f32, by: f32) -> f32 {
    let abx = bx - ax;
    let aby = by - ay;
    let len_sq = abx * abx + aby * aby;
    if len_sq <= 1e-6 {
        return ((px - ax).powi(2) + (py - ay).powi(2)).sqrt();
    }
    let t = (((px - ax) * abx + (py - ay) * aby) / len_sq).clamp(0.0, 1.0);
    let cx = ax + abx * t;
    let cy = ay + aby * t;
    ((px - cx).powi(2) + (py - cy).powi(2)).sqrt()
}

fn render_music_note_rgba(size: u32, color: [u8; 4]) -> Vec<u8> {
    let mut out = vec![0u8; (size * size * 4) as usize];
    let s = size as f32;
    let aa = 1.15 / s;

    for y in 0..size {
        for x in 0..size {
            let u = (x as f32 + 0.5) / s;
            let v = (y as f32 + 0.5) / s;

            // Two note heads (slightly tilted ellipses)
            let d_head1 = {
                let dx = (u - 0.27) / 0.125;
                let dy = (v - 0.75) / 0.095;
                (dx * dx + dy * dy).sqrt() - 1.0
            } * 0.10;
            let d_head2 = {
                let dx = (u - 0.71) / 0.125;
                let dy = (v - 0.68) / 0.095;
                (dx * dx + dy * dy).sqrt() - 1.0
            } * 0.10;

            // Two stems and angled top beam
            let d_stem1 = dist_to_segment(u, v, 0.365, 0.25, 0.365, 0.74) - 0.036;
            let d_stem2 = dist_to_segment(u, v, 0.805, 0.18, 0.805, 0.67) - 0.036;
            let d_beam = dist_to_segment(u, v, 0.365, 0.24, 0.805, 0.17) - 0.062;

            let d = d_head1.min(d_head2).min(d_stem1).min(d_stem2).min(d_beam);
            let cov = (0.5 - d / aa).clamp(0.0, 1.0);
            if cov > 0.002 {
                let idx = ((y * size + x) * 4) as usize;
                out[idx] = color[0];
                out[idx + 1] = color[1];
                out[idx + 2] = color[2];
                out[idx + 3] = ((color[3] as f32) * cov).round().clamp(0.0, 255.0) as u8;
            }
        }
    }
    out
}

fn wrap_words_into_lines<'a>(words: &'a [String], font_size: f32, avail_w: f32) -> Vec<Vec<(usize, &'a str)>> {
    let space_w = (font_size * 0.30).max(4.0);
    let mut lines: Vec<Vec<(usize, &'a str)>> = Vec::new();
    let mut cur_line: Vec<(usize, &'a str)> = Vec::new();
    let mut cur_w = 0.0_f32;

    for (idx, word) in words.iter().enumerate() {
        let word_w = (word.chars().count() as f32) * font_size * 0.60;
        let needed = if cur_line.is_empty() {
            word_w
        } else {
            cur_w + space_w + word_w
        };
        if !cur_line.is_empty() && needed > avail_w {
            lines.push(std::mem::take(&mut cur_line));
            cur_w = word_w;
            cur_line.push((idx, word.as_str()));
        } else {
            cur_w = needed;
            cur_line.push((idx, word.as_str()));
        }
    }
    if !cur_line.is_empty() {
        lines.push(cur_line);
    }
    lines
}

/// Builds the desktop `lyrics` widget [`UiPanel`] in Apple Music style (wrapped lines, smooth per-word fade).
pub fn build_lyrics_widget(spec: &LyricsWidgetSpec) -> UiPanel {
    let muted = if spec.muted_color[3] > 0 {
        spec.muted_color
    } else {
        spec.text_color
    };

    let content_node = if spec.words.is_empty() {
        let idle_child = if spec.playing {
            let icon_size = (spec.height * 0.36).clamp(24.0, 44.0);
            let px_size = icon_size.round().clamp(24.0, 64.0) as u32;
            let rgba = render_music_note_rgba(px_size, spec.text_color);
            UiNode::icon(icon_size, ' ', spec.text_color).rgba_pixels(rgba, px_size, px_size)
        } else {
            UiNode::text("...")
                .font_size(spec.font_size.min(28.0))
                .color(muted)
        };
        UiNode::row()
            .child(UiNode::spacer())
            .child(idle_child)
            .child(UiNode::spacer())
    } else {
        let avail_w = (spec.width - 36.0).max(40.0);
        let avail_h = (spec.height - 20.0).max(20.0);
        let mut eff_font = spec.font_size.min(36.0).max(11.0);
        let mut wrapped = wrap_words_into_lines(&spec.words, eff_font, avail_w);

        for _ in 0..16 {
            let line_h = eff_font * 1.25;
            let line_gap = (eff_font * 0.18).max(2.0);
            let total_h = (wrapped.len() as f32) * line_h
                + (wrapped.len().saturating_sub(1) as f32) * line_gap;
            let max_word_w = spec
                .words
                .iter()
                .map(|w| (w.chars().count() as f32) * eff_font * 0.60)
                .fold(0.0_f32, f32::max);

            if total_h <= avail_h && max_word_w <= avail_w {
                break;
            }
            let next_font = (eff_font * 0.88).max(10.5);
            if (next_font - eff_font).abs() < 0.05 {
                break;
            }
            eff_font = next_font;
            wrapped = wrap_words_into_lines(&spec.words, eff_font, avail_w);
        }

        let word_gap = (eff_font * 0.28).max(3.5);
        let line_gap = (eff_font * 0.18).max(2.0);
        let mut col = UiNode::column().gap(line_gap);
        for line in wrapped {
            let mut row = UiNode::row().gap(word_gap).child(UiNode::spacer());
            for (idx, word) in line {
                let color = if idx < spec.active_word_idx {
                    spec.text_color
                } else if idx == spec.active_word_idx {
                    lerp_rgba(muted, spec.text_color, spec.active_word_progress)
                } else {
                    muted
                };
                row = row.child(UiNode::text(word).font_size(eff_font).color(color));
            }
            row = row.child(UiNode::spacer());
            col = col.child(row);
        }
        col
    };

    let panel = UiPanel::new("widget-lyrics")
        .anchor(spec.center_in.into())
        .margin(spec.margin)
        .width(spec.width)
        .height(spec.height)
        .child(
            UiNode::column()
                .padding_x(18.0)
                .padding_y(10.0)
                .child(UiNode::spacer())
                .child(content_node)
                .child(UiNode::spacer()),
        );

    apply_widget_panel_style(
        panel,
        spec.background,
        spec.corner_radius,
        spec.bg_color,
        spec.border_color,
        spec.border_width,
        spec.shadow,
    )
}

/// Builds the desktop `text` widget [`UiPanel`].
pub fn build_text_widget(spec: &TextWidgetSpec) -> UiPanel {
    build_centered_text_widget(
        "widget-text",
        &spec.text,
        spec.width,
        spec.height,
        spec.font_size,
        spec.text_color,
        spec.background,
        spec.bg_color,
        spec.border_color,
        spec.border_width,
        spec.corner_radius,
        spec.shadow,
        spec.center_in,
        spec.margin,
    )
}

fn sdf_rounded_box(px: f32, py: f32, cx: f32, cy: f32, half_w: f32, half_h: f32, r: f32) -> f32 {
    let qx = (px - cx).abs() - (half_w - r);
    let qy = (py - cy).abs() - (half_h - r);
    let out_dist = (qx.max(0.0).powi(2) + qy.max(0.0).powi(2)).sqrt();
    let in_dist = qx.max(qy).min(0.0);
    out_dist + in_dist - r
}

fn sdf_triangle(px: f32, py: f32, ax: f32, ay: f32, bx: f32, by: f32, cx: f32, cy: f32) -> f32 {
    let e0x = bx - ax;
    let e0y = by - ay;
    let e1x = cx - bx;
    let e1y = cy - by;
    let e2x = ax - cx;
    let e2y = ay - cy;

    let v0x = px - ax;
    let v0y = py - ay;
    let v1x = px - bx;
    let v1y = py - by;
    let v2x = px - cx;
    let v2y = py - cy;

    let t0 = ((v0x * e0x + v0y * e0y) / (e0x * e0x + e0y * e0y)).clamp(0.0, 1.0);
    let pq0x = v0x - e0x * t0;
    let pq0y = v0y - e0y * t0;

    let t1 = ((v1x * e1x + v1y * e1y) / (e1x * e1x + e1y * e1y)).clamp(0.0, 1.0);
    let pq1x = v1x - e1x * t1;
    let pq1y = v1y - e1y * t1;

    let t2 = ((v2x * e2x + v2y * e2y) / (e2x * e2x + e2y * e2y)).clamp(0.0, 1.0);
    let pq2x = v2x - e2x * t2;
    let pq2y = v2y - e2y * t2;

    let s = (e0x * e2y - e0y * e2x).signum();
    let d0 = (pq0x * pq0x + pq0y * pq0y, s * (v0x * e0y - v0y * e0x));
    let d1 = (pq1x * pq1x + pq1y * pq1y, s * (v1x * e1y - v1y * e1x));
    let d2 = (pq2x * pq2x + pq2y * pq2y, s * (v2x * e2y - v2y * e2x));

    let min_dist_sq = d0.0.min(d1.0).min(d2.0);
    let min_sign = d0.1.min(d1.1).min(d2.1);
    -min_dist_sq.sqrt() * min_sign.signum()
}

fn rasterize_sdf_icon<F: Fn(f32, f32) -> f32>(size: u32, color: [u8; 4], sdf: F) -> Vec<u8> {
    let mut out = vec![0u8; (size * size * 4) as usize];
    let s = size as f32;
    let aa = 1.25 / s;
    for y in 0..size {
        for x in 0..size {
            let u = (x as f32 + 0.5) / s;
            let v = (y as f32 + 0.5) / s;
            let d = sdf(u, v);
            let cov = (0.5 - d / aa).clamp(0.0, 1.0);
            if cov > 0.002 {
                let idx = ((y * size + x) * 4) as usize;
                out[idx] = color[0];
                out[idx + 1] = color[1];
                out[idx + 2] = color[2];
                out[idx + 3] = ((color[3] as f32) * cov).round().clamp(0.0, 255.0) as u8;
            }
        }
    }
    out
}

fn render_camera_icon_rgba(size: u32, color: [u8; 4]) -> Vec<u8> {
    rasterize_sdf_icon(size, color, |u, v| {
        let body = sdf_rounded_box(u, v, 0.37, 0.50, 0.25, 0.20, 0.07);
        let lens = sdf_triangle(u, v, 0.56, 0.50, 0.87, 0.31, 0.87, 0.69) - 0.025;
        body.min(lens)
    })
}

fn render_pause_icon_rgba(size: u32, color: [u8; 4]) -> Vec<u8> {
    rasterize_sdf_icon(size, color, |u, v| {
        let left = sdf_rounded_box(u, v, 0.33, 0.50, 0.085, 0.27, 0.035);
        let right = sdf_rounded_box(u, v, 0.67, 0.50, 0.085, 0.27, 0.035);
        left.min(right)
    })
}

fn render_play_icon_rgba(size: u32, color: [u8; 4]) -> Vec<u8> {
    rasterize_sdf_icon(size, color, |u, v| {
        sdf_triangle(u, v, 0.29, 0.23, 0.79, 0.50, 0.29, 0.77) - 0.03
    })
}

fn render_stop_icon_rgba(size: u32, color: [u8; 4]) -> Vec<u8> {
    rasterize_sdf_icon(size, color, |u, v| {
        sdf_rounded_box(u, v, 0.50, 0.50, 0.25, 0.25, 0.06)
    })
}

fn recorder_icon_button(
    id: &str,
    btn_bg: [u8; 4],
    btn_border: [u8; 4],
    icon_size: f32,
    fallback_char: char,
    icon_color: [u8; 4],
    rgba: Vec<u8>,
    px_size: u32,
) -> UiNode {
    UiNode::card()
        .interactive_id(id)
        .padding_x(10.0)
        .padding_y(8.0)
        .gap(0.0)
        .corner_radius((icon_size * 0.55).max(10.0))
        .bg_color(btn_bg)
        .border_color(btn_border)
        .child(UiNode::icon(icon_size, fallback_char, icon_color).rgba_pixels(rgba, px_size, px_size))
}

/// Builds the desktop `recorder` widget [`UiPanel`] with pure icon buttons.
///
/// - Idle: camera icon button (`recorder:start`).
/// - Recording: pause/resume icon button (`recorder:pause`) and stop icon button (`recorder:stop`).
pub fn build_recorder_widget(spec: &RecorderWidgetSpec) -> UiPanel {
    let icon_size = (spec.height * 0.42).clamp(18.0, 32.0);
    let px_size = icon_size.round().clamp(18.0, 64.0) as u32;

    let btn_bg = [
        spec.text_color[0],
        spec.text_color[1],
        spec.text_color[2],
        24,
    ];
    let btn_border = [
        spec.text_color[0],
        spec.text_color[1],
        spec.text_color[2],
        42,
    ];

    let stop_color = if spec.stop_color[3] > 0 {
        spec.stop_color
    } else {
        [243, 139, 168, 255]
    };
    let accent_color = if spec.accent_color[3] > 0 {
        spec.accent_color
    } else {
        spec.text_color
    };

    let controls_row = if spec.recording {
        let (pause_char, pause_color, pause_rgba) = if spec.paused {
            (
                'R',
                accent_color,
                render_play_icon_rgba(px_size, accent_color),
            )
        } else {
            (
                'P',
                spec.text_color,
                render_pause_icon_rgba(px_size, spec.text_color),
            )
        };
        let stop_rgba = render_stop_icon_rgba(px_size, stop_color);
        UiNode::row()
            .gap(10.0)
            .child(UiNode::spacer())
            .child(recorder_icon_button(
                "recorder:pause",
                btn_bg,
                btn_border,
                icon_size,
                pause_char,
                pause_color,
                pause_rgba,
                px_size,
            ))
            .child(recorder_icon_button(
                "recorder:stop",
                [stop_color[0], stop_color[1], stop_color[2], 32],
                [stop_color[0], stop_color[1], stop_color[2], 72],
                icon_size,
                'S',
                stop_color,
                stop_rgba,
                px_size,
            ))
            .child(UiNode::spacer())
    } else {
        let cam_rgba = render_camera_icon_rgba(px_size, spec.text_color);
        UiNode::row()
            .child(UiNode::spacer())
            .child(recorder_icon_button(
                "recorder:start",
                btn_bg,
                btn_border,
                icon_size,
                'C',
                spec.text_color,
                cam_rgba,
                px_size,
            ))
            .child(UiNode::spacer())
    };

    let panel = UiPanel::new("widget-recorder")
        .anchor(spec.center_in.into())
        .margin(spec.margin)
        .width(spec.width)
        .height(spec.height)
        .child(
            UiNode::column()
                .padding_x(10.0)
                .padding_y(6.0)
                .child(UiNode::spacer())
                .child(controls_row)
                .child(UiNode::spacer()),
        );

    apply_widget_panel_style(
        panel,
        spec.background,
        spec.corner_radius,
        spec.bg_color,
        spec.border_color,
        spec.border_width,
        spec.shadow,
    )
}

fn days_in_month(year: i32, month: u32) -> u32 {
    let is_leap = (year % 4 == 0 && year % 100 != 0) || (year % 400 == 0);
    match month {
        1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
        4 | 6 | 9 | 11 => 30,
        2 => if is_leap { 29 } else { 28 },
        _ => 30,
    }
}

fn first_weekday_mon0(year: i32, month: u32) -> usize {
    const T: [i32; 12] = [0, 3, 2, 5, 0, 3, 5, 1, 4, 6, 2, 4];
    let y = if month < 3 { year - 1 } else { year };
    let m = month.clamp(1, 12) as usize;
    let sun0 = (y + y / 4 - y / 100 + y / 400 + T[m - 1] + 1).rem_euclid(7) as usize;
    (sun0 + 6) % 7
}

/// Builds the desktop `calendar` widget [`UiPanel`] for the current month.
pub fn build_calendar_widget(spec: &CalendarWidgetSpec) -> UiPanel {
    const WEEKDAYS: [&str; 7] = ["Mo", "Tu", "We", "Th", "Fr", "Sa", "Su"];

    let month = spec.month.clamp(1, 12);
    let total_days = days_in_month(spec.year, month) as usize;
    let leading_empty = first_weekday_mon0(spec.year, month);
    let num_weeks = (leading_empty + total_days).div_ceil(7).max(1);

    let title_font = (spec.font_size * 1.15).max(11.0);
    let header_font = (spec.font_size * 0.85).max(9.0);
    let day_pad_x = (spec.font_size * 0.35).max(3.0);
    let day_pad_y = (spec.font_size * 0.15).max(2.0);
    let day_radius = (spec.font_size * 0.45).max(4.0);

    let mut grid_row = UiNode::row();
    for (col, weekday) in WEEKDAYS.iter().enumerate() {
        if col > 0 {
            grid_row = grid_row.child(UiNode::spacer());
        }

        let mut col_node = UiNode::column().gap(2.0).child(
            UiNode::row()
                .child(UiNode::spacer())
                .child(
                    UiNode::text(*weekday)
                        .font_size(header_font)
                        .color(spec.muted_color),
                )
                .child(UiNode::spacer()),
        );

        for week in 0..num_weeks {
            let cell_idx = week * 7 + col;
            let day_cell = if cell_idx >= leading_empty && (cell_idx - leading_empty) < total_days
            {
                let day_num = (cell_idx - leading_empty + 1) as u32;
                let is_today = day_num == spec.day;
                let (bg, fg) = if is_today {
                    (spec.accent_color, spec.accent_text_color)
                } else {
                    ([0, 0, 0, 0], spec.text_color)
                };
                UiNode::card()
                    .padding_x(day_pad_x)
                    .padding_y(day_pad_y)
                    .corner_radius(day_radius)
                    .bg_color(bg)
                    .border_color([0, 0, 0, 0])
                    .child(
                        UiNode::text(day_num.to_string())
                            .font_size(spec.font_size)
                            .color(fg),
                    )
            } else {
                UiNode::card()
                    .padding_x(day_pad_x)
                    .padding_y(day_pad_y)
                    .corner_radius(day_radius)
                    .bg_color([0, 0, 0, 0])
                    .border_color([0, 0, 0, 0])
                    .child(
                        UiNode::text(" ")
                            .font_size(spec.font_size)
                            .color([0, 0, 0, 0]),
                    )
            };

            col_node = col_node.child(
                UiNode::row()
                    .child(UiNode::spacer())
                    .child(day_cell)
                    .child(UiNode::spacer()),
            );
        }

        grid_row = grid_row.child(col_node);
    }

    let panel = UiPanel::new("widget-calendar")
        .anchor(spec.center_in.into())
        .margin(spec.margin)
        .width(spec.width)
        .height(spec.height)
        .child(
            UiNode::column()
                .padding_x(16.0)
                .padding_y(12.0)
                .gap(8.0)
                .child(UiNode::spacer())
                .child(
                    UiNode::row()
                        .child(UiNode::spacer())
                        .child(
                            UiNode::text(&spec.month_label)
                                .font_size(title_font)
                                .color(spec.text_color),
                        )
                        .child(UiNode::spacer()),
                )
                .child(grid_row)
                .child(UiNode::spacer()),
        );

    apply_widget_panel_style(
        panel,
        spec.background,
        spec.corner_radius,
        spec.bg_color,
        spec.border_color,
        spec.border_width,
        spec.shadow,
    )
}

/// Builds all enabled desktop widget panels from [`WidgetsSpec`].
pub fn build_widgets(spec: &WidgetsSpec) -> Vec<UiPanel> {
    let mut panels = Vec::new();
    if let Some(ref time_spec) = spec.time {
        if time_spec.enabled {
            panels.push(build_time_widget(time_spec));
        }
    }
    if let Some(ref calendar_spec) = spec.calendar {
        if calendar_spec.enabled {
            panels.push(build_calendar_widget(calendar_spec));
        }
    }
    if let Some(ref lyrics_spec) = spec.lyrics {
        if lyrics_spec.enabled {
            panels.push(build_lyrics_widget(lyrics_spec));
        }
    }
    if let Some(ref text_spec) = spec.text {
        if text_spec.enabled {
            panels.push(build_text_widget(text_spec));
        }
    }
    if let Some(ref recorder_spec) = spec.recorder {
        if recorder_spec.enabled {
            panels.push(build_recorder_widget(recorder_spec));
        }
    }
    panels
}

#[cfg(test)]
mod tests {
    use super::*;

    fn collect_ids_and_texts(node: &UiNode, ids: &mut Vec<String>, texts: &mut Vec<String>) {
        match node {
            UiNode::Text { content, .. } => texts.push(content.clone()),
            UiNode::Card {
                interactive_id,
                children,
                ..
            } => {
                if let Some(id) = interactive_id {
                    ids.push(id.clone());
                }
                for ch in children {
                    collect_ids_and_texts(ch, ids, texts);
                }
            }
            UiNode::Row { children, .. }
            | UiNode::Column { children, .. }
            | UiNode::ScrollArea { children, .. } => {
                for ch in children {
                    collect_ids_and_texts(ch, ids, texts);
                }
            }
            _ => {}
        }
    }

    #[test]
    fn recorder_widget_states_use_icons_only() {
        let mut spec = RecorderWidgetSpec {
            enabled: true,
            recording: false,
            paused: false,
            width: 120.0,
            height: 56.0,
            text_color: [240, 240, 240, 255],
            accent_color: [122, 162, 247, 255],
            stop_color: [243, 139, 168, 255],
            background: true,
            bg_color: [24, 26, 36, 140],
            border_color: [255, 255, 255, 40],
            border_width: 1.0,
            corner_radius: 20.0,
            shadow: true,
            center_in: WidgetAnchor::BottomLeft,
            margin: 24.0,
        };

        let idle = build_recorder_widget(&spec);
        assert_eq!(idle.id, "widget-recorder");
        let mut ids = Vec::new();
        let mut texts = Vec::new();
        collect_ids_and_texts(idle.child.as_ref().unwrap(), &mut ids, &mut texts);
        assert_eq!(ids, vec!["recorder:start"]);
        assert!(texts.is_empty());

        spec.recording = true;
        let rec = build_recorder_widget(&spec);
        ids.clear();
        texts.clear();
        collect_ids_and_texts(rec.child.as_ref().unwrap(), &mut ids, &mut texts);
        assert_eq!(ids, vec!["recorder:pause", "recorder:stop"]);
        assert!(texts.is_empty());

        spec.paused = true;
        let paused = build_recorder_widget(&spec);
        ids.clear();
        texts.clear();
        collect_ids_and_texts(paused.child.as_ref().unwrap(), &mut ids, &mut texts);
        assert_eq!(ids, vec!["recorder:pause", "recorder:stop"]);
        assert!(texts.is_empty());
    }

    #[test]
    fn calendar_math_and_panel_build() {
        assert_eq!(days_in_month(2024, 2), 29);
        assert_eq!(days_in_month(2026, 2), 28);
        assert_eq!(days_in_month(2026, 12), 31);
        // 2026-12-01 is Tuesday -> index 1 when Monday=0.
        assert_eq!(first_weekday_mon0(2026, 12), 1);

        let spec = CalendarWidgetSpec {
            enabled: true,
            year: 2026,
            month: 12,
            day: 29,
            month_label: "December 2026".to_string(),
            width: 260.0,
            height: 220.0,
            font_size: 13.0,
            text_color: [240, 240, 240, 255],
            muted_color: [160, 160, 160, 255],
            accent_color: [122, 162, 247, 255],
            accent_text_color: [15, 18, 25, 255],
            background: true,
            bg_color: [24, 26, 36, 140],
            border_color: [255, 255, 255, 40],
            border_width: 1.0,
            corner_radius: 20.0,
            shadow: true,
            center_in: WidgetAnchor::Center,
            margin: 32.0,
        };
        let panel = build_calendar_widget(&spec);
        assert_eq!(panel.id, "widget-calendar");
        assert!(panel.visible);
        assert!(panel.child.is_some());
    }
}
