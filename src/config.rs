use std::path::PathBuf;

use serde::{Deserialize, Serialize};

use crate::keys;
use crate::socd::SocdMode;

pub const VALORANT_EXE: &str = "VALORANT-Win64-Shipping.exe";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum Lang {
    En,
    Ru,
}

impl Lang {
    pub fn system_default() -> Self {
        if crate::win::user_prefers_russian() {
            Lang::Ru
        } else {
            Lang::En
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
pub enum Method {
    /// Low-level keyboard hook. Can swallow events, supports neutral mode.
    #[default]
    Release,
    /// Raw Input only. Never sits in the hook chain, plays nice with macros.
    Hybrid,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct KeyPair {
    pub a: u16,
    pub b: u16,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Profile {
    pub name: String,
    /// Executable name, compared case-insensitively. Empty = not set.
    pub exe: String,
    /// Used when the process can't be opened to read its name.
    pub title_hint: String,
    /// Ignore `exe` and run in every window. Handy for testing in Notepad.
    pub any_window: bool,
    pub method: Method,
    pub mode: SocdMode,
    pub pairs: Vec<KeyPair>,
}

impl Default for Profile {
    fn default() -> Self {
        Self {
            name: String::new(),
            exe: String::new(),
            title_hint: String::new(),
            any_window: false,
            method: Method::Release,
            mode: SocdMode::LastWins,
            pairs: vec![KeyPair {
                a: keys::VK_A,
                b: keys::VK_D,
            }],
        }
    }
}

impl Profile {
    pub fn valorant() -> Self {
        Self {
            name: "VALORANT".into(),
            exe: VALORANT_EXE.into(),
            title_hint: "VALORANT".into(),
            ..Default::default()
        }
    }

    pub fn matches(&self, exe: Option<&str>, title: &str) -> bool {
        if self.any_window {
            return true;
        }
        match exe {
            Some(exe) => !self.exe.is_empty() && exe.eq_ignore_ascii_case(&self.exe),
            None => {
                !self.title_hint.is_empty()
                    && title
                        .to_lowercase()
                        .contains(&self.title_hint.to_lowercase())
            }
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Config {
    pub lang: Lang,
    pub enabled: bool,
    pub toggle_hotkey: Option<u16>,
    pub start_minimized: bool,
    pub close_to_tray: bool,
    pub check_updates: bool,
    pub profiles: Vec<Profile>,
    pub selected: usize,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            lang: Lang::system_default(),
            enabled: true,
            toggle_hotkey: Some(keys::VK_F8),
            start_minimized: false,
            close_to_tray: true,
            check_updates: true,
            profiles: vec![Profile::valorant()],
            selected: 0,
        }
    }
}

impl Config {
    pub fn path() -> PathBuf {
        let base = std::env::var_os("APPDATA")
            .map(PathBuf::from)
            .unwrap_or_else(|| PathBuf::from("."));
        base.join("Kiseki").join("config.json")
    }

    pub fn load() -> Self {
        let path = Self::path();
        let Ok(text) = std::fs::read_to_string(&path) else {
            return Self::default();
        };
        match serde_json::from_str::<Config>(&text) {
            Ok(mut cfg) => {
                cfg.fix_up();
                cfg
            }
            Err(err) => {
                // Keep the broken file around instead of silently eating the
                // user's profiles.
                let backup = path.with_extension("json.broken");
                let _ = std::fs::rename(&path, &backup);
                eprintln!("config is broken ({err}), moved to {}", backup.display());
                Self::default()
            }
        }
    }

    pub fn save(&self) -> std::io::Result<()> {
        let path = Self::path();
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir)?;
        }
        let text = serde_json::to_string_pretty(self).expect("config always serializes");
        // Write to a temp file first so a crash can't leave half a config behind.
        let tmp = path.with_extension("json.tmp");
        std::fs::write(&tmp, text)?;
        std::fs::rename(&tmp, &path)
    }

    fn fix_up(&mut self) {
        if self.selected >= self.profiles.len() {
            self.selected = 0;
        }
    }

    /// Finds the profile for the foreground window. Specific profiles beat
    /// "any window" ones, so a test profile doesn't shadow the real game.
    pub fn profile_for(&self, exe: Option<&str>, title: &str) -> Option<usize> {
        let specific = self
            .profiles
            .iter()
            .position(|p| !p.any_window && p.matches(exe, title));
        specific.or_else(|| self.profiles.iter().position(|p| p.any_window))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn valorant_matches_by_exe_and_title() {
        let p = Profile::valorant();
        assert!(p.matches(Some("valorant-win64-shipping.exe"), ""));
        assert!(!p.matches(Some("notepad.exe"), "VALORANT"));
        assert!(p.matches(None, "VALORANT  "));
    }

    #[test]
    fn specific_profile_wins_over_any_window() {
        let mut cfg = Config::default();
        cfg.profiles.insert(
            0,
            Profile {
                name: "test".into(),
                any_window: true,
                ..Default::default()
            },
        );
        assert_eq!(cfg.profile_for(Some(VALORANT_EXE), ""), Some(1));
        assert_eq!(cfg.profile_for(Some("notepad.exe"), ""), Some(0));
    }

    #[test]
    fn old_configs_get_defaults_for_new_fields() {
        let cfg: Config = serde_json::from_str(r#"{"enabled": false}"#).unwrap();
        assert!(!cfg.enabled);
        assert_eq!(cfg.profiles.len(), 1);
    }
}
