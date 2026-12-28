use std::{
    fs,
    io::Write,
    path::{Path, PathBuf},
    process::{Command, Stdio},
    time::{SystemTime, UNIX_EPOCH},
};

use fontdue::Font;
use smithay::{
    backend::{
        allocator::Fourcc,
        renderer::{
            element::{
                memory::{MemoryRenderBuffer, MemoryRenderBufferRenderElement},
                solid::SolidColorRenderElement,
                Id, Kind,
            },
            utils::CommitCounter,
            Color32F, ImportMem, Renderer,
        },
    },
    utils::{Point, Rectangle, Transform},
};
use tracing::{error, info, warn};

use crate::notifications::{draw_text, load_system_font};

/// Interactive region screenshot state.
pub struct ScreenshotState {
    pub active: bool,
    pub selecting: bool,
    pub drag_start: (f64, f64),
    pub drag_end: (f64, f64),
    pub selection: Option<Rectangle<i32, smithay::utils::Logical>>,
    pub pending_capture: Option<Rectangle<i32, smithay::utils::Logical>>,
    font: Option<Font>,
    overlay_ids: [Id; 8],
    commit: CommitCounter,
    hud_cache: Option<(String, MemoryRenderBuffer)>,
}

impl ScreenshotState {
    pub fn new() -> Self {
        Self {
            active: false,
            selecting: false,
            drag_start: (0.0, 0.0),
            drag_end: (0.0, 0.0),
            selection: None,
            pending_capture: None,
            font: load_system_font(),
            overlay_ids: std::array::from_fn(|_| Id::new()),
            commit: CommitCounter::default(),
            hud_cache: None,
        }
    }

    pub fn open(&mut self) {
        self.active = true;
        self.selecting = false;
        self.selection = None;
        self.pending_capture = None;
        self.commit.increment();
    }

    pub fn cancel(&mut self) {
        self.active = false;
        self.selecting = false;
        self.selection = None;
        self.commit.increment();
    }

    pub fn start_drag(&mut self, pos: (f64, f64), output_size: (i32, i32)) {
        self.selecting = true;
        self.drag_start = clamp_pos(pos, output_size);
        self.drag_end = self.drag_start;
        self.selection = compute_rect(self.drag_start, self.drag_end, output_size);
        self.commit.increment();
    }

    pub fn update_drag(&mut self, pos: (f64, f64), output_size: (i32, i32)) {
        if !self.selecting {
            return;
        }
        self.drag_end = clamp_pos(pos, output_size);
        self.selection = compute_rect(self.drag_start, self.drag_end, output_size);
        self.commit.increment();
    }

    pub fn finish_drag(&mut self) {
        self.selecting = false;
        self.commit.increment();
    }

    /// Confirms capture on `Space`. Returns `true` if a valid selection was queued.
    pub fn confirm_capture(&mut self) -> bool {
        let Some(rect) = self.selection else {
            return false;
        };
        if rect.size.w < 2 || rect.size.h < 2 {
            return false;
        }
        self.pending_capture = Some(rect);
        self.active = false;
        self.selecting = false;
        self.selection = None;
        self.commit.increment();
        true
    }

    /// Appends the dim mask, selection border, and HUD pill into `elements` (front-to-back).
    pub fn append_overlay_elements<R, E>(
        &mut self,
        renderer: &mut R,
        output_size: (i32, i32),
        elements: &mut Vec<E>,
        wrap_solid: fn(SolidColorRenderElement) -> E,
        wrap_mem: fn(MemoryRenderBufferRenderElement<R>) -> E,
    ) where
        R: Renderer + ImportMem,
        R::TextureId: Send + Clone + 'static,
    {
        if !self.active || output_size.0 <= 0 || output_size.1 <= 0 {
            return;
        }

        let label = match self.selection {
            Some(r) if r.size.w >= 2 && r.size.h >= 2 => {
                format!("{} x {}  •  Space: capture  •  Esc: cancel", r.size.w, r.size.h)
            }
            _ => "Drag to select area  •  Esc: cancel".to_string(),
        };

        let needs_hud = self
            .hud_cache
            .as_ref()
            .map(|(cached, _)| cached != &label)
            .unwrap_or(true);
        if needs_hud {
            let buf = build_hud_buffer(self.font.as_ref(), &label);
            self.hud_cache = Some((label, buf));
        }

        if let Some((_, ref hud_buf)) = self.hud_cache {
            let (hud_x, hud_y) = hud_position(output_size, self.selection, hud_buf);
            if let Ok(elem) = MemoryRenderBufferRenderElement::from_buffer(
                renderer,
                Point::<f64, _>::from((hud_x as f64, hud_y as f64)),
                hud_buf,
                None,
                None,
                None,
                Kind::Unspecified,
            ) {
                elements.push(wrap_mem(elem));
            }
        }

        let dim_color = Color32F::new(0.0, 0.0, 0.0, 0.45);
        let border_color = Color32F::new(0.478, 0.635, 0.969, 0.95);
        let out_w = output_size.0;
        let out_h = output_size.1;

        match self.selection {
            Some(r) if r.size.w > 0 && r.size.h > 0 => {
                let x0 = r.loc.x.clamp(0, out_w);
                let y0 = r.loc.y.clamp(0, out_h);
                let x1 = (r.loc.x + r.size.w).clamp(0, out_w);
                let y1 = (r.loc.y + r.size.h).clamp(0, out_h);
                let sel_w = (x1 - x0).max(0);
                let sel_h = (y1 - y0).max(0);

                // Selection border (drawn around the cutout)
                let bw = 2;
                let border_rects: [Rectangle<i32, smithay::utils::Physical>; 4] = [
                    Rectangle::new((x0 - bw, y0 - bw).into(), (sel_w + bw * 2, bw).into()),
                    Rectangle::new((x0 - bw, y1).into(), (sel_w + bw * 2, bw).into()),
                    Rectangle::new((x0 - bw, y0).into(), (bw, sel_h).into()),
                    Rectangle::new((x1, y0).into(), (bw, sel_h).into()),
                ];
                for (idx, rect) in border_rects.into_iter().enumerate() {
                    if rect.size.w > 0 && rect.size.h > 0 {
                        elements.push(wrap_solid(SolidColorRenderElement::new(
                            self.overlay_ids[4 + idx].clone(),
                            rect,
                            self.commit,
                            border_color,
                            Kind::Unspecified,
                        )));
                    }
                }

                // 4 dim strips around the selection
                let dim_rects = [
                    (0, 0, out_w, y0),
                    (0, y1, out_w, out_h - y1),
                    (0, y0, x0, sel_h),
                    (x1, y0, out_w - x1, sel_h),
                ];
                for (idx, (dx, dy, dw, dh)) in dim_rects.into_iter().enumerate() {
                    if dw > 0 && dh > 0 {
                        elements.push(wrap_solid(SolidColorRenderElement::new(
                            self.overlay_ids[idx].clone(),
                            Rectangle::new((dx, dy).into(), (dw, dh).into()),
                            self.commit,
                            dim_color,
                            Kind::Unspecified,
                        )));
                    }
                }
            }
            _ => {
                elements.push(wrap_solid(SolidColorRenderElement::new(
                    self.overlay_ids[0].clone(),
                    Rectangle::new((0, 0).into(), (out_w, out_h).into()),
                    self.commit,
                    dim_color,
                    Kind::Unspecified,
                )));
            }
        }
    }
}

fn clamp_pos(pos: (f64, f64), output_size: (i32, i32)) -> (f64, f64) {
    (
        pos.0.clamp(0.0, output_size.0.max(1) as f64),
        pos.1.clamp(0.0, output_size.1.max(1) as f64),
    )
}

fn compute_rect(
    a: (f64, f64),
    b: (f64, f64),
    output_size: (i32, i32),
) -> Option<Rectangle<i32, smithay::utils::Logical>> {
    let x0 = a.0.min(b.0).floor() as i32;
    let y0 = a.1.min(b.1).floor() as i32;
    let x1 = a.0.max(b.0).ceil() as i32;
    let y1 = a.1.max(b.1).ceil() as i32;

    let x0 = x0.clamp(0, output_size.0.max(0));
    let y0 = y0.clamp(0, output_size.1.max(0));
    let x1 = x1.clamp(0, output_size.0.max(0));
    let y1 = y1.clamp(0, output_size.1.max(0));

    let w = x1 - x0;
    let h = y1 - y0;
    if w > 0 && h > 0 {
        Some(Rectangle::new((x0, y0).into(), (w, h).into()))
    } else {
        None
    }
}

fn hud_position(
    output_size: (i32, i32),
    selection: Option<Rectangle<i32, smithay::utils::Logical>>,
    hud_buf: &MemoryRenderBuffer,
) -> (i32, i32) {
    let _ = hud_buf;
    let hud_w = 340;
    let hud_h = 30;
    if let Some(r) = selection {
        let x = r.loc.x.clamp(12, (output_size.0 - hud_w - 12).max(12));
        let y = if r.loc.y >= hud_h + 14 {
            r.loc.y - hud_h - 8
        } else if r.loc.y + r.size.h + hud_h + 14 <= output_size.1 {
            r.loc.y + r.size.h + 8
        } else {
            16
        };
        (x, y)
    } else {
        (((output_size.0 - hud_w) / 2).max(12), 20)
    }
}

fn build_hud_buffer(font: Option<&Font>, text: &str) -> MemoryRenderBuffer {
    let width = 340usize;
    let height = 30usize;
    let mut rgba = vec![0u8; width * height * 4];

    for y in 0..height {
        for x in 0..width {
            let idx = (y * width + x) * 4;
            let is_border = x == 0 || y == 0 || x + 1 == width || y + 1 == height;
            if is_border {
                rgba[idx] = 122;
                rgba[idx + 1] = 162;
                rgba[idx + 2] = 247;
                rgba[idx + 3] = 210;
            } else {
                rgba[idx] = 18;
                rgba[idx + 1] = 20;
                rgba[idx + 2] = 28;
                rgba[idx + 3] = 225;
            }
        }
    }

    if let Some(font) = font {
        draw_text(&mut rgba, width, height, font, text, 13.0, 12, 8, [235, 239, 250]);
    }

    MemoryRenderBuffer::from_slice(
        &rgba,
        Fourcc::Abgr8888,
        (width as i32, height as i32),
        1,
        Transform::Normal,
        None,
    )
}

/// Expands a leading `~/` in `dir` and spawns a background thread to save PNG and copy to clipboard.
pub fn save_and_copy_screenshot(
    rgba: Vec<u8>,
    width: u32,
    height: u32,
    dir_spec: String,
    wayland_display: String,
) {
    std::thread::spawn(move || {
        let png_bytes = encode_rgba_png(width, height, &rgba);
        let dir = expand_tilde(&dir_spec);
        if let Err(err) = fs::create_dir_all(&dir) {
            error!(path = %dir.display(), error = %err, "Failed to create screenshot directory");
        } else {
            let file_path = unique_screenshot_path(&dir);
            match fs::write(&file_path, &png_bytes) {
                Ok(()) => info!(path = %file_path.display(), width, height, "Saved screenshot"),
                Err(err) => error!(path = %file_path.display(), error = %err, "Failed to save screenshot"),
            }
        }

        copy_png_to_clipboard(&png_bytes, &wayland_display);
    });
}

fn copy_png_to_clipboard(png_bytes: &[u8], wayland_display: &str) {
    let mut cmd = Command::new("wl-copy");
    cmd.arg("--type")
        .arg("image/png")
        .env("WAYLAND_DISPLAY", wayland_display)
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::piped());

    match cmd.spawn() {
        Ok(mut child) => {
            if let Some(mut stdin) = child.stdin.take() {
                if let Err(err) = stdin.write_all(png_bytes) {
                    warn!(error = %err, "Failed to write PNG to wl-copy stdin");
                }
            }
            match child.wait_with_output() {
                Ok(out) if out.status.success() => {
                    info!("Copied screenshot to clipboard");
                }
                Ok(out) => {
                    let stderr = String::from_utf8_lossy(&out.stderr);
                    warn!(status = %out.status, stderr = %stderr.trim(), "wl-copy exited with error");
                }
                Err(err) => warn!(error = %err, "Failed waiting for wl-copy"),
            }
        }
        Err(err) => warn!(error = %err, "Failed to spawn wl-copy"),
    }
}

fn expand_tilde(spec: &str) -> PathBuf {
    if let Some(rest) = spec.strip_prefix("~/") {
        if let Ok(home) = std::env::var("HOME") {
            return PathBuf::from(home).join(rest);
        }
    } else if spec == "~" {
        if let Ok(home) = std::env::var("HOME") {
            return PathBuf::from(home);
        }
    }
    PathBuf::from(spec)
}

fn unique_screenshot_path(dir: &Path) -> PathBuf {
    let secs = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0);
    let (year, month, day, hour, min, sec) = format_utc_timestamp(secs);
    let base = format!("screenshot-{year:04}-{month:02}-{day:02}_{hour:02}-{min:02}-{sec:02}");
    let candidate = dir.join(format!("{base}.png"));
    if !candidate.exists() {
        return candidate;
    }
    for i in 1..1000 {
        let numbered = dir.join(format!("{base}-{i}.png"));
        if !numbered.exists() {
            return numbered;
        }
    }
    dir.join(format!("{base}-{secs}.png"))
}

/// Converts Unix timestamp (seconds) into `(year, month, day, hour, min, sec)` in UTC.
fn format_utc_timestamp(unix_secs: i64) -> (i64, u32, u32, u32, u32, u32) {
    let days = unix_secs.div_euclid(86_400);
    let sod = unix_secs.rem_euclid(86_400) as u32;
    let hour = sod / 3600;
    let min = (sod % 3600) / 60;
    let sec = sod % 60;

    // Howard Hinnant's civil-from-days algorithm
    let z = days + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = (z - era * 146_097) as u32;
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146_096) / 365;
    let y = (yoe as i64) + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = y + if m <= 2 { 1 } else { 0 };
    (year, m, d, hour, min, sec)
}

/// Encodes an RGBA8 image into a valid PNG using uncompressed zlib stored blocks.
fn encode_rgba_png(width: u32, height: u32, rgba: &[u8]) -> Vec<u8> {
    let row_bytes = width as usize * 4 + 1;
    let raw_len = row_bytes * height as usize;
    let num_blocks = raw_len.div_ceil(65_535).max(1);
    let zlib_len = 2 + raw_len + num_blocks * 5 + 4;

    let mut out = Vec::with_capacity(8 + 25 + 12 + zlib_len + 12);
    out.extend_from_slice(&[137, 80, 78, 71, 13, 10, 26, 10]);

    let mut ihdr = [0u8; 13];
    ihdr[0..4].copy_from_slice(&width.to_be_bytes());
    ihdr[4..8].copy_from_slice(&height.to_be_bytes());
    ihdr[8] = 8; // bit depth
    ihdr[9] = 6; // color type: RGBA
    ihdr[10] = 0; // compression
    ihdr[11] = 0; // filter
    ihdr[12] = 0; // interlace
    write_png_chunk(&mut out, b"IHDR", &ihdr);

    // Build zlib stream (CM=8, CINFO=7, FCHECK so (CMF*256+FLG) % 31 == 0 -> 0x78, 0x01)
    let mut zlib = Vec::with_capacity(zlib_len);
    zlib.push(0x78);
    zlib.push(0x01);

    let mut raw = Vec::with_capacity(raw_len);
    let stride = width as usize * 4;
    for y in 0..height as usize {
        raw.push(0); // filter type None
        let start = y * stride;
        let end = start + stride;
        if end <= rgba.len() {
            raw.extend_from_slice(&rgba[start..end]);
        } else {
            raw.resize(raw.len() + stride, 0);
        }
    }

    let mut offset = 0;
    while offset < raw.len() {
        let chunk_len = (raw.len() - offset).min(65_535);
        let is_last = offset + chunk_len >= raw.len();
        zlib.push(if is_last { 0x01 } else { 0x00 });
        let len16 = chunk_len as u16;
        zlib.extend_from_slice(&len16.to_le_bytes());
        zlib.extend_from_slice(&(!len16).to_le_bytes());
        zlib.extend_from_slice(&raw[offset..offset + chunk_len]);
        offset += chunk_len;
    }

    zlib.extend_from_slice(&adler32(&raw).to_be_bytes());
    write_png_chunk(&mut out, b"IDAT", &zlib);
    write_png_chunk(&mut out, b"IEND", &[]);
    out
}

fn write_png_chunk(out: &mut Vec<u8>, chunk_type: &[u8; 4], data: &[u8]) {
    out.extend_from_slice(&(data.len() as u32).to_be_bytes());
    out.extend_from_slice(chunk_type);
    out.extend_from_slice(data);
    let mut crc = crc32_update(0xffff_ffff, chunk_type);
    crc = crc32_update(crc, data) ^ 0xffff_ffff;
    out.extend_from_slice(&crc.to_be_bytes());
}

fn crc32_update(mut crc: u32, data: &[u8]) -> u32 {
    for &b in data {
        crc ^= b as u32;
        for _ in 0..8 {
            let mask = (crc & 1).wrapping_neg();
            crc = (crc >> 1) ^ (0xedb8_8320 & mask);
        }
    }
    crc
}

fn adler32(data: &[u8]) -> u32 {
    const MOD: u32 = 65_521;
    let mut s1 = 1u32;
    let mut s2 = 0u32;
    for &b in data {
        s1 = (s1 + b as u32) % MOD;
        s2 = (s2 + s1) % MOD;
    }
    (s2 << 16) | s1
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn png_encoding_has_valid_structure_and_crc() {
        let rgba = vec![
            255, 0, 0, 255, // red
            0, 255, 0, 255, // green
            0, 0, 255, 255, // blue
            255, 255, 255, 255, // white
        ];
        let png = encode_rgba_png(2, 2, &rgba);
        assert_eq!(&png[0..8], &[137, 80, 78, 71, 13, 10, 26, 10]);
        assert_eq!(&png[12..16], b"IHDR");
        let w = u32::from_be_bytes(png[16..20].try_into().unwrap());
        let h = u32::from_be_bytes(png[20..24].try_into().unwrap());
        assert_eq!((w, h), (2, 2));
        assert!(png.windows(4).any(|w| w == b"IDAT"));
        assert_eq!(&png[png.len() - 8..png.len() - 4], b"IEND");
    }

    #[test]
    fn selection_confirm_requires_non_empty_rect() {
        let mut st = ScreenshotState::new();
        st.open();
        assert!(!st.confirm_capture());

        st.start_drag((100.0, 100.0), (1920, 1080));
        st.update_drag((250.0, 200.0), (1920, 1080));
        st.finish_drag();
        assert!(st.confirm_capture());
        assert!(!st.active);
        let cap = st.pending_capture.expect("pending_capture should be set");
        assert_eq!((cap.loc.x, cap.loc.y, cap.size.w, cap.size.h), (100, 100, 150, 100));
    }

    #[test]
    fn utc_timestamp_epoch_and_known_date() {
        assert_eq!(format_utc_timestamp(0), (1970, 1, 1, 0, 0, 0));
        // 2026-12-28 14:21:03 UTC = 1798467663
        assert_eq!(format_utc_timestamp(1_798_467_663), (2026, 12, 28, 14, 21, 3));
    }
}
