use std::{
    fs,
    path::PathBuf,
    time::{Instant, SystemTime},
};

use serde::{Deserialize, Serialize};
use smithay::input::keyboard::{keysyms, Keysym, ModifiersState};
use tracing::{error, info, warn};

/// Modifier key acting as the compositor's `Super` key.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum SuperKey {
    #[serde(alias = "win", alias = "mod4", alias = "logo")]
    Super,
    Alt,
    Ctrl,
}

impl Default for SuperKey {
    fn default() -> Self {
        Self::Super
    }
}

impl SuperKey {
    pub fn is_pressed(self, mods: &ModifiersState) -> bool {
        match self {
            Self::Super => mods.logo,
            Self::Alt => mods.alt,
            Self::Ctrl => mods.ctrl,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct BorderConfig {
    pub width: i32,
    pub active_color: String,
    pub inactive_color: String,
}

impl Default for BorderConfig {
    fn default() -> Self {
        Self {
            width: 2,
            active_color: "#7aa2f7".to_string(),
            inactive_color: "#414868".to_string(),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct InertiaConfig {
    pub enabled: bool,
    pub strength: f64,
    pub friction: f64,
}

impl Default for InertiaConfig {
    fn default() -> Self {
        Self {
            enabled: true,
            strength: 1.15,
            friction: 2.5,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct AnimationConfig {
    pub enabled: bool,
    pub speed: f64,
}

impl Default for AnimationConfig {
    fn default() -> Self {
        Self {
            enabled: true,
            speed: 1.0,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct KeyboardConfig {
    pub layout: String,
    pub variant: String,
    pub model: String,
    pub options: String,
    pub repeat_delay: i32,
    pub repeat_rate: i32,
}

impl Default for KeyboardConfig {
    fn default() -> Self {
        Self {
            layout: "us,ru".to_string(),
            variant: String::new(),
            model: String::new(),
            options: "grp:alt_shift_toggle".to_string(),
            repeat_delay: 200,
            repeat_rate: 25,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct KeybindsConfig {
    pub terminal_cmd: String,
    pub launcher_cmd: String,
    pub spawn_terminal: String,
    pub spawn_launcher: String,
    pub close_window: String,
    pub toggle_fullscreen: String,
    pub zoom_in: String,
    pub zoom_out: String,
    pub zoom_reset: String,
    pub volume_up: String,
    pub volume_down: String,
    pub volume_mute: String,
    pub volume_step: i32,
    pub screenshot: String,
    pub quit: String,
}

impl Default for KeybindsConfig {
    fn default() -> Self {
        Self {
            terminal_cmd: "foot".to_string(),
            launcher_cmd: "internal".to_string(),
            spawn_terminal: "Super+Q".to_string(),
            spawn_launcher: "Super+Space".to_string(),
            close_window: "Super+C".to_string(),
            toggle_fullscreen: "Super+F".to_string(),
            zoom_in: "Super+Equal".to_string(),
            zoom_out: "Super+Minus".to_string(),
            zoom_reset: "Super+0".to_string(),
            volume_up: "XF86AudioRaiseVolume".to_string(),
            volume_down: "XF86AudioLowerVolume".to_string(),
            volume_mute: "XF86AudioMute".to_string(),
            volume_step: 5,
            screenshot: "Print".to_string(),
            quit: "Super+Escape".to_string(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct GlassConfig {
    pub enabled: bool,
    pub corner_radius: Option<f32>,
    pub border_width: Option<f32>,
    pub shadow_opacity: Option<f32>,
    pub shadow_radius: Option<f32>,
}

impl Default for GlassConfig {
    fn default() -> Self {
        Self {
            enabled: true,
            corner_radius: None,
            border_width: None,
            shadow_opacity: None,
            shadow_radius: None,
        }
    }
}

/// Top-level Horizon-WM configuration (`~/.config/horizon/config.toml`).
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct HorizonConfig {
    pub super_key: SuperKey,
    pub prefer_no_csd: bool,
    pub corner_radius: i32,
    pub border: BorderConfig,
    pub inertia: InertiaConfig,
    pub animations: AnimationConfig,
    pub keyboard: KeyboardConfig,
    pub keybinds: KeybindsConfig,
    pub glass: GlassConfig,
    pub screenshot_dir: String,
}

impl Default for HorizonConfig {
    fn default() -> Self {
        Self {
            super_key: SuperKey::default(),
            prefer_no_csd: true,
            corner_radius: 10,
            border: BorderConfig::default(),
            inertia: InertiaConfig::default(),
            animations: AnimationConfig::default(),
            keyboard: KeyboardConfig::default(),
            keybinds: KeybindsConfig::default(),
            glass: GlassConfig::default(),
            screenshot_dir: "~/Pictures/Screenshots".to_string(),
        }
    }
}

/// Parsed keybinding matcher.
#[derive(Debug, Clone)]
pub struct ParsedKeybind {
    need_super: bool,
    need_shift: bool,
    need_ctrl: bool,
    need_alt: bool,
    keysym: u32,
}

impl ParsedKeybind {
    pub fn parse(spec: &str) -> Option<Self> {
        let mut need_super = false;
        let mut need_shift = false;
        let mut need_ctrl = false;
        let mut need_alt = false;
        let mut key_part: Option<&str> = None;

        for part in spec.split('+').map(str::trim).filter(|s| !s.is_empty()) {
            match part.to_ascii_lowercase().as_str() {
                "super" | "logo" | "win" | "mod4" => need_super = true,
                "shift" => need_shift = true,
                "ctrl" | "control" => need_ctrl = true,
                "alt" | "mod1" => need_alt = true,
                _ => key_part = Some(part),
            }
        }

        let keysym = parse_keysym(key_part?)?;
        Some(Self {
            need_super,
            need_shift,
            need_ctrl,
            need_alt,
            keysym,
        })
    }

    pub fn matches(&self, mods: &ModifiersState, sym: Keysym, super_key: SuperKey) -> bool {
        if self.need_super != super_key.is_pressed(mods) {
            return false;
        }
        if self.need_shift != mods.shift {
            return false;
        }
        if super_key != SuperKey::Ctrl && self.need_ctrl != mods.ctrl {
            return false;
        }
        if super_key != SuperKey::Alt && self.need_alt != mods.alt {
            return false;
        }
        sym.raw() == self.keysym
            || to_lower_ascii_keysym(sym.raw()) == to_lower_ascii_keysym(self.keysym)
    }
}

fn to_lower_ascii_keysym(raw: u32) -> u32 {
    if (b'A' as u32..=b'Z' as u32).contains(&raw) {
        raw + 32
    } else {
        raw
    }
}

fn parse_keysym(name: &str) -> Option<u32> {
    let lower = name.to_ascii_lowercase();
    match lower.as_str() {
        "space" => Some(keysyms::KEY_space),
        "escape" | "esc" => Some(keysyms::KEY_Escape),
        "return" | "enter" => Some(keysyms::KEY_Return),
        "tab" => Some(keysyms::KEY_Tab),
        "backspace" => Some(keysyms::KEY_BackSpace),
        "equal" | "=" | "plus" => Some(keysyms::KEY_equal),
        "minus" | "-" => Some(keysyms::KEY_minus),
        "left" => Some(keysyms::KEY_Left),
        "right" => Some(keysyms::KEY_Right),
        "up" => Some(keysyms::KEY_Up),
        "xf86audioraisevolume" | "volumeup" => Some(keysyms::KEY_XF86AudioRaiseVolume),
        "xf86audiolowervolume" | "volumedown" => Some(keysyms::KEY_XF86AudioLowerVolume),
        "xf86audiomute" | "volumemute" => Some(keysyms::KEY_XF86AudioMute),
        "xf86audiomicmute" | "micmute" => Some(keysyms::KEY_XF86AudioMicMute),
        "print" | "printscreen" | "sys_req" | "sysreq" => Some(keysyms::KEY_Print),
        "down" => Some(keysyms::KEY_Down),
        _ => {
            let mut chars = lower.chars();
            let ch = chars.next()?;
            if chars.next().is_none() && ch.is_ascii() {
                Some(ch as u32)
            } else {
                None
            }
        }
    }
}

/// Parses `#RRGGBB` or `#RRGGBBAA` into `[r, g, b, a]`.
pub fn parse_hex_color(hex: &str, fallback: [u8; 4]) -> [u8; 4] {
    let s = hex.trim().trim_start_matches('#');
    match s.len() {
        6 => {
            if let (Ok(r), Ok(g), Ok(b)) = (
                u8::from_str_radix(&s[0..2], 16),
                u8::from_str_radix(&s[2..4], 16),
                u8::from_str_radix(&s[4..6], 16),
            ) {
                return [r, g, b, 255];
            }
        }
        8 => {
            if let (Ok(r), Ok(g), Ok(b), Ok(a)) = (
                u8::from_str_radix(&s[0..2], 16),
                u8::from_str_radix(&s[2..4], 16),
                u8::from_str_radix(&s[4..6], 16),
                u8::from_str_radix(&s[6..8], 16),
            ) {
                return [r, g, b, a];
            }
        }
        _ => {}
    }
    fallback
}

/// Watches `~/.config/horizon/config.toml` and hot-reloads changes.
pub struct ConfigWatcher {
    path: PathBuf,
    last_modified: Option<SystemTime>,
    last_check: Instant,
}

impl ConfigWatcher {
    pub fn init() -> (Self, HorizonConfig) {
        let path = config_file_path();
        if !path.exists() {
            if let Some(parent) = path.parent() {
                let _ = fs::create_dir_all(parent);
            }
            let default_cfg = HorizonConfig::default();
            if let Ok(toml_str) = toml::to_string_pretty(&default_cfg) {
                if let Err(err) = fs::write(&path, toml_str) {
                    warn!(path = %path.display(), error = %err, "Failed to write default config");
                } else {
                    info!(path = %path.display(), "Created default config.toml");
                }
            }
        }

        let cfg = load_config_from(&path).unwrap_or_default();
        let last_modified = fs::metadata(&path).and_then(|m| m.modified()).ok();
        info!(path = %path.display(), "Loaded Horizon-WM config");

        (
            Self {
                path,
                last_modified,
                last_check: Instant::now(),
            },
            cfg,
        )
    }

    /// Checks for file modification every ~300 ms and returns a newly parsed config if changed.
    pub fn poll_reload(&mut self) -> Option<HorizonConfig> {
        let now = Instant::now();
        if now.duration_since(self.last_check).as_millis() < 300 {
            return None;
        }
        self.last_check = now;

        let modified = fs::metadata(&self.path).and_then(|m| m.modified()).ok()?;
        if Some(modified) == self.last_modified {
            return None;
        }
        self.last_modified = Some(modified);

        match load_config_from(&self.path) {
            Ok(cfg) => {
                info!(path = %self.path.display(), "Hot-reloaded config.toml");
                Some(cfg)
            }
            Err(err) => {
                error!(path = %self.path.display(), error = %err, "Failed to parse config.toml");
                None
            }
        }
    }
}

fn config_file_path() -> PathBuf {
    if let Ok(home) = std::env::var("HOME") {
        PathBuf::from(home).join(".config/horizon/config.toml")
    } else {
        PathBuf::from("config.toml")
    }
}

fn load_config_from(path: &PathBuf) -> Result<HorizonConfig, String> {
    let content = fs::read_to_string(path).map_err(|e| e.to_string())?;
    toml::from_str(&content).map_err(|e| e.to_string())
}
