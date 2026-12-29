use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum VisualizerAnchor {
    Bottom,
    Top,
    Left,
    Right,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct VisualizerSpec {
    pub screen_size: (i32, i32),
    pub anchor: VisualizerAnchor,
    pub values: Vec<f32>,
    pub gap: f32,
    pub max_height: f32,
    pub corner_radius: f32,
    pub color_base: [u8; 4],
    pub color_tip: [u8; 4],
    pub parallax_scale: f64,
    pub parallax_offset: (f64, f64),
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct VisualizerBar {
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
    pub radius: f32,
    pub color_base: [f32; 4],
    pub color_tip: [f32; 4],
    pub dir: [f32; 2],
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct VisualizerLayout {
    pub bars: Vec<VisualizerBar>,
}

fn rgba_u8_to_f32(c: [u8; 4]) -> [f32; 4] {
    [
        c[0] as f32 / 255.0,
        c[1] as f32 / 255.0,
        c[2] as f32 / 255.0,
        c[3] as f32 / 255.0,
    ]
}

/// Computes screen-space bar rectangles and gradient parameters for the audio visualizer.
pub fn build_visualizer(spec: &VisualizerSpec) -> VisualizerLayout {
    let n = spec.values.len();
    if n == 0 || spec.screen_size.0 <= 0 || spec.screen_size.1 <= 0 {
        return VisualizerLayout { bars: Vec::new() };
    }

    let out_w = spec.screen_size.0 as f32;
    let out_h = spec.screen_size.1 as f32;
    let scale = (spec.parallax_scale as f32).clamp(1.0, 2.0);
    let margin_x = out_w * (scale - 1.0);
    let margin_y = out_h * (scale - 1.0);
    let target_x = (-margin_x * 0.5 + spec.parallax_offset.0 as f32).clamp(-margin_x, 0.0);
    let target_y = (-margin_y * 0.5 + spec.parallax_offset.1 as f32).clamp(-margin_y, 0.0);

    let (span, start) = match spec.anchor {
        VisualizerAnchor::Bottom | VisualizerAnchor::Top => (out_w * scale, target_x),
        VisualizerAnchor::Left | VisualizerAnchor::Right => (out_h * scale, target_y),
    };

    let gaps_count = n.saturating_sub(1) as f32;
    let max_gap = if gaps_count > 0.0 {
        ((span - n as f32) / gaps_count).max(0.0)
    } else {
        0.0
    };
    let eff_gap = spec.gap.clamp(0.0, 64.0).min(max_gap);
    let bar_thickness = ((span - eff_gap * gaps_count) / n as f32).max(1.0);
    let max_h = spec.max_height.clamp(8.0, match spec.anchor {
        VisualizerAnchor::Bottom | VisualizerAnchor::Top => out_h,
        VisualizerAnchor::Left | VisualizerAnchor::Right => out_w,
    });

    let color_base = rgba_u8_to_f32(spec.color_base);
    let color_tip = rgba_u8_to_f32(spec.color_tip);
    let dir = match spec.anchor {
        VisualizerAnchor::Bottom => [0.0, -1.0],
        VisualizerAnchor::Top => [0.0, 1.0],
        VisualizerAnchor::Left => [1.0, 0.0],
        VisualizerAnchor::Right => [-1.0, 0.0],
    };

    let perp_shift_x = spec.parallax_offset.0 as f32;
    let perp_shift_y = spec.parallax_offset.1 as f32;

    let has_audio = spec.values.iter().any(|&v| v > 0.002);
    if !has_audio {
        return VisualizerLayout { bars: Vec::new() };
    }

    let mut bars = Vec::with_capacity(n);
    for (i, &val) in spec.values.iter().enumerate() {
        let amp = val.clamp(0.0, 1.0);
        let raw_len = (amp * max_h).max(2.0);

        let pos = start + i as f32 * (bar_thickness + eff_gap);
        let (x, y, w, h) = match spec.anchor {
            VisualizerAnchor::Bottom => {
                let len = (raw_len - perp_shift_y).max(0.0);
                if len < 1.0 || pos + bar_thickness < 0.0 || pos > out_w {
                    continue;
                }
                (pos, out_h - len, bar_thickness, len)
            }
            VisualizerAnchor::Top => {
                let len = (raw_len + perp_shift_y).max(0.0);
                if len < 1.0 || pos + bar_thickness < 0.0 || pos > out_w {
                    continue;
                }
                (pos, 0.0, bar_thickness, len)
            }
            VisualizerAnchor::Left => {
                let len = (raw_len + perp_shift_x).max(0.0);
                if len < 1.0 || pos + bar_thickness < 0.0 || pos > out_h {
                    continue;
                }
                (0.0, pos, len, bar_thickness)
            }
            VisualizerAnchor::Right => {
                let len = (raw_len - perp_shift_x).max(0.0);
                if len < 1.0 || pos + bar_thickness < 0.0 || pos > out_h {
                    continue;
                }
                (out_w - len, pos, len, bar_thickness)
            }
        };

        let radius = spec.corner_radius.max(0.0).min(w * 0.5).min(h * 0.5);
        bars.push(VisualizerBar {
            x,
            y,
            w,
            h,
            radius,
            color_base,
            color_tip,
            dir,
        });
    }

    VisualizerLayout { bars }
}
