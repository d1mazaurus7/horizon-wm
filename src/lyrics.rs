use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

use tracing::{debug, warn};
use zbus::blocking::Connection;
use zbus::zvariant::{OwnedValue, Value};

/// Single word cue in milliseconds from track start.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WordCue {
    pub start_ms: u64,
    pub end_ms: u64,
    pub word: String,
}

/// A single lyric line containing word-level cues.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LineCue {
    pub start_ms: u64,
    pub end_ms: u64,
    pub words: Vec<WordCue>,
}

/// Apple Music-style split of the active line into words with smooth per-word transition.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct LyricsDisplay {
    pub playing: bool,
    pub words: Vec<String>,
    pub active_word_idx: usize,
    /// Quantized smooth transition progress (0..=255) for `active_word_idx`.
    pub active_word_progress: u8,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct TrackKey {
    artist: String,
    title: String,
    album: String,
    length_ms: u64,
    url: String,
}

#[derive(Debug, Default)]
struct LyricsSharedState {
    playing: bool,
    rate: f64,
    base_pos_ms: u64,
    pos_updated_at: Option<Instant>,
    track: Option<TrackKey>,
    lines: Vec<LineCue>,
}

/// Background service that tracks MPRIS2 playback position and resolves word-by-word synced lyrics.
pub struct LyricsService {
    shared: Arc<Mutex<LyricsSharedState>>,
}

impl LyricsService {
    pub fn new() -> Self {
        let shared = Arc::new(Mutex::new(LyricsSharedState {
            playing: false,
            rate: 1.0,
            base_pos_ms: 0,
            pos_updated_at: None,
            track: None,
            lines: Vec::new(),
        }));

        let worker_shared = Arc::clone(&shared);
        if let Err(err) = thread::Builder::new()
            .name("horizon-lyrics".to_string())
            .spawn(move || run_mpris_loop(worker_shared))
        {
            warn!(error = ?err, "lyrics: failed to spawn MPRIS worker thread");
        }

        Self { shared }
    }

    /// Returns the active line words, active word index, and smooth transition progress.
    pub fn current_display(&self) -> LyricsDisplay {
        let guard = match self.shared.lock() {
            Ok(g) => g,
            Err(_) => return LyricsDisplay::default(),
        };

        if guard.track.is_none() {
            return LyricsDisplay::default();
        }
        if guard.lines.is_empty() {
            return LyricsDisplay {
                playing: guard.playing,
                ..Default::default()
            };
        }

        let pos_ms = if guard.playing {
            let elapsed_ms = guard
                .pos_updated_at
                .map(|t| t.elapsed().as_secs_f64() * 1000.0 * guard.rate.max(0.1))
                .unwrap_or(0.0);
            guard.base_pos_ms.saturating_add(elapsed_ms.round() as u64)
        } else {
            guard.base_pos_ms
        };

        lookup_display_at(&guard.lines, pos_ms, guard.playing)
    }
}

impl Default for LyricsService {
    fn default() -> Self {
        Self::new()
    }
}

/// Binary-searches the active line and computes smooth transition progress for the active word.
pub fn lookup_display_at(lines: &[LineCue], pos_ms: u64, playing: bool) -> LyricsDisplay {
    if lines.is_empty() {
        return LyricsDisplay {
            playing,
            ..Default::default()
        };
    }
    let idx = lines.partition_point(|l| l.start_ms <= pos_ms);
    if idx == 0 {
        return LyricsDisplay {
            playing,
            ..Default::default()
        };
    }
    let line = &lines[idx - 1];
    if pos_ms >= line.end_ms || line.words.is_empty() {
        return LyricsDisplay {
            playing,
            ..Default::default()
        };
    }

    let word_idx = line
        .words
        .partition_point(|w| w.start_ms <= pos_ms)
        .saturating_sub(1);
    let cue = &line.words[word_idx];
    let fade_ms = (cue.end_ms.saturating_sub(cue.start_ms)).clamp(140, 260);
    let raw_t = ((pos_ms.saturating_sub(cue.start_ms)) as f32 / fade_ms as f32).clamp(0.0, 1.0);
    let smooth = raw_t * raw_t * (3.0 - 2.0 * raw_t);
    let step = (smooth * 16.0).round() as u8;
    let progress = if step >= 16 { 255 } else { step * 16 };

    LyricsDisplay {
        playing,
        words: line.words.iter().map(|w| w.word.clone()).collect(),
        active_word_idx: word_idx,
        active_word_progress: progress,
    }
}

fn run_mpris_loop(shared: Arc<Mutex<LyricsSharedState>>) {
    let mut conn: Option<Connection> = None;
    let mut last_fetched_track: Option<TrackKey> = None;
    let fetch_in_flight = Arc::new(Mutex::new(false));

    loop {
        if conn.is_none() {
            match Connection::session() {
                Ok(c) => conn = Some(c),
                Err(_) => {
                    thread::sleep(Duration::from_secs(2));
                    continue;
                }
            }
        }

        let Some(ref bus) = conn else {
            thread::sleep(Duration::from_secs(1));
            continue;
        };

        match poll_active_player(bus) {
            Some(snapshot) => {
                let track_changed = last_fetched_track.as_ref() != Some(&snapshot.track);
                if let Ok(mut guard) = shared.lock() {
                    guard.playing = snapshot.playing;
                    guard.rate = snapshot.rate;
                    guard.base_pos_ms = snapshot.position_ms;
                    guard.pos_updated_at = Some(Instant::now());
                    if track_changed {
                        guard.track = Some(snapshot.track.clone());
                        guard.lines.clear();
                    }
                }

                if track_changed {
                    let already_fetching = fetch_in_flight
                        .lock()
                        .map(|g| *g)
                        .unwrap_or(false);
                    if !already_fetching {
                        last_fetched_track = Some(snapshot.track.clone());
                        if let Ok(mut f) = fetch_in_flight.lock() {
                            *f = true;
                        }
                        let shared_clone = Arc::clone(&shared);
                        let flight_clone = Arc::clone(&fetch_in_flight);
                        let track_clone = snapshot.track;
                        let embedded = snapshot.embedded_lrc;
                        let _ = thread::Builder::new()
                            .name("horizon-lyrics-fetch".to_string())
                            .spawn(move || {
                                let lines = resolve_lyrics_for_track(&track_clone, embedded.as_deref());
                                if let Ok(mut guard) = shared_clone.lock() {
                                    if guard.track.as_ref() == Some(&track_clone) {
                                        guard.lines = lines;
                                    }
                                }
                                if let Ok(mut f) = flight_clone.lock() {
                                    *f = false;
                                }
                            });
                    }
                }
            }
            None => {
                if let Ok(mut guard) = shared.lock() {
                    guard.playing = false;
                    guard.track = None;
                    guard.lines.clear();
                }
                last_fetched_track = None;
            }
        }

        thread::sleep(Duration::from_millis(250));
    }
}

struct MprisSnapshot {
    track: TrackKey,
    playing: bool,
    rate: f64,
    position_ms: u64,
    embedded_lrc: Option<String>,
}

fn poll_active_player(bus: &Connection) -> Option<MprisSnapshot> {
    let dbus_proxy = zbus::blocking::fdo::DBusProxy::new(bus).ok()?;
    let names = dbus_proxy.list_names().ok()?;

    let mut fallback: Option<MprisSnapshot> = None;
    for name in names {
        let s = name.as_str();
        if !s.starts_with("org.mpris.MediaPlayer2.") {
            continue;
        }
        if let Some(snap) = read_player_snapshot(bus, s) {
            if snap.playing {
                return Some(snap);
            }
            if fallback.is_none() {
                fallback = Some(snap);
            }
        }
    }
    fallback
}

fn read_player_snapshot(bus: &Connection, dest: &str) -> Option<MprisSnapshot> {
    let proxy = zbus::blocking::Proxy::new(
        bus,
        dest,
        "/org/mpris/MediaPlayer2",
        "org.mpris.MediaPlayer2.Player",
    )
    .ok()?;

    let status: String = proxy.get_property("PlaybackStatus").ok()?;
    let playing = status == "Playing";
    let rate: f64 = proxy.get_property("Rate").unwrap_or(1.0);
    let pos_us: i64 = proxy.get_property("Position").unwrap_or(0);
    let position_ms = (pos_us.max(0) as u64) / 1000;

    let metadata: HashMap<String, OwnedValue> = proxy.get_property("Metadata").ok()?;
    let title = extract_string(&metadata, "xesam:title")?;
    if title.trim().is_empty() {
        return None;
    }
    let artist = extract_artist(&metadata).unwrap_or_default();
    let album = extract_string(&metadata, "xesam:album").unwrap_or_default();
    let url = extract_string(&metadata, "xesam:url").unwrap_or_default();
    let embedded_lrc = extract_string(&metadata, "xesam:asText");
    let length_ms = extract_i64_or_u64(&metadata, "mpris:length")
        .map(|us| us / 1000)
        .unwrap_or(0);

    Some(MprisSnapshot {
        track: TrackKey {
            artist,
            title,
            album,
            length_ms,
            url,
        },
        playing,
        rate,
        position_ms,
        embedded_lrc,
    })
}

fn extract_string(map: &HashMap<String, OwnedValue>, key: &str) -> Option<String> {
    let val = map.get(key)?;
    match &**val {
        Value::Str(s) => Some(s.as_str().to_string()),
        _ => None,
    }
}

fn extract_artist(map: &HashMap<String, OwnedValue>) -> Option<String> {
    let val = map.get("xesam:artist")?;
    match &**val {
        Value::Array(arr) => {
            let parts: Vec<String> = arr
                .iter()
                .filter_map(|v| match v {
                    Value::Str(s) => Some(s.as_str().to_string()),
                    _ => None,
                })
                .filter(|s| !s.trim().is_empty())
                .collect();
            if parts.is_empty() {
                None
            } else {
                Some(parts.join(", "))
            }
        }
        Value::Str(s) => Some(s.as_str().to_string()),
        _ => None,
    }
}

fn extract_i64_or_u64(map: &HashMap<String, OwnedValue>, key: &str) -> Option<u64> {
    let val = map.get(key)?;
    match &**val {
        Value::I64(n) => Some((*n).max(0) as u64),
        Value::U64(n) => Some(*n),
        Value::I32(n) => Some((*n).max(0) as u64),
        Value::U32(n) => Some(*n as u64),
        _ => None,
    }
}

fn resolve_lyrics_for_track(track: &TrackKey, embedded_lrc: Option<&str>) -> Vec<LineCue> {
    if let Some(raw) = embedded_lrc {
        let lines = parse_lrc_to_lines(raw);
        if !lines.is_empty() {
            return lines;
        }
    }

    if let Some(sidecar) = find_sidecar_lrc(&track.url) {
        if let Ok(raw) = fs::read_to_string(&sidecar) {
            let lines = parse_lrc_to_lines(&raw);
            if !lines.is_empty() {
                debug!(path = ?sidecar, "lyrics: loaded sidecar .lrc");
                return lines;
            }
        }
    }

    if let Some(cache_path) = lyrics_cache_path(track) {
        if let Ok(raw) = fs::read_to_string(&cache_path) {
            let lines = parse_lrc_to_lines(&raw);
            if !lines.is_empty() {
                debug!(path = ?cache_path, "lyrics: loaded cached .lrc");
                return lines;
            }
        }

        if let Some(fetched) = fetch_lrclib(track) {
            let lines = parse_lrc_to_lines(&fetched);
            if !lines.is_empty() {
                if let Some(parent) = cache_path.parent() {
                    let _ = fs::create_dir_all(parent);
                }
                let _ = fs::write(&cache_path, &fetched);
                debug!(artist = %track.artist, title = %track.title, count = lines.len(), "lyrics: fetched from lrclib");
                return lines;
            }
        }
    }

    Vec::new()
}

fn find_sidecar_lrc(url: &str) -> Option<PathBuf> {
    let path_str = url.strip_prefix("file://")?;
    let path = Path::new(path_str);
    let lrc = path.with_extension("lrc");
    if lrc.is_file() {
        Some(lrc)
    } else {
        None
    }
}

fn lyrics_cache_path(track: &TrackKey) -> Option<PathBuf> {
    let home = std::env::var_os("HOME")?;
    let mut dir = PathBuf::from(home);
    dir.push(".cache");
    dir.push("horizon");
    dir.push("lyrics");
    let raw_name = if track.artist.is_empty() {
        track.title.clone()
    } else {
        format!("{} - {}", track.artist, track.title)
    };
    let safe: String = raw_name
        .chars()
        .map(|c| match c {
            '/' | '\\' | ':' | '*' | '?' | '"' | '<' | '>' | '|' => '_',
            _ => c,
        })
        .collect();
    dir.push(format!("{safe}.lrc"));
    Some(dir)
}

fn fetch_lrclib(track: &TrackKey) -> Option<String> {
    let mut cmd = Command::new("curl");
    cmd.args(["-sG", "--max-time", "5", "https://lrclib.net/api/get"]);
    cmd.arg("--data-urlencode")
        .arg(format!("track_name={}", track.title));
    if !track.artist.is_empty() {
        cmd.arg("--data-urlencode")
            .arg(format!("artist_name={}", track.artist));
    }
    if !track.album.is_empty() {
        cmd.arg("--data-urlencode")
            .arg(format!("album_name={}", track.album));
    }
    if track.length_ms > 0 {
        cmd.arg("--data-urlencode")
            .arg(format!("duration={}", track.length_ms / 1000));
    }

    let out = cmd.output().ok()?;
    if !out.status.success() {
        return None;
    }
    let json: serde_json::Value = serde_json::from_slice(&out.stdout).ok()?;
    json.get("syncedLyrics")
        .and_then(|v| v.as_str())
        .map(|s| s.to_string())
        .filter(|s| !s.trim().is_empty())
}

/// Parses standard LRC (`[mm:ss.xx]`) and enhanced word-level LRC (`<mm:ss.xx>`) into line cues.
pub fn parse_lrc_to_lines(lrc: &str) -> Vec<LineCue> {
    struct LineEntry {
        start_ms: u64,
        text: String,
    }

    let mut raw_lines = Vec::new();
    for raw_line in lrc.lines() {
        let mut rest = raw_line.trim();
        let mut timestamps = Vec::new();
        while let Some(after_open) = rest.strip_prefix('[') {
            let Some(close_idx) = after_open.find(']') else {
                break;
            };
            let tag = &after_open[..close_idx];
            if let Some(ms) = parse_timestamp_ms(tag) {
                timestamps.push(ms);
                rest = after_open[close_idx + 1..].trim_start();
            } else {
                timestamps.clear();
                break;
            }
        }
        if timestamps.is_empty() {
            continue;
        }
        for ts in timestamps {
            raw_lines.push(LineEntry {
                start_ms: ts,
                text: rest.to_string(),
            });
        }
    }

    raw_lines.sort_by_key(|l| l.start_ms);

    let mut lines = Vec::new();
    for i in 0..raw_lines.len() {
        let line = &raw_lines[i];
        let trimmed = line.text.trim();
        if trimmed.is_empty() {
            continue;
        }
        let next_start = raw_lines
            .get(i + 1)
            .map(|n| n.start_ms)
            .unwrap_or_else(|| line.start_ms.saturating_add(4500));
        if next_start <= line.start_ms {
            continue;
        }

        if let Some(inline_cues) = parse_inline_word_timestamps(trimmed, line.start_ms, next_start) {
            let end_ms = inline_cues.last().map(|w| w.end_ms).unwrap_or(next_start);
            lines.push(LineCue {
                start_ms: line.start_ms,
                end_ms,
                words: inline_cues,
            });
            continue;
        }

        let words_str: Vec<&str> = trimmed.split_whitespace().collect();
        if words_str.is_empty() {
            continue;
        }

        let raw_span = next_start - line.start_ms;
        let natural_cap = ((words_str.len() as u64) * 650).max(1200);
        let span_ms = raw_span.min(natural_cap);

        let weights: Vec<u64> = words_str
            .iter()
            .map(|w| (w.chars().count() as u64).max(2))
            .collect();
        let total_weight: u64 = weights.iter().sum::<u64>().max(1);

        let mut acc_weight = 0u64;
        let mut words = Vec::with_capacity(words_str.len());
        for (idx, word) in words_str.iter().enumerate() {
            let start_ms = line.start_ms + (span_ms * acc_weight) / total_weight;
            acc_weight += weights[idx];
            let end_ms = line.start_ms + (span_ms * acc_weight) / total_weight;
            words.push(WordCue {
                start_ms,
                end_ms: end_ms.max(start_ms + 1),
                word: (*word).to_string(),
            });
        }

        lines.push(LineCue {
            start_ms: line.start_ms,
            end_ms: line.start_ms + span_ms,
            words,
        });
    }

    lines
}

fn parse_inline_word_timestamps(text: &str, line_start: u64, next_line_start: u64) -> Option<Vec<WordCue>> {
    if !text.contains('<') {
        return None;
    }

    let mut raw_tokens: Vec<(Option<u64>, String)> = Vec::new();
    let mut rest = text;
    let mut current_ts: Option<u64> = None;

    while !rest.is_empty() {
        if let Some(lt) = rest.find('<') {
            let before = rest[..lt].trim();
            if !before.is_empty() {
                for w in before.split_whitespace() {
                    raw_tokens.push((current_ts, w.to_string()));
                }
            }
            let after_lt = &rest[lt + 1..];
            if let Some(gt) = after_lt.find('>') {
                let tag = &after_lt[..gt];
                if let Some(ms) = parse_timestamp_ms(tag) {
                    current_ts = Some(ms);
                    rest = &after_lt[gt + 1..];
                    continue;
                }
            }
            // Malformed '<', fall back to standard line splitting.
            return None;
        } else {
            for w in rest.split_whitespace() {
                raw_tokens.push((current_ts, w.to_string()));
            }
            break;
        }
    }

    if raw_tokens.is_empty() || raw_tokens.iter().all(|(ts, _)| ts.is_none()) {
        return None;
    }

    let mut cues = Vec::with_capacity(raw_tokens.len());
    for i in 0..raw_tokens.len() {
        let start_ms = raw_tokens[i].0.unwrap_or(line_start);
        let end_ms = raw_tokens
            .get(i + 1)
            .and_then(|(ts, _)| *ts)
            .unwrap_or(next_line_start)
            .min(start_ms.saturating_add(1500))
            .max(start_ms + 1);
        cues.push(WordCue {
            start_ms,
            end_ms,
            word: raw_tokens[i].1.clone(),
        });
    }
    Some(cues)
}

fn parse_timestamp_ms(tag: &str) -> Option<u64> {
    let (min_str, sec_str) = tag.trim().split_once(':')?;
    let mins: u64 = min_str.parse().ok()?;
    let (secs_part, frac_part) = match sec_str.split_once('.') {
        Some((s, f)) => (s, Some(f)),
        None => (sec_str, None),
    };
    let secs: u64 = secs_part.parse().ok()?;
    let millis: u64 = match frac_part {
        Some(f) if f.len() >= 3 => f[..3].parse().ok()?,
        Some(f) if f.len() == 2 => f.parse::<u64>().ok()? * 10,
        Some(f) if f.len() == 1 => f.parse::<u64>().ok()? * 100,
        _ => 0,
    };
    Some(mins * 60_000 + secs * 1000 + millis)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_standard_lrc_into_apple_music_display() {
        let lrc = "\
[ti:Test Song]
[00:01.00] When we ride, when we pull up
[00:04.00] Next line
";
        let lines = parse_lrc_to_lines(lrc);
        assert_eq!(lines.len(), 2);
        assert_eq!(lines[0].words.len(), 7);

        let d0 = lookup_display_at(&lines, 1050, true);
        assert!(d0.playing);
        assert_eq!(d0.active_word_idx, 0);
        assert_eq!(d0.words, vec!["When", "we", "ride,", "when", "we", "pull", "up"]);

        let d_next = lookup_display_at(&lines, 4500, true);
        assert_eq!(d_next.active_word_idx, 0);
        assert_eq!(d_next.words, vec!["Next", "line"]);

        let d_idle = lookup_display_at(&lines, 500, true);
        assert!(d_idle.playing);
        assert!(d_idle.words.is_empty());

        let d_paused = lookup_display_at(&lines, 500, false);
        assert!(!d_paused.playing);
        assert!(d_paused.words.is_empty());
    }

    #[test]
    fn parses_enhanced_inline_word_lrc() {
        let lrc = "[00:10.00] <00:10.00> One <00:10.25> two <00:10.50> three\n[00:11.00] End";
        let lines = parse_lrc_to_lines(lrc);
        assert_eq!(lines.len(), 2);
        let d0 = lookup_display_at(&lines, 10100, true);
        assert_eq!(d0.active_word_idx, 0);
        assert_eq!(d0.words, vec!["One", "two", "three"]);

        let d1 = lookup_display_at(&lines, 10300, true);
        assert_eq!(d1.active_word_idx, 1);

        let d2 = lookup_display_at(&lines, 10800, true);
        assert_eq!(d2.active_word_idx, 2);
        assert_eq!(d2.active_word_progress, 255);
    }
}
