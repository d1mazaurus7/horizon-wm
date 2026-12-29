use std::{
    collections::{HashMap, HashSet},
    env, fs,
    path::{Path, PathBuf},
    process::Command,
    sync::mpsc,
    time::UNIX_EPOCH,
};

use horizon_ui::{Anchor, M3Theme, UiNode, UiPanel};
use serde::Serialize;
use tracing::{debug, warn};

use crate::{config::HorizonConfig, shell_config::ResolvedShellStyle, state::ShellReloader};

const THUMB_W: u32 = 320;
const THUMB_H: u32 = 180;

const STATIC_EXTS: &[&str] = &["png", "jpg", "jpeg", "webp", "bmp", "gif"];
const VIDEO_EXTS: &[&str] = &["mp4", "webm", "mkv", "mov", "avi", "m4v"];

#[derive(Debug, Clone, Copy)]
struct Spring1D {
    pos: f64,
    vel: f64,
    target: f64,
}

impl Spring1D {
    fn new(initial: f64) -> Self {
        Self {
            pos: initial,
            vel: 0.0,
            target: initial,
        }
    }

    fn snap(&mut self, value: f64) {
        self.pos = value;
        self.vel = 0.0;
        self.target = value;
    }

    fn set_target(&mut self, target: f64) {
        self.target = target;
    }

    fn step(&mut self, dt: f64) -> bool {
        const STIFFNESS: f64 = 310.0;
        const DAMPING: f64 = 20.5;

        let disp = self.pos - self.target;
        if disp.abs() < 0.002 && self.vel.abs() < 0.01 {
            if (self.pos - self.target).abs() > f64::EPSILON || self.vel != 0.0 {
                self.pos = self.target;
                self.vel = 0.0;
                return true;
            }
            return false;
        }

        let substeps = 2;
        let sub_dt = (dt / substeps as f64).min(0.02);
        for _ in 0..substeps {
            let accel = -STIFFNESS * (self.pos - self.target) - DAMPING * self.vel;
            self.vel += accel * sub_dt;
            self.pos += self.vel * sub_dt;
        }
        true
    }
}

#[derive(Debug, Clone)]
pub struct WallpaperEntry {
    pub path: PathBuf,
    pub name: String,
    pub is_video: bool,
}

#[derive(Debug, Clone, Serialize)]
struct WallpaperSlotSpec {
    offset: i32,
    name: String,
    is_video: bool,
}

#[derive(Debug, Clone, Serialize)]
struct WallpaperWheelSpec {
    screen_size: (i32, i32),
    total_count: usize,
    wheel_frac: f32,
    open_progress: f32,
    opacity: f32,
    active_border: [u8; 4],
    inactive_border: [u8; 4],
    border_width: f32,
    corner_radius: f32,
    slots: Vec<WallpaperSlotSpec>,
    theme: M3Theme,
}

struct ThumbJob {
    path: PathBuf,
    is_video: bool,
}

struct ThumbResult {
    path: PathBuf,
    rgba: Vec<u8>,
    w: u32,
    h: u32,
}

/// Interactive bottom-arc wallpaper wheel state and background thumbnail loader.
pub struct WallpaperPickerState {
    pub is_open: bool,
    pub is_closing: bool,
    pub entries: Vec<WallpaperEntry>,
    pub selected_idx: usize,
    wheel_spring: Spring1D,
    open_spring: Spring1D,
    thumb_cache: HashMap<PathBuf, (Vec<u8>, u32, u32)>,
    pending_paths: HashSet<PathBuf>,
    job_tx: mpsc::Sender<ThumbJob>,
    result_rx: mpsc::Receiver<ThumbResult>,
    revision: u64,
}

impl Default for WallpaperPickerState {
    fn default() -> Self {
        Self::new()
    }
}

impl WallpaperPickerState {
    pub fn new() -> Self {
        let (job_tx, job_rx) = mpsc::channel::<ThumbJob>();
        let (result_tx, result_rx) = mpsc::channel::<ThumbResult>();

        std::thread::Builder::new()
            .name("horizon-wallpaper-thumbs".into())
            .spawn(move || worker_loop(job_rx, result_tx))
            .ok();

        Self {
            is_open: false,
            is_closing: false,
            entries: Vec::new(),
            selected_idx: 0,
            wheel_spring: Spring1D::new(0.0),
            open_spring: Spring1D::new(0.0),
            thumb_cache: HashMap::new(),
            pending_paths: HashSet::new(),
            job_tx,
            result_rx,
            revision: 0,
        }
    }

    pub fn revision(&self) -> u64 {
        self.revision
    }

    pub fn is_visible(&self) -> bool {
        self.is_open || self.is_closing
    }

    pub fn is_animating(&self) -> bool {
        self.is_closing
            || (self.wheel_spring.pos - self.wheel_spring.target).abs() > 0.002
            || self.wheel_spring.vel.abs() > 0.01
            || (self.open_spring.pos - self.open_spring.target).abs() > 0.002
            || self.open_spring.vel.abs() > 0.01
    }

    pub fn blur_strength(&self) -> f32 {
        self.open_spring.pos.clamp(0.0, 1.0) as f32
    }

    pub fn open(&mut self, config: &HorizonConfig) {
        self.scan(config);
        self.preselect_current_wallpaper();
        self.queue_missing_thumbnails();
        self.wheel_spring.snap(self.selected_idx as f64);
        self.is_open = true;
        self.is_closing = false;
        self.open_spring.set_target(1.0);
        self.revision = self.revision.wrapping_add(1);
    }

    pub fn close(&mut self) {
        if self.is_open {
            self.is_open = false;
            self.is_closing = true;
            self.open_spring.set_target(0.0);
            self.revision = self.revision.wrapping_add(1);
        }
    }

    pub fn toggle(&mut self, config: &HorizonConfig) {
        if self.is_open {
            self.close();
        } else {
            self.open(config);
        }
    }

    pub fn move_selection(&mut self, delta: isize) {
        if self.entries.is_empty() || delta == 0 {
            return;
        }
        let len = self.entries.len() as isize;
        let next_target = self.wheel_spring.target + delta as f64;
        self.wheel_spring.set_target(next_target);
        self.selected_idx = (next_target.round() as isize).rem_euclid(len) as usize;
        self.revision = self.revision.wrapping_add(1);
    }

    pub fn tick(&mut self, dt: f64, anim_enabled: bool) -> bool {
        if !self.is_visible() {
            return false;
        }
        let moved = if anim_enabled {
            let w = self.wheel_spring.step(dt);
            let o = self.open_spring.step(dt);
            w || o
        } else {
            let w = (self.wheel_spring.pos - self.wheel_spring.target).abs() > f64::EPSILON;
            let o = (self.open_spring.pos - self.open_spring.target).abs() > f64::EPSILON;
            self.wheel_spring.snap(self.wheel_spring.target);
            self.open_spring.snap(self.open_spring.target);
            w || o
        };

        if self.is_closing && self.open_spring.pos <= 0.01 {
            self.is_closing = false;
            self.open_spring.snap(0.0);
            self.revision = self.revision.wrapping_add(1);
            return true;
        }

        if moved {
            self.revision = self.revision.wrapping_add(1);
        }
        moved
    }

    pub fn select_offset(&mut self, offset: i32) {
        if self.entries.is_empty() || offset == 0 {
            return;
        }
        self.move_selection(offset as isize);
    }

    pub fn selected_path(&self) -> Option<String> {
        self.entries
            .get(self.selected_idx)
            .map(|e| e.path.to_string_lossy().into_owned())
    }

    pub fn poll_thumbnails(&mut self) -> bool {
        let mut updated = false;
        while let Ok(res) = self.result_rx.try_recv() {
            self.pending_paths.remove(&res.path);
            self.thumb_cache.insert(res.path, (res.rgba, res.w, res.h));
            updated = true;
        }
        if updated {
            self.revision = self.revision.wrapping_add(1);
        }
        updated
    }

    fn scan(&mut self, config: &HorizonConfig) {
        let static_dir = expand_tilde(&config.static_wallpapers);
        let video_dir = expand_tilde(&config.video_wallpapers);

        let mut seen = HashSet::new();
        let mut entries = Vec::new();

        let same_dir = canonical_or_raw(&static_dir) == canonical_or_raw(&video_dir);
        if same_dir {
            collect_dir(&static_dir, true, true, &mut seen, &mut entries);
        } else {
            collect_dir(&static_dir, true, false, &mut seen, &mut entries);
            collect_dir(&video_dir, false, true, &mut seen, &mut entries);
        }

        entries.sort_by(|a, b| {
            a.name
                .to_ascii_lowercase()
                .cmp(&b.name.to_ascii_lowercase())
                .then_with(|| a.path.cmp(&b.path))
        });

        debug!(
            count = entries.len(),
            static_dir = %static_dir.display(),
            video_dir = %video_dir.display(),
            "Scanned wallpapers"
        );
        self.entries = entries;
        if self.selected_idx >= self.entries.len() {
            self.selected_idx = 0;
        }
    }

    fn preselect_current_wallpaper(&mut self) {
        let Some(home) = env::var_os("HOME").map(PathBuf::from) else {
            return;
        };
        let state_file = home.join(".cache/current_wallpaper");
        let Ok(raw) = fs::read_to_string(state_file) else {
            return;
        };
        let target = PathBuf::from(raw.trim());
        let target_canon = fs::canonicalize(&target).unwrap_or(target);
        if let Some(pos) = self.entries.iter().position(|e| {
            fs::canonicalize(&e.path).unwrap_or_else(|_| e.path.clone()) == target_canon
        }) {
            self.selected_idx = pos;
        }
    }

    fn queue_missing_thumbnails(&mut self) {
        for entry in &self.entries {
            if self.thumb_cache.contains_key(&entry.path) || self.pending_paths.contains(&entry.path) {
                continue;
            }
            self.pending_paths.insert(entry.path.clone());
            let _ = self.job_tx.send(ThumbJob {
                path: entry.path.clone(),
                is_video: entry.is_video,
            });
        }
    }

    fn visible_slots(&self) -> (f32, Vec<(i32, usize)>) {
        let len = self.entries.len();
        if len == 0 {
            return (0.0, Vec::new());
        }
        let center_base = self.wheel_spring.pos.round() as isize;
        let wheel_frac = (self.wheel_spring.pos - center_base as f64) as f32;
        let offsets: &[i32] = match len {
            1 => &[0],
            2 => &[-1, 0, 1],
            _ => &[-3, -2, -1, 0, 1, 2, 3],
        };
        let slots = offsets
            .iter()
            .map(|&off| {
                let idx = (center_base + off as isize).rem_euclid(len as isize) as usize;
                (off, idx)
            })
            .collect();
        (wheel_frac, slots)
    }

    /// Builds the wallpaper wheel [`UiPanel`] via `horizon-shell` (with fallback) and attaches thumbnails.
    pub fn build_panel(
        &self,
        shell_reloader: &ShellReloader,
        theme: &M3Theme,
        config: &HorizonConfig,
        shell_style: &ResolvedShellStyle,
        screen_size: (i32, i32),
    ) -> UiPanel {
        let (wheel_frac, visible) = self.visible_slots();
        let (active_border, inactive_border) = config
            .border
            .resolve_colors(theme.primary, theme.outline_variant);
        let border_width = config.border.width.max(0) as f32;
        let corner_radius = shell_style.corner_radius.max(0.0);

        let slots: Vec<WallpaperSlotSpec> = visible
            .iter()
            .map(|&(offset, idx)| {
                let entry = &self.entries[idx];
                WallpaperSlotSpec {
                    offset,
                    name: entry.name.clone(),
                    is_video: entry.is_video,
                }
            })
            .collect();

        let spec = WallpaperWheelSpec {
            screen_size,
            total_count: self.entries.len(),
            wheel_frac,
            open_progress: self.blur_strength(),
            opacity: shell_style.opacity,
            active_border,
            inactive_border,
            border_width,
            corner_radius,
            slots,
            theme: theme.clone(),
        };

        let mut panel = serde_json::to_vec(&spec)
            .ok()
            .and_then(|json| shell_reloader.build_wallpaper_wheel(&json))
            .unwrap_or_else(|| fallback_wheel_panel(&spec));

        for &(offset, idx) in &visible {
            let entry = &self.entries[idx];
            if let Some((pixels, w, h)) = self.thumb_cache.get(&entry.path) {
                panel.inject_image_rgba(&format!("slot:{offset}"), pixels.clone(), *w, *h);
            }
        }

        panel
    }
}

fn fallback_wheel_panel(spec: &WallpaperWheelSpec) -> UiPanel {
    let opacity = spec.opacity.clamp(0.0, 1.0);
    if spec.slots.is_empty() {
        let mut bg = spec.theme.surface_container;
        bg[3] = ((bg[3] as f32 / 255.0) * opacity * 255.0).round().clamp(0.0, 255.0) as u8;
        let mut border = spec.active_border;
        border[3] = ((border[3] as f32 / 255.0) * opacity * 255.0).round().clamp(0.0, 255.0) as u8;
        return UiPanel::new("wallpaper-wheel")
            .anchor(Anchor::Bottom)
            .margin(28.0)
            .width(280.0)
            .height(48.0)
            .corner_radius(spec.corner_radius.max(12.0))
            .bg_color(bg)
            .border_color(border)
            .border_width(spec.border_width.max(1.0))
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

    let pad = (spec.border_width + 8.0).max(10.0);
    let w0 = 240.0_f32;
    let h0 = 135.0_f32;
    let total_w = w0 + pad * 2.0;
    let total_h = h0 + pad * 2.0;
    UiPanel::new("wallpaper-wheel")
        .anchor(Anchor::Bottom)
        .margin(20.0)
        .width(total_w)
        .height(total_h)
        .bg_color([0, 0, 0, 0])
        .border_width(0.0)
        .shadow(0.0, 0.0, [0.0, 0.0])
        .child(
            UiNode::row().child(
                UiNode::image_card(pad, pad, w0, h0)
                    .corner_radius(spec.corner_radius)
                    .border_width(spec.border_width)
                    .bg_color(spec.theme.surface_container_high)
                    .border_color(spec.active_border)
                    .opacity(opacity)
                    .interactive_id("slot:0"),
            ),
        )
}

fn expand_tilde(raw: &str) -> PathBuf {
    let trimmed = raw.trim();
    if let Some(rest) = trimmed.strip_prefix("~/") {
        if let Some(home) = env::var_os("HOME") {
            return PathBuf::from(home).join(rest);
        }
    } else if trimmed == "~" {
        if let Some(home) = env::var_os("HOME") {
            return PathBuf::from(home);
        }
    }
    PathBuf::from(trimmed)
}

fn canonical_or_raw(path: &Path) -> PathBuf {
    fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf())
}

fn collect_dir(
    dir: &Path,
    allow_static: bool,
    allow_video: bool,
    seen: &mut HashSet<PathBuf>,
    out: &mut Vec<WallpaperEntry>,
) {
    let Ok(read_dir) = fs::read_dir(dir) else {
        return;
    };
    for entry in read_dir.flatten() {
        let path = entry.path();
        if !path.is_file() {
            continue;
        }
        let Some(ext) = path.extension().and_then(|e| e.to_str()) else {
            continue;
        };
        let ext_lower = ext.to_ascii_lowercase();
        let is_static = allow_static && STATIC_EXTS.contains(&ext_lower.as_str());
        let is_video = allow_video && VIDEO_EXTS.contains(&ext_lower.as_str());
        if !is_static && !is_video {
            continue;
        }
        let canon = canonical_or_raw(&path);
        if !seen.insert(canon) {
            continue;
        }
        let name = path
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or("wallpaper")
            .to_string();
        out.push(WallpaperEntry {
            path,
            name,
            is_video,
        });
    }
}

fn worker_loop(job_rx: mpsc::Receiver<ThumbJob>, result_tx: mpsc::Sender<ThumbResult>) {
    let cache_dir = env::var_os("HOME")
        .map(PathBuf::from)
        .map(|h| h.join(".cache/horizon/wallpaper-thumbs"));
    if let Some(ref dir) = cache_dir {
        let _ = fs::create_dir_all(dir);
    }

    while let Ok(job) = job_rx.recv() {
        let cache_file = cache_dir
            .as_ref()
            .and_then(|dir| thumb_cache_path(dir, &job.path));

        if let Some(ref cf) = cache_file {
            if let Some((rgba, w, h)) = read_cached_rgba(cf) {
                if result_tx
                    .send(ThumbResult {
                        path: job.path,
                        rgba,
                        w,
                        h,
                    })
                    .is_err()
                {
                    break;
                }
                continue;
            }
        }

        let decoded = decode_thumbnail(&job.path, job.is_video);
        if let Some((rgba, w, h)) = decoded {
            if let Some(ref cf) = cache_file {
                write_cached_rgba(cf, &rgba, w, h);
            }
            if result_tx
                .send(ThumbResult {
                    path: job.path,
                    rgba,
                    w,
                    h,
                })
                .is_err()
            {
                break;
            }
        } else {
            warn!(path = %job.path.display(), "Failed to decode wallpaper thumbnail");
        }
    }
}

fn thumb_cache_path(cache_dir: &Path, path: &Path) -> Option<PathBuf> {
    let meta = fs::metadata(path).ok()?;
    let mtime = meta
        .modified()
        .ok()
        .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
        .map(|d| d.as_secs())
        .unwrap_or(0);
    let len = meta.len();

    let mut hash: u64 = 0xcbf29ce484222325;
    for b in path.to_string_lossy().as_bytes() {
        hash ^= *b as u64;
        hash = hash.wrapping_mul(0x100000001b3);
    }
    for b in mtime.to_le_bytes().into_iter().chain(len.to_le_bytes()) {
        hash ^= b as u64;
        hash = hash.wrapping_mul(0x100000001b3);
    }
    Some(cache_dir.join(format!("{hash:016x}.rgba")))
}

fn read_cached_rgba(path: &Path) -> Option<(Vec<u8>, u32, u32)> {
    let bytes = fs::read(path).ok()?;
    if bytes.len() < 8 {
        return None;
    }
    let w = u32::from_le_bytes(bytes[0..4].try_into().ok()?);
    let h = u32::from_le_bytes(bytes[4..8].try_into().ok()?);
    let expected = 8 + (w as usize) * (h as usize) * 4;
    if bytes.len() != expected {
        return None;
    }
    Some((bytes[8..].to_vec(), w, h))
}

fn write_cached_rgba(path: &Path, rgba: &[u8], w: u32, h: u32) {
    let mut buf = Vec::with_capacity(8 + rgba.len());
    buf.extend_from_slice(&w.to_le_bytes());
    buf.extend_from_slice(&h.to_le_bytes());
    buf.extend_from_slice(rgba);
    let _ = fs::write(path, buf);
}

fn decode_thumbnail(path: &Path, is_video: bool) -> Option<(Vec<u8>, u32, u32)> {
    let vf = format!(
        "scale={THUMB_W}:{THUMB_H}:force_original_aspect_ratio=increase,crop={THUMB_W}:{THUMB_H}"
    );
    let expected_len = (THUMB_W as usize) * (THUMB_H as usize) * 4;

    if is_video {
        if let Some(rgba) = run_ffmpeg_rgba(path, Some("1"), &vf, expected_len) {
            return Some((rgba, THUMB_W, THUMB_H));
        }
    }
    if let Some(rgba) = run_ffmpeg_rgba(path, None, &vf, expected_len) {
        return Some((rgba, THUMB_W, THUMB_H));
    }

    if path
        .extension()
        .and_then(|e| e.to_str())
        .is_some_and(|e| e.eq_ignore_ascii_case("png"))
    {
        return decode_png_thumbnail(path);
    }

    None
}

fn run_ffmpeg_rgba(path: &Path, seek: Option<&str>, vf: &str, expected_len: usize) -> Option<Vec<u8>> {
    let mut cmd = Command::new("ffmpeg");
    cmd.args(["-hide_banner", "-loglevel", "error", "-y"]);
    if let Some(ss) = seek {
        cmd.args(["-ss", ss]);
    }
    cmd.arg("-i")
        .arg(path)
        .args([
            "-frames:v",
            "1",
            "-vf",
            vf,
            "-f",
            "rawvideo",
            "-pix_fmt",
            "rgba",
            "pipe:1",
        ]);
    let out = cmd.output().ok()?;
    if out.status.success() && out.stdout.len() >= expected_len {
        let mut rgba = out.stdout;
        rgba.truncate(expected_len);
        return Some(rgba);
    }
    None
}

fn decode_png_thumbnail(path: &Path) -> Option<(Vec<u8>, u32, u32)> {
    let file = fs::File::open(path).ok()?;
    let mut decoder = png::Decoder::new(std::io::BufReader::new(file));
    decoder.set_transformations(png::Transformations::EXPAND | png::Transformations::STRIP_16);
    let mut reader = decoder.read_info().ok()?;
    let mut buf = vec![0; reader.output_buffer_size()?];
    let info = reader.next_frame(&mut buf).ok()?;
    let src_w = info.width;
    let src_h = info.height;
    if src_w == 0 || src_h == 0 {
        return None;
    }

    let raw = &buf[..info.buffer_size()];
    let rgba_src: Vec<u8> = match info.color_type {
        png::ColorType::Rgba => raw.to_vec(),
        png::ColorType::Rgb => raw
            .chunks_exact(3)
            .flat_map(|c| [c[0], c[1], c[2], 255])
            .collect(),
        png::ColorType::GrayscaleAlpha => raw
            .chunks_exact(2)
            .flat_map(|c| [c[0], c[0], c[0], c[1]])
            .collect(),
        png::ColorType::Grayscale => raw.iter().flat_map(|&g| [g, g, g, 255]).collect(),
        _ => return None,
    };

    // Aspect-fill center crop to THUMB_W x THUMB_H
    let target_aspect = THUMB_W as f32 / THUMB_H as f32;
    let src_aspect = src_w as f32 / src_h as f32;
    let (crop_w, crop_h, crop_x, crop_y) = if src_aspect > target_aspect {
        let cw = (src_h as f32 * target_aspect).round().max(1.0);
        (cw, src_h as f32, (src_w as f32 - cw) * 0.5, 0.0)
    } else {
        let ch = (src_w as f32 / target_aspect).round().max(1.0);
        (src_w as f32, ch, 0.0, (src_h as f32 - ch) * 0.5)
    };

    let mut out = vec![0u8; (THUMB_W as usize) * (THUMB_H as usize) * 4];
    for dy in 0..THUMB_H {
        let sy = ((crop_y + (dy as f32 / THUMB_H as f32) * crop_h) as u32).min(src_h - 1);
        for dx in 0..THUMB_W {
            let sx = ((crop_x + (dx as f32 / THUMB_W as f32) * crop_w) as u32).min(src_w - 1);
            let sidx = ((sy * src_w + sx) as usize) * 4;
            let didx = ((dy * THUMB_W + dx) as usize) * 4;
            out[didx..didx + 4].copy_from_slice(&rgba_src[sidx..sidx + 4]);
        }
    }

    Some((out, THUMB_W, THUMB_H))
}
