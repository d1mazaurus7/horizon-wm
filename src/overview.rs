use std::{f64::consts::TAU, time::Instant};

use smithay::utils::{Logical, Rectangle};

use crate::layout::WindowState;

/// Default slow angular velocity (rad/s) for the solar-system rotation.
const DEFAULT_AUTO_SPIN_SPEED: f64 = 0.12;
/// Default tilt angle (radians) when 3D mode is enabled (~52 degrees).
const DEFAULT_TILT_3D: f64 = 0.90;
/// Maximum tilt angle (radians) to avoid degenerating into an invisible edge.
const MAX_TILT: f64 = 1.42;
/// Perspective focal distance in logical pixels.
pub const PERSPECTIVE_FOV: f64 = 1400.0;
/// Number of concentric orbits around the center window.
pub const NUM_ORBITS: usize = 3;
/// Zoom limits matching Infinite Canvas.
const MIN_OVERVIEW_ZOOM: f64 = 0.25;
const MAX_OVERVIEW_ZOOM: f64 = 3.0;

/// Dragging state for moving a window onto a different orbit in Overview.
#[derive(Debug, Clone, Copy)]
pub struct OverviewDrag {
    pub win_idx: usize,
    pub press_pos: (f64, f64),
    pub has_dragged: bool,
}

/// Computed screen-space pose of a single window in Overview mode.
#[derive(Debug, Clone)]
pub struct OverviewWindowPose {
    pub win_idx: usize,
    pub screen_rect: Rectangle<f64, Logical>,
    pub z_depth: f64,
    pub is_center: bool,
}

/// Computed screen-space geometry for an orbit ring.
#[derive(Debug, Clone, Copy)]
pub struct OrbitRing {
    pub radius: f64,
}

/// Adaptive sizing metrics for the center window, orbiting windows, and 3 orbit radii.
#[derive(Debug, Clone, Copy)]
struct AdaptiveMetrics {
    center_w: f64,
    center_h: f64,
    max_pw: f64,
    max_ph: f64,
    radii: [f64; NUM_ORBITS],
}

/// State for the solar-system Overview mode (2D & 3D).
#[derive(Debug)]
pub struct OverviewState {
    pub is_open: bool,
    pub is_3d: bool,
    /// Spring-animated open/close progress (`0.0` = closed, `1.0` = open).
    pub open_t: f64,
    pub open_vel: f64,
    /// Current orbit rotation angle in radians (updated continuously for slow spin + user drag).
    pub orbit_angle: f64,
    /// Current tilt angle in radians (`0.0` = flat 2D top-down, `> 0.0` = 3D tilted).
    pub tilt: f64,
    /// Target tilt angle in radians.
    pub target_tilt: f64,
    /// Remembered 3D tilt angle when toggling 3D on/off.
    pub saved_tilt_3d: f64,
    /// True while the user is dragging with the middle mouse button to rotate/tilt the 3D orbit.
    pub is_orbiting: bool,
    /// Active left-mouse drag of a window across orbits.
    pub dragging_window: Option<OverviewDrag>,
    /// Angular spin speed in radians/sec.
    pub auto_spin_speed: f64,
    /// Camera zoom in Overview (spring-animated, matching desktop zoom).
    pub zoom: f64,
    pub zoom_target: f64,
    pub zoom_velocity: f64,
    /// Camera pan offset (used when zooming in on a clicked window in Overview).
    pub pan_offset: (f64, f64),
    pub pan_target: (f64, f64),
    /// Window currently zoomed/focused inside Overview (via single click).
    pub focused_win: Option<usize>,
    /// Last left click `(time, win_idx, screen_pos)` for double-click detection.
    pub last_click: Option<(Instant, usize, (f64, f64))>,
}

impl Default for OverviewState {
    fn default() -> Self {
        Self {
            is_open: false,
            is_3d: false,
            open_t: 0.0,
            open_vel: 0.0,
            orbit_angle: 0.0,
            tilt: 0.0,
            target_tilt: 0.0,
            saved_tilt_3d: DEFAULT_TILT_3D,
            is_orbiting: false,
            dragging_window: None,
            auto_spin_speed: DEFAULT_AUTO_SPIN_SPEED,
            zoom: 1.0,
            zoom_target: 1.0,
            zoom_velocity: 0.0,
            pan_offset: (0.0, 0.0),
            pan_target: (0.0, 0.0),
            focused_win: None,
            last_click: None,
        }
    }
}

impl OverviewState {
    pub fn open(&mut self, enable_3d: Option<bool>) {
        self.is_open = true;
        if let Some(d3) = enable_3d {
            self.set_3d(d3);
        }
    }

    pub fn close(&mut self) {
        self.is_open = false;
        self.is_orbiting = false;
        self.dragging_window = None;
        self.focused_win = None;
        self.pan_target = (0.0, 0.0);
        self.zoom_target = 1.0;
    }

    pub fn reset_view(&mut self) {
        self.focused_win = None;
        self.pan_target = (0.0, 0.0);
        self.zoom_target = 1.0;
    }

    pub fn toggle(&mut self) {
        if self.is_open {
            self.close();
        } else {
            self.open(None);
        }
    }

    pub fn set_3d(&mut self, enable: bool) {
        self.is_3d = enable;
        if enable {
            if self.saved_tilt_3d < 0.2 {
                self.saved_tilt_3d = DEFAULT_TILT_3D;
            }
            self.target_tilt = self.saved_tilt_3d;
        } else {
            if self.tilt > 0.1 {
                self.saved_tilt_3d = self.tilt;
            }
            self.target_tilt = 0.0;
        }
    }

    pub fn toggle_3d(&mut self) {
        if !self.is_open {
            self.open(Some(true));
        } else {
            self.set_3d(!self.is_3d);
        }
    }

    pub fn adjust_zoom(&mut self, factor: f64) {
        self.zoom_target = (self.zoom_target * factor).clamp(MIN_OVERVIEW_ZOOM, MAX_OVERVIEW_ZOOM);
    }

    /// Returns the current screen-space center of the solar system (accounting for pan & zoom).
    pub fn system_center(&self, output_size: (i32, i32)) -> (f64, f64) {
        let cx = output_size.0.max(1) as f64 * 0.5;
        let cy = output_size.1.max(1) as f64 * 0.5;
        (cx + self.pan_offset.0 * self.zoom, cy + self.pan_offset.1 * self.zoom)
    }

    /// Focuses and zooms Overview smoothly onto window `win_idx` (keeping Overview open).
    pub fn zoom_to_window(
        &mut self,
        win_idx: usize,
        windows: &[WindowState],
        active_idx: Option<usize>,
        output_size: (i32, i32),
    ) {
        if win_idx >= windows.len() {
            return;
        }
        let mut manageable: Vec<usize> = windows
            .iter()
            .enumerate()
            .filter(|(_, w)| {
                !w.is_closing
                    && !w
                        .window
                        .x11_surface()
                        .is_some_and(|x| x.is_override_redirect())
            })
            .map(|(i, _)| i)
            .collect();
        if manageable.is_empty() {
            return;
        }
        let center_idx = find_center_window_idx(windows, &manageable, active_idx, output_size);
        manageable.retain(|&i| i != center_idx);

        self.focused_win = Some(win_idx);

        if win_idx == center_idx {
            self.pan_target = (0.0, 0.0);
            self.zoom_target = 1.65;
            return;
        }

        let metrics = self.compute_adaptive_metrics_at_unit_zoom(
            windows,
            &manageable,
            &windows[center_idx],
            output_size,
        );
        let slot = manageable.iter().position(|&i| i == win_idx).unwrap_or(0);
        let win = &windows[win_idx];
        let orbit_idx = win
            .overview_orbit
            .unwrap_or(slot % NUM_ORBITS)
            .min(NUM_ORBITS - 1);
        let orbit_r = metrics.radii[orbit_idx];
        let spin_mult = orbit_spin_mult(orbit_idx);
        let base_angle = win
            .overview_angle
            .unwrap_or_else(|| TAU * (slot as f64) / (manageable.len().max(1) as f64));
        let theta = base_angle + self.orbit_angle * spin_mult;

        let x0 = orbit_r * theta.cos();
        let z0 = orbit_r * theta.sin();
        let y_cam = z0 * self.tilt.cos();
        let z_cam = z0 * self.tilt.sin();
        let persp = (PERSPECTIVE_FOV / (PERSPECTIVE_FOV - z_cam)).clamp(0.50, 1.75);

        self.pan_target = (-x0 * persp, -y_cam * persp);
        self.zoom_target = 1.9;
    }

    /// Updates spring open/close, rotation, tilt, pan, and spring zoom each frame.
    pub fn tick(&mut self, dt: f64, anim_enabled: bool, anim_speed: f64) {
        let target_open = if self.is_open { 1.0 } else { 0.0 };
        if !anim_enabled {
            self.open_t = target_open;
            self.open_vel = 0.0;
            self.tilt = self.target_tilt;
            self.zoom = self.zoom_target;
            self.zoom_velocity = 0.0;
            self.pan_offset = self.pan_target;
        } else {
            // Spring physics for smooth, springy open AND close ("разборка окон").
            if (self.open_t - target_open).abs() > 1e-4 || self.open_vel.abs() > 1e-3 {
                let omega = 13.5 * anim_speed;
                let zeta = 0.78;
                let k = omega * omega;
                let c = 2.0 * zeta * omega;
                let sub_steps = ((dt / 0.002).ceil() as usize).clamp(1, 32);
                let sub_dt = dt / sub_steps as f64;
                for _ in 0..sub_steps {
                    let accel = -k * (self.open_t - target_open) - c * self.open_vel;
                    self.open_vel += accel * sub_dt;
                    self.open_t += self.open_vel * sub_dt;
                }
                if (self.open_t - target_open).abs() < 1e-3 && self.open_vel.abs() < 1e-3 {
                    self.open_t = target_open;
                    self.open_vel = 0.0;
                }
            } else {
                self.open_t = target_open;
                self.open_vel = 0.0;
            }

            let tilt_diff = self.target_tilt - self.tilt;
            let tilt_factor = (1.0 - (-14.0 * anim_speed * dt).exp()).clamp(0.0, 1.0);
            if tilt_diff.abs() < 1e-4 {
                self.tilt = self.target_tilt;
            } else {
                self.tilt += tilt_diff * tilt_factor;
            }

            let pan_factor = (1.0 - (-12.0 * anim_speed * dt).exp()).clamp(0.0, 1.0);
            self.pan_offset.0 += (self.pan_target.0 - self.pan_offset.0) * pan_factor;
            self.pan_offset.1 += (self.pan_target.1 - self.pan_offset.1) * pan_factor;

            // Spring-animated zoom in log-space matching desktop zoom.
            if (self.zoom - self.zoom_target).abs() > 1e-5 || self.zoom_velocity.abs() > 1e-4 {
                let mut x = self.zoom.ln();
                let target_x = self.zoom_target.ln();
                let omega = 16.5 * anim_speed;
                let zeta = 0.76;
                let k = omega * omega;
                let c = 2.0 * zeta * omega;

                let sub_steps = ((dt / 0.002).ceil() as usize).clamp(1, 32);
                let sub_dt = dt / sub_steps as f64;
                for _ in 0..sub_steps {
                    let accel = -k * (x - target_x) - c * self.zoom_velocity;
                    self.zoom_velocity += accel * sub_dt;
                    x += self.zoom_velocity * sub_dt;
                }

                let new_zoom = x.exp().clamp(MIN_OVERVIEW_ZOOM, MAX_OVERVIEW_ZOOM);
                if (new_zoom - self.zoom_target).abs() < 1e-4 && self.zoom_velocity.abs() < 1e-3 {
                    self.zoom = self.zoom_target;
                    self.zoom_velocity = 0.0;
                } else {
                    self.zoom = new_zoom;
                }
            } else if (self.zoom - self.zoom_target).abs() > 1e-6 {
                self.zoom = self.zoom_target;
                self.zoom_velocity = 0.0;
            }
        }

        // Smooth, slow solar-system rotation when open, not dragged, and not zoomed onto a window.
        if self.is_open
            && !self.is_orbiting
            && self.dragging_window.is_none()
            && self.focused_win.is_none()
        {
            self.orbit_angle += self.auto_spin_speed * dt;
        }
    }

    /// Adjusts 3D orbit yaw and tilt from middle-mouse drag deltas in screen pixels.
    pub fn drag_orbit(&mut self, dx: f64, dy: f64) {
        if !self.is_3d {
            self.is_3d = true;
        }
        let cdx = dx.clamp(-60.0, 60.0);
        let cdy = dy.clamp(-60.0, 60.0);
        self.orbit_angle += cdx * 0.0055;
        self.target_tilt = (self.target_tilt + cdy * 0.0050).clamp(0.0, MAX_TILT);
        if self.target_tilt > 0.1 {
            self.saved_tilt_3d = self.target_tilt;
        }
    }

    /// Returns `true` if Overview should be rendered (either open or still animating out).
    pub fn is_active(&self) -> bool {
        self.is_open || self.open_t > 1e-3 || self.open_vel.abs() > 1e-3
    }

    /// Assigns an independent orbit ring and non-overlapping angle to any newly spawned window.
    pub fn ensure_orbit_assignments(
        &self,
        windows: &mut [WindowState],
        active_idx: Option<usize>,
        output_size: (i32, i32),
    ) {
        let manageable: Vec<usize> = windows
            .iter()
            .enumerate()
            .filter(|(_, w)| {
                !w.is_closing
                    && !w
                        .window
                        .x11_surface()
                        .is_some_and(|x| x.is_override_redirect())
            })
            .map(|(i, _)| i)
            .collect();

        if manageable.len() <= 1 {
            return;
        }

        let center_idx = find_center_window_idx(windows, &manageable, active_idx, output_size);

        for &idx in &manageable {
            if idx == center_idx {
                continue;
            }
            if windows[idx].overview_orbit.is_some() && windows[idx].overview_angle.is_some() {
                continue;
            }

            let mut counts = [0usize; NUM_ORBITS];
            for &other in &manageable {
                if other != center_idx && other != idx {
                    if let Some(orb) = windows[other].overview_orbit {
                        if orb < NUM_ORBITS {
                            counts[orb] += 1;
                        }
                    }
                }
            }
            let target_orbit = counts
                .iter()
                .enumerate()
                .min_by_key(|&(_, &c)| c)
                .map(|(o, _)| o)
                .unwrap_or(0);

            let mut existing_angles: Vec<f64> = manageable
                .iter()
                .filter(|&&other| {
                    other != center_idx
                        && other != idx
                        && windows[other].overview_orbit == Some(target_orbit)
                })
                .filter_map(|&other| windows[other].overview_angle)
                .map(|a| a.rem_euclid(TAU))
                .collect();

            let angle = if existing_angles.is_empty() {
                (-std::f64::consts::FRAC_PI_2 + (target_orbit as f64) * (TAU / 6.0))
                    .rem_euclid(TAU)
            } else {
                existing_angles
                    .sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
                let mut best_gap = -1.0;
                let mut best_mid = 0.0;
                for i in 0..existing_angles.len() {
                    let a = existing_angles[i];
                    let b = if i + 1 < existing_angles.len() {
                        existing_angles[i + 1]
                    } else {
                        existing_angles[0] + TAU
                    };
                    let gap = b - a;
                    if gap > best_gap {
                        best_gap = gap;
                        best_mid = (a + gap * 0.5).rem_euclid(TAU);
                    }
                }
                best_mid
            };

            windows[idx].overview_orbit = Some(target_orbit);
            windows[idx].overview_angle = Some(angle);
        }
    }

    fn compute_adaptive_metrics_at_unit_zoom(
        &self,
        windows: &[WindowState],
        manageable_orbiting: &[usize],
        center_win: &WindowState,
        output_size: (i32, i32),
    ) -> AdaptiveMetrics {
        let out_w = output_size.0.max(1) as f64;
        let out_h = output_size.1.max(1) as f64;
        let min_dim = out_w.min(out_h);

        let (orig_cw, orig_ch) = window_base_size(center_win, output_size);
        let (mut cw, mut ch) = fit_aspect(orig_cw, orig_ch, out_w * 0.26, out_h * 0.26);

        let k = manageable_orbiting.len().max(1);
        let count_scale = (6.0 / (k as f64)).sqrt().clamp(0.58, 1.0);
        let mut max_pw = (out_w * 0.145 * count_scale).max(88.0);
        let mut max_ph = (out_h * 0.145 * count_scale).max(64.0);

        let mut orbit_counts = [0usize; NUM_ORBITS];
        let mut max_actual_pw = 0.0f64;
        let mut max_actual_ph = 0.0f64;
        for (slot, &idx) in manageable_orbiting.iter().enumerate() {
            let orb = windows[idx]
                .overview_orbit
                .unwrap_or(slot % NUM_ORBITS)
                .min(NUM_ORBITS - 1);
            orbit_counts[orb] += 1;
            let (ow, oh) = window_base_size(&windows[idx], output_size);
            let (pw, ph) = fit_aspect(ow, oh, max_pw, max_ph);
            max_actual_pw = max_actual_pw.max(pw);
            max_actual_ph = max_actual_ph.max(ph);
        }
        if max_actual_pw < 1.0 {
            max_actual_pw = max_pw;
            max_actual_ph = max_ph;
        }

        let gap = 22.0;
        let center_half_diag = (cw * 0.5).hypot(ch * 0.5);
        let planet_half_diag = (max_actual_pw * 0.5).hypot(max_actual_ph * 0.5);

        let min_r0_for_center = center_half_diag + planet_half_diag + gap;
        let step = (planet_half_diag * 1.75 + gap).max(min_dim * 0.11);

        let mut radii = [
            min_r0_for_center,
            min_r0_for_center + step,
            min_r0_for_center + step * 2.0,
        ];

        for o in 0..NUM_ORBITS {
            let m = orbit_counts[o];
            if m >= 2 {
                let min_chord_r =
                    (planet_half_diag + gap * 0.5) / (std::f64::consts::PI / m as f64).sin();
                if radii[o] < min_chord_r {
                    let diff = min_chord_r - radii[o];
                    for r in &mut radii[o..] {
                        *r += diff;
                    }
                }
            }
        }

        let available_r = min_dim * 0.47;
        let total_extent = radii[NUM_ORBITS - 1] + max_actual_ph * 0.55;
        let fit_scale = if total_extent > available_r && total_extent > 1.0 {
            (available_r / total_extent).clamp(0.45, 1.0)
        } else {
            1.0
        };

        cw *= fit_scale;
        ch *= fit_scale;
        max_pw *= fit_scale;
        max_ph *= fit_scale;
        for r in &mut radii {
            *r *= fit_scale;
        }

        AdaptiveMetrics {
            center_w: cw,
            center_h: ch,
            max_pw,
            max_ph,
            radii,
        }
    }

    fn compute_adaptive_metrics(
        &self,
        windows: &[WindowState],
        manageable_orbiting: &[usize],
        center_win: &WindowState,
        output_size: (i32, i32),
    ) -> AdaptiveMetrics {
        let mut m = self.compute_adaptive_metrics_at_unit_zoom(
            windows,
            manageable_orbiting,
            center_win,
            output_size,
        );
        m.center_w *= self.zoom;
        m.center_h *= self.zoom;
        m.max_pw *= self.zoom;
        m.max_ph *= self.zoom;
        for r in &mut m.radii {
            *r *= self.zoom;
        }
        m
    }

    /// Converts a screen pointer position back into `(x0, z0)` on the 3D orbit plane.
    pub fn screen_to_orbit_plane(
        &self,
        screen_pos: (f64, f64),
        output_size: (i32, i32),
    ) -> Option<(f64, f64)> {
        let (cx, cy) = self.system_center(output_size);
        let px = screen_pos.0 - cx;
        let py = screen_pos.1 - cy;
        let fov = PERSPECTIVE_FOV * self.zoom;
        let cos_t = self.tilt.cos().max(0.08);
        let sin_t = self.tilt.sin();
        let denom = cos_t * fov + py * sin_t;
        if denom <= 1.0 {
            return None;
        }
        let x0 = (px * cos_t * fov) / denom;
        let z0 = (py * fov) / denom;
        Some((x0, z0))
    }

    /// Snaps a dragged window to the nearest orbit ring and updates its angle.
    pub fn drag_window_to_screen_pos(
        &self,
        windows: &mut [WindowState],
        win_idx: usize,
        screen_pos: (f64, f64),
        active_idx: Option<usize>,
        output_size: (i32, i32),
    ) {
        if win_idx >= windows.len() {
            return;
        }
        let Some((x0, z0)) = self.screen_to_orbit_plane(screen_pos, output_size) else {
            return;
        };
        let mut manageable: Vec<usize> = windows
            .iter()
            .enumerate()
            .filter(|(_, w)| {
                !w.is_closing
                    && !w
                        .window
                        .x11_surface()
                        .is_some_and(|x| x.is_override_redirect())
            })
            .map(|(i, _)| i)
            .collect();
        let center_idx = find_center_window_idx(windows, &manageable, active_idx, output_size);
        manageable.retain(|&i| i != center_idx);
        let metrics = self.compute_adaptive_metrics(
            windows,
            &manageable,
            &windows[center_idx],
            output_size,
        );

        let dist = x0.hypot(z0);
        let nearest_orbit = metrics
            .radii
            .iter()
            .enumerate()
            .min_by(|(_, a), (_, b)| {
                ((*a - dist).abs())
                    .partial_cmp(&((*b - dist).abs()))
                    .unwrap_or(std::cmp::Ordering::Equal)
            })
            .map(|(i, _)| i)
            .unwrap_or(0);

        let spin_mult = orbit_spin_mult(nearest_orbit);
        let theta = z0.atan2(x0);
        windows[win_idx].overview_orbit = Some(nearest_orbit);
        windows[win_idx].overview_angle =
            Some((theta - self.orbit_angle * spin_mult).rem_euclid(TAU));
    }

    /// Computes orbit rings and depth-sorted window poses (front-to-back) for the current frame.
    pub fn compute_layout(
        &self,
        windows: &[WindowState],
        active_idx: Option<usize>,
        output_size: (i32, i32),
        camera_offset: (f64, f64),
        desktop_zoom: f64,
    ) -> (Vec<OrbitRing>, Vec<OverviewWindowPose>) {
        let out_w = output_size.0.max(1) as f64;
        let out_h = output_size.1.max(1) as f64;
        let (cx, cy) = self.system_center(output_size);
        let min_dim = out_w.min(out_h);

        let mut manageable: Vec<usize> = windows
            .iter()
            .enumerate()
            .filter(|(_, w)| {
                !w.is_closing
                    && !w
                        .window
                        .x11_surface()
                        .is_some_and(|x| x.is_override_redirect())
            })
            .map(|(i, _)| i)
            .collect();

        if manageable.is_empty() {
            let r0 = min_dim * 0.25 * self.zoom;
            let step = min_dim * 0.13 * self.zoom;
            let rings = vec![
                OrbitRing { radius: r0 },
                OrbitRing { radius: r0 + step },
                OrbitRing {
                    radius: r0 + step * 2.0,
                },
            ];
            return (rings, Vec::new());
        }

        let center_idx = find_center_window_idx(windows, &manageable, active_idx, output_size);
        manageable.retain(|&i| i != center_idx);

        let metrics = self.compute_adaptive_metrics(
            windows,
            &manageable,
            &windows[center_idx],
            output_size,
        );

        let t = self.open_t;
        let cos_tilt = self.tilt.cos();
        let sin_tilt = self.tilt.sin();
        let fov = PERSPECTIVE_FOV * self.zoom;

        let mut poses = Vec::with_capacity(manageable.len() + 1);

        // Center window pose
        {
            let win = &windows[center_idx];
            let target_rect = Rectangle::new(
                (cx - metrics.center_w * 0.5, cy - metrics.center_h * 0.5).into(),
                (metrics.center_w, metrics.center_h).into(),
            );
            let normal_rect = normal_screen_rect(win, output_size, camera_offset, desktop_zoom);
            poses.push(OverviewWindowPose {
                win_idx: center_idx,
                screen_rect: lerp_rect(normal_rect, target_rect, t),
                z_depth: 0.0,
                is_center: true,
            });
        }

        let rings: Vec<OrbitRing> = metrics
            .radii
            .iter()
            .map(|&r| OrbitRing { radius: r })
            .collect();

        if manageable.is_empty() {
            return (rings, poses);
        }

        for (slot, &win_idx) in manageable.iter().enumerate() {
            let win = &windows[win_idx];
            let orbit_idx = win
                .overview_orbit
                .unwrap_or(slot % NUM_ORBITS)
                .min(NUM_ORBITS - 1);
            let orbit_r = metrics.radii[orbit_idx];
            let spin_mult = orbit_spin_mult(orbit_idx);
            let base_angle = win
                .overview_angle
                .unwrap_or_else(|| TAU * (slot as f64) / (manageable.len().max(1) as f64));
            let theta = base_angle + self.orbit_angle * spin_mult;

            let x0 = orbit_r * theta.cos();
            let z0 = orbit_r * theta.sin();

            let x_cam = x0;
            let y_cam = z0 * cos_tilt;
            let z_cam = z0 * sin_tilt;

            let persp = (fov / (fov - z_cam)).clamp(0.50, 1.75);

            let (orig_w, orig_h) = window_base_size(win, output_size);
            let (base_w, base_h) = fit_aspect(orig_w, orig_h, metrics.max_pw, metrics.max_ph);
            let pw = base_w * persp;
            let ph = base_h * persp;

            let px = cx + x_cam * persp - pw * 0.5;
            let py = cy + y_cam * persp - ph * 0.5;
            let target_rect = Rectangle::new((px, py).into(), (pw, ph).into());
            let normal_rect = normal_screen_rect(win, output_size, camera_offset, desktop_zoom);

            poses.push(OverviewWindowPose {
                win_idx,
                screen_rect: lerp_rect(normal_rect, target_rect, t),
                z_depth: z_cam * t.max(0.0),
                is_center: false,
            });
        }

        // Front-to-back sort: largest `z_depth` (closest to camera) first.
        poses.sort_by(|a, b| {
            b.z_depth
                .partial_cmp(&a.z_depth)
                .unwrap_or(std::cmp::Ordering::Equal)
                .then_with(|| b.is_center.cmp(&a.is_center))
                .then_with(|| b.win_idx.cmp(&a.win_idx))
        });

        (rings, poses)
    }
}

fn orbit_spin_mult(orbit_idx: usize) -> f64 {
    match orbit_idx {
        0 => 1.0,
        1 => 0.70,
        _ => 0.48,
    }
}

fn find_center_window_idx(
    windows: &[WindowState],
    manageable: &[usize],
    _active_idx: Option<usize>,
    output_size: (i32, i32),
) -> usize {
    *manageable
        .iter()
        .max_by(|&&idx_a, &&idx_b| {
            let area_a = window_area(&windows[idx_a], output_size);
            let area_b = window_area(&windows[idx_b], output_size);
            area_a
                .partial_cmp(&area_b)
                .unwrap_or(std::cmp::Ordering::Equal)
                .then_with(|| windows[idx_b].tile_index.cmp(&windows[idx_a].tile_index))
        })
        .unwrap_or(&0)
}

fn window_base_size(win: &WindowState, output_size: (i32, i32)) -> (f64, f64) {
    if win.is_fullscreen {
        (
            output_size.0.max(1) as f64,
            output_size.1.max(1) as f64,
        )
    } else {
        (
            win.current_rect.size.w.max(1.0),
            win.current_rect.size.h.max(1.0),
        )
    }
}

fn window_area(win: &WindowState, output_size: (i32, i32)) -> f64 {
    let (w, h) = window_base_size(win, output_size);
    w * h
}

fn fit_aspect(orig_w: f64, orig_h: f64, max_w: f64, max_h: f64) -> (f64, f64) {
    let scale = (max_w / orig_w.max(1.0))
        .min(max_h / orig_h.max(1.0))
        .min(1.0);
    ((orig_w * scale).max(40.0), (orig_h * scale).max(30.0))
}

fn normal_screen_rect(
    win: &WindowState,
    output_size: (i32, i32),
    camera_offset: (f64, f64),
    zoom: f64,
) -> Rectangle<f64, Logical> {
    if win.is_fullscreen {
        Rectangle::new(
            (0.0, 0.0).into(),
            (output_size.0.max(1) as f64, output_size.1.max(1) as f64).into(),
        )
    } else {
        Rectangle::new(
            (
                (win.current_rect.loc.x - camera_offset.0) * zoom,
                (win.current_rect.loc.y - camera_offset.1) * zoom,
            )
                .into(),
            (
                (win.current_rect.size.w * zoom).max(1.0),
                (win.current_rect.size.h * zoom).max(1.0),
            )
                .into(),
        )
    }
}

fn lerp_rect(
    a: Rectangle<f64, Logical>,
    b: Rectangle<f64, Logical>,
    t: f64,
) -> Rectangle<f64, Logical> {
    Rectangle::new(
        (
            a.loc.x + (b.loc.x - a.loc.x) * t,
            a.loc.y + (b.loc.y - a.loc.y) * t,
        )
            .into(),
        (
            (a.size.w + (b.size.w - a.size.w) * t).max(1.0),
            (a.size.h + (b.size.h - a.size.h) * t).max(1.0),
        )
            .into(),
    )
}
