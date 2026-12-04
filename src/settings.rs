//! Persistent user settings, stored as JSON in the platform's config folder:
//!
//! * Windows: `%APPDATA%\AutoKey\settings.json`
//! * macOS:   `~/Library/Application Support/AutoKey/settings.json`

use std::path::PathBuf;

use serde::{Deserialize, Serialize};

use crate::hotkeys::Shortcut;
use crate::platform;
use crate::typing::{KeyMode, TypingProfile};

pub const MIN_FONT_SIZE: f32 = 11.0;
pub const MAX_FONT_SIZE: f32 = 24.0;
pub const DEFAULT_FONT_SIZE: f32 = 14.0;
pub const MAX_START_DELAY: f32 = 10.0;

/// The accent colour that matches the AutoKey icon.
pub const DEFAULT_ACCENT: [u8; 3] = [0x1E, 0x63, 0xE9];

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum ThemeMode {
    #[default]
    System,
    Light,
    Dark,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    // Appearance
    pub theme: ThemeMode,
    pub accent: [u8; 3],
    pub font_size: f32,

    // Typing
    pub profile: TypingProfile,
    /// Seconds to wait after pressing Start, to click into the target window.
    pub start_delay: f32,
    pub hide_while_typing: bool,
    /// Show a small always-on-top panel with progress and controls while typing.
    pub show_status_panel: bool,
    /// Where the user last left the status panel (top-left corner, in points).
    pub status_panel_pos: Option<[f32; 2]>,
    pub pause_on_focus_change: bool,
    pub shift_enter_newlines: bool,
    pub skip_indentation: bool,
    pub key_mode: KeyMode,

    // Hotkeys
    pub hotkeys_enabled: bool,
    pub start_hotkey: Shortcut,
    pub stop_hotkey: Shortcut,
    /// Turns `hide_from_capture` on and off; none unless the user picks one.
    pub hide_hotkey: Option<Shortcut>,
    pub escape_stops: bool,

    // Window & privacy
    pub always_on_top: bool,
    /// Keep AutoKey's windows out of screenshots, screen recordings, screen sharing and remote
    /// access apps; they still show on this computer's screen.
    pub hide_from_capture: bool,
    pub remember_text: bool,
    pub text: String,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            theme: ThemeMode::System,
            accent: DEFAULT_ACCENT,
            font_size: DEFAULT_FONT_SIZE,
            profile: TypingProfile::default(),
            start_delay: 3.0,
            hide_while_typing: true,
            show_status_panel: true,
            status_panel_pos: None,
            pause_on_focus_change: true,
            shift_enter_newlines: false,
            skip_indentation: false,
            key_mode: KeyMode::Unicode,
            hotkeys_enabled: true,
            start_hotkey: Shortcut::default_start(),
            stop_hotkey: Shortcut::default_stop(),
            hide_hotkey: None,
            escape_stops: true,
            always_on_top: false,
            hide_from_capture: false,
            remember_text: false,
            text: String::new(),
        }
    }
}

impl Settings {
    pub fn path() -> Option<PathBuf> {
        platform::config_dir().map(|dir| dir.join("settings.json"))
    }

    /// Loads the settings file, falling back to defaults if it is missing or invalid.
    pub fn load() -> Self {
        let mut settings = Self::path()
            .and_then(|path| std::fs::read_to_string(path).ok())
            // Editors such as Notepad may add a byte-order mark, which JSON does not allow.
            .and_then(|json| serde_json::from_str::<Self>(json.trim_start_matches('\u{feff}')).ok())
            .unwrap_or_default();
        settings.sanitize();
        settings
    }

    pub fn save(&self) -> std::io::Result<()> {
        let Some(path) = Self::path() else {
            return Err(std::io::Error::new(std::io::ErrorKind::NotFound, "no config folder"));
        };
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir)?;
        }
        let mut stored = self.clone();
        if !stored.remember_text {
            stored.text.clear();
        }
        let json = serde_json::to_string_pretty(&stored).map_err(std::io::Error::other)?;
        // Write to a temporary file first so a crash never leaves a half-written file behind.
        let tmp = path.with_extension("json.tmp");
        std::fs::write(&tmp, json)?;
        std::fs::rename(&tmp, &path)
    }

    pub fn sanitize(&mut self) {
        self.font_size = if self.font_size.is_finite() {
            self.font_size.clamp(MIN_FONT_SIZE, MAX_FONT_SIZE)
        } else {
            DEFAULT_FONT_SIZE
        };
        self.start_delay =
            if self.start_delay.is_finite() { self.start_delay.clamp(0.0, MAX_START_DELAY) } else { 3.0 };
        self.profile.sanitize();
        if self.status_panel_pos.is_some_and(|[x, y]| !x.is_finite() || !y.is_finite()) {
            self.status_panel_pos = None;
        }
        if self.start_hotkey == self.stop_hotkey {
            self.stop_hotkey = Shortcut::default_stop();
            if self.start_hotkey == self.stop_hotkey {
                self.start_hotkey = Shortcut::default_start();
            }
        }
        if self.hide_hotkey_clashes() {
            self.hide_hotkey = None;
        }
        if !self.remember_text {
            self.text.clear();
        }
    }

    /// Whether the hide hotkey is the same as the start or the stop hotkey.
    pub fn hide_hotkey_clashes(&self) -> bool {
        self.hide_hotkey.is_some_and(|hide| hide == self.start_hotkey || hide == self.stop_hotkey)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::hotkeys::HotkeyKey;

    #[test]
    fn settings_round_trip_through_json() {
        let hide_hotkey = Some(Shortcut { ctrl: true, key: HotkeyKey::F12, ..Shortcut::default_start() });
        let mut settings = Settings { theme: ThemeMode::Dark, font_size: 18.0, hide_hotkey, ..Settings::default() };
        settings.profile.wpm = 77.0;
        let json = serde_json::to_string(&settings).unwrap();
        let back: Settings = serde_json::from_str(&json).unwrap();
        assert_eq!(back, settings);
    }

    #[test]
    fn missing_fields_use_defaults() {
        let back: Settings = serde_json::from_str(r#"{ "theme": "Light" }"#).unwrap();
        assert_eq!(back.theme, ThemeMode::Light);
        assert_eq!(back.font_size, DEFAULT_FONT_SIZE);
        assert_eq!(back.accent, DEFAULT_ACCENT);
        assert!(!back.hide_from_capture);
        assert_eq!(back.hide_hotkey, None);
    }

    #[test]
    fn a_hide_hotkey_that_clashes_is_dropped() {
        let mut settings = Settings { hide_hotkey: Some(Shortcut::default_stop()), ..Settings::default() };
        assert!(settings.hide_hotkey_clashes());
        settings.sanitize();
        assert_eq!(settings.hide_hotkey, None);

        let own_key = Some(Shortcut { key: HotkeyKey::F12, ..Shortcut::default_start() });
        let mut settings = Settings { hide_hotkey: own_key, ..Settings::default() };
        settings.sanitize();
        assert_eq!(settings.hide_hotkey, own_key);
    }

    #[test]
    fn sanitize_fixes_out_of_range_values() {
        let mut settings = Settings { font_size: 99.0, start_delay: -4.0, ..Settings::default() };
        settings.sanitize();
        assert_eq!(settings.font_size, MAX_FONT_SIZE);
        assert_eq!(settings.start_delay, 0.0);
    }
}
