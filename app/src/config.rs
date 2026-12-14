//! Settings kept between runs in a small TOML file (`%APPDATA%\MuseControl\config.toml`
//! on Windows, `~/.config/MuseControl/config.toml` on Linux). Versions before the
//! name MuseControl kept them under `TX-RZ50`: [`migrate`] moves them over once.

use std::fs;
use std::net::IpAddr;
use std::path::PathBuf;

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Config {
    /// The receiver last connected to, so `--host` can be left out.
    pub host: Option<IpAddr>,
    /// Icon in the notification area; closing the window then only hides it.
    pub tray: bool,
    /// Starts in the notification area (minimized when there is no icon).
    pub start_minimized: bool,
    pub hotkeys: Hotkeys,
    /// Folders scanned for the "Musique du PC" screen.
    pub music_folders: Vec<PathBuf>,
    /// Description address of the receiver's DLNA renderer, once found.
    pub renderer: Option<String>,
    /// The output whose sound "Son du PC" sends (Windows' id); none: Windows' default
    /// output, whichever it is.
    pub pc_sound_output: Option<String>,
    /// The way through the music last used: `albums`, `artists`, `genres` or `titles`.
    pub music_view: String,
    /// Language of the interface: `auto` (the system's), `fr` or `en`.
    pub language: String,
    /// Looks for a newer version on GitHub at start (at most once a day).
    pub check_updates: bool,
    /// When it last looked (seconds since 1970).
    pub update_checked_at: Option<u64>,
    /// A version the user chose to skip: not offered again.
    pub update_skip: Option<String>,
}

/// Keyboard shortcuts that work in every application, written like
/// `ctrl+alt+ArrowUp` (modifiers `ctrl`, `alt`, `shift`, `super`; key names from the
/// W3C `code` values: `KeyM`, `ArrowUp`, `F9`, …).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Hotkeys {
    pub enabled: bool,
    pub volume_up: String,
    pub volume_down: String,
    pub mute: String,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            host: None,
            tray: true,
            start_minimized: false,
            hotkeys: Hotkeys::default(),
            music_folders: Vec::new(),
            renderer: None,
            pc_sound_output: None,
            music_view: "albums".into(),
            language: "auto".into(),
            check_updates: true,
            update_checked_at: None,
            update_skip: None,
        }
    }
}

impl Default for Hotkeys {
    fn default() -> Self {
        Self {
            enabled: true,
            volume_up: "ctrl+alt+ArrowUp".into(),
            volume_down: "ctrl+alt+ArrowDown".into(),
            mute: "ctrl+alt+KeyM".into(),
        }
    }
}

impl Config {
    pub fn path() -> Option<PathBuf> {
        Some(dirs::config_dir()?.join(folder()).join("config.toml"))
    }

    /// The saved settings; the defaults when there is no file or it cannot be read.
    pub fn load() -> Self {
        Self::path()
            .and_then(|p| fs::read_to_string(p).ok())
            .map(|text| Self::parse(&text))
            .unwrap_or_default()
    }

    pub fn parse(text: &str) -> Self {
        toml::from_str(text).unwrap_or_default()
    }

    pub fn save(&self) -> std::io::Result<()> {
        let path = Self::path().ok_or_else(|| std::io::Error::other("no settings folder"))?;
        if let Some(dir) = path.parent() {
            fs::create_dir_all(dir)?;
        }
        let text = toml::to_string_pretty(self).map_err(std::io::Error::other)?;
        fs::write(path, text)
    }

    /// Changes the saved settings (read again first, so other changes are kept).
    pub fn update(change: impl FnOnce(&mut Self)) -> Self {
        let mut cfg = Self::load();
        let before = cfg.clone();
        change(&mut cfg);
        if cfg != before {
            let _ = cfg.save();
        }
        cfg
    }

    /// The folder for the music index and the album covers.
    pub fn cache_dir() -> PathBuf {
        dirs::cache_dir()
            .unwrap_or_else(std::env::temp_dir)
            .join(folder())
    }

    /// Remembers the receiver's address when it changed. A simulated receiver on this
    /// computer is never remembered: the next normal start would look for it there.
    pub fn remember_host(ip: IpAddr) {
        if ip.is_loopback() {
            return;
        }
        let mut cfg = Self::load();
        if cfg.host != Some(ip) {
            cfg.host = Some(ip);
            let _ = cfg.save();
        }
    }
}

/// `MuseControl`, or `MuseControl-<name>` for a test copy started with `MUSECONTROL_INSTANCE`
/// (its settings and cache stay apart from the everyday ones).
fn folder() -> String {
    match std::env::var("MUSECONTROL_INSTANCE") {
        Ok(name) if !name.is_empty() => format!("MuseControl-{name}"),
        _ => "MuseControl".to_owned(),
    }
}

/// Moves the settings and the music cache of the versions named TX-RZ50 to the
/// MuseControl folders, once: only when the new folder does not exist yet.
pub fn migrate() {
    let new = folder();
    let Some(old) = new
        .strip_prefix("MuseControl")
        .map(|rest| format!("TX-RZ50{rest}"))
    else {
        return;
    };
    for base in [dirs::config_dir(), dirs::cache_dir()]
        .into_iter()
        .flatten()
    {
        let (from, to) = (base.join(&old), base.join(&new));
        if from.is_dir() && !to.exists() {
            let _ = fs::rename(&from, &to);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn missing_entries_take_the_defaults() {
        let cfg = Config::parse("host = \"192.168.1.20\"\n[hotkeys]\nenabled = false\n");
        assert_eq!(cfg.host, Some("192.168.1.20".parse().unwrap()));
        assert!(cfg.tray);
        assert!(!cfg.hotkeys.enabled);
        assert_eq!(cfg.hotkeys.mute, "ctrl+alt+KeyM");
        assert_eq!(Config::parse("not toml ["), Config::default());
    }

    #[test]
    fn round_trip() {
        let cfg = Config {
            host: Some("10.0.0.2".parse().unwrap()),
            music_folders: vec!["D:\\Musique".into()],
            renderer: Some("http://10.0.0.2:8888/upnp_descriptor_0".into()),
            ..Config::default()
        };
        let text = toml::to_string_pretty(&cfg).unwrap();
        assert_eq!(Config::parse(&text), cfg);
    }
}
