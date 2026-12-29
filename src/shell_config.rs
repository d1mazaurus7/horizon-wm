use std::{
    fs,
    path::PathBuf,
    time::{Instant, SystemTime},
};

use serde::{Deserialize, Serialize};
use tracing::{error, info, warn};

use crate::config::WallpaperParallaxConfig;

/// Blur setting in `shell.toml`: either a boolean (`true`/`false`) or a strength (`0.0..=1.0`).
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum ShellBlur {
    Bool(bool),
    Strength(f32),
}

impl Default for ShellBlur {
    fn default() -> Self {
        Self::Bool(true)
    }
}

impl ShellBlur {
    pub fn is_enabled(self) -> bool {
        match self {
            Self::Bool(b) => b,
            Self::Strength(s) => s > 0.01,
        }
    }

    pub fn explicit_strength(self) -> Option<f32> {
        match self {
            Self::Bool(_) => None,
            Self::Strength(s) => Some(s.clamp(0.0, 1.0)),
        }
    }
}

impl Serialize for ShellBlur {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        match *self {
            Self::Bool(b) => serializer.serialize_bool(b),
            Self::Strength(s) => serializer.serialize_f32(s),
        }
    }
}

impl<'de> Deserialize<'de> for ShellBlur {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        struct BlurVisitor;
        impl<'de> serde::de::Visitor<'de> for BlurVisitor {
            type Value = ShellBlur;

            fn expecting(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
                f.write_str("a boolean or a float strength between 0.0 and 1.0")
            }

            fn visit_bool<E: serde::de::Error>(self, v: bool) -> Result<Self::Value, E> {
                Ok(ShellBlur::Bool(v))
            }

            fn visit_f64<E: serde::de::Error>(self, v: f64) -> Result<Self::Value, E> {
                Ok(ShellBlur::Strength((v as f32).clamp(0.0, 1.0)))
            }

            fn visit_i64<E: serde::de::Error>(self, v: i64) -> Result<Self::Value, E> {
                Ok(ShellBlur::Strength((v as f32).clamp(0.0, 1.0)))
            }

            fn visit_u64<E: serde::de::Error>(self, v: u64) -> Result<Self::Value, E> {
                Ok(ShellBlur::Strength((v as f32).clamp(0.0, 1.0)))
            }
        }
        deserializer.deserialize_any(BlurVisitor)
    }
}

/// Optional per-element overrides (`[shell.bar]`, `[shell.launcher]`, `[shell.wallpapers]`, `[shell.widgets]`).
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct ShellOverride {
    #[serde(alias = "alpha", alias = "bg_opacity")]
    pub opacity: Option<f32>,
    pub blur: Option<ShellBlur>,
    #[serde(alias = "border_radius")]
    pub corner_radius: Option<f32>,
}

/// Global `[shell]` settings and per-element overrides in `shell.toml`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct ShellSection {
    #[serde(alias = "alpha", alias = "bg_opacity")]
    pub opacity: f32,
    pub blur: ShellBlur,
    #[serde(alias = "border_radius")]
    pub corner_radius: f32,
    #[serde(alias = "top_bar", alias = "top-bar", alias = "topbar")]
    pub bar: ShellOverride,
    #[serde(alias = "laucnher")]
    pub launcher: ShellOverride,
    #[serde(alias = "wallpaper", alias = "wallpaper_wheel")]
    pub wallpapers: ShellOverride,
    #[serde(alias = "widget")]
    pub widgets: ShellOverride,
}

impl Default for ShellSection {
    fn default() -> Self {
        Self {
            opacity: 0.85,
            blur: ShellBlur::Bool(true),
            corner_radius: 20.0,
            bar: ShellOverride::default(),
            launcher: ShellOverride::default(),
            wallpapers: ShellOverride::default(),
            widgets: ShellOverride::default(),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum WidgetAnchor {
    #[default]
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

fn deserialize_widget_anchor<'de, D>(deserializer: D) -> Result<WidgetAnchor, D::Error>
where
    D: serde::Deserializer<'de>,
{
    let raw = String::deserialize(deserializer)?;
    match raw.trim().to_ascii_lowercase().as_str() {
        "" | "center" => Ok(WidgetAnchor::Center),
        "right" => Ok(WidgetAnchor::Right),
        "left" => Ok(WidgetAnchor::Left),
        "bottom" | "botton" => Ok(WidgetAnchor::Bottom),
        "top" => Ok(WidgetAnchor::Top),
        "top-left" | "top_left" | "topleft" => Ok(WidgetAnchor::TopLeft),
        "top-right" | "top_right" | "topright" => Ok(WidgetAnchor::TopRight),
        "bottom-left" | "bottom_left" | "bottomleft" => Ok(WidgetAnchor::BottomLeft),
        "bottom-right" | "bottom_right" | "bottomright" => Ok(WidgetAnchor::BottomRight),
        other => {
            warn!(center_in = %other, "Unknown widget center_in, defaulting to center");
            Ok(WidgetAnchor::Center)
        }
    }
}

/// Flexible widget size: either `[width, height]` in logical pixels or a uniform `scale` multiplier.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum WidgetSize {
    Dimensions([f32; 2]),
    Scale(f32),
}

/// Configuration for the `time` desktop widget (`[widget.time]` in `shell.toml`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct TimeWidgetConfig {
    pub enabled: bool,
    pub format: String,
    pub size: Option<WidgetSize>,
    pub width: Option<f32>,
    pub height: Option<f32>,
    pub font_size: Option<f32>,
    pub color: String,
    pub bg_color: String,
    #[serde(alias = "bg", alias = "show_background")]
    pub background: Option<bool>,
    #[serde(alias = "bg_opacity", alias = "alpha")]
    pub opacity: Option<f32>,
    pub blur: Option<bool>,
    pub blur_strength: Option<f32>,
    pub corner_radius: Option<f32>,
    pub border_width: Option<f32>,
    pub shadow: Option<bool>,
    #[serde(alias = "anchor")]
    pub center_in: Option<WidgetAnchor>,
    pub margin: Option<f32>,
    pub offset: Option<[f32; 2]>,
    pub parallax: Option<WallpaperParallaxConfig>,
}

impl Default for TimeWidgetConfig {
    fn default() -> Self {
        Self {
            enabled: true,
            format: "%H:%M".to_string(),
            size: None,
            width: None,
            height: None,
            font_size: None,
            color: "matugen".to_string(),
            bg_color: "matugen".to_string(),
            background: None,
            opacity: None,
            blur: None,
            blur_strength: None,
            corner_radius: None,
            border_width: None,
            shadow: None,
            center_in: None,
            margin: None,
            offset: None,
            parallax: None,
        }
    }
}

/// Configuration for the `calendar` desktop widget (`[widget.calendar]` in `shell.toml`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct CalendarWidgetConfig {
    pub enabled: bool,
    pub size: Option<WidgetSize>,
    pub width: Option<f32>,
    pub height: Option<f32>,
    pub font_size: Option<f32>,
    pub color: String,
    pub bg_color: String,
    #[serde(alias = "bg", alias = "show_background")]
    pub background: Option<bool>,
    #[serde(alias = "bg_opacity", alias = "alpha")]
    pub opacity: Option<f32>,
    pub blur: Option<bool>,
    pub blur_strength: Option<f32>,
    pub corner_radius: Option<f32>,
    pub border_width: Option<f32>,
    pub shadow: Option<bool>,
    #[serde(alias = "anchor")]
    pub center_in: Option<WidgetAnchor>,
    pub margin: Option<f32>,
    pub offset: Option<[f32; 2]>,
    pub parallax: Option<WallpaperParallaxConfig>,
}

impl Default for CalendarWidgetConfig {
    fn default() -> Self {
        Self {
            enabled: true,
            size: None,
            width: None,
            height: None,
            font_size: None,
            color: "matugen".to_string(),
            bg_color: "matugen".to_string(),
            background: None,
            opacity: None,
            blur: None,
            blur_strength: None,
            corner_radius: None,
            border_width: None,
            shadow: None,
            center_in: None,
            margin: None,
            offset: Some([0.0, 185.0]),
            parallax: None,
        }
    }
}

/// Configuration for the `lyrics` desktop widget (`[widget.lyrics]` in `shell.toml`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct LyricsWidgetConfig {
    pub enabled: bool,
    pub size: Option<WidgetSize>,
    pub width: Option<f32>,
    pub height: Option<f32>,
    pub font_size: Option<f32>,
    pub color: String,
    pub bg_color: String,
    #[serde(alias = "bg", alias = "show_background")]
    pub background: Option<bool>,
    #[serde(alias = "bg_opacity", alias = "alpha")]
    pub opacity: Option<f32>,
    pub blur: Option<bool>,
    pub blur_strength: Option<f32>,
    pub corner_radius: Option<f32>,
    pub border_width: Option<f32>,
    pub shadow: Option<bool>,
    #[serde(alias = "anchor")]
    pub center_in: Option<WidgetAnchor>,
    pub margin: Option<f32>,
    pub offset: Option<[f32; 2]>,
    pub parallax: Option<WallpaperParallaxConfig>,
}

impl Default for LyricsWidgetConfig {
    fn default() -> Self {
        Self {
            enabled: true,
            size: None,
            width: None,
            height: None,
            font_size: None,
            color: "matugen".to_string(),
            bg_color: "matugen".to_string(),
            background: None,
            opacity: None,
            blur: None,
            blur_strength: None,
            corner_radius: None,
            border_width: None,
            shadow: None,
            center_in: None,
            margin: None,
            offset: Some([0.0, -135.0]),
            parallax: None,
        }
    }
}

/// Configuration for the `text` desktop widget (`[widget.text]` in `shell.toml`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct TextWidgetConfig {
    pub enabled: bool,
    pub text: String,
    pub size: Option<WidgetSize>,
    pub width: Option<f32>,
    pub height: Option<f32>,
    pub font_size: Option<f32>,
    pub color: String,
    pub bg_color: String,
    #[serde(alias = "bg", alias = "show_background")]
    pub background: Option<bool>,
    #[serde(alias = "bg_opacity", alias = "alpha")]
    pub opacity: Option<f32>,
    pub blur: Option<bool>,
    pub blur_strength: Option<f32>,
    pub corner_radius: Option<f32>,
    pub border_width: Option<f32>,
    pub shadow: Option<bool>,
    #[serde(alias = "anchor")]
    pub center_in: Option<WidgetAnchor>,
    pub margin: Option<f32>,
    pub offset: Option<[f32; 2]>,
    pub parallax: Option<WallpaperParallaxConfig>,
}

impl Default for TextWidgetConfig {
    fn default() -> Self {
        Self {
            enabled: true,
            text: "@valtrynx".to_string(),
            size: None,
            width: None,
            height: None,
            font_size: None,
            color: "matugen".to_string(),
            bg_color: "matugen".to_string(),
            background: None,
            opacity: None,
            blur: None,
            blur_strength: None,
            corner_radius: None,
            border_width: None,
            shadow: None,
            center_in: Some(WidgetAnchor::BottomRight),
            margin: Some(24.0),
            offset: None,
            parallax: None,
        }
    }
}

/// Configuration for the `recorder` desktop widget (`[widget.recorder]` in `shell.toml`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct RecorderWidgetConfig {
    pub enabled: bool,
    pub output_dir: String,
    pub fps: u32,
    pub target: String,
    pub audio: String,
    pub size: Option<WidgetSize>,
    pub width: Option<f32>,
    pub height: Option<f32>,
    pub font_size: Option<f32>,
    pub color: String,
    pub bg_color: String,
    #[serde(alias = "bg", alias = "show_background")]
    pub background: Option<bool>,
    #[serde(alias = "bg_opacity", alias = "alpha")]
    pub opacity: Option<f32>,
    pub blur: Option<bool>,
    pub blur_strength: Option<f32>,
    pub corner_radius: Option<f32>,
    pub border_width: Option<f32>,
    pub shadow: Option<bool>,
    #[serde(alias = "anchor")]
    pub center_in: Option<WidgetAnchor>,
    pub margin: Option<f32>,
    pub offset: Option<[f32; 2]>,
    pub parallax: Option<WallpaperParallaxConfig>,
}

impl Default for RecorderWidgetConfig {
    fn default() -> Self {
        Self {
            enabled: true,
            output_dir: "~/Video".to_string(),
            fps: 60,
            target: "screen".to_string(),
            audio: "default_output".to_string(),
            size: None,
            width: None,
            height: None,
            font_size: None,
            color: "matugen".to_string(),
            bg_color: "matugen".to_string(),
            background: None,
            opacity: None,
            blur: None,
            blur_strength: None,
            corner_radius: None,
            border_width: None,
            shadow: None,
            center_in: Some(WidgetAnchor::BottomLeft),
            margin: Some(24.0),
            offset: None,
            parallax: None,
        }
    }
}

/// Global defaults for desktop widgets (`[widget]`) and per-widget overrides (`[widget.time]`, `[widget.calendar]`, `[widget.lyrics]`, `[widget.text]`, `[widget.recorder]`) in `shell.toml`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct WidgetConfig {
    pub enabled: bool,
    pub size: Option<WidgetSize>,
    pub width: Option<f32>,
    pub height: Option<f32>,
    pub font_size: Option<f32>,
    #[serde(alias = "bg", alias = "show_background")]
    pub background: bool,
    #[serde(alias = "bg_opacity", alias = "alpha")]
    pub opacity: f32,
    pub blur: bool,
    pub blur_strength: f32,
    pub corner_radius: f32,
    pub border_width: f32,
    pub shadow: bool,
    #[serde(alias = "anchor", deserialize_with = "deserialize_widget_anchor")]
    pub center_in: WidgetAnchor,
    pub margin: f32,
    pub offset: [f32; 2],
    pub parallax: WallpaperParallaxConfig,
    pub time: TimeWidgetConfig,
    pub calendar: CalendarWidgetConfig,
    pub lyrics: LyricsWidgetConfig,
    pub text: TextWidgetConfig,
    pub recorder: RecorderWidgetConfig,
}

impl Default for WidgetConfig {
    fn default() -> Self {
        Self {
            enabled: true,
            size: None,
            width: None,
            height: None,
            font_size: None,
            background: true,
            opacity: 0.55,
            blur: true,
            blur_strength: 0.7,
            corner_radius: 20.0,
            border_width: 1.0,
            shadow: true,
            center_in: WidgetAnchor::Center,
            margin: 32.0,
            offset: [0.0, 0.0],
            parallax: WallpaperParallaxConfig::default(),
            time: TimeWidgetConfig::default(),
            calendar: CalendarWidgetConfig::default(),
            lyrics: LyricsWidgetConfig::default(),
            text: TextWidgetConfig::default(),
            recorder: RecorderWidgetConfig::default(),
        }
    }
}

/// Effective resolved settings for the `time` widget after merging `[widget]` and `[widget.time]`.
#[derive(Debug, Clone, PartialEq)]
pub struct ResolvedTimeWidgetConfig {
    pub enabled: bool,
    pub format: String,
    pub width: f32,
    pub height: f32,
    pub font_size: f32,
    pub color: String,
    pub bg_color: String,
    pub background: bool,
    pub opacity: f32,
    pub blur: bool,
    pub blur_strength: f32,
    pub corner_radius: f32,
    pub border_width: f32,
    pub shadow: bool,
    pub center_in: WidgetAnchor,
    pub margin: f32,
    pub offset: [f32; 2],
    pub parallax: WallpaperParallaxConfig,
}

/// Effective resolved settings for the `calendar` widget after merging `[widget]` and `[widget.calendar]`.
#[derive(Debug, Clone, PartialEq)]
pub struct ResolvedCalendarWidgetConfig {
    pub enabled: bool,
    pub width: f32,
    pub height: f32,
    pub font_size: f32,
    pub color: String,
    pub bg_color: String,
    pub background: bool,
    pub opacity: f32,
    pub blur: bool,
    pub blur_strength: f32,
    pub corner_radius: f32,
    pub border_width: f32,
    pub shadow: bool,
    pub center_in: WidgetAnchor,
    pub margin: f32,
    pub offset: [f32; 2],
    pub parallax: WallpaperParallaxConfig,
}

/// Effective resolved settings for the `lyrics` widget after merging `[widget]` and `[widget.lyrics]`.
#[derive(Debug, Clone, PartialEq)]
pub struct ResolvedLyricsWidgetConfig {
    pub enabled: bool,
    pub width: f32,
    pub height: f32,
    pub font_size: f32,
    pub color: String,
    pub bg_color: String,
    pub background: bool,
    pub opacity: f32,
    pub blur: bool,
    pub blur_strength: f32,
    pub corner_radius: f32,
    pub border_width: f32,
    pub shadow: bool,
    pub center_in: WidgetAnchor,
    pub margin: f32,
    pub offset: [f32; 2],
    pub parallax: WallpaperParallaxConfig,
}

/// Effective resolved settings for the `text` widget after merging `[widget]` and `[widget.text]`.
#[derive(Debug, Clone, PartialEq)]
pub struct ResolvedTextWidgetConfig {
    pub enabled: bool,
    pub text: String,
    pub width: f32,
    pub height: f32,
    pub font_size: f32,
    pub color: String,
    pub bg_color: String,
    pub background: bool,
    pub opacity: f32,
    pub blur: bool,
    pub blur_strength: f32,
    pub corner_radius: f32,
    pub border_width: f32,
    pub shadow: bool,
    pub center_in: WidgetAnchor,
    pub margin: f32,
    pub offset: [f32; 2],
    pub parallax: WallpaperParallaxConfig,
}

/// Effective resolved settings for the `recorder` widget after merging `[widget]` and `[widget.recorder]`.
#[derive(Debug, Clone, PartialEq)]
pub struct ResolvedRecorderWidgetConfig {
    pub enabled: bool,
    pub output_dir: String,
    pub fps: u32,
    pub target: String,
    pub audio: String,
    pub width: f32,
    pub height: f32,
    pub color: String,
    pub bg_color: String,
    pub background: bool,
    pub opacity: f32,
    pub blur: bool,
    pub blur_strength: f32,
    pub corner_radius: f32,
    pub border_width: f32,
    pub shadow: bool,
    pub center_in: WidgetAnchor,
    pub margin: f32,
    pub offset: [f32; 2],
    pub parallax: WallpaperParallaxConfig,
}

impl WidgetConfig {
    fn resolve_dimensions(
        &self,
        size: Option<WidgetSize>,
        width: Option<f32>,
        height: Option<f32>,
        font_size: Option<f32>,
        base: (f32, f32, f32),
    ) -> (f32, f32, f32) {
        let size_spec = size.or(self.size);
        let scale = match size_spec {
            Some(WidgetSize::Scale(s)) => s.clamp(0.25, 6.0),
            _ => 1.0,
        };
        let (dim_w, dim_h) = match size_spec {
            Some(WidgetSize::Dimensions([w, h])) => (Some(w), Some(h)),
            _ => (None, None),
        };

        let w = width
            .or(dim_w)
            .or(self.width)
            .unwrap_or(base.0 * scale)
            .clamp(40.0, 2400.0);
        let h = height
            .or(dim_h)
            .or(self.height)
            .unwrap_or(base.1 * scale)
            .clamp(24.0, 1600.0);
        let f = font_size
            .or(self.font_size)
            .unwrap_or(base.2 * scale)
            .clamp(10.0, 320.0);
        (w, h, f)
    }

    /// Resolves effective `[widget.time]` settings by falling back to `[widget]` defaults.
    pub fn resolve_time(&self) -> ResolvedTimeWidgetConfig {
        let t = &self.time;
        let (width, height, font_size) = self.resolve_dimensions(
            t.size,
            t.width,
            t.height,
            t.font_size,
            (260.0, 110.0, 56.0),
        );

        ResolvedTimeWidgetConfig {
            enabled: self.enabled && t.enabled,
            format: if t.format.trim().is_empty() {
                "%H:%M".to_string()
            } else {
                t.format.clone()
            },
            width,
            height,
            font_size,
            color: t.color.clone(),
            bg_color: t.bg_color.clone(),
            background: t.background.unwrap_or(self.background),
            opacity: t.opacity.unwrap_or(self.opacity).clamp(0.0, 1.0),
            blur: t.blur.unwrap_or(self.blur),
            blur_strength: t.blur_strength.unwrap_or(self.blur_strength).clamp(0.0, 1.0),
            corner_radius: t.corner_radius.unwrap_or(self.corner_radius).max(0.0),
            border_width: t.border_width.unwrap_or(self.border_width).max(0.0),
            shadow: t.shadow.unwrap_or(self.shadow),
            center_in: t.center_in.unwrap_or(self.center_in),
            margin: t.margin.unwrap_or(self.margin).max(0.0),
            offset: t.offset.unwrap_or(self.offset),
            parallax: t.parallax.clone().unwrap_or_else(|| self.parallax.clone()),
        }
    }

    /// Resolves effective `[widget.calendar]` settings by falling back to `[widget]` defaults.
    pub fn resolve_calendar(&self) -> ResolvedCalendarWidgetConfig {
        let c = &self.calendar;
        let (width, height, font_size) = self.resolve_dimensions(
            c.size,
            c.width,
            c.height,
            c.font_size,
            (260.0, 220.0, 13.0),
        );

        ResolvedCalendarWidgetConfig {
            enabled: self.enabled && c.enabled,
            width,
            height,
            font_size,
            color: c.color.clone(),
            bg_color: c.bg_color.clone(),
            background: c.background.unwrap_or(self.background),
            opacity: c.opacity.unwrap_or(self.opacity).clamp(0.0, 1.0),
            blur: c.blur.unwrap_or(self.blur),
            blur_strength: c.blur_strength.unwrap_or(self.blur_strength).clamp(0.0, 1.0),
            corner_radius: c.corner_radius.unwrap_or(self.corner_radius).max(0.0),
            border_width: c.border_width.unwrap_or(self.border_width).max(0.0),
            shadow: c.shadow.unwrap_or(self.shadow),
            center_in: c.center_in.unwrap_or(self.center_in),
            margin: c.margin.unwrap_or(self.margin).max(0.0),
            offset: c.offset.unwrap_or(self.offset),
            parallax: c.parallax.clone().unwrap_or_else(|| self.parallax.clone()),
        }
    }

    /// Resolves effective `[widget.lyrics]` settings by falling back to `[widget]` defaults.
    pub fn resolve_lyrics(&self) -> ResolvedLyricsWidgetConfig {
        let l = &self.lyrics;
        let (width, height, font_size) = self.resolve_dimensions(
            l.size,
            l.width,
            l.height,
            l.font_size,
            (340.0, 88.0, 34.0),
        );

        ResolvedLyricsWidgetConfig {
            enabled: self.enabled && l.enabled,
            width,
            height,
            font_size,
            color: l.color.clone(),
            bg_color: l.bg_color.clone(),
            background: l.background.unwrap_or(self.background),
            opacity: l.opacity.unwrap_or(self.opacity).clamp(0.0, 1.0),
            blur: l.blur.unwrap_or(self.blur),
            blur_strength: l.blur_strength.unwrap_or(self.blur_strength).clamp(0.0, 1.0),
            corner_radius: l.corner_radius.unwrap_or(self.corner_radius).max(0.0),
            border_width: l.border_width.unwrap_or(self.border_width).max(0.0),
            shadow: l.shadow.unwrap_or(self.shadow),
            center_in: l.center_in.unwrap_or(self.center_in),
            margin: l.margin.unwrap_or(self.margin).max(0.0),
            offset: l.offset.unwrap_or(self.offset),
            parallax: l.parallax.clone().unwrap_or_else(|| self.parallax.clone()),
        }
    }

    /// Resolves effective `[widget.text]` settings by falling back to `[widget]` defaults.
    pub fn resolve_text(&self) -> ResolvedTextWidgetConfig {
        let tx = &self.text;
        let (width, height, font_size) = self.resolve_dimensions(
            tx.size,
            tx.width,
            tx.height,
            tx.font_size,
            (180.0, 48.0, 18.0),
        );

        ResolvedTextWidgetConfig {
            enabled: self.enabled && tx.enabled,
            text: tx.text.clone(),
            width,
            height,
            font_size,
            color: tx.color.clone(),
            bg_color: tx.bg_color.clone(),
            background: tx.background.unwrap_or(self.background),
            opacity: tx.opacity.unwrap_or(self.opacity).clamp(0.0, 1.0),
            blur: tx.blur.unwrap_or(self.blur),
            blur_strength: tx.blur_strength.unwrap_or(self.blur_strength).clamp(0.0, 1.0),
            corner_radius: tx.corner_radius.unwrap_or(self.corner_radius).max(0.0),
            border_width: tx.border_width.unwrap_or(self.border_width).max(0.0),
            shadow: tx.shadow.unwrap_or(self.shadow),
            center_in: tx.center_in.unwrap_or(self.center_in),
            margin: tx.margin.unwrap_or(self.margin).max(0.0),
            offset: tx.offset.unwrap_or(self.offset),
            parallax: tx.parallax.clone().unwrap_or_else(|| self.parallax.clone()),
        }
    }

    /// Resolves effective `[widget.recorder]` settings by falling back to `[widget]` defaults.
    pub fn resolve_recorder(&self) -> ResolvedRecorderWidgetConfig {
        let rec = &self.recorder;
        let (width, height, _) = self.resolve_dimensions(
            rec.size,
            rec.width,
            rec.height,
            rec.font_size,
            (120.0, 56.0, 16.0),
        );

        ResolvedRecorderWidgetConfig {
            enabled: self.enabled && rec.enabled,
            output_dir: if rec.output_dir.trim().is_empty() {
                "~/Video".to_string()
            } else {
                rec.output_dir.clone()
            },
            fps: rec.fps.clamp(1, 240),
            target: if rec.target.trim().is_empty() {
                "screen".to_string()
            } else {
                rec.target.clone()
            },
            audio: rec.audio.trim().to_string(),
            width,
            height,
            color: rec.color.clone(),
            bg_color: rec.bg_color.clone(),
            background: rec.background.unwrap_or(self.background),
            opacity: rec.opacity.unwrap_or(self.opacity).clamp(0.0, 1.0),
            blur: rec.blur.unwrap_or(self.blur),
            blur_strength: rec.blur_strength.unwrap_or(self.blur_strength).clamp(0.0, 1.0),
            corner_radius: rec.corner_radius.unwrap_or(self.corner_radius).max(0.0),
            border_width: rec.border_width.unwrap_or(self.border_width).max(0.0),
            shadow: rec.shadow.unwrap_or(self.shadow),
            center_in: rec.center_in.unwrap_or(self.center_in),
            margin: rec.margin.unwrap_or(self.margin).max(0.0),
            offset: rec.offset.unwrap_or(self.offset),
            parallax: rec.parallax.clone().unwrap_or_else(|| self.parallax.clone()),
        }
    }
}

/// Top-level `shell.toml` configuration file (`~/.config/horizon/shell.toml`).
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct ShellConfigFile {
    pub shell: ShellSection,
    #[serde(alias = "widgets")]
    pub widget: WidgetConfig,
}

/// Effective resolved style for a shell element after merging `[shell]` and `[shell.<element>]`.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ResolvedShellStyle {
    pub opacity: f32,
    pub blur_enabled: bool,
    pub blur_strength: Option<f32>,
    pub corner_radius: f32,
}

impl ResolvedShellStyle {
    pub fn effective_blur_strength(self, default_strength: f32) -> f32 {
        if !self.blur_enabled {
            0.0
        } else {
            self.blur_strength.unwrap_or(default_strength).clamp(0.0, 1.0)
        }
    }
}

impl ShellConfigFile {
    fn resolve(&self, ov: &ShellOverride) -> ResolvedShellStyle {
        let blur = ov.blur.unwrap_or(self.shell.blur);
        ResolvedShellStyle {
            opacity: ov.opacity.unwrap_or(self.shell.opacity).clamp(0.0, 1.0),
            blur_enabled: blur.is_enabled(),
            blur_strength: blur.explicit_strength(),
            corner_radius: ov.corner_radius.unwrap_or(self.shell.corner_radius).max(0.0),
        }
    }

    pub fn resolve_bar(&self) -> ResolvedShellStyle {
        self.resolve(&self.shell.bar)
    }

    pub fn resolve_launcher(&self) -> ResolvedShellStyle {
        self.resolve(&self.shell.launcher)
    }

    pub fn resolve_wallpapers(&self) -> ResolvedShellStyle {
        self.resolve(&self.shell.wallpapers)
    }

    pub fn resolve_widgets(&self) -> ResolvedShellStyle {
        self.resolve(&self.shell.widgets)
    }
}

/// Watches `~/.config/horizon/shell.toml` and hot-reloads changes.
pub struct ShellConfigWatcher {
    path: PathBuf,
    last_modified: Option<SystemTime>,
    last_len: u64,
    last_check: Instant,
}

impl ShellConfigWatcher {
    pub fn init() -> (Self, ShellConfigFile) {
        let path = shell_config_file_path();
        if !path.exists() {
            if let Some(parent) = path.parent() {
                let _ = fs::create_dir_all(parent);
            }
            let default_cfg = ShellConfigFile::default();
            if let Ok(toml_str) = toml::to_string_pretty(&default_cfg) {
                if let Err(err) = fs::write(&path, toml_str) {
                    warn!(path = %path.display(), error = %err, "Failed to write default shell.toml");
                } else {
                    info!(path = %path.display(), "Created default shell.toml");
                }
            }
        }

        let cfg = load_shell_config_from(&path).unwrap_or_default();
        let meta = fs::metadata(&path).ok();
        let last_modified = meta.as_ref().and_then(|m| m.modified().ok());
        let last_len = meta.map(|m| m.len()).unwrap_or(0);
        info!(path = %path.display(), "Loaded Horizon-WM shell config");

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
    pub fn poll_reload(&mut self) -> Option<ShellConfigFile> {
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

        match load_shell_config_from(&self.path) {
            Ok(cfg) => {
                info!(path = %self.path.display(), "Hot-reloaded shell.toml");
                Some(cfg)
            }
            Err(err) => {
                error!(path = %self.path.display(), error = %err, "Failed to parse shell.toml");
                None
            }
        }
    }

    /// Forces an immediate reload of `shell.toml`.
    pub fn reload_now(&mut self) -> Result<ShellConfigFile, String> {
        let meta = fs::metadata(&self.path).map_err(|e| e.to_string())?;
        self.last_modified = meta.modified().ok();
        self.last_len = meta.len();
        let cfg = load_shell_config_from(&self.path)?;
        info!(path = %self.path.display(), "Reloaded shell.toml on request");
        Ok(cfg)
    }
}

fn shell_config_file_path() -> PathBuf {
    if let Ok(home) = std::env::var("HOME") {
        PathBuf::from(home).join(".config/horizon/shell.toml")
    } else {
        PathBuf::from("shell.toml")
    }
}

fn load_shell_config_from(path: &PathBuf) -> Result<ShellConfigFile, String> {
    let content = fs::read_to_string(path).map_err(|e| e.to_string())?;
    toml::from_str(&content).map_err(|e| e.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shell_toml_inherits_and_overrides_per_element() {
        let toml_str = r#"
[shell]
opacity = 0.72
blur = true
corner_radius = 16.0

[shell.bar]
opacity = 0.9
corner_radius = 22.0

[shell.launcher]
blur = 0.55

[shell.wallpapers]
blur = false
corner_radius = 12.0

[shell.widgets]
opacity = 0.4
"#;
        let cfg: ShellConfigFile = toml::from_str(toml_str).unwrap();

        let bar = cfg.resolve_bar();
        assert!((bar.opacity - 0.9).abs() < 1e-5);
        assert!(bar.blur_enabled);
        assert_eq!(bar.blur_strength, None);
        assert!((bar.corner_radius - 22.0).abs() < 1e-5);

        let launcher = cfg.resolve_launcher();
        assert!((launcher.opacity - 0.72).abs() < 1e-5);
        assert!(launcher.blur_enabled);
        assert_eq!(launcher.blur_strength, Some(0.55));
        assert!((launcher.corner_radius - 16.0).abs() < 1e-5);

        let wallpapers = cfg.resolve_wallpapers();
        assert!((wallpapers.opacity - 0.72).abs() < 1e-5);
        assert!(!wallpapers.blur_enabled);
        assert_eq!(wallpapers.effective_blur_strength(1.0), 0.0);
        assert!((wallpapers.corner_radius - 12.0).abs() < 1e-5);

        let widgets = cfg.resolve_widgets();
        assert!((widgets.opacity - 0.4).abs() < 1e-5);
        assert!(widgets.blur_enabled);
        assert!((widgets.corner_radius - 16.0).abs() < 1e-5);
    }

    #[test]
    fn shell_toml_supports_aliases() {
        let toml_str = r#"
[shell]
alpha = 0.6
blur = 0.8
border_radius = 24.0

[shell.top_bar]
opacity = 0.95
"#;
        let cfg: ShellConfigFile = toml::from_str(toml_str).unwrap();
        let bar = cfg.resolve_bar();
        assert!((bar.opacity - 0.95).abs() < 1e-5);
        assert!((bar.effective_blur_strength(0.7) - 0.8).abs() < 1e-5);
        assert!((bar.corner_radius - 24.0).abs() < 1e-5);
    }

    #[test]
    fn shell_toml_parses_widget_and_time_config() {
        let cfg: ShellConfigFile = toml::from_str(
            r#"
            [widget]
            enabled = true
            background = true
            opacity = 0.45
            blur = true
            blur_strength = 0.8
            center_in = "top"
            margin = 40.0

            [widget.parallax]
            enabled = true
            scale = 1.12
            strength = 0.1

            [widget.time]
            enabled = true
            size = [320, 140]
            font_size = 72.0
            center_in = "right"
            background = false
            format = "%H:%M:%S"
            "#,
        )
        .unwrap();

        assert!(cfg.widget.enabled);
        assert_eq!(cfg.widget.center_in, WidgetAnchor::Top);
        assert!((cfg.widget.opacity - 0.45).abs() < 1e-6);
        assert!(cfg.widget.blur);

        let resolved = cfg.widget.resolve_time();
        assert!(resolved.enabled);
        assert!((resolved.width - 320.0).abs() < 1e-6);
        assert!((resolved.height - 140.0).abs() < 1e-6);
        assert!((resolved.font_size - 72.0).abs() < 1e-6);
        assert_eq!(resolved.center_in, WidgetAnchor::Right);
        assert!(!resolved.background);
        assert_eq!(resolved.format, "%H:%M:%S");
        assert!(resolved.parallax.enabled);
        assert!((resolved.parallax.scale - 1.12).abs() < 1e-6);

        let scaled: ShellConfigFile = toml::from_str(
            r#"
            [widget]
            size = 1.5
            center_in = "bottom"
            "#,
        )
        .unwrap();
        let res_scaled = scaled.widget.resolve_time();
        assert_eq!(res_scaled.center_in, WidgetAnchor::Bottom);
        assert!((res_scaled.width - 390.0).abs() < 1e-6);
        assert!((res_scaled.height - 165.0).abs() < 1e-6);
        assert!((res_scaled.font_size - 84.0).abs() < 1e-6);

        let cal_cfg: ShellConfigFile = toml::from_str(
            r#"
            [widget.calendar]
            enabled = true
            size = [280, 240]
            font_size = 14.0
            center_in = "top-right"
            offset = [-12.0, 24.0]
            "#,
        )
        .unwrap();
        let res_cal = cal_cfg.widget.resolve_calendar();
        assert!(res_cal.enabled);
        assert!((res_cal.width - 280.0).abs() < 1e-6);
        assert!((res_cal.height - 240.0).abs() < 1e-6);
        assert!((res_cal.font_size - 14.0).abs() < 1e-6);
        assert_eq!(res_cal.center_in, WidgetAnchor::TopRight);
        assert_eq!(res_cal.offset, [-12.0, 24.0]);

        let lyrics_cfg: ShellConfigFile = toml::from_str(
            r#"
            [widget.lyrics]
            enabled = true
            size = [400, 96]
            font_size = 40.0
            center_in = "bottom"
            offset = [0.0, -40.0]
            "#,
        )
        .unwrap();
        let res_lyrics = lyrics_cfg.widget.resolve_lyrics();
        assert!(res_lyrics.enabled);
        assert!((res_lyrics.width - 400.0).abs() < 1e-6);
        assert!((res_lyrics.height - 96.0).abs() < 1e-6);
        assert!((res_lyrics.font_size - 40.0).abs() < 1e-6);
        assert_eq!(res_lyrics.center_in, WidgetAnchor::Bottom);
        assert_eq!(res_lyrics.offset, [0.0, -40.0]);
    }
}
