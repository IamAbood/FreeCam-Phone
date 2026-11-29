//! Settings persisted as TOML in %APPDATA%\FreeCamPhone\settings.toml.

use serde::{Deserialize, Serialize};
use std::path::PathBuf;

#[derive(Serialize, Deserialize, Clone, Copy, PartialEq, Debug, Default)]
pub enum Backend {
    /// Media Foundation on Windows 11, DirectShow otherwise.
    #[default]
    Auto,
    MediaFoundation,
    DirectShow,
    Both,
}

#[derive(Serialize, Deserialize, Clone, Debug)]
#[serde(default)]
pub struct Settings {
    /// Empty = auto-detect.
    pub adb_path: String,
    pub backend: Backend,
    pub mirror: bool,
    /// Turn the picture upside down (some phones/browsers deliver it rotated).
    pub rotate180: bool,
    /// Vertical (portrait) virtual camera.
    pub portrait: bool,
    pub start_with_windows: bool,
    /// 480 / 720 / 1080.
    pub resolution: u16,
    pub fps: u8,
    /// Render device for phone audio (e.g. "CABLE Input"); empty = off.
    pub audio_device: String,
    /// "usb:<serial>" / "wifi:<name>"; empty = automatic (USB preferred).
    pub device: String,
    /// Secret in the phone-browser URL; generated on first run.
    pub web_token: String,
    /// Phone browsers allowed on this PC (random ids the pages keep); cleared by "New link".
    pub allowed_phones: Vec<String>,
    /// Colour filter the PC applies to every frame.
    pub filter: Filter,
    /// Phone-browser effects (run on the phone): background (an index into
    /// BACKGROUNDS: none, blur or a picture), auto-framing.
    pub background: u8,
    pub framing: bool,
    /// The phone browser's microphone noise suppression.
    pub noise_suppression: bool,
    /// Saved looks, "1".."3" (Ctrl+Alt+F1..F3).
    pub presets: std::collections::BTreeMap<String, Preset>,
}

/// What the phone page puts behind you; the index is what goes over the wire.
pub const BACKGROUNDS: [&str; 8] = [
    "None",
    "Blur",
    "Dark",
    "Purple",
    "Sunset",
    "Lights",
    "Green screen",
    "Your picture",
];
/// BACKGROUNDS index of the user's own picture (background_path()).
pub const CUSTOM_BG: u8 = 7;
/// Largest background picture we send to the phone.
pub const MAX_BG_BYTES: usize = 6 * 1024 * 1024;

/// %APPDATA%\FreeCamPhone\background.img: a copy of the chosen picture.
pub fn background_path() -> Option<PathBuf> {
    Some(dir()?.join("background.img"))
}

/// A saved look: what "Use" puts back.
#[derive(Serialize, Deserialize, Clone, Copy, PartialEq, Debug, Default)]
#[serde(default)]
pub struct Preset {
    pub zoom: f32,
    pub filter: Filter,
    pub background: u8,
    pub framing: bool,
    pub mirror: bool,
}

#[derive(Serialize, Deserialize, Clone, Copy, PartialEq, Debug, Default)]
pub enum Filter {
    #[default]
    None,
    Warm,
    Cool,
    Vivid,
    Mono,
    Soft,
    Bright,
}

impl Filter {
    pub const ALL: [(Filter, &'static str); 7] = [
        (Filter::None, "None"),
        (Filter::Warm, "Warm"),
        (Filter::Cool, "Cool"),
        (Filter::Vivid, "Vivid"),
        (Filter::Mono, "B&W"),
        (Filter::Soft, "Soft skin"),
        (Filter::Bright, "Brighten"),
    ];

    pub fn apply(self, f: &mut framebus::Frame) {
        // Luma curve: gamma, then contrast around mid-grey, then lift.
        let lut = |gamma: f32, contrast: f32, lift: f32| -> [u8; 256] {
            std::array::from_fn(|i| {
                let g = (i as f32 / 255.0).powf(gamma) * 255.0;
                ((g - 128.0) * contrast + 128.0 + lift).clamp(0.0, 255.0) as u8
            })
        };
        match self {
            Filter::None => {}
            Filter::Warm => f.grade(&lut(1.0, 1.0, 4.0), 1.05, -8.0, 10.0),
            Filter::Cool => f.grade(&lut(1.0, 1.0, 0.0), 1.0, 10.0, -6.0),
            Filter::Vivid => f.grade(&lut(1.0, 1.15, 0.0), 1.35, 0.0, 0.0),
            Filter::Mono => f.grade(&lut(1.0, 1.1, 0.0), 0.0, 0.0, 0.0),
            Filter::Soft => {
                f.soften();
                f.grade(&lut(0.95, 0.95, 6.0), 0.95, 0.0, 2.0);
            }
            Filter::Bright => f.grade(&lut(0.75, 1.0, 0.0), 1.05, 0.0, 0.0),
        }
    }
}

impl Default for Settings {
    fn default() -> Self {
        Settings {
            adb_path: String::new(),
            backend: Backend::Auto,
            mirror: false,
            rotate180: false,
            portrait: false,
            start_with_windows: false,
            resolution: 720,
            fps: 30,
            audio_device: "CABLE Input".into(),
            device: String::new(),
            web_token: String::new(),
            allowed_phones: Vec::new(),
            filter: Filter::None,
            background: 0,
            framing: false,
            noise_suppression: true,
            presets: Default::default(),
        }
    }
}

/// %APPDATA%\FreeCamPhone
pub fn dir() -> Option<PathBuf> {
    Some(PathBuf::from(std::env::var_os("APPDATA")?).join("FreeCamPhone"))
}

fn path() -> Option<PathBuf> {
    Some(dir()?.join("settings.toml"))
}

impl Settings {
    pub fn load() -> Settings {
        path()
            .and_then(|p| std::fs::read_to_string(p).ok())
            .and_then(|s| toml::from_str(&s).ok())
            .unwrap_or_default()
    }

    pub fn save(&self) {
        let Some(p) = path() else { return };
        if let Some(dir) = p.parent() {
            let _ = std::fs::create_dir_all(dir);
        }
        if let Ok(s) = toml::to_string_pretty(self) {
            let _ = std::fs::write(p, s);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn toml_round_trip_and_defaults() {
        let mut s = Settings {
            mirror: true,
            backend: Backend::Both,
            ..Default::default()
        };
        let p = Preset {
            zoom: 2.0,
            filter: Filter::Warm,
            background: 3,
            framing: false,
            mirror: true,
        };
        s.presets.insert("2".into(), p);
        let back: Settings = toml::from_str(&toml::to_string(&s).unwrap()).unwrap();
        assert_eq!(back.presets.get("2"), Some(&p));
        assert!(back.mirror);
        assert_eq!(back.backend, Backend::Both);
        let partial: Settings = toml::from_str("fps = 60").unwrap();
        assert_eq!(partial.fps, 60);
        assert_eq!(partial.resolution, 720);
        // 0.9 files (blur flag instead of a background) still load, keeping the link.
        let old = "web_token = \"abc\"\nblur = true\n[presets.1]\nzoom = 2.0\nfilter = \"Warm\"\nblur = true\nframing = false\nmirror = false\n";
        let old: Settings = toml::from_str(old).unwrap();
        assert_eq!(old.web_token, "abc");
        assert_eq!(old.presets["1"].zoom, 2.0);
    }
}
