use std::{
    fs,
    io::Read,
    path::PathBuf,
    process::{Child, Command, Stdio},
    sync::{
        atomic::{AtomicBool, AtomicU64, Ordering},
        Arc, Mutex,
    },
    thread::{self, JoinHandle},
};

use horizon_ui::M3Theme;
use serde::Deserialize;
use smithay::{
    backend::{allocator::Fourcc, renderer::element::memory::MemoryRenderBuffer},
    utils::Transform,
};
use tracing::{debug, warn};

use crate::config::{ShadowConfig, VisualizerAnchor, VisualizerConfig, VisualizerStyle};

pub struct WaveBuffers {
    pub wave: (MemoryRenderBuffer, (f64, f64)),
    pub shadow: Option<(MemoryRenderBuffer, (f64, f64))>,
}

#[derive(Debug, Clone, Deserialize)]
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

struct AudioProcess {
    child: Child,
    stop: Arc<AtomicBool>,
    reader: Option<JoinHandle<()>>,
    conf_path: PathBuf,
}

impl Drop for AudioProcess {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        let _ = self.child.kill();
        let _ = self.child.wait();
        if let Some(handle) = self.reader.take() {
            let _ = handle.join();
        }
        let _ = fs::remove_file(&self.conf_path);
    }
}

/// Manages a background `cava` process streaming raw 16-bit spectrum bars.
pub struct VisualizerAudio {
    active_cfg: Option<(usize, u32)>,
    process: Option<AudioProcess>,
    shared_bars: Arc<Mutex<Vec<f32>>>,
    frame_seq: Arc<AtomicU64>,
    generation: u64,
    spawn_failed: bool,
}

impl VisualizerAudio {
    pub fn new() -> Self {
        Self {
            active_cfg: None,
            process: None,
            shared_bars: Arc::new(Mutex::new(Vec::new())),
            frame_seq: Arc::new(AtomicU64::new(0)),
            generation: 0,
            spawn_failed: false,
        }
    }

    pub fn sync(&mut self, enabled: bool, bars: usize, hz: u32) {
        let bars = bars.clamp(1, 256);
        let hz = hz.clamp(30, 240);

        if !enabled {
            self.stop();
            self.spawn_failed = false;
            return;
        }

        if self.active_cfg == Some((bars, hz)) {
            if let Some(ref mut proc) = self.process {
                if let Ok(Some(_)) = proc.child.try_wait() {
                    self.stop();
                } else {
                    return;
                }
            } else if self.spawn_failed {
                return;
            }
        }

        self.stop();
        self.start(bars, hz);
    }

    fn stop(&mut self) {
        self.process = None;
        self.active_cfg = None;
        if let Ok(mut guard) = self.shared_bars.lock() {
            guard.fill(0.0);
        }
        self.frame_seq.fetch_add(1, Ordering::Relaxed);
    }

    fn start(&mut self, bars: usize, hz: u32) {
        self.generation += 1;
        let conf_path = std::env::temp_dir().join(format!(
            "horizon-cava-{}-{}.conf",
            std::process::id(),
            self.generation
        ));
        let conf_text = format!(
            "[general]\nframerate = {hz}\nbars = {bars}\nautosens = 1\nsensitivity = 100\n\n[input]\nmethod = pipewire\nsource = auto\n\n[output]\nmethod = raw\nraw_target = /dev/stdout\ndata_format = binary\nbit_format = 16bit\nchannels = mono\nmono_option = average\n\n[smoothing]\nmonstercat = 1\nwaves = 0\nnoise_reduction = 55\n"
        );
        if let Err(err) = fs::write(&conf_path, conf_text) {
            warn!(error = %err, "Failed to write temporary cava config");
            self.spawn_failed = true;
            return;
        }

        let mut child = match Command::new("cava")
            .arg("-p")
            .arg(&conf_path)
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
        {
            Ok(c) => c,
            Err(err) => {
                warn!(error = %err, "Failed to spawn cava for audio visualizer");
                let _ = fs::remove_file(&conf_path);
                self.spawn_failed = true;
                return;
            }
        };

        let Some(mut stdout) = child.stdout.take() else {
            let _ = child.kill();
            let _ = child.wait();
            let _ = fs::remove_file(&conf_path);
            self.spawn_failed = true;
            return;
        };

        if let Ok(mut guard) = self.shared_bars.lock() {
            guard.resize(bars, 0.0);
            guard.fill(0.0);
        }

        let stop = Arc::new(AtomicBool::new(false));
        let stop_thread = Arc::clone(&stop);
        let shared = Arc::clone(&self.shared_bars);
        let seq = Arc::clone(&self.frame_seq);

        let reader = thread::spawn(move || {
            let mut buf = vec![0u8; bars * 2];
            let mut decoded = vec![0.0f32; bars];
            const INV_U16_MAX: f32 = 1.0 / 65535.0;
            while !stop_thread.load(Ordering::Relaxed) {
                if stdout.read_exact(&mut buf).is_err() {
                    break;
                }
                for (i, chunk) in buf.chunks_exact(2).enumerate() {
                    let sample = u16::from_le_bytes([chunk[0], chunk[1]]);
                    decoded[i] = sample as f32 * INV_U16_MAX;
                }
                if let Ok(mut guard) = shared.lock() {
                    if guard.len() != decoded.len() {
                        guard.resize(decoded.len(), 0.0);
                    }
                    guard.copy_from_slice(&decoded);
                }
                seq.fetch_add(1, Ordering::Relaxed);
            }
        });

        debug!(bars, hz, "Started cava audio visualizer backend");
        self.spawn_failed = false;
        self.active_cfg = Some((bars, hz));
        self.process = Some(AudioProcess {
            child,
            stop,
            reader: Some(reader),
            conf_path,
        });
    }

    #[inline]
    pub fn sequence(&self) -> u64 {
        self.frame_seq.load(Ordering::Relaxed)
    }

    pub fn snapshot(&self, out: &mut Vec<f32>) {
        if let Ok(guard) = self.shared_bars.lock() {
            out.resize(guard.len(), 0.0);
            out.copy_from_slice(&guard);
        }
    }
}

/// Coordinates audio spectrum state, parallax offset, and zero-alloc layout/wave caching.
pub struct VisualizerManager {
    audio: VisualizerAudio,
    raw_values: Vec<f32>,
    pub values: Vec<f32>,
    pub parallax: (f64, f64),
    last_seq: u64,
    prev_parallax: (f64, f64),
    pub cached_bars: Vec<VisualizerBar>,
    scratch_heights: Vec<f32>,
    scratch_rgba: Vec<u8>,
    scratch_shadow_rgba: Vec<u8>,
    cached_wave: Option<WaveBuffers>,
    wave_dirty: bool,
    last_wave_key: Option<(i32, i32, VisualizerAnchor, bool, [u8; 4], [u8; 4])>,
}

impl VisualizerManager {
    pub fn new() -> Self {
        Self {
            audio: VisualizerAudio::new(),
            raw_values: Vec::new(),
            values: Vec::new(),
            parallax: (0.0, 0.0),
            last_seq: 0,
            prev_parallax: (0.0, 0.0),
            cached_bars: Vec::new(),
            scratch_heights: Vec::new(),
            scratch_rgba: Vec::new(),
            scratch_shadow_rgba: Vec::new(),
            cached_wave: None,
            wave_dirty: true,
            last_wave_key: None,
        }
    }

    pub fn update(
        &mut self,
        cfg: &VisualizerConfig,
        dx: f64,
        dy: f64,
        output_size: (i32, i32),
    ) {
        self.audio.sync(cfg.enabled, cfg.bars, cfg.hz);

        if cfg.enabled {
            let seq = self.audio.sequence();
            let has_new_audio = seq != self.last_seq;
            if has_new_audio {
                self.last_seq = seq;
                self.audio.snapshot(&mut self.raw_values);
            }

            if has_new_audio || self.values.iter().any(|&v| v > 0.001) {
                if self.values.len() != self.raw_values.len() {
                    self.values.resize(self.raw_values.len(), 0.0);
                }
                let sens = cfg.sensitivity.clamp(0.1, 10.0);
                let mut changed = false;
                for (dst, &raw) in self.values.iter_mut().zip(self.raw_values.iter()) {
                    let boosted = (raw * sens).clamp(0.0, 1.0).powf(0.85);
                    let blend = if boosted > *dst { 0.72 } else { 0.28 };
                    let next = *dst + (boosted - *dst) * blend;
                    let clamped = if next < 0.001 { 0.0 } else { next };
                    if (clamped - *dst).abs() > 1e-4 {
                        changed = true;
                    }
                    *dst = clamped;
                }
                if changed {
                    self.wave_dirty = true;
                }
            }
        } else if !self.values.is_empty() {
            self.raw_values.clear();
            self.values.clear();
            self.cached_wave = None;
            self.wave_dirty = true;
        }

        let scale = cfg.parallax.scale.clamp(1.0, 2.0);
        if !cfg.enabled || !cfg.parallax.enabled || scale <= 1.0 {
            self.parallax = (0.0, 0.0);
        } else {
            let out_w = output_size.0.max(1) as f64;
            let out_h = output_size.1.max(1) as f64;
            let max_x = ((out_w * (scale - 1.0)) / 2.0 - 1.0).max(0.0);
            let max_y = ((out_h * (scale - 1.0)) / 2.0 - 1.0).max(0.0);

            self.parallax.0 =
                (self.parallax.0 - dx * cfg.parallax.strength).clamp(-max_x, max_x);
            self.parallax.1 =
                (self.parallax.1 - dy * cfg.parallax.strength).clamp(-max_y, max_y);
        }

        if (self.parallax.0 - self.prev_parallax.0).abs() > 0.05
            || (self.parallax.1 - self.prev_parallax.1).abs() > 0.05
        {
            self.prev_parallax = self.parallax;
            self.wave_dirty = true;
        }
    }

    pub fn is_active(&self, cfg: &VisualizerConfig) -> bool {
        cfg.enabled && self.values.iter().any(|&v| v > 0.002)
    }

    /// Computes bar rectangles directly into `self.cached_bars` with zero heap allocations.
    pub fn build_bars_into(
        &mut self,
        cfg: &VisualizerConfig,
        corner_radius: i32,
        output_size: (i32, i32),
        theme: &M3Theme,
    ) -> &[VisualizerBar] {
        self.cached_bars.clear();
        let n = self.values.len();
        if !cfg.enabled || n == 0 || output_size.0 <= 0 || output_size.1 <= 0 {
            return &self.cached_bars;
        }
        if !self.values.iter().any(|&v| v > 0.002) {
            return &self.cached_bars;
        }

        let out_w = output_size.0 as f32;
        let out_h = output_size.1 as f32;
        let scale = if cfg.parallax.enabled {
            (cfg.parallax.scale as f32).clamp(1.0, 2.0)
        } else {
            1.0
        };
        let parallax_offset = if cfg.parallax.enabled && scale > 1.0 {
            self.parallax
        } else {
            (0.0, 0.0)
        };
        let margin_x = out_w * (scale - 1.0);
        let margin_y = out_h * (scale - 1.0);
        let target_x = (-margin_x * 0.5 + parallax_offset.0 as f32).clamp(-margin_x, 0.0);
        let target_y = (-margin_y * 0.5 + parallax_offset.1 as f32).clamp(-margin_y, 0.0);

        let (span, start) = match cfg.anchors {
            VisualizerAnchor::Bottom | VisualizerAnchor::Top => (out_w * scale, target_x),
            VisualizerAnchor::Left | VisualizerAnchor::Right => (out_h * scale, target_y),
        };

        let gaps_count = n.saturating_sub(1) as f32;
        let max_gap = if gaps_count > 0.0 {
            ((span - n as f32) / gaps_count).max(0.0)
        } else {
            0.0
        };
        let eff_gap = cfg.gap.clamp(0.0, 64.0).min(max_gap);
        let bar_thickness = ((span - eff_gap * gaps_count) / n as f32).max(1.0);
        let max_h = cfg.max_height.clamp(
            8.0,
            match cfg.anchors {
                VisualizerAnchor::Bottom | VisualizerAnchor::Top => out_h,
                VisualizerAnchor::Left | VisualizerAnchor::Right => out_w,
            },
        );

        let (c_base_u8, c_tip_u8) = cfg.resolve_colors(theme.primary_container, theme.primary);
        let color_base = rgba_u8_to_f32(c_base_u8);
        let color_tip = rgba_u8_to_f32(c_tip_u8);
        let dir = match cfg.anchors {
            VisualizerAnchor::Bottom => [0.0, -1.0],
            VisualizerAnchor::Top => [0.0, 1.0],
            VisualizerAnchor::Left => [1.0, 0.0],
            VisualizerAnchor::Right => [-1.0, 0.0],
        };

        let perp_shift_x = parallax_offset.0 as f32;
        let perp_shift_y = parallax_offset.1 as f32;
        let cr = corner_radius.max(0) as f32;

        for (i, &val) in self.values.iter().enumerate() {
            let amp = val.clamp(0.0, 1.0);
            let raw_len = (amp * max_h).max(2.0);
            let pos = start + i as f32 * (bar_thickness + eff_gap);
            let (x, y, w, h) = match cfg.anchors {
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

            let radius = cr.min(w * 0.5).min(h * 0.5);
            self.cached_bars.push(VisualizerBar {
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

        &self.cached_bars
    }

    /// Renders (or returns cached) smooth connected wave buffer (`style = "wave"`) with LUT & tight bounds.
    pub fn build_wave_buffer(
        &mut self,
        cfg: &VisualizerConfig,
        shadow_cfg: &ShadowConfig,
        output_size: (i32, i32),
        theme: &M3Theme,
    ) -> Option<&WaveBuffers> {
        if !cfg.enabled
            || cfg.style != VisualizerStyle::Wave
            || self.values.is_empty()
            || output_size.0 <= 0
            || output_size.1 <= 0
        {
            self.cached_wave = None;
            return None;
        }
        if !self.values.iter().any(|&v| v > 0.002) {
            self.cached_wave = None;
            return None;
        }

        let (color_base, color_tip) = cfg.resolve_colors(theme.primary_container, theme.primary);
        let wave_key = (
            output_size.0,
            output_size.1,
            cfg.anchors,
            cfg.shadow && shadow_cfg.enabled,
            color_base,
            color_tip,
        );
        if !self.wave_dirty && self.last_wave_key == Some(wave_key) && self.cached_wave.is_some() {
            return self.cached_wave.as_ref();
        }
        self.last_wave_key = Some(wave_key);
        self.wave_dirty = false;

        let out_w = output_size.0 as f32;
        let out_h = output_size.1 as f32;
        let scale = if cfg.parallax.enabled {
            cfg.parallax.scale.clamp(1.0, 2.0) as f32
        } else {
            1.0
        };
        let offset = if cfg.parallax.enabled && scale > 1.0 {
            self.parallax
        } else {
            (0.0, 0.0)
        };
        let margin_x = out_w * (scale - 1.0);
        let margin_y = out_h * (scale - 1.0);
        let target_x = (-margin_x * 0.5 + offset.0 as f32).clamp(-margin_x, 0.0);
        let target_y = (-margin_y * 0.5 + offset.1 as f32).clamp(-margin_y, 0.0);
        let perp_x = offset.0 as f32;
        let perp_y = offset.1 as f32;

        let max_h = cfg.max_height.clamp(
            8.0,
            match cfg.anchors {
                VisualizerAnchor::Bottom | VisualizerAnchor::Top => out_h,
                VisualizerAnchor::Left | VisualizerAnchor::Right => out_w,
            },
        );
        let lut = build_gradient_lut(rgba_u8_to_f32(color_base), rgba_u8_to_f32(color_tip));

        let shadow_blur = shadow_cfg.blur.max(0.0);
        let shadow_spread = shadow_cfg.spread.clamp(-64.0, 128.0);
        let (shadow_rgba, shadow_alpha) = shadow_cfg.resolve(true, theme.shadow);
        let shadow_active = cfg.shadow
            && shadow_cfg.enabled
            && shadow_alpha > 0.001
            && (shadow_blur > 0.01
                || shadow_spread > 0.01
                || shadow_cfg.offset_x.abs() > 0.1
                || shadow_cfg.offset_y.abs() > 0.1);
        let shadow_col = [
            shadow_rgba[0] as f32 / 255.0,
            shadow_rgba[1] as f32 / 255.0,
            shadow_rgba[2] as f32 / 255.0,
            shadow_alpha,
        ];

        match cfg.anchors {
            VisualizerAnchor::Bottom | VisualizerAnchor::Top => {
                let w = output_size.0;
                let span = out_w * scale;
                let inv_span = 1.0 / span.max(1.0);
                self.scratch_heights.resize(w as usize, 0.0);
                let mut max_len = 0.0f32;
                for px in 0..w as usize {
                    let u = ((px as f32 - target_x) * inv_span).clamp(0.0, 1.0);
                    let amp = sample_catmull_rom(&self.values, u);
                    let raw_len = (amp * max_h).max(2.0);
                    let len = match cfg.anchors {
                        VisualizerAnchor::Bottom => (raw_len - perp_y).clamp(0.0, out_h),
                        VisualizerAnchor::Top => (raw_len + perp_y).clamp(0.0, out_h),
                        _ => 0.0,
                    };
                    self.scratch_heights[px] = len;
                    if len > max_len {
                        max_len = len;
                    }
                }
                let buf_h = (max_len.ceil() as i32 + 2).clamp(1, output_size.1);
                let needed = (w * buf_h * 4) as usize;
                self.scratch_rgba.resize(needed, 0);
                self.scratch_rgba[..needed].fill(0);

                let is_bottom = cfg.anchors == VisualizerAnchor::Bottom;
                for x in 0..w {
                    let len = self.scratch_heights[x as usize];
                    if len <= 0.01 {
                        continue;
                    }
                    let inv_len = 255.0 / len.max(1.0);
                    let y_end = (len.ceil() as i32 + 1).min(buf_h);
                    for d in 0..y_end {
                        let y = if is_bottom { buf_h - 1 - d } else { d };
                        let dist_from_base = d as f32 + 0.5;
                        let cov = (len - dist_from_base + 0.5).clamp(0.0, 1.0);
                        if cov <= 0.001 {
                            continue;
                        }
                        let lut_idx = ((dist_from_base * inv_len) as usize).min(255);
                        let idx = ((y * w + x) * 4) as usize;
                        write_lut_pixel(&mut self.scratch_rgba[idx..idx + 4], lut[lut_idx], cov);
                    }
                }

                let buf_y = if is_bottom {
                    (output_size.1 - buf_h) as f64
                } else {
                    0.0
                };
                let wave_buf = MemoryRenderBuffer::from_slice(
                    &self.scratch_rgba[..needed],
                    Fourcc::Abgr8888,
                    (w, buf_h),
                    1,
                    Transform::Normal,
                    None,
                );

                let shadow = if shadow_active {
                    let y_shift = if is_bottom {
                        -shadow_cfg.offset_y
                    } else {
                        shadow_cfg.offset_y
                    };
                    let s_max_len = (max_len + shadow_spread + shadow_blur + y_shift.abs())
                        .clamp(1.0, out_h);
                    let s_buf_h = (s_max_len.ceil() as i32 + 2).clamp(1, output_size.1);
                    let s_needed = (w * s_buf_h * 4) as usize;
                    self.scratch_shadow_rgba.resize(s_needed, 0);
                    self.scratch_shadow_rgba[..s_needed].fill(0);

                    let ox = shadow_cfg.offset_x.round() as i32;
                    let inner_edge = -(shadow_blur * 0.2).min(2.0);
                    let s_base_pixel = pack_premul_u32(shadow_col);
                    for x in 0..w {
                        let src_x = (x - ox).clamp(0, w - 1) as usize;
                        let s_len = (self.scratch_heights[src_x] + shadow_spread + y_shift).max(0.0);
                        let d_end = ((s_len + shadow_blur).ceil() as i32 + 1).min(s_buf_h);
                        for d in 0..d_end {
                            let y = if is_bottom { s_buf_h - 1 - d } else { d };
                            let dist = d as f32 + 0.5 - s_len;
                            let cov = shadow_falloff(dist, inner_edge, shadow_blur);
                            if cov <= 0.001 {
                                continue;
                            }
                            let idx = ((y * w + x) * 4) as usize;
                            write_lut_pixel(&mut self.scratch_shadow_rgba[idx..idx + 4], s_base_pixel, cov);
                        }
                    }
                    let s_y = if is_bottom {
                        (output_size.1 - s_buf_h) as f64
                    } else {
                        0.0
                    };
                    let s_buf = MemoryRenderBuffer::from_slice(
                        &self.scratch_shadow_rgba[..s_needed],
                        Fourcc::Abgr8888,
                        (w, s_buf_h),
                        1,
                        Transform::Normal,
                        None,
                    );
                    Some((s_buf, (0.0, s_y)))
                } else {
                    None
                };

                self.cached_wave = Some(WaveBuffers {
                    wave: (wave_buf, (0.0, buf_y)),
                    shadow,
                });
                self.cached_wave.as_ref()
            }
            VisualizerAnchor::Left | VisualizerAnchor::Right => {
                let h = output_size.1;
                let span = out_h * scale;
                let inv_span = 1.0 / span.max(1.0);
                self.scratch_heights.resize(h as usize, 0.0);
                let mut max_len = 0.0f32;
                for py in 0..h as usize {
                    let u = ((py as f32 - target_y) * inv_span).clamp(0.0, 1.0);
                    let amp = sample_catmull_rom(&self.values, u);
                    let raw_len = (amp * max_h).max(2.0);
                    let len = match cfg.anchors {
                        VisualizerAnchor::Left => (raw_len + perp_x).clamp(0.0, out_w),
                        VisualizerAnchor::Right => (raw_len - perp_x).clamp(0.0, out_w),
                        _ => 0.0,
                    };
                    self.scratch_heights[py] = len;
                    if len > max_len {
                        max_len = len;
                    }
                }
                let buf_w = (max_len.ceil() as i32 + 2).clamp(1, output_size.0);
                let needed = (buf_w * h * 4) as usize;
                self.scratch_rgba.resize(needed, 0);
                self.scratch_rgba[..needed].fill(0);

                let is_left = cfg.anchors == VisualizerAnchor::Left;
                for y in 0..h {
                    let len = self.scratch_heights[y as usize];
                    if len <= 0.01 {
                        continue;
                    }
                    let inv_len = 255.0 / len.max(1.0);
                    let d_end = (len.ceil() as i32 + 1).min(buf_w);
                    for d in 0..d_end {
                        let x = if is_left { d } else { buf_w - 1 - d };
                        let dist_from_base = d as f32 + 0.5;
                        let cov = (len - dist_from_base + 0.5).clamp(0.0, 1.0);
                        if cov <= 0.001 {
                            continue;
                        }
                        let lut_idx = ((dist_from_base * inv_len) as usize).min(255);
                        let idx = ((y * buf_w + x) * 4) as usize;
                        write_lut_pixel(&mut self.scratch_rgba[idx..idx + 4], lut[lut_idx], cov);
                    }
                }

                let buf_x = if is_left {
                    0.0
                } else {
                    (output_size.0 - buf_w) as f64
                };
                let wave_buf = MemoryRenderBuffer::from_slice(
                    &self.scratch_rgba[..needed],
                    Fourcc::Abgr8888,
                    (buf_w, h),
                    1,
                    Transform::Normal,
                    None,
                );

                let shadow = if shadow_active {
                    let x_shift = if is_left {
                        shadow_cfg.offset_x
                    } else {
                        -shadow_cfg.offset_x
                    };
                    let s_max_len = (max_len + shadow_spread + shadow_blur + x_shift.abs())
                        .clamp(1.0, out_w);
                    let s_buf_w = (s_max_len.ceil() as i32 + 2).clamp(1, output_size.0);
                    let s_needed = (s_buf_w * h * 4) as usize;
                    self.scratch_shadow_rgba.resize(s_needed, 0);
                    self.scratch_shadow_rgba[..s_needed].fill(0);

                    let oy = shadow_cfg.offset_y.round() as i32;
                    let inner_edge = -(shadow_blur * 0.2).min(2.0);
                    let s_base_pixel = pack_premul_u32(shadow_col);
                    for y in 0..h {
                        let src_y = (y - oy).clamp(0, h - 1) as usize;
                        let s_len = (self.scratch_heights[src_y] + shadow_spread + x_shift).max(0.0);
                        let d_end = ((s_len + shadow_blur).ceil() as i32 + 1).min(s_buf_w);
                        for d in 0..d_end {
                            let x = if is_left { d } else { s_buf_w - 1 - d };
                            let dist = d as f32 + 0.5 - s_len;
                            let cov = shadow_falloff(dist, inner_edge, shadow_blur);
                            if cov <= 0.001 {
                                continue;
                            }
                            let idx = ((y * s_buf_w + x) * 4) as usize;
                            write_lut_pixel(&mut self.scratch_shadow_rgba[idx..idx + 4], s_base_pixel, cov);
                        }
                    }
                    let s_x = if is_left {
                        0.0
                    } else {
                        (output_size.0 - s_buf_w) as f64
                    };
                    let s_buf = MemoryRenderBuffer::from_slice(
                        &self.scratch_shadow_rgba[..s_needed],
                        Fourcc::Abgr8888,
                        (s_buf_w, h),
                        1,
                        Transform::Normal,
                        None,
                    );
                    Some((s_buf, (s_x, 0.0)))
                } else {
                    None
                };

                self.cached_wave = Some(WaveBuffers {
                    wave: (wave_buf, (buf_x, 0.0)),
                    shadow,
                });
                self.cached_wave.as_ref()
            }
        }
    }
}

#[inline]
fn rgba_u8_to_f32(c: [u8; 4]) -> [f32; 4] {
    [
        c[0] as f32 / 255.0,
        c[1] as f32 / 255.0,
        c[2] as f32 / 255.0,
        c[3] as f32 / 255.0,
    ]
}

#[inline]
fn pack_premul_u32(c: [f32; 4]) -> [u8; 4] {
    let a = c[3].clamp(0.0, 1.0);
    [
        (c[0] * a * 255.0).round().clamp(0.0, 255.0) as u8,
        (c[1] * a * 255.0).round().clamp(0.0, 255.0) as u8,
        (c[2] * a * 255.0).round().clamp(0.0, 255.0) as u8,
        (a * 255.0).round().clamp(0.0, 255.0) as u8,
    ]
}

fn build_gradient_lut(base: [f32; 4], tip: [f32; 4]) -> [[u8; 4]; 256] {
    let mut lut = [[0u8; 4]; 256];
    for (i, slot) in lut.iter_mut().enumerate() {
        let t = i as f32 / 255.0;
        let col = [
            base[0] + (tip[0] - base[0]) * t,
            base[1] + (tip[1] - base[1]) * t,
            base[2] + (tip[2] - base[2]) * t,
            base[3] + (tip[3] - base[3]) * t,
        ];
        *slot = pack_premul_u32(col);
    }
    lut
}

#[inline]
fn write_lut_pixel(dst: &mut [u8], premul: [u8; 4], cov: f32) {
    if cov >= 0.996 {
        dst.copy_from_slice(&premul);
    } else {
        let scale = (cov * 256.0) as u32;
        dst[0] = ((premul[0] as u32 * scale) >> 8) as u8;
        dst[1] = ((premul[1] as u32 * scale) >> 8) as u8;
        dst[2] = ((premul[2] as u32 * scale) >> 8) as u8;
        dst[3] = ((premul[3] as u32 * scale) >> 8) as u8;
    }
}

#[inline]
fn shadow_falloff(dist: f32, inner_edge: f32, blur: f32) -> f32 {
    if blur <= 0.01 {
        (0.5 - dist).clamp(0.0, 1.0)
    } else {
        let denom = (blur - inner_edge).max(1e-4);
        let x = ((dist - inner_edge) / denom).clamp(0.0, 1.0);
        let smooth = x * x * (3.0 - 2.0 * x);
        let t = 1.0 - smooth;
        t * t
    }
}

#[inline]
fn sample_catmull_rom(values: &[f32], u: f32) -> f32 {
    let n = values.len();
    if n == 0 {
        return 0.0;
    }
    if n == 1 {
        return values[0];
    }
    let pos = u.clamp(0.0, 1.0) * (n - 1) as f32;
    let i1 = (pos.floor() as usize).min(n - 1);
    let t = pos - i1 as f32;
    let p0 = values[i1.saturating_sub(1)];
    let p1 = values[i1];
    let p2 = values[(i1 + 1).min(n - 1)];
    let p3 = values[(i1 + 2).min(n - 1)];

    let t2 = t * t;
    let t3 = t2 * t;
    let v = 0.5
        * ((2.0 * p1)
            + (-p0 + p2) * t
            + (2.0 * p0 - 5.0 * p1 + 4.0 * p2 - p3) * t2
            + (-p0 + 3.0 * p1 - 3.0 * p2 + p3) * t3);
    v.clamp(0.0, 1.0)
}
