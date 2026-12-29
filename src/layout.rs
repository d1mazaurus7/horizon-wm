use smithay::{
    backend::renderer::gles::element::PixelShaderElement,
    desktop::Window,
    utils::{Logical, Rectangle},
};

/// Default gap between windows in Infinite Canvas mode (in logical pixels).
pub const CANVAS_GAP: f64 = 24.0;

/// Fallback size used before a newly created window commits its geometry.
pub const DEFAULT_WINDOW_SIZE: (i32, i32) = (800, 600);

/// Active window management mode.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Mode {
    Tiling,
    Canvas,
}

/// Cardinal direction for spatial focus navigation in Infinite Canvas mode.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FocusDirection {
    Left,
    Right,
    Top,
    Bottom,
}

impl FocusDirection {
    /// Unit vector `(dx, dy)` in logical canvas coordinates.
    pub fn unit_vec(self) -> (f64, f64) {
        match self {
            Self::Left => (-1.0, 0.0),
            Self::Right => (1.0, 0.0),
            Self::Top => (0.0, -1.0),
            Self::Bottom => (0.0, 1.0),
        }
    }
}

/// Cache key for a window's GPU SDF border element.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BorderCacheKey {
    pub area: Rectangle<i32, Logical>,
    pub half_w_bits: u32,
    pub half_h_bits: u32,
    pub radius_bits: u32,
    pub border_width_bits: u32,
    pub color: [u8; 4],
    pub alpha_bits: u32,
}

/// Cache key for a window's GPU SDF drop shadow element.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ShadowCacheKey {
    pub area: Rectangle<i32, Logical>,
    pub half_w_bits: u32,
    pub half_h_bits: u32,
    pub radius_bits: u32,
    pub blur_bits: u32,
    pub color: [u8; 4],
    pub alpha_bits: u32,
}

/// Unified window state holding coordinates for both Tiling and Infinite Canvas modes.
#[derive(Debug)]
pub struct WindowState {
    pub id: u64,
    pub window: Window,
    pub canvas_pos: (f64, f64),
    pub canvas_size: (i32, i32),
    pub tile_index: usize,
    pub tile_width: i32,
    pub overview_orbit: Option<usize>,
    pub overview_angle: Option<f64>,
    pub tiling_rect: Rectangle<f64, Logical>,
    pub current_rect: Rectangle<f64, Logical>,
    pub anim_start_rect: Rectangle<f64, Logical>,
    pub is_fullscreen: bool,
    pub saved_canvas_pos: (f64, f64),
    pub saved_canvas_size: (i32, i32),
    pub user_placed: bool,
    pub anim_open: f64,
    pub is_closing: bool,
    pub anim_close: f64,
    pub close_sent: bool,
    pub border_cache: Option<(BorderCacheKey, PixelShaderElement)>,
    pub shadow_cache: Option<(ShadowCacheKey, PixelShaderElement)>,
}

impl WindowState {
    pub fn new(window: Window, canvas_pos: (f64, f64), tile_index: usize) -> Self {
        static NEXT_WINDOW_ID: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);
        let id = NEXT_WINDOW_ID.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let size = DEFAULT_WINDOW_SIZE;
        let initial_rect = Rectangle::new(
            canvas_pos.into(),
            (size.0 as f64, size.1 as f64).into(),
        );
        Self {
            id,
            window,
            canvas_pos,
            canvas_size: size,
            tile_index,
            tile_width: 0,
            overview_orbit: None,
            overview_angle: None,
            tiling_rect: initial_rect,
            current_rect: initial_rect,
            anim_start_rect: initial_rect,
            is_fullscreen: false,
            saved_canvas_pos: canvas_pos,
            saved_canvas_size: size,
            user_placed: false,
            anim_open: 0.0,
            is_closing: false,
            anim_close: 1.0,
            close_sent: false,
            border_cache: None,
            shadow_cache: None,
        }
    }
}

/// Default column width in Tiling mode (half of the available screen width so 2 windows fit side by side).
pub fn default_tiling_width(output_w: i32, gap: f64) -> i32 {
    ((output_w as f64 - 3.0 * gap) / 2.0)
        .floor()
        .max(100.0) as i32
}

/// Computes Niri-style horizontal strip rectangles for all manageable windows in `tile_index` order.
pub fn compute_tiling_rects(
    windows: &mut [WindowState],
    output_size: (i32, i32),
    top_inset: f64,
) {
    let gap = CANVAS_GAP;
    let default_w = default_tiling_width(output_size.0, gap) as f64;
    let tile_h = (output_size.1 as f64 - top_inset - gap)
        .round()
        .max(100.0);

    let mut order: Vec<(usize, usize)> = windows
        .iter()
        .enumerate()
        .filter(|(_, w)| {
            !w.is_closing
                && !w
                    .window
                    .x11_surface()
                    .is_some_and(|x| x.is_override_redirect())
        })
        .map(|(idx, w)| (w.tile_index, idx))
        .collect();
    order.sort_by_key(|&(tile_idx, idx)| (tile_idx, idx));

    let mut x = gap;
    for (_, idx) in order {
        let win = &mut windows[idx];
        let w = if win.tile_width > 0 {
            win.tile_width as f64
        } else {
            default_w
        };
        win.tiling_rect = Rectangle::new((x, top_inset).into(), (w, tile_h).into());
        x += w + gap;
    }
}

/// Cubic ease-out curve for smooth open/close animations.
pub fn ease_out_cubic(t: f64) -> f64 {
    let inv = 1.0 - t.clamp(0.0, 1.0);
    1.0 - inv * inv * inv
}

/// Converts screen coordinates to world coordinates in Infinite Canvas mode.
pub fn screen_to_world(screen: (f64, f64), camera_offset: (f64, f64), zoom: f64) -> (f64, f64) {
    ((screen.0 / zoom) + camera_offset.0, (screen.1 / zoom) + camera_offset.1)
}

/// Converts world coordinates to screen coordinates in Infinite Canvas mode.
pub fn world_to_screen(world: (f64, f64), camera_offset: (f64, f64), zoom: f64) -> (f64, f64) {
    ((world.0 - camera_offset.0) * zoom, (world.1 - camera_offset.1) * zoom)
}

/// Returns `true` if two axis-aligned rectangles overlap when padded by `gap`.
pub fn rects_overlap(
    a_pos: (f64, f64),
    a_size: (i32, i32),
    b_pos: (f64, f64),
    b_size: (i32, i32),
    gap: f64,
) -> bool {
    let ax1 = a_pos.0;
    let ay1 = a_pos.1;
    let ax2 = a_pos.0 + a_size.0.max(1) as f64;
    let ay2 = a_pos.1 + a_size.1.max(1) as f64;

    let bx1 = b_pos.0;
    let by1 = b_pos.1;
    let bx2 = b_pos.0 + b_size.0.max(1) as f64;
    let by2 = b_pos.1 + b_size.1.max(1) as f64;

    ax1 < bx2 + gap && ax2 + gap > bx1 && ay1 < by2 + gap && ay2 + gap > by1
}

/// Finds a non-overlapping position on the Infinite Canvas near `desired_pos`.
pub fn find_non_overlapping_pos(
    existing: &[WindowState],
    desired_pos: (f64, f64),
    size: (i32, i32),
) -> (f64, f64) {
    if !overlaps_any(existing, None, desired_pos, size) {
        return desired_pos;
    }

    let w = size.0.max(1) as f64;
    let h = size.1.max(1) as f64;

    // Collect candidate positions adjacent to existing windows (right, left, below, above).
    let mut candidates = Vec::with_capacity(existing.len() * 4);
    for win in existing {
        if win.is_closing
            || win
                .window
                .x11_surface()
                .is_some_and(|x| x.is_override_redirect())
        {
            continue;
        }
        let wx = win.canvas_pos.0;
        let wy = win.canvas_pos.1;
        let ww = win.canvas_size.0.max(1) as f64;
        let wh = win.canvas_size.1.max(1) as f64;

        candidates.push((wx + ww + CANVAS_GAP, wy));
        candidates.push((wx - w - CANVAS_GAP, wy));
        candidates.push((wx, wy + wh + CANVAS_GAP));
        candidates.push((wx, wy - h - CANVAS_GAP));
    }

    candidates.sort_by(|a, b| {
        let da = (a.0 - desired_pos.0).powi(2) + (a.1 - desired_pos.1).powi(2);
        let db = (b.0 - desired_pos.0).powi(2) + (b.1 - desired_pos.1).powi(2);
        da.partial_cmp(&db).unwrap_or(std::cmp::Ordering::Equal)
    });

    for candidate in candidates {
        if !overlaps_any(existing, None, candidate, size) {
            return candidate;
        }
    }

    // Fallback: place to the right of the rightmost window.
    let max_x = existing
        .iter()
        .filter(|win| {
            !win.is_closing
                && !win
                    .window
                    .x11_surface()
                    .is_some_and(|x| x.is_override_redirect())
        })
        .map(|w| w.canvas_pos.0 + w.canvas_size.0.max(1) as f64 + CANVAS_GAP)
        .fold(desired_pos.0, f64::max);
    (max_x, desired_pos.1)
}

/// Pushes overlapping windows apart so no two windows overlap on the canvas.
pub fn resolve_overlaps(windows: &mut [WindowState], anchor_idx: usize) {
    let len = windows.len();
    if len <= 1 || anchor_idx >= len {
        return;
    }

    // Run a bounded number of passes to settle any cascading overlaps.
    for _ in 0..(len * 2) {
        let mut moved_any = false;
        for i in 0..len {
            if windows[i]
                .window
                .x11_surface()
                .is_some_and(|x| x.is_override_redirect())
            {
                continue;
            }
            for j in 0..len {
                if i == j
                    || windows[j]
                        .window
                        .x11_surface()
                        .is_some_and(|x| x.is_override_redirect())
                {
                    continue;
                }
                if !rects_overlap(
                    windows[i].canvas_pos,
                    windows[i].canvas_size,
                    windows[j].canvas_pos,
                    windows[j].canvas_size,
                    CANVAS_GAP,
                ) {
                    continue;
                }

                // Keep `anchor_idx` stationary when possible; otherwise push `j`.
                let (stationary, mover) = if j == anchor_idx { (j, i) } else { (i, j) };
                let s_pos = windows[stationary].canvas_pos;
                let s_size = windows[stationary].canvas_size;
                let m_pos = windows[mover].canvas_pos;
                let m_size = windows[mover].canvas_size;

                let push_right = (s_pos.0 + s_size.0 as f64 + CANVAS_GAP) - m_pos.0;
                let push_left = (m_pos.0 + m_size.0 as f64 + CANVAS_GAP) - s_pos.0;
                let push_down = (s_pos.1 + s_size.1 as f64 + CANVAS_GAP) - m_pos.1;
                let push_up = (m_pos.1 + m_size.1 as f64 + CANVAS_GAP) - s_pos.1;

                // Pick the smallest positive displacement along X or Y.
                let min_push = [
                    (push_right, (push_right, 0.0)),
                    (push_left, (-push_left, 0.0)),
                    (push_down, (0.0, push_down)),
                    (push_up, (0.0, -push_up)),
                ]
                .into_iter()
                .filter(|(d, _)| *d > 0.0)
                .min_by(|a, b| a.0.partial_cmp(&b.0).unwrap_or(std::cmp::Ordering::Equal));

                if let Some((_, (dx, dy))) = min_push {
                    windows[mover].canvas_pos.0 += dx;
                    windows[mover].canvas_pos.1 += dy;
                    windows[mover].current_rect.loc = windows[mover].canvas_pos.into();
                    moved_any = true;
                }
            }
        }
        if !moved_any {
            break;
        }
    }
}

/// Checks if a rectangle `(pos, size)` overlaps any window in `windows` except `skip_idx`.
pub fn overlaps_any(
    windows: &[WindowState],
    skip_idx: Option<usize>,
    pos: (f64, f64),
    size: (i32, i32),
) -> bool {
    windows.iter().enumerate().any(|(idx, win)| {
        if Some(idx) == skip_idx
            || win.is_closing
            || win
                .window
                .x11_surface()
                .is_some_and(|x| x.is_override_redirect())
        {
            return false;
        }
        rects_overlap(pos, size, win.canvas_pos, win.canvas_size, CANVAS_GAP)
    })
}

/// Picks the best neighbor window index in `dir` from `current_center` among `(idx, center)` candidates.
pub fn pick_canvas_neighbor(
    candidates: &[(usize, (f64, f64))],
    current_idx: usize,
    current_center: (f64, f64),
    dir: FocusDirection,
) -> Option<usize> {
    let (dx, dy) = dir.unit_vec();
    let mut best: Option<(usize, f64)> = None;

    for &(idx, (wx, wy)) in candidates {
        if idx == current_idx {
            continue;
        }
        let vx = wx - current_center.0;
        let vy = wy - current_center.1;
        let along = vx * dx + vy * dy;
        if along <= 1.0 {
            continue;
        }
        let perp = (vx * dy - vy * dx).abs();
        // Penalize off-axis offset so aligned windows are preferred over closer diagonal ones.
        let score = along.hypot(2.0 * perp);
        if best.is_none_or(|(_, best_score)| score < best_score) {
            best = Some((idx, score));
        }
    }

    best.map(|(idx, _)| idx)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_tiling_width_splits_screen_in_two() {
        let w = default_tiling_width(1280, CANVAS_GAP);
        // Two windows + 3 gaps (left, middle, right) == 1280
        assert_eq!(w, 604);
        assert_eq!(w * 2 + (3.0 * CANVAS_GAP) as i32, 1280);
    }

    #[test]
    fn pick_canvas_neighbor_selects_cardinal_windows() {
        let candidates = [
            (0, (500.0, 500.0)),
            (1, (1400.0, 500.0)),  // right
            (2, (-400.0, 500.0)),  // left
            (3, (500.0, -200.0)),  // top
            (4, (500.0, 1050.0)),  // bottom
            (5, (650.0, 1150.0)),  // diagonal bottom-right, closer along X=150 than (1)
        ];
        let origin = (500.0, 500.0);
        assert_eq!(pick_canvas_neighbor(&candidates, 0, origin, FocusDirection::Right), Some(1));
        assert_eq!(pick_canvas_neighbor(&candidates, 0, origin, FocusDirection::Left), Some(2));
        assert_eq!(pick_canvas_neighbor(&candidates, 0, origin, FocusDirection::Top), Some(3));
        assert_eq!(pick_canvas_neighbor(&candidates, 0, origin, FocusDirection::Bottom), Some(4));
        assert_eq!(pick_canvas_neighbor(&candidates, 3, (500.0, -200.0), FocusDirection::Top), None);
    }
}
