//! System-wide hotkeys, so typing can be started, paused and stopped while
//! another application has keyboard focus.

use std::sync::{Arc, Mutex};

use eframe::egui;
use global_hotkey::hotkey::{Code, HotKey, Modifiers};
use global_hotkey::{GlobalHotKeyEvent, GlobalHotKeyManager, HotKeyState};
use serde::{Deserialize, Serialize};

/// Keys that can be used for hotkeys. Only keys that AutoKey never types itself
/// are offered, so a hotkey can never be triggered by the simulated typing.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum HotkeyKey {
    F1,
    F2,
    F3,
    F4,
    F5,
    F6,
    F7,
    F8,
    F9,
    F10,
    F11,
    F12,
    Insert,
    Home,
    End,
    PageUp,
    PageDown,
}

impl HotkeyKey {
    pub const ALL: [HotkeyKey; 17] = [
        Self::F1,
        Self::F2,
        Self::F3,
        Self::F4,
        Self::F5,
        Self::F6,
        Self::F7,
        Self::F8,
        Self::F9,
        Self::F10,
        Self::F11,
        Self::F12,
        Self::Insert,
        Self::Home,
        Self::End,
        Self::PageUp,
        Self::PageDown,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Self::F1 => "F1",
            Self::F2 => "F2",
            Self::F3 => "F3",
            Self::F4 => "F4",
            Self::F5 => "F5",
            Self::F6 => "F6",
            Self::F7 => "F7",
            Self::F8 => "F8",
            Self::F9 => "F9",
            Self::F10 => "F10",
            Self::F11 => "F11",
            Self::F12 => "F12",
            Self::Insert => "Insert",
            Self::Home => "Home",
            Self::End => "End",
            Self::PageUp => "Page Up",
            Self::PageDown => "Page Down",
        }
    }

    fn code(self) -> Code {
        match self {
            Self::F1 => Code::F1,
            Self::F2 => Code::F2,
            Self::F3 => Code::F3,
            Self::F4 => Code::F4,
            Self::F5 => Code::F5,
            Self::F6 => Code::F6,
            Self::F7 => Code::F7,
            Self::F8 => Code::F8,
            Self::F9 => Code::F9,
            Self::F10 => Code::F10,
            Self::F11 => Code::F11,
            Self::F12 => Code::F12,
            Self::Insert => Code::Insert,
            Self::Home => Code::Home,
            Self::End => Code::End,
            Self::PageUp => Code::PageUp,
            Self::PageDown => Code::PageDown,
        }
    }
}

/// Modifier names as they appear on the keyboard of the current platform.
pub const CTRL_LABEL: &str = if cfg!(target_os = "macos") { "Control" } else { "Ctrl" };
pub const ALT_LABEL: &str = if cfg!(target_os = "macos") { "Option" } else { "Alt" };
pub const META_LABEL: &str = if cfg!(target_os = "macos") { "Command" } else { "Win" };

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Shortcut {
    pub ctrl: bool,
    pub alt: bool,
    pub shift: bool,
    pub meta: bool,
    pub key: HotkeyKey,
}

impl Default for Shortcut {
    fn default() -> Self {
        Self::default_start()
    }
}

impl Shortcut {
    pub fn default_start() -> Self {
        Self { ctrl: false, alt: false, shift: false, meta: false, key: HotkeyKey::F8 }
    }

    pub fn default_stop() -> Self {
        Self { key: HotkeyKey::F9, ..Self::default_start() }
    }

    /// Alternatives tried when a default hotkey is already taken by another app.
    pub fn fallbacks(action: HotkeyAction) -> Vec<Shortcut> {
        let plain = |key| Shortcut { key, ..Self::default_start() };
        let ctrl = |key| Shortcut { ctrl: true, key, ..Self::default_start() };
        match action {
            HotkeyAction::StartPause => vec![
                plain(HotkeyKey::F7),
                plain(HotkeyKey::F10),
                plain(HotkeyKey::F6),
                ctrl(HotkeyKey::F8),
                ctrl(HotkeyKey::F7),
            ],
            HotkeyAction::Stop => {
                vec![plain(HotkeyKey::F10), plain(HotkeyKey::F11), ctrl(HotkeyKey::F9), ctrl(HotkeyKey::F10)]
            }
            // No default to stand in for: the user picks this one.
            HotkeyAction::HideFromCapture => Vec::new(),
        }
    }

    pub fn has_modifiers(&self) -> bool {
        self.ctrl || self.alt || self.shift || self.meta
    }

    pub fn label(&self) -> String {
        let mut parts: Vec<&str> = Vec::new();
        if self.ctrl {
            parts.push(CTRL_LABEL);
        }
        if self.alt {
            parts.push(ALT_LABEL);
        }
        if self.shift {
            parts.push("Shift");
        }
        if self.meta {
            parts.push(if cfg!(target_os = "macos") { "Cmd" } else { META_LABEL });
        }
        parts.push(self.key.label());
        parts.join("+")
    }

    fn to_hotkey(self) -> HotKey {
        let mut mods = Modifiers::empty();
        mods.set(Modifiers::CONTROL, self.ctrl);
        mods.set(Modifiers::ALT, self.alt);
        mods.set(Modifiers::SHIFT, self.shift);
        mods.set(Modifiers::META, self.meta);
        HotKey::new(Some(mods), self.key.code())
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum HotkeyAction {
    /// Start typing, or pause / resume it.
    StartPause,
    Stop,
    /// Turn "Hide from screen sharing" on or off.
    HideFromCapture,
}

pub struct Hotkeys {
    manager: Option<GlobalHotKeyManager>,
    queue: Arc<Mutex<Vec<u32>>>,
    registered: Vec<(HotKey, HotkeyAction)>,
    escape: Option<HotKey>,
    /// The hotkeys last asked for (see `configure`).
    config: Option<Vec<(Shortcut, HotkeyAction)>>,
    /// Problem to show in the settings window (e.g. a hotkey taken by another app).
    pub error: Option<String>,
}

impl Hotkeys {
    pub fn new(ctx: &egui::Context) -> Self {
        let queue = Arc::new(Mutex::new(Vec::new()));
        let (manager, error) = match GlobalHotKeyManager::new() {
            Ok(manager) => (Some(manager), None),
            Err(err) => (None, Some(format!("Global hotkeys are not available on this system ({err})."))),
        };
        if manager.is_some() {
            let queue = Arc::clone(&queue);
            let ctx = ctx.clone();
            // Events arrive on the UI thread, outside egui's frame: queue them and wake the
            // UI, which handles them on its next frame.
            GlobalHotKeyEvent::set_event_handler(Some(move |event: GlobalHotKeyEvent| {
                if event.state == HotKeyState::Pressed {
                    if let Ok(mut queue) = queue.lock() {
                        queue.push(event.id);
                    }
                    ctx.request_repaint();
                }
            }));
        }
        Self { manager, queue, registered: Vec::new(), escape: None, config: None, error }
    }

    pub fn available(&self) -> bool {
        self.manager.is_some()
    }

    /// Registers `hotkeys`, which must all differ, in place of the current ones (does nothing
    /// if they are unchanged). Returns the actions whose hotkey could not be registered.
    pub fn configure(&mut self, hotkeys: &[(Shortcut, HotkeyAction)]) -> Vec<HotkeyAction> {
        if self.config.as_deref() == Some(hotkeys) {
            return Vec::new();
        }
        self.config = Some(hotkeys.to_vec());
        let Some(manager) = &self.manager else { return Vec::new() };

        for (hotkey, _) in self.registered.drain(..) {
            let _ = manager.unregister(hotkey);
        }
        self.error = None;
        let mut failed = Vec::new();
        let mut labels = Vec::new();
        for &(shortcut, action) in hotkeys {
            let hotkey = shortcut.to_hotkey();
            match manager.register(hotkey) {
                Ok(()) => self.registered.push((hotkey, action)),
                Err(_) => {
                    failed.push(action);
                    labels.push(shortcut.label());
                }
            }
        }
        if !labels.is_empty() {
            let it = if labels.len() == 1 { "it" } else { "them" };
            self.error = Some(format!(
                "Could not register {} – another app already uses {it}. Pick a different key.",
                labels.join(" and ")
            ));
        }
        failed
    }

    /// Whether `shortcut` could be registered right now (it is not taken by another app).
    pub fn is_free(&self, shortcut: Shortcut) -> bool {
        let Some(manager) = &self.manager else { return false };
        let hotkey = shortcut.to_hotkey();
        if self.registered.iter().any(|(h, _)| h.id() == hotkey.id()) {
            return false;
        }
        match manager.register(hotkey) {
            Ok(()) => {
                let _ = manager.unregister(hotkey);
                true
            }
            Err(_) => false,
        }
    }

    /// Grabs the Esc key only while typing is in progress, so it stays free otherwise.
    pub fn set_escape_active(&mut self, active: bool) {
        let Some(manager) = &self.manager else { return };
        match (active, self.escape) {
            (true, None) => {
                let hotkey = HotKey::new(None, Code::Escape);
                if manager.register(hotkey).is_ok() {
                    self.escape = Some(hotkey);
                }
            }
            (false, Some(hotkey)) => {
                let _ = manager.unregister(hotkey);
                self.escape = None;
            }
            _ => {}
        }
    }

    /// Hotkey presses since the last call.
    pub fn poll(&mut self) -> Vec<HotkeyAction> {
        let ids: Vec<u32> = match self.queue.lock() {
            Ok(mut queue) => queue.drain(..).collect(),
            Err(_) => return Vec::new(),
        };
        ids.into_iter()
            .filter_map(|id| {
                if self.escape.is_some_and(|esc| esc.id() == id) {
                    return Some(HotkeyAction::Stop);
                }
                self.registered.iter().find(|(hotkey, _)| hotkey.id() == id).map(|&(_, action)| action)
            })
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn labels_are_readable() {
        assert_eq!(Shortcut::default_start().label(), "F8");
        let s = Shortcut { ctrl: true, shift: true, ..Shortcut::default_stop() };
        assert_eq!(s.label(), format!("{CTRL_LABEL}+Shift+F9"));
    }

    #[test]
    fn hotkey_ids_differ() {
        assert_ne!(Shortcut::default_start().to_hotkey().id(), Shortcut::default_stop().to_hotkey().id());
    }
}
