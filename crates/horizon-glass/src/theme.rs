use std::{
    env, fs,
    path::{Path, PathBuf},
};

use serde::{de, Deserialize, Deserializer, Serialize, Serializer};
use tracing::{debug, info, warn};

/// Material Design 3 color tokens (compatible with `matugen` JSON output).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct M3Theme {
    #[serde(with = "hex_color")]
    pub background: [u8; 4],
    #[serde(with = "hex_color")]
    pub on_background: [u8; 4],
    #[serde(with = "hex_color")]
    pub surface: [u8; 4],
    #[serde(with = "hex_color")]
    pub surface_dim: [u8; 4],
    #[serde(with = "hex_color")]
    pub surface_bright: [u8; 4],
    #[serde(with = "hex_color")]
    pub surface_container_lowest: [u8; 4],
    #[serde(with = "hex_color")]
    pub surface_container_low: [u8; 4],
    #[serde(with = "hex_color")]
    pub surface_container: [u8; 4],
    #[serde(with = "hex_color")]
    pub surface_container_high: [u8; 4],
    #[serde(with = "hex_color")]
    pub surface_container_highest: [u8; 4],
    #[serde(with = "hex_color")]
    pub on_surface: [u8; 4],
    #[serde(with = "hex_color")]
    pub surface_variant: [u8; 4],
    #[serde(with = "hex_color")]
    pub on_surface_variant: [u8; 4],
    #[serde(with = "hex_color")]
    pub surface_tint: [u8; 4],
    #[serde(with = "hex_color")]
    pub primary: [u8; 4],
    #[serde(with = "hex_color")]
    pub on_primary: [u8; 4],
    #[serde(with = "hex_color")]
    pub primary_container: [u8; 4],
    #[serde(with = "hex_color")]
    pub on_primary_container: [u8; 4],
    #[serde(with = "hex_color")]
    pub secondary: [u8; 4],
    #[serde(with = "hex_color")]
    pub on_secondary: [u8; 4],
    #[serde(with = "hex_color")]
    pub secondary_container: [u8; 4],
    #[serde(with = "hex_color")]
    pub on_secondary_container: [u8; 4],
    #[serde(with = "hex_color")]
    pub tertiary: [u8; 4],
    #[serde(with = "hex_color")]
    pub on_tertiary: [u8; 4],
    #[serde(with = "hex_color")]
    pub tertiary_container: [u8; 4],
    #[serde(with = "hex_color")]
    pub on_tertiary_container: [u8; 4],
    #[serde(with = "hex_color")]
    pub error: [u8; 4],
    #[serde(with = "hex_color")]
    pub on_error: [u8; 4],
    #[serde(with = "hex_color")]
    pub error_container: [u8; 4],
    #[serde(with = "hex_color")]
    pub on_error_container: [u8; 4],
    #[serde(with = "hex_color")]
    pub outline: [u8; 4],
    #[serde(with = "hex_color")]
    pub outline_variant: [u8; 4],
    #[serde(with = "hex_color")]
    pub shadow: [u8; 4],
    #[serde(with = "hex_color")]
    pub scrim: [u8; 4],
    #[serde(with = "hex_color")]
    pub inverse_surface: [u8; 4],
    #[serde(with = "hex_color")]
    pub inverse_on_surface: [u8; 4],
    #[serde(with = "hex_color")]
    pub inverse_primary: [u8; 4],
}

impl Default for M3Theme {
    fn default() -> Self {
        Self::dark_default()
    }
}

impl M3Theme {
    /// Default Material Design 3 dark tonal palette (used as fallback when `colors.json` is absent).
    pub fn dark_default() -> Self {
        Self {
            background: [0x11, 0x13, 0x18, 0xff],
            on_background: [0xe2, 0xe2, 0xe9, 0xff],
            surface: [0x11, 0x13, 0x18, 0xff],
            surface_dim: [0x11, 0x13, 0x18, 0xff],
            surface_bright: [0x37, 0x39, 0x3e, 0xff],
            surface_container_lowest: [0x0c, 0x0e, 0x13, 0xff],
            surface_container_low: [0x19, 0x1c, 0x20, 0xff],
            surface_container: [0x1d, 0x20, 0x24, 0xff],
            surface_container_high: [0x28, 0x2a, 0x2f, 0xff],
            surface_container_highest: [0x33, 0x35, 0x3a, 0xff],
            on_surface: [0xe2, 0xe2, 0xe9, 0xff],
            surface_variant: [0x44, 0x47, 0x4e, 0xff],
            on_surface_variant: [0xc4, 0xc6, 0xd0, 0xff],
            surface_tint: [0xaa, 0xc7, 0xff, 0xff],
            primary: [0xaa, 0xc7, 0xff, 0xff],
            on_primary: [0x0a, 0x30, 0x5f, 0xff],
            primary_container: [0x28, 0x47, 0x77, 0xff],
            on_primary_container: [0xd6, 0xe3, 0xff, 0xff],
            secondary: [0xbe, 0xc6, 0xdc, 0xff],
            on_secondary: [0x28, 0x31, 0x41, 0xff],
            secondary_container: [0x3e, 0x47, 0x59, 0xff],
            on_secondary_container: [0xda, 0xe2, 0xf9, 0xff],
            tertiary: [0xdd, 0xbc, 0xe0, 0xff],
            on_tertiary: [0x3f, 0x28, 0x44, 0xff],
            tertiary_container: [0x57, 0x3e, 0x5c, 0xff],
            on_tertiary_container: [0xfa, 0xd8, 0xfd, 0xff],
            error: [0xff, 0xb4, 0xab, 0xff],
            on_error: [0x69, 0x00, 0x05, 0xff],
            error_container: [0x93, 0x00, 0x0a, 0xff],
            on_error_container: [0xff, 0xda, 0xd6, 0xff],
            outline: [0x8e, 0x90, 0x99, 0xff],
            outline_variant: [0x44, 0x47, 0x4e, 0xff],
            shadow: [0x00, 0x00, 0x00, 0xff],
            scrim: [0x00, 0x00, 0x00, 0xff],
            inverse_surface: [0xe2, 0xe2, 0xe9, 0xff],
            inverse_on_surface: [0x2e, 0x30, 0x36, 0xff],
            inverse_primary: [0x41, 0x5f, 0x91, 0xff],
        }
    }

    /// Returns `~/.config/horizon/colors.json` if `HOME` is set.
    pub fn default_path() -> Option<PathBuf> {
        env::var_os("HOME").map(|h| PathBuf::from(h).join(".config/horizon/colors.json"))
    }

    /// Loads theme from `~/.config/horizon/colors.json`, falling back to [`M3Theme::dark_default`].
    pub fn load_default() -> Self {
        let Some(path) = Self::default_path() else {
            return Self::dark_default();
        };
        Self::load_from_file(&path).unwrap_or_else(Self::dark_default)
    }

    /// Loads an `M3Theme` from a JSON file (supports flat hex JSON and `matugen` nested `colors` JSON).
    pub fn load_from_file(path: &Path) -> Option<Self> {
        let contents = match fs::read_to_string(path) {
            Ok(s) => s,
            Err(err) => {
                debug!(path = %path.display(), error = %err, "horizon-glass: colors.json not loaded, using dark M3 default");
                return None;
            }
        };

        match Self::from_json_str(&contents) {
            Ok(theme) => {
                info!(path = %path.display(), "horizon-glass: loaded Material 3 theme");
                Some(theme)
            }
            Err(err) => {
                warn!(path = %path.display(), error = %err, "horizon-glass: failed to parse colors.json, using dark M3 default");
                None
            }
        }
    }

    /// Parses an `M3Theme` from JSON, supporting both flat `{ "primary": "#..." }`
    /// and `matugen` `{ "colors": { "dark": { ... } } }` / `{ "colors": { "primary": { "dark": "#..." } } }` schemas.
    pub fn from_json_str(json: &str) -> Result<Self, serde_json::Error> {
        let val: serde_json::Value = serde_json::from_str(json)?;
        if let Some(colors) = val.get("colors") {
            if let Some(dark) = colors.get("dark") {
                if dark.is_object() {
                    return serde_json::from_value(dark.clone());
                }
            }
            if let Some(obj) = colors.as_object() {
                let mut flat = serde_json::Map::new();
                for (k, v) in obj {
                    if let Some(dark_val) = v.get("dark") {
                        flat.insert(k.clone(), dark_val.clone());
                    } else if v.is_string() {
                        flat.insert(k.clone(), v.clone());
                    }
                }
                if !flat.is_empty() {
                    return serde_json::from_value(serde_json::Value::Object(flat));
                }
            }
        }
        serde_json::from_value(val)
    }

    /// Converts `[u8; 4]` RGBA to normalized `[f32; 4]`.
    pub fn to_f32(rgba: [u8; 4]) -> [f32; 4] {
        [
            rgba[0] as f32 / 255.0,
            rgba[1] as f32 / 255.0,
            rgba[2] as f32 / 255.0,
            rgba[3] as f32 / 255.0,
        ]
    }

    /// Returns a copy of `rgba` with the alpha channel replaced.
    pub fn with_alpha(rgba: [u8; 4], alpha: u8) -> [u8; 4] {
        [rgba[0], rgba[1], rgba[2], alpha]
    }
}

/// Parses `#RRGGBB` or `#RRGGBBAA` (with or without leading `#`).
pub fn parse_hex_rgba(s: &str) -> Option<[u8; 4]> {
    let hex = s.trim().strip_prefix('#').unwrap_or(s.trim());
    match hex.len() {
        6 => {
            let r = u8::from_str_radix(&hex[0..2], 16).ok()?;
            let g = u8::from_str_radix(&hex[2..4], 16).ok()?;
            let b = u8::from_str_radix(&hex[4..6], 16).ok()?;
            Some([r, g, b, 255])
        }
        8 => {
            let r = u8::from_str_radix(&hex[0..2], 16).ok()?;
            let g = u8::from_str_radix(&hex[2..4], 16).ok()?;
            let b = u8::from_str_radix(&hex[4..6], 16).ok()?;
            let a = u8::from_str_radix(&hex[6..8], 16).ok()?;
            Some([r, g, b, a])
        }
        _ => None,
    }
}

mod hex_color {
    use super::*;

    pub fn serialize<S>(color: &[u8; 4], serializer: S) -> Result<S::Ok, S::Error>
    where
        S: Serializer,
    {
        if color[3] == 255 {
            serializer.serialize_str(&format!("#{:02x}{:02x}{:02x}", color[0], color[1], color[2]))
        } else {
            serializer.serialize_str(&format!(
                "#{:02x}{:02x}{:02x}{:02x}",
                color[0], color[1], color[2], color[3]
            ))
        }
    }

    pub fn deserialize<'de, D>(deserializer: D) -> Result<[u8; 4], D::Error>
    where
        D: Deserializer<'de>,
    {
        struct HexOrArray;

        impl<'de> de::Visitor<'de> for HexOrArray {
            type Value = [u8; 4];

            fn expecting(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
                f.write_str("a #RRGGBB hex string or [r, g, b, a] array")
            }

            fn visit_str<E>(self, v: &str) -> Result<[u8; 4], E>
            where
                E: de::Error,
            {
                parse_hex_rgba(v)
                    .ok_or_else(|| de::Error::custom(format!("invalid hex color: {v}")))
            }

            fn visit_seq<A>(self, mut seq: A) -> Result<[u8; 4], A::Error>
            where
                A: de::SeqAccess<'de>,
            {
                let r: u8 = seq
                    .next_element()?
                    .ok_or_else(|| de::Error::invalid_length(0, &self))?;
                let g: u8 = seq
                    .next_element()?
                    .ok_or_else(|| de::Error::invalid_length(1, &self))?;
                let b: u8 = seq
                    .next_element()?
                    .ok_or_else(|| de::Error::invalid_length(2, &self))?;
                let a: u8 = seq.next_element()?.unwrap_or(255);
                Ok([r, g, b, a])
            }
        }

        deserializer.deserialize_any(HexOrArray)
    }
}
