use std::{
    collections::BTreeMap,
    fs,
    path::PathBuf,
    time::{Instant, SystemTime},
};

use serde::{Deserialize, Serialize};
use smithay::input::keyboard::{keysyms, xkb, Keysym, ModifiersState};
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

/// Color source for window borders.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum BorderColorMode {
    #[default]
    Custom,
    Matugen,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct BorderConfig {
    pub width: i32,
    #[serde(alias = "theme")]
    pub mode: BorderColorMode,
    pub active_color: String,
    pub inactive_color: String,
}

impl Default for BorderConfig {
    fn default() -> Self {
        Self {
            width: 2,
            mode: BorderColorMode::Custom,
            active_color: "#7aa2f7".to_string(),
            inactive_color: "#414868".to_string(),
        }
    }
}

impl BorderConfig {
    /// Resolves `(active_color, inactive_color)` as RGBA bytes, using `matugen` palette when configured.
    pub fn resolve_colors(&self, matugen_active: [u8; 4], matugen_inactive: [u8; 4]) -> ([u8; 4], [u8; 4]) {
        let use_matugen = self.mode == BorderColorMode::Matugen;
        let active = if use_matugen || self.active_color.trim().eq_ignore_ascii_case("matugen") {
            matugen_active
        } else {
            parse_hex_color(&self.active_color, [122, 162, 247, 255])
        };
        let inactive = if use_matugen || self.inactive_color.trim().eq_ignore_ascii_case("matugen") {
            matugen_inactive
        } else {
            parse_hex_color(&self.inactive_color, [65, 72, 104, 255])
        };
        (active, inactive)
    }
}

/// Configuration for window drop shadows (`[shadow]`).
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct ShadowConfig {
    /// Enable or disable window drop shadows.
    pub enabled: bool,
    /// Shadow opacity/strength for the focused window (`0.0..=1.0`).
    #[serde(alias = "opacity", alias = "alpha")]
    pub strength: f32,
    /// Optional shadow opacity/strength for unfocused windows (`0.0..=1.0`).
    /// When omitted, scales `strength` by `0.65`.
    #[serde(alias = "inactive_opacity")]
    pub inactive_strength: Option<f32>,
    /// Shadow blur softness radius in logical pixels.
    #[serde(alias = "blur_radius", alias = "softness")]
    pub blur: f32,
    /// Shadow spread/expansion in logical pixels (negative values shrink).
    #[serde(alias = "size", alias = "amount")]
    pub spread: f32,
    /// Horizontal shadow offset in logical pixels.
    pub offset_x: f32,
    /// Vertical shadow offset in logical pixels.
    pub offset_y: f32,
    /// Shadow color (`#RRGGBB`, `#RRGGBBAA`, or `"matugen"`).
    pub color: String,
    /// Optional shadow color for unfocused windows (`#RRGGBB`, `#RRGGBBAA`, or `"matugen"`).
    pub inactive_color: Option<String>,
}

impl Default for ShadowConfig {
    fn default() -> Self {
        Self {
            enabled: true,
            strength: 0.45,
            inactive_strength: None,
            blur: 24.0,
            spread: 4.0,
            offset_x: 0.0,
            offset_y: 8.0,
            color: "#000000".to_string(),
            inactive_color: None,
        }
    }
}

impl ShadowConfig {
    /// Resolves `(color_rgba, effective_strength)` for an active or inactive window.
    pub fn resolve(&self, is_active: bool, matugen_shadow: [u8; 4]) -> ([u8; 4], f32) {
        let strength = if is_active {
            self.strength
        } else {
            self.inactive_strength.unwrap_or(self.strength * 0.65)
        }
        .clamp(0.0, 1.0);

        let color_str = if is_active {
            self.color.as_str()
        } else {
            self.inactive_color.as_deref().unwrap_or(&self.color)
        };

        let rgba = if color_str.trim().eq_ignore_ascii_case("matugen") {
            matugen_shadow
        } else {
            parse_hex_color(color_str, [0, 0, 0, 255])
        };

        let effective_alpha = ((rgba[3] as f32 / 255.0) * strength).clamp(0.0, 1.0);
        ([rgba[0], rgba[1], rgba[2], 255], effective_alpha)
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
    pub volume_step: i32,
}

impl Default for KeybindsConfig {
    fn default() -> Self {
        Self {
            terminal_cmd: "foot".to_string(),
            launcher_cmd: "internal".to_string(),
            volume_step: 5,
        }
    }
}

pub fn default_binds() -> BTreeMap<String, String> {
    let mut binds = BTreeMap::new();
    binds.insert("Super+Q".to_string(), "spawn-terminal".to_string());
    binds.insert("Super+Space".to_string(), "spawn-launcher".to_string());
    binds.insert("Super+C".to_string(), "close-window".to_string());
    binds.insert("Super+F".to_string(), "toggle-fullscreen".to_string());
    binds.insert(
        "XF86AudioRaiseVolume".to_string(),
        "volume-up".to_string(),
    );
    binds.insert(
        "XF86AudioLowerVolume".to_string(),
        "volume-down".to_string(),
    );
    binds.insert("XF86AudioMute".to_string(), "volume-mute".to_string());
    binds.insert("Super+Shift+T".to_string(), "mode-tiling".to_string());
    binds.insert("Super+Shift+I".to_string(), "mode-canvas".to_string());
    binds.insert("Super+Left".to_string(), "focus-left".to_string());
    binds.insert("Super+Right".to_string(), "focus-right".to_string());
    binds.insert("Print".to_string(), "screenshot".to_string());
    binds.insert("Super+Escape".to_string(), "quit".to_string());
    binds
}

pub fn default_tiling_binds() -> BTreeMap<String, String> {
    BTreeMap::new()
}

pub fn default_canvas_binds() -> BTreeMap<String, String> {
    let mut binds = BTreeMap::new();
    binds.insert("Super+Equal".to_string(), "zoom-in".to_string());
    binds.insert("Super+Minus".to_string(), "zoom-out".to_string());
    binds.insert("Super+0".to_string(), "zoom-reset".to_string());
    binds.insert("Super+Up".to_string(), "focus-top".to_string());
    binds.insert("Super+Down".to_string(), "focus-bottom".to_string());
    binds.insert("Super+Shift+Left".to_string(), "pan-left".to_string());
    binds.insert("Super+Shift+Right".to_string(), "pan-right".to_string());
    binds.insert("Super+Shift+Up".to_string(), "pan-up".to_string());
    binds.insert("Super+Shift+Down".to_string(), "pan-down".to_string());
    binds
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct TilingConfig {
    #[serde(default = "default_tiling_binds")]
    pub binds: BTreeMap<String, String>,
    #[serde(skip)]
    pub compiled_binds: Vec<CompiledBind>,
}

impl Default for TilingConfig {
    fn default() -> Self {
        Self {
            binds: default_tiling_binds(),
            compiled_binds: Vec::new(),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct CanvasConfig {
    #[serde(default = "default_canvas_binds")]
    pub binds: BTreeMap<String, String>,
    #[serde(skip)]
    pub compiled_binds: Vec<CompiledBind>,
}

impl Default for CanvasConfig {
    fn default() -> Self {
        Self {
            binds: default_canvas_binds(),
            compiled_binds: Vec::new(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct UiConfig {
    pub enabled: bool,
    pub corner_radius: Option<f32>,
    pub border_width: Option<f32>,
    pub shadow_opacity: Option<f32>,
    pub shadow_radius: Option<f32>,
}

impl Default for UiConfig {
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

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct WallpaperParallaxConfig {
    pub enabled: bool,
    pub scale: f64,
    pub strength: f64,
}

impl Default for WallpaperParallaxConfig {
    fn default() -> Self {
        Self {
            enabled: true,
            scale: 1.08,
            strength: 0.08,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct BlurConfig {
    /// Enable backdrop blur behind semi-transparent windows (default `true`).
    #[serde(alias = "windows", alias = "blur-windows", alias = "blur_windows")]
    pub enabled: bool,
    /// Global blur strength (`0.0..=1.0`).
    #[serde(alias = "intensity")]
    pub strength: f32,
    /// Dual Kawase blur offset/radius multiplier (default `2.4`).
    #[serde(alias = "radius", alias = "size")]
    pub offset: f32,
    /// Optional darkening applied to blurred surfaces (`0.0..=1.0`).
    pub dim: f32,
    /// When true, clicking empty desktop smoothly disables wallpaper blur until a window is clicked.
    #[serde(alias = "blur-off-when-active")]
    pub blur_off_when_active: bool,
}

impl Default for BlurConfig {
    fn default() -> Self {
        Self {
            enabled: true,
            strength: 0.7,
            offset: 2.4,
            dim: 0.0,
            blur_off_when_active: false,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum VisualizerAnchor {
    #[default]
    Bottom,
    Top,
    Left,
    Right,
}

fn deserialize_visualizer_anchor<'de, D>(deserializer: D) -> Result<VisualizerAnchor, D::Error>
where
    D: serde::Deserializer<'de>,
{
    let raw = String::deserialize(deserializer)?;
    let trimmed = raw.trim().to_ascii_lowercase();
    match trimmed.as_str() {
        "" | "bottom" | "botton" => Ok(VisualizerAnchor::Bottom),
        "top" => Ok(VisualizerAnchor::Top),
        "left" => Ok(VisualizerAnchor::Left),
        "right" => Ok(VisualizerAnchor::Right),
        other => {
            warn!(anchor = %other, "Unknown visualizer anchor, defaulting to bottom");
            Ok(VisualizerAnchor::Bottom)
        }
    }
}

fn deserialize_visualizer_hz<'de, D>(deserializer: D) -> Result<u32, D::Error>
where
    D: serde::Deserializer<'de>,
{
    struct HzVisitor;
    impl<'de> serde::de::Visitor<'de> for HzVisitor {
        type Value = u32;

        fn expecting(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
            f.write_str("an integer or string like 60, 90, 120, 144, 180 or \"120hz\"")
        }

        fn visit_i64<E: serde::de::Error>(self, v: i64) -> Result<u32, E> {
            Ok(snap_visualizer_hz(v.max(1) as u32))
        }

        fn visit_u64<E: serde::de::Error>(self, v: u64) -> Result<u32, E> {
            Ok(snap_visualizer_hz(v.max(1) as u32))
        }

        fn visit_str<E: serde::de::Error>(self, v: &str) -> Result<u32, E> {
            let digits = v.trim().trim_end_matches(|c: char| !c.is_ascii_digit());
            let parsed = digits.parse::<u32>().unwrap_or(120);
            Ok(snap_visualizer_hz(parsed))
        }
    }
    deserializer.deserialize_any(HzVisitor)
}

fn snap_visualizer_hz(hz: u32) -> u32 {
    const ALLOWED: [u32; 5] = [60, 90, 120, 144, 180];
    *ALLOWED
        .iter()
        .min_by_key(|&&candidate| candidate.abs_diff(hz))
        .unwrap_or(&120)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum VisualizerStyle {
    #[default]
    Bars,
    Wave,
}

/// Configuration for the integrated audio visualizer (`[visualizer]`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct VisualizerConfig {
    pub enabled: bool,
    pub style: VisualizerStyle,
    #[serde(alias = "anchor", deserialize_with = "deserialize_visualizer_anchor")]
    pub anchors: VisualizerAnchor,
    /// Bar/wave color (`#RRGGBB`, `#RRGGBBAA`, or `"matugen"`).
    pub color: String,
    /// In `matugen` mode, smoothly transitions from dark (`primary_container`) at the base to light (`primary`) at the tip.
    #[serde(alias = "gradient", alias = "smooth_gradient")]
    pub matugen_gradient: bool,
    #[serde(alias = "bar_count", alias = "count")]
    pub bars: usize,
    #[serde(alias = "spacing", alias = "bar_gap")]
    pub gap: f32,
    #[serde(alias = "height")]
    pub max_height: f32,
    /// Audio sensitivity multiplier (`0.1..=10.0`, default `1.5`).
    #[serde(alias = "sens")]
    pub sensitivity: f32,
    /// Enable drop shadows for the visualizer (uses global `[shadow]` settings).
    #[serde(alias = "shadows")]
    pub shadow: bool,
    #[serde(alias = "fps", alias = "refresh_rate", deserialize_with = "deserialize_visualizer_hz")]
    pub hz: u32,
    pub parallax: WallpaperParallaxConfig,
}

impl Default for VisualizerConfig {
    fn default() -> Self {
        Self {
            enabled: true,
            style: VisualizerStyle::Bars,
            anchors: VisualizerAnchor::Bottom,
            color: "matugen".to_string(),
            matugen_gradient: true,
            bars: 48,
            gap: 6.0,
            max_height: 220.0,
            sensitivity: 1.5,
            shadow: false,
            hz: 120,
            parallax: WallpaperParallaxConfig::default(),
        }
    }
}

impl VisualizerConfig {
    /// Resolves `(base_color, tip_color)` as RGBA bytes using `matugen` palette when configured.
    pub fn resolve_colors(&self, matugen_dark: [u8; 4], matugen_light: [u8; 4]) -> ([u8; 4], [u8; 4]) {
        if self.color.trim().eq_ignore_ascii_case("matugen") {
            if self.matugen_gradient {
                (matugen_dark, matugen_light)
            } else {
                (matugen_light, matugen_light)
            }
        } else {
            let c = parse_hex_color(&self.color, [169, 199, 255, 255]);
            (c, c)
        }
    }
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct EffectsConfig {
    #[serde(rename = "blur-wallpaper", alias = "blur_wallpaper")]
    pub blur_wallpaper: bool,
    #[serde(alias = "blur-off-when-active")]
    pub blur_off_when_active: bool,
    pub wallpaper_parallax: WallpaperParallaxConfig,
}

/// Top-level Horizon-WM configuration (`~/.config/horizon/config.toml`).
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct HorizonConfig {
    pub super_key: SuperKey,
    pub prefer_no_csd: bool,
    #[serde(alias = "border_radius")]
    pub corner_radius: i32,
    pub border: BorderConfig,
    #[serde(alias = "shadows")]
    pub shadow: ShadowConfig,
    pub blur: BlurConfig,
    pub inertia: InertiaConfig,
    pub animations: AnimationConfig,
    pub effects: EffectsConfig,
    #[serde(rename = "blur-wallpaper", alias = "blur_wallpaper")]
    pub blur_wallpaper: bool,
    #[serde(alias = "blur-off-when-active")]
    pub blur_off_when_active: bool,
    pub keyboard: KeyboardConfig,
    pub keybinds: KeybindsConfig,
    #[serde(default = "default_binds")]
    pub binds: BTreeMap<String, String>,
    #[serde(skip)]
    pub compiled_binds: Vec<CompiledBind>,
    pub tiling: TilingConfig,
    pub canvas: CanvasConfig,
    pub ui: UiConfig,
    pub visualizer: VisualizerConfig,
    pub screenshot_dir: String,
    #[serde(rename = "static-wallpapers", alias = "static_wallpapers")]
    pub static_wallpapers: String,
    #[serde(rename = "video-wallpapers", alias = "video_wallpapers")]
    pub video_wallpapers: String,
}

impl Default for HorizonConfig {
    fn default() -> Self {
        let mut cfg = Self {
            super_key: SuperKey::default(),
            prefer_no_csd: true,
            corner_radius: 10,
            border: BorderConfig::default(),
            shadow: ShadowConfig::default(),
            blur: BlurConfig::default(),
            inertia: InertiaConfig::default(),
            animations: AnimationConfig::default(),
            effects: EffectsConfig::default(),
            blur_wallpaper: false,
            blur_off_when_active: false,
            keyboard: KeyboardConfig::default(),
            keybinds: KeybindsConfig::default(),
            binds: default_binds(),
            compiled_binds: Vec::new(),
            tiling: TilingConfig::default(),
            canvas: CanvasConfig::default(),
            ui: UiConfig::default(),
            visualizer: VisualizerConfig::default(),
            screenshot_dir: "~/Pictures/Screenshots".to_string(),
            static_wallpapers: "~/Pictures/Wallpapers".to_string(),
            video_wallpapers: "~/Pictures/Wallpapers".to_string(),
        };
        cfg.compile_binds();
        cfg
    }
}

fn compile_bind_map(binds: &BTreeMap<String, String>) -> Vec<CompiledBind> {
    let mut compiled = Vec::with_capacity(binds.len());
    for (key_spec, action_spec) in binds {
        let Some(keybind) = ParsedKeybind::parse(key_spec) else {
            warn!(key = %key_spec, "Ignoring invalid keybind specification");
            continue;
        };
        match BindAction::parse(action_spec) {
            Ok(action) => {
                compiled.push(CompiledBind { keybind, action });
            }
            Err(err) => {
                warn!(key = %key_spec, action = %action_spec, error = %err, "Ignoring invalid bind action");
            }
        }
    }
    compiled
}

impl HorizonConfig {
    /// Returns whether wallpaper blurring is enabled either at top-level or under `[effects]`.
    pub fn blur_wallpaper_enabled(&self) -> bool {
        self.blur_wallpaper || self.effects.blur_wallpaper
    }

    /// Returns whether `blur_off_when_active` is enabled under `[blur]`, `[effects]`, or top-level.
    pub fn blur_off_when_active_enabled(&self) -> bool {
        self.blur_off_when_active
            || self.effects.blur_off_when_active
            || self.blur.blur_off_when_active
    }

    /// Parses global `[binds]`, `[tiling.binds]`, and `[canvas.binds]` into compiled bind lists.
    pub fn compile_binds(&mut self) {
        self.compiled_binds = compile_bind_map(&self.binds);
        self.tiling.compiled_binds = compile_bind_map(&self.tiling.binds);
        self.canvas.compiled_binds = compile_bind_map(&self.canvas.binds);
    }
}

/// Action triggered by a user-configured keybinding.
#[derive(Debug, Clone, PartialEq)]
pub enum BindAction {
    Spawn { program: String, args: Vec<String> },
    SpawnSh(String),
    SpawnTerminal,
    SpawnLauncher,
    Wallpapers,
    CloseWindow,
    ToggleFullscreen,
    PanCamera(f64, f64),
    Zoom(f64),
    ZoomReset,
    VolumeUp,
    VolumeDown,
    VolumeMute,
    Screenshot,
    ModeTiling,
    ModeCanvas,
    ModeToggle,
    OverviewToggle,
    Overview3dToggle,
    FocusLeft,
    FocusRight,
    FocusTop,
    FocusBottom,
    Quit,
    None,
}

#[derive(Debug, Clone)]
pub struct CompiledBind {
    pub keybind: ParsedKeybind,
    pub action: BindAction,
}

impl BindAction {
    pub fn parse(spec: &str) -> Result<Self, String> {
        let trimmed = spec.trim();
        if trimmed.is_empty() {
            return Err("empty action".to_string());
        }

        if let Some(rest) = strip_command_prefix(trimmed, "spawn-sh")
            .or_else(|| strip_command_prefix(trimmed, "spawn_sh"))
        {
            if rest.is_empty() {
                return Err("spawn-sh requires a shell command".to_string());
            }
            return Ok(Self::SpawnSh(unwrap_outer_quotes(rest)));
        }

        if let Some(rest) = strip_command_prefix(trimmed, "spawn") {
            let parts = split_shell_words(rest)?;
            let mut iter = parts.into_iter();
            let Some(program) = iter.next() else {
                return Err("spawn requires a program name".to_string());
            };
            let args: Vec<String> = iter.collect();
            return Ok(Self::Spawn { program, args });
        }

        let normalized = trimmed.to_ascii_lowercase().replace('-', "_");
        match normalized.as_str() {
            "spawn_terminal" | "terminal" => Ok(Self::SpawnTerminal),
            "spawn_launcher" | "launcher" => Ok(Self::SpawnLauncher),
            "spawn_wallpapers" | "wallpapers" | "wallpaper" | "wallpaper_picker" => {
                Ok(Self::Wallpapers)
            }
            "close_window" | "close" => Ok(Self::CloseWindow),
            "toggle_fullscreen" | "fullscreen" => Ok(Self::ToggleFullscreen),
            "zoom_in" => Ok(Self::Zoom(1.1)),
            "zoom_out" => Ok(Self::Zoom(1.0 / 1.1)),
            "zoom_reset" => Ok(Self::ZoomReset),
            "pan_left" => Ok(Self::PanCamera(-120.0, 0.0)),
            "pan_right" => Ok(Self::PanCamera(120.0, 0.0)),
            "pan_up" => Ok(Self::PanCamera(0.0, -120.0)),
            "pan_down" => Ok(Self::PanCamera(0.0, 120.0)),
            "volume_up" => Ok(Self::VolumeUp),
            "volume_down" => Ok(Self::VolumeDown),
            "volume_mute" => Ok(Self::VolumeMute),
            "screenshot" => Ok(Self::Screenshot),
            "mode_tiling" | "change_mode_tiling" => Ok(Self::ModeTiling),
            "mode_canvas" | "change_mode_canvas" => Ok(Self::ModeCanvas),
            "mode_toggle" | "change_mode_toggle" => Ok(Self::ModeToggle),
            "overview" | "overview_toggle" | "spawn_overview" => Ok(Self::OverviewToggle),
            "overview_3d" | "overview_3d_toggle" | "spawn_overview_3d" => {
                Ok(Self::Overview3dToggle)
            }
            "focus_left" => Ok(Self::FocusLeft),
            "focus_right" => Ok(Self::FocusRight),
            "focus_top" | "focus_up" => Ok(Self::FocusTop),
            "focus_bottom" | "focus_down" => Ok(Self::FocusBottom),
            "quit" => Ok(Self::Quit),
            "none" | "noop" | "unbind" => Ok(Self::None),
            _ => Err(format!("unknown action '{trimmed}'")),
        }
    }
}

fn strip_command_prefix<'a>(input: &'a str, prefix: &str) -> Option<&'a str> {
    if input.len() < prefix.len() {
        return None;
    }
    let head = &input[..prefix.len()];
    if !head.eq_ignore_ascii_case(prefix) {
        return None;
    }
    let rest = &input[prefix.len()..];
    if rest.is_empty() || rest.starts_with(char::is_whitespace) {
        Some(rest.trim())
    } else {
        None
    }
}

fn unwrap_outer_quotes(s: &str) -> String {
    let bytes = s.as_bytes();
    if bytes.len() >= 2 {
        let quote = bytes[0];
        if (quote == b'"' || quote == b'\'') && bytes[bytes.len() - 1] == quote {
            let inner = &s[1..s.len() - 1];
            let mut escaped = false;
            let mut closes_early = false;
            for ch in inner.chars() {
                if escaped {
                    escaped = false;
                    continue;
                }
                if quote == b'"' && ch == '\\' {
                    escaped = true;
                    continue;
                }
                if ch as u32 == quote as u32 {
                    closes_early = true;
                    break;
                }
            }
            if !closes_early {
                if quote == b'"' {
                    return unescape_double_quoted(inner);
                }
                return inner.to_string();
            }
        }
    }
    s.to_string()
}

fn unescape_double_quoted(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut chars = s.chars();
    while let Some(ch) = chars.next() {
        if ch == '\\' {
            match chars.next() {
                Some('n') => out.push('\n'),
                Some('t') => out.push('\t'),
                Some(other) => out.push(other),
                None => out.push('\\'),
            }
        } else {
            out.push(ch);
        }
    }
    out
}

fn split_shell_words(input: &str) -> Result<Vec<String>, String> {
    let mut words = Vec::new();
    let mut current = String::new();
    let mut in_token = false;
    let mut quote: Option<char> = None;
    let mut chars = input.chars().peekable();

    while let Some(ch) = chars.next() {
        match quote {
            Some('\'') => {
                if ch == '\'' {
                    quote = None;
                } else {
                    current.push(ch);
                }
            }
            Some('"') => {
                if ch == '"' {
                    quote = None;
                } else if ch == '\\' {
                    if let Some(next) = chars.next() {
                        current.push(next);
                    } else {
                        return Err("trailing backslash in quoted string".to_string());
                    }
                } else {
                    current.push(ch);
                }
            }
            Some(_) => unreachable!(),
            None => {
                if ch.is_whitespace() {
                    if in_token {
                        words.push(std::mem::take(&mut current));
                        in_token = false;
                    }
                } else if ch == '\'' || ch == '"' {
                    quote = Some(ch);
                    in_token = true;
                } else if ch == '\\' {
                    in_token = true;
                    if let Some(next) = chars.next() {
                        current.push(next);
                    } else {
                        return Err("trailing backslash".to_string());
                    }
                } else {
                    in_token = true;
                    current.push(ch);
                }
            }
        }
    }

    if quote.is_some() {
        return Err("unclosed quote in spawn arguments".to_string());
    }
    if in_token {
        words.push(current);
    }
    Ok(words)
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
            if let (Some(ch), None) = (chars.next(), chars.next()) {
                if ch.is_ascii() {
                    return Some(ch as u32);
                }
            }
            let sym = xkb::keysym_from_name(name, xkb::KEYSYM_CASE_INSENSITIVE);
            if sym.raw() != keysyms::KEY_NoSymbol && sym.raw() != 0 {
                Some(sym.raw())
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
    last_len: u64,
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
        let meta = fs::metadata(&path).ok();
        let last_modified = meta.as_ref().and_then(|m| m.modified().ok());
        let last_len = meta.map(|m| m.len()).unwrap_or(0);
        info!(path = %path.display(), "Loaded Horizon-WM config");

        (
            Self {
                path,
                last_modified,
                last_len,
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

        let meta = fs::metadata(&self.path).ok()?;
        let modified = meta.modified().ok();
        let len = meta.len();
        if modified == self.last_modified && len == self.last_len {
            return None;
        }
        self.last_modified = modified;
        self.last_len = len;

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

    /// Forces an immediate reload of `config.toml`.
    pub fn reload_now(&mut self) -> Result<HorizonConfig, String> {
        let meta = fs::metadata(&self.path).map_err(|e| e.to_string())?;
        self.last_modified = meta.modified().ok();
        self.last_len = meta.len();
        let cfg = load_config_from(&self.path)?;
        info!(path = %self.path.display(), "Reloaded config.toml on request");
        Ok(cfg)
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
    let mut cfg: HorizonConfig = toml::from_str(&content).map_err(|e| e.to_string())?;
    cfg.compile_binds();
    Ok(cfg)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_spawn_and_spawn_sh() {
        assert_eq!(
            BindAction::parse(r#"spawn "foot""#),
            Ok(BindAction::Spawn {
                program: "foot".to_string(),
                args: vec![],
            })
        );
        assert_eq!(
            BindAction::parse("spawn nautilus --new-window"),
            Ok(BindAction::Spawn {
                program: "nautilus".to_string(),
                args: vec!["--new-window".to_string()],
            })
        );
        assert_eq!(
            BindAction::parse(r#"spawn-sh "echo 'hello world'""#),
            Ok(BindAction::SpawnSh("echo 'hello world'".to_string()))
        );
        assert_eq!(
            BindAction::parse("spawn-sh echo 'hello world'"),
            Ok(BindAction::SpawnSh("echo 'hello world'".to_string()))
        );
    }

    #[test]
    fn parse_builtin_actions_and_toml_binds() {
        assert_eq!(BindAction::parse("close-window"), Ok(BindAction::CloseWindow));
        assert_eq!(BindAction::parse("close_window"), Ok(BindAction::CloseWindow));
        assert_eq!(BindAction::parse("mode-toggle"), Ok(BindAction::ModeToggle));
        assert_eq!(BindAction::parse("change-mode-tiling"), Ok(BindAction::ModeTiling));
        assert_eq!(BindAction::parse("change-mode-canvas"), Ok(BindAction::ModeCanvas));
        assert_eq!(BindAction::parse("change-mode-toggle"), Ok(BindAction::ModeToggle));

        let toml_str = r#"
            [binds]
            "Super+W" = 'spawn "foot"'
            "Super+E" = 'spawn "nautilus"'
            "Super+I" = "spawn-sh \"echo 'hello world'\""
            "Super+C" = "close-window"
        "#;
        let mut cfg: HorizonConfig = toml::from_str(toml_str).unwrap();
        cfg.compile_binds();
        assert_eq!(cfg.compiled_binds.len(), 4);
    }

    #[test]
    fn parse_xkb_named_keysyms() {
        assert!(ParsedKeybind::parse("Super+W").is_some());
        assert!(ParsedKeybind::parse("Super+F1").is_some());
        assert!(ParsedKeybind::parse("Super+Delete").is_some());
        assert!(ParsedKeybind::parse("Print").is_some());
    }

    #[test]
    fn border_matugen_mode_and_per_color() {
        let m_active = [1, 2, 3, 255];
        let m_inactive = [4, 5, 6, 255];

        let cfg: HorizonConfig = toml::from_str(
            r#"
            [border]
            mode = "matugen"
        "#,
        )
        .unwrap();
        assert_eq!(cfg.border.resolve_colors(m_active, m_inactive), (m_active, m_inactive));

        let cfg_alias: HorizonConfig = toml::from_str(
            r#"
            [border]
            theme = "matugen"
        "#,
        )
        .unwrap();
        assert_eq!(cfg_alias.border.resolve_colors(m_active, m_inactive), (m_active, m_inactive));

        let cfg_mixed: HorizonConfig = toml::from_str(
            r##"
            [border]
            active_color = "matugen"
            inactive_color = "#112233"
        "##,
        )
        .unwrap();
        assert_eq!(
            cfg_mixed.border.resolve_colors(m_active, m_inactive),
            (m_active, [0x11, 0x22, 0x33, 0xff])
        );
    }

    #[test]
    fn parse_mode_specific_tiling_and_canvas_binds() {
        let toml_str = r#"
            [tiling.binds]
            "Super+Left" = "focus-left"
            "Super+Right" = "focus-right"

            [canvas.binds]
            "Super+Left" = "focus-left"
            "Super+Right" = "focus-right"
            "Super+Up" = "focus-top"
            "Super+Down" = "focus-bottom"
        "#;
        let mut cfg: HorizonConfig = toml::from_str(toml_str).unwrap();
        cfg.compile_binds();
        assert_eq!(cfg.tiling.compiled_binds.len(), 2);
        assert_eq!(cfg.canvas.compiled_binds.len(), 4);
        assert!(cfg
            .tiling
            .compiled_binds
            .iter()
            .any(|b| b.action == BindAction::FocusLeft));
        assert!(cfg
            .tiling
            .compiled_binds
            .iter()
            .any(|b| b.action == BindAction::FocusRight));
        assert!(cfg
            .canvas
            .compiled_binds
            .iter()
            .any(|b| b.action == BindAction::FocusTop));
        assert!(cfg
            .canvas
            .compiled_binds
            .iter()
            .any(|b| b.action == BindAction::FocusBottom));
    }

    #[test]
    fn parse_effects_wallpaper_parallax_config() {
        let toml_str = r#"
            [effects.wallpaper_parallax]
            enabled = true
            scale = 1.12
            strength = 0.15
        "#;
        let cfg: HorizonConfig = toml::from_str(toml_str).unwrap();
        assert!(cfg.effects.wallpaper_parallax.enabled);
        assert!((cfg.effects.wallpaper_parallax.scale - 1.12).abs() < 1e-6);
        assert!((cfg.effects.wallpaper_parallax.strength - 0.15).abs() < 1e-6);
    }

    #[test]
    fn parse_custom_wallpaper_paths() {
        let default_cfg = HorizonConfig::default();
        assert_eq!(default_cfg.static_wallpapers, "~/Pictures/Wallpapers");
        assert_eq!(default_cfg.video_wallpapers, "~/Pictures/Wallpapers");

        let toml_str = r#"
            static-wallpapers = "/mnt/media/walls/static"
            video-wallpapers = "/mnt/media/walls/live"
        "#;
        let cfg: HorizonConfig = toml::from_str(toml_str).unwrap();
        assert_eq!(cfg.static_wallpapers, "/mnt/media/walls/static");
        assert_eq!(cfg.video_wallpapers, "/mnt/media/walls/live");
    }

    #[test]
    fn parse_window_shadow_config() {
        let default_cfg = HorizonConfig::default();
        assert!(default_cfg.shadow.enabled);
        assert!((default_cfg.shadow.strength - 0.45).abs() < 1e-6);
        assert!((default_cfg.shadow.blur - 24.0).abs() < 1e-6);
        assert!((default_cfg.shadow.spread - 4.0).abs() < 1e-6);

        let toml_str = r##"
            [shadow]
            enabled = true
            strength = 0.65
            inactive_strength = 0.25
            blur = 32.0
            spread = 8.0
            offset_x = 2.0
            offset_y = 12.0
            color = "#112233"
            inactive_color = "matugen"
        "##;
        let cfg: HorizonConfig = toml::from_str(toml_str).unwrap();
        assert!(cfg.shadow.enabled);
        let (active_col, active_alpha) = cfg.shadow.resolve(true, [9, 8, 7, 255]);
        assert_eq!(active_col, [0x11, 0x22, 0x33, 0xff]);
        assert!((active_alpha - 0.65).abs() < 1e-6);

        let (inactive_col, inactive_alpha) = cfg.shadow.resolve(false, [9, 8, 7, 255]);
        assert_eq!(inactive_col, [9, 8, 7, 255]);
        assert!((inactive_alpha - 0.25).abs() < 1e-6);
    }

    #[test]
    fn parse_global_blur_and_blur_wallpaper_config() {
        let default_cfg = HorizonConfig::default();
        assert!(default_cfg.blur.enabled);
        assert!(!default_cfg.blur_wallpaper_enabled());
        assert!((default_cfg.blur.strength - 0.7).abs() < 1e-6);
        assert!((default_cfg.blur.offset - 2.4).abs() < 1e-6);
        assert!((default_cfg.blur.dim - 0.0).abs() < 1e-6);

        let disabled_windows: HorizonConfig = toml::from_str(
            r#"
            [blur]
            windows = false
            "#,
        )
        .unwrap();
        assert!(!disabled_windows.blur.enabled);

        let top_level: HorizonConfig = toml::from_str(
            r#"
            blur-wallpaper = true

            [blur]
            strength = 0.85
            offset = 3.2
            dim = 0.15
            "#,
        )
        .unwrap();
        assert!(top_level.blur_wallpaper_enabled());
        assert!((top_level.blur.strength - 0.85).abs() < 1e-6);
        assert!((top_level.blur.offset - 3.2).abs() < 1e-6);
        assert!((top_level.blur.dim - 0.15).abs() < 1e-6);

        let under_effects: HorizonConfig = toml::from_str(
            r#"
            [effects]
            blur-wallpaper = true
            "#,
        )
        .unwrap();
        assert!(under_effects.blur_wallpaper_enabled());
        assert!(!under_effects.blur_off_when_active_enabled());

        let under_blur: HorizonConfig = toml::from_str(
            r#"
            [blur]
            blur_off_when_active = true
            "#,
        )
        .unwrap();
        assert!(under_blur.blur_off_when_active_enabled());

        let under_top: HorizonConfig = toml::from_str(
            r#"
            blur_off_when_active = true
            "#,
        )
        .unwrap();
        assert!(under_top.blur_off_when_active_enabled());
    }

    #[test]
    fn parse_visualizer_config() {
        let cfg: HorizonConfig = toml::from_str(
            r#"
            border_radius = 8

            [visualizer]
            enabled = true
            anchors = "top"
            color = "matugen"
            matugen_gradient = true
            bars = 64
            gap = 4.5
            max_height = 260.0
            hz = "144hz"

            [visualizer.parallax]
            enabled = true
            scale = 1.2
            strength = 0.12
            "#,
        )
        .unwrap();
        assert_eq!(cfg.corner_radius, 8);
        assert!(cfg.visualizer.enabled);
        assert_eq!(cfg.visualizer.anchors, VisualizerAnchor::Top);
        assert_eq!(cfg.visualizer.color, "matugen");
        assert!(cfg.visualizer.matugen_gradient);
        assert_eq!(cfg.visualizer.bars, 64);
        assert!((cfg.visualizer.gap - 4.5).abs() < 1e-6);
        assert!((cfg.visualizer.max_height - 260.0).abs() < 1e-6);
        assert_eq!(cfg.visualizer.hz, 144);
        assert!(cfg.visualizer.parallax.enabled);
        assert!((cfg.visualizer.parallax.scale - 1.2).abs() < 1e-6);
        assert!((cfg.visualizer.parallax.strength - 0.12).abs() < 1e-6);

        let empty_anchor: HorizonConfig = toml::from_str(
            r#"
            [visualizer]
            anchors = ""
            style = "wave"
            sensitivity = 2.2
            shadow = true
            hz = 180
            "#,
        )
        .unwrap();
        assert_eq!(empty_anchor.visualizer.anchors, VisualizerAnchor::Bottom);
        assert_eq!(empty_anchor.visualizer.style, VisualizerStyle::Wave);
        assert!((empty_anchor.visualizer.sensitivity - 2.2).abs() < 1e-6);
        assert!(empty_anchor.visualizer.shadow);
        assert_eq!(empty_anchor.visualizer.hz, 180);
    }
}
