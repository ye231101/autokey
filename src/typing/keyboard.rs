//! Sends simulated keystrokes to whatever window currently has keyboard focus.
//!
//! * **Windows** – `SendInput`, either as Unicode characters (works with every
//!   layout and IME) or as real virtual-key/scan codes for remote desktops,
//!   virtual machines and games that ignore Unicode input.
//! * **macOS** – Quartz events through `enigo` (needs the Accessibility permission).

use std::time::Duration;

use serde::{Deserialize, Serialize};

use super::planner::Action;

/// How characters are delivered (only meaningful on Windows).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum KeyMode {
    /// Unicode characters: independent of keyboard layout, Caps Lock and IME state.
    #[default]
    Unicode,
    /// Real key presses (with Shift/AltGr) – for remote desktops, VMs and games.
    KeyCodes,
}

/// The keys pressed for a line break: Enter, with these modifiers held down. Chat apps send the
/// message on a plain Enter and start a new line on Shift+Enter; spreadsheets start a new line
/// inside a cell on Alt+Enter (Excel) or Ctrl+Enter (Google Sheets, LibreOffice Calc).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct LineBreak {
    /// Ctrl (Control on macOS).
    pub ctrl: bool,
    /// Alt (Option on macOS).
    pub alt: bool,
    pub shift: bool,
    /// Command. Only on macOS: Windows keeps the combinations with its Windows key for itself.
    pub meta: bool,
}

/// Options that apply while executing a plan.
#[derive(Clone, Copy, Debug)]
pub struct KeyOptions {
    #[cfg_attr(not(windows), allow(dead_code))]
    pub mode: KeyMode,
    pub line_break: LineBreak,
}

/// Small pause between a modifier and the key it modifies, like a real finger.
const MODIFIER_LEAD: Duration = Duration::from_millis(18);

fn sleep(d: Duration) {
    if !d.is_zero() {
        std::thread::sleep(d);
    }
}

// ---------------------------------------------------------------------------------------------
// Windows
// ---------------------------------------------------------------------------------------------

#[cfg(windows)]
pub use self::windows::Keyboard;

#[cfg(windows)]
mod windows {
    use std::mem::size_of;
    use std::time::Duration;

    use windows_sys::Win32::UI::Input::KeyboardAndMouse::{
        GetKeyState, GetKeyboardLayout, HKL, INPUT, INPUT_0, INPUT_KEYBOARD, KEYBDINPUT, KEYEVENTF_EXTENDEDKEY,
        KEYEVENTF_KEYUP, KEYEVENTF_UNICODE, MAPVK_VK_TO_VSC, MapVirtualKeyExW, SendInput, VK_BACK, VK_CAPITAL,
        VK_CONTROL, VK_DELETE, VK_DOWN, VK_END, VK_HOME, VK_INSERT, VK_LEFT, VK_MENU, VK_NEXT, VK_PRIOR, VK_RETURN,
        VK_RIGHT, VK_SHIFT, VK_TAB, VK_UP, VkKeyScanExW,
    };
    use windows_sys::Win32::UI::WindowsAndMessaging::{GetForegroundWindow, GetWindowThreadProcessId};

    use super::{Action, KeyMode, KeyOptions, LineBreak, MODIFIER_LEAD, sleep};

    /// Marks AutoKey's synthetic input (`dwExtraInfo`), so tools and tests can recognise it.
    pub const INPUT_MARKER: usize = 0x4155_544F; // "AUTO"

    pub struct Keyboard {
        options: KeyOptions,
    }

    fn input(vk: u16, scan: u16, flags: u32) -> INPUT {
        INPUT {
            r#type: INPUT_KEYBOARD,
            Anonymous: INPUT_0 {
                ki: KEYBDINPUT { wVk: vk, wScan: scan, dwFlags: flags, time: 0, dwExtraInfo: INPUT_MARKER },
            },
        }
    }

    fn send(inputs: &[INPUT]) -> Result<(), String> {
        // SAFETY: `inputs` is a valid slice of initialised INPUT structures.
        let sent = unsafe { SendInput(inputs.len() as u32, inputs.as_ptr(), size_of::<INPUT>() as i32) };
        if sent as usize == inputs.len() {
            Ok(())
        } else {
            Err("Windows refused the simulated keystroke. If the target app runs as administrator, \
                 run AutoKey as administrator too."
                .into())
        }
    }

    /// Keyboard layout of the window that will receive the keystrokes.
    fn target_layout() -> HKL {
        // SAFETY: plain Win32 queries without pointers we own.
        unsafe {
            let window = GetForegroundWindow();
            let thread = GetWindowThreadProcessId(window, std::ptr::null_mut());
            GetKeyboardLayout(thread)
        }
    }

    fn scan_code(vk: u16, layout: HKL) -> u16 {
        // SAFETY: MapVirtualKeyExW has no memory-safety preconditions.
        unsafe { MapVirtualKeyExW(u32::from(vk), MAPVK_VK_TO_VSC, layout) as u16 }
    }

    /// The arrows and the keys above them are "extended" keys. Without the flag Windows takes
    /// them for the number pad's keys, and with Num Lock on Shift+Home then does not select.
    fn extended(vk: u16) -> u32 {
        match vk {
            VK_LEFT | VK_RIGHT | VK_UP | VK_DOWN | VK_HOME | VK_END | VK_PRIOR | VK_NEXT | VK_INSERT | VK_DELETE => {
                KEYEVENTF_EXTENDEDKEY
            }
            _ => 0,
        }
    }

    fn key_down(vk: u16, layout: HKL) -> INPUT {
        input(vk, scan_code(vk, layout), extended(vk))
    }

    fn key_up(vk: u16, layout: HKL) -> INPUT {
        input(vk, scan_code(vk, layout), extended(vk) | KEYEVENTF_KEYUP)
    }

    /// The keyboard layout of the target window, looked up once and only when a keystroke needs
    /// it (Unicode characters do not).
    struct Layout(Option<HKL>);

    impl Layout {
        fn get(&mut self) -> HKL {
            *self.0.get_or_insert_with(target_layout)
        }
    }

    /// The input events of one keystroke.
    struct Keystroke {
        modifiers_down: Vec<INPUT>,
        down: Vec<INPUT>,
        up: Vec<INPUT>,
        modifiers_up: Vec<INPUT>,
    }

    impl Keystroke {
        /// A character as Unicode input (VK_PACKET), independent of the keyboard layout.
        fn unicode(c: char) -> Self {
            let mut buf = [0u16; 2];
            let units = c.encode_utf16(&mut buf);
            Self {
                modifiers_down: Vec::new(),
                down: units.iter().map(|&u| input(0, u, KEYEVENTF_UNICODE)).collect(),
                up: units.iter().map(|&u| input(0, u, KEYEVENTF_UNICODE | KEYEVENTF_KEYUP)).collect(),
                modifiers_up: Vec::new(),
            }
        }

        /// A character as the keys that type it on the target's keyboard layout.
        fn key_code(c: char, layout: &mut Layout) -> Self {
            let mut buf = [0u16; 2];
            let units = c.encode_utf16(&mut buf);
            if units.len() != 1 {
                return Self::unicode(c);
            }
            // SAFETY: VkKeyScanExW has no memory-safety preconditions.
            let scan = unsafe { VkKeyScanExW(units[0], layout.get()) };
            if scan == -1 {
                return Self::unicode(c); // not on this keyboard layout
            }
            let vk = (scan as u16) & 0xFF;
            let modifiers = ((scan as u16) >> 8) & 0xFF;
            if modifiers & !0b111 != 0 {
                return Self::unicode(c); // needs exotic modifiers (Kana, …)
            }
            let mut shift = modifiers & 1 != 0;
            let ctrl = modifiers & 2 != 0;
            let alt = modifiers & 4 != 0;
            // Caps Lock inverts Shift for letters.
            // SAFETY: GetKeyState has no memory-safety preconditions.
            let caps_lock = unsafe { GetKeyState(i32::from(VK_CAPITAL)) } & 1 != 0;
            if caps_lock && (u16::from(b'A')..=u16::from(b'Z')).contains(&vk) {
                shift = !shift;
            }
            Self::virtual_key(vk, shift, ctrl, alt, layout)
        }

        fn virtual_key(vk: u16, shift: bool, ctrl: bool, alt: bool, layout: &mut Layout) -> Self {
            let layout = layout.get();
            let modifiers: Vec<u16> = [(ctrl, VK_CONTROL), (alt, VK_MENU), (shift, VK_SHIFT)]
                .into_iter()
                .filter_map(|(on, key)| on.then_some(key))
                .collect();
            Self {
                modifiers_down: modifiers.iter().map(|&m| key_down(m, layout)).collect(),
                down: vec![key_down(vk, layout)],
                up: vec![key_up(vk, layout)],
                modifiers_up: modifiers.iter().rev().map(|&m| key_up(m, layout)).collect(),
            }
        }

        /// Presses the keystroke like a finger: modifiers a moment before the key, the key held
        /// down for `hold`.
        fn press(&self, hold: Duration) -> Result<(), String> {
            if !self.modifiers_down.is_empty() {
                send(&self.modifiers_down)?;
                sleep(MODIFIER_LEAD);
            }
            send(&self.down)?;
            sleep(hold);
            let result = send(&self.up);
            if !self.modifiers_up.is_empty() {
                sleep(MODIFIER_LEAD);
                send(&self.modifiers_up)?;
            }
            result
        }

        /// All its events in order, without pauses.
        fn events(self) -> impl Iterator<Item = INPUT> {
            self.modifiers_down.into_iter().chain(self.down).chain(self.up).chain(self.modifiers_up)
        }
    }

    impl Keyboard {
        pub fn new(options: KeyOptions) -> Result<Self, String> {
            Ok(Self { options })
        }

        pub fn perform(&mut self, action: Action, hold: Duration) -> Result<(), String> {
            self.keystroke(action, &mut Layout(None)).press(hold)
        }

        /// Sends the keystrokes of `actions` in a single `SendInput` call, so that they reach
        /// the target window together and it applies them all before it redraws.
        pub fn burst(&mut self, actions: &[Action]) -> Result<(), String> {
            let mut layout = Layout(None);
            let events: Vec<INPUT> = actions.iter().flat_map(|&a| self.keystroke(a, &mut layout).events()).collect();
            send(&events)
        }

        fn keystroke(&self, action: Action, layout: &mut Layout) -> Keystroke {
            let plain = |vk, layout: &mut Layout| Keystroke::virtual_key(vk, false, false, false, layout);
            let shifted = |vk, layout: &mut Layout| Keystroke::virtual_key(vk, true, false, false, layout);
            match action {
                Action::Char(c) => match self.options.mode {
                    KeyMode::Unicode => Keystroke::unicode(c),
                    KeyMode::KeyCodes => Keystroke::key_code(c, layout),
                },
                Action::Enter => {
                    // The Windows key is never held (see `LineBreak::meta`).
                    let LineBreak { ctrl, alt, shift, .. } = self.options.line_break;
                    Keystroke::virtual_key(VK_RETURN, shift, ctrl, alt, layout)
                }
                Action::Tab => plain(VK_TAB, layout),
                Action::Backspace => plain(VK_BACK, layout),
                Action::Left => plain(VK_LEFT, layout),
                Action::Right => plain(VK_RIGHT, layout),
                Action::SelectToLineStart => shifted(VK_HOME, layout),
                Action::SelectToLineEnd => shifted(VK_END, layout),
            }
        }
    }

    /// Verifies what `SendInput` really produces, without disturbing any application:
    /// a low-level keyboard hook sees AutoKey's marked keystrokes before any window
    /// does, records them and swallows them. Real keystrokes pass through untouched.
    ///
    /// Run with: `cargo test injected_keystrokes -- --ignored --nocapture`
    #[cfg(test)]
    mod injection_test {
        use std::sync::Mutex;
        use std::sync::mpsc;
        use std::time::Duration;

        use windows_sys::Win32::Foundation::{LPARAM, LRESULT, WPARAM};
        use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
        use windows_sys::Win32::System::Threading::GetCurrentThreadId;
        use windows_sys::Win32::UI::Input::KeyboardAndMouse::{
            GetKeyState, VK_CAPITAL, VK_END, VK_HOME, VK_LEFT, VK_LSHIFT, VK_PACKET, VK_RIGHT, VK_RSHIFT, VK_SHIFT,
        };
        use windows_sys::Win32::UI::WindowsAndMessaging::{
            CallNextHookEx, GetMessageW, HC_ACTION, KBDLLHOOKSTRUCT, LLKHF_EXTENDED, LLKHF_INJECTED, MSG,
            PostThreadMessageW, SetWindowsHookExW, UnhookWindowsHookEx, WH_KEYBOARD_LL, WM_KEYDOWN, WM_KEYUP, WM_QUIT,
        };

        use super::{INPUT_MARKER, Keyboard};
        use crate::typing::keyboard::{KeyMode, KeyOptions, LineBreak};
        use crate::typing::planner::Action;

        /// (message, virtual key, scan code / UTF-16 unit, extended key)
        type Event = (u32, u32, u32, bool);

        static EVENTS: Mutex<Vec<Event>> = Mutex::new(Vec::new());

        unsafe extern "system" fn hook(code: i32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
            if code == HC_ACTION as i32 {
                // SAFETY: for HC_ACTION, lparam points to a KBDLLHOOKSTRUCT.
                let info = unsafe { &*(lparam as *const KBDLLHOOKSTRUCT) };
                if info.dwExtraInfo == INPUT_MARKER && info.flags & LLKHF_INJECTED != 0 {
                    let extended = info.flags & LLKHF_EXTENDED != 0;
                    EVENTS.lock().unwrap().push((wparam as u32, info.vkCode, info.scanCode, extended));
                    return 1; // swallow it: no application ever receives this keystroke
                }
            }
            // SAFETY: forwarding to the next hook with the original arguments.
            unsafe { CallNextHookEx(std::ptr::null_mut(), code, wparam, lparam) }
        }

        /// Windows reports the generic Shift key as left Shift (VK_LSHIFT) to hooks.
        fn is_shift(vk: u32) -> bool {
            vk == u32::from(VK_SHIFT) || vk == u32::from(VK_LSHIFT) || vk == u32::from(VK_RSHIFT)
        }

        fn with_hook(send: impl FnOnce()) -> Vec<Event> {
            EVENTS.lock().unwrap().clear();
            let (tx, rx) = mpsc::channel();
            let thread = std::thread::spawn(move || {
                // SAFETY: installs/removes a hook owned by this thread and pumps its messages.
                unsafe {
                    let hook = SetWindowsHookExW(WH_KEYBOARD_LL, Some(hook), GetModuleHandleW(std::ptr::null()), 0);
                    tx.send((GetCurrentThreadId(), !hook.is_null())).unwrap();
                    if hook.is_null() {
                        return;
                    }
                    let mut msg: MSG = std::mem::zeroed();
                    while GetMessageW(&mut msg, std::ptr::null_mut(), 0, 0) > 0 {}
                    UnhookWindowsHookEx(hook);
                }
            });
            let (thread_id, installed) = rx.recv().unwrap();
            assert!(installed, "could not install the keyboard hook");
            std::thread::sleep(Duration::from_millis(150));
            send();
            std::thread::sleep(Duration::from_millis(250));
            // SAFETY: posting WM_QUIT to our own hook thread.
            unsafe { PostThreadMessageW(thread_id, WM_QUIT, 0, 0) };
            thread.join().unwrap();
            EVENTS.lock().unwrap().clone()
        }

        #[test]
        #[ignore]
        fn injected_keystrokes_are_well_formed() {
            // Unicode mode: every character becomes VK_PACKET events carrying its UTF-16 units.
            let events = with_hook(|| {
                let options = KeyOptions { mode: KeyMode::Unicode, line_break: LineBreak::default() };
                let mut kb = Keyboard::new(options).unwrap();
                for c in "aZ€한🎉".chars() {
                    kb.perform(Action::Char(c), Duration::from_millis(5)).unwrap();
                }
            });
            println!("unicode events: {events:x?}");
            let packet = |msg, unit: u32| (msg, u32::from(VK_PACKET), unit, false);
            let (down, up) = (WM_KEYDOWN, WM_KEYUP);
            let mut expected = Vec::new();
            for unit in [0x61, 0x5A, 0x20AC, 0xD55C] {
                expected.push(packet(down, unit));
                expected.push(packet(up, unit));
            }
            expected.extend([packet(down, 0xD83C), packet(down, 0xDF89), packet(up, 0xD83C), packet(up, 0xDF89)]);
            assert_eq!(events, expected);

            // Key-code mode: real virtual keys, with Shift held around capitals and symbols.
            let events = with_hook(|| {
                let options = KeyOptions { mode: KeyMode::KeyCodes, line_break: LineBreak::default() };
                let mut kb = Keyboard::new(options).unwrap();
                for c in ['Z', 'é'] {
                    kb.perform(Action::Char(c), Duration::from_millis(5)).unwrap();
                }
            });
            println!("key-code events: {events:x?}");
            let vk_z = u32::from(b'Z');
            let shift_down = events.iter().position(|e| e.0 == WM_KEYDOWN && is_shift(e.1));
            let z_down = events.iter().position(|e| e.0 == WM_KEYDOWN && e.1 == vk_z).expect("no Z key press");
            let z_up = events.iter().position(|e| e.0 == WM_KEYUP && e.1 == vk_z).expect("no Z key release");
            let shift_up = events.iter().position(|e| e.0 == WM_KEYUP && is_shift(e.1));
            // With Caps Lock on, a capital needs no Shift; otherwise Shift must wrap the key.
            // SAFETY: GetKeyState has no preconditions.
            let caps_lock = unsafe { GetKeyState(i32::from(VK_CAPITAL)) } & 1 != 0;
            if caps_lock {
                assert!(shift_down.is_none(), "Shift pressed although Caps Lock is on: {events:x?}");
            } else {
                let (sd, su) = (shift_down.expect("no Shift press"), shift_up.expect("no Shift release"));
                assert!(sd < z_down && z_down < z_up && z_up < su, "Shift does not wrap Z: {events:x?}");
            }
            // 'é' is typed after Z: as layout keys if the keyboard has it, otherwise as a Unicode packet.
            let after_z: Vec<_> = events[z_up + 1..].iter().filter(|e| !is_shift(e.1)).collect();
            assert!(after_z.len() >= 2, "'é' was not typed: {events:x?}");
            assert!(events.iter().all(|e| e.2 != 0), "missing scan codes: {events:x?}");

            // Code editor mode's editing keys: arrows, and Shift around Home and End – all of
            // them the extended keys, not the number pad's.
            let events = with_hook(|| {
                let options = KeyOptions { mode: KeyMode::Unicode, line_break: LineBreak::default() };
                let mut kb = Keyboard::new(options).unwrap();
                for action in [Action::Left, Action::Right, Action::SelectToLineStart, Action::SelectToLineEnd] {
                    kb.perform(action, Duration::from_millis(5)).unwrap();
                }
            });
            println!("editing events: {events:x?}");
            let keys: Vec<(u32, u32)> =
                events.iter().map(|e| (e.0, if is_shift(e.1) { u32::from(VK_SHIFT) } else { e.1 })).collect();
            let key = |msg, vk: u16| (msg, u32::from(vk));
            #[rustfmt::skip]
            let expected = [
                key(down, VK_LEFT), key(up, VK_LEFT),
                key(down, VK_RIGHT), key(up, VK_RIGHT),
                key(down, VK_SHIFT), key(down, VK_HOME), key(up, VK_HOME), key(up, VK_SHIFT),
                key(down, VK_SHIFT), key(down, VK_END), key(up, VK_END), key(up, VK_SHIFT),
            ];
            assert_eq!(keys, expected, "{events:x?}");
            assert!(events.iter().all(|e| is_shift(e.1) || e.3), "not sent as extended keys: {events:x?}");
            assert!(events.iter().all(|e| e.2 != 0), "missing scan codes: {events:x?}");

            // A burst: such keystrokes all in one go, in order. (Keys that would change little
            // if they ever got past the hook.)
            for mode in [KeyMode::Unicode, KeyMode::KeyCodes] {
                let events = with_hook(|| {
                    let mut kb = Keyboard::new(KeyOptions { mode, line_break: LineBreak::default() }).unwrap();
                    kb.burst(&[Action::Char('a'), Action::SelectToLineStart, Action::Right, Action::Left]).unwrap();
                });
                println!("{mode:?} burst events: {events:x?}");
                let keys: Vec<(u32, u32)> =
                    events.iter().map(|e| (e.0, if is_shift(e.1) { u32::from(VK_SHIFT) } else { e.1 })).collect();
                let a = if mode == KeyMode::Unicode { u32::from(VK_PACKET) } else { u32::from(b'A') };
                #[rustfmt::skip]
                let expected = [
                    (down, a), (up, a),
                    key(down, VK_SHIFT), key(down, VK_HOME), key(up, VK_HOME), key(up, VK_SHIFT),
                    key(down, VK_RIGHT), key(up, VK_RIGHT),
                    key(down, VK_LEFT), key(up, VK_LEFT),
                ];
                // SAFETY: GetKeyState has no preconditions.
                let caps_lock = unsafe { GetKeyState(i32::from(VK_CAPITAL)) } & 1 != 0;
                if mode == KeyMode::Unicode || !caps_lock {
                    assert_eq!(keys, expected, "{mode:?}: {events:x?}");
                }
                let extended = |vk: u32| [VK_HOME, VK_LEFT, VK_RIGHT].iter().any(|&k| u32::from(k) == vk);
                assert!(events.iter().all(|e| e.3 == extended(e.1)), "extended key flags: {events:x?}");
                assert!(events.iter().all(|e| e.2 != 0), "missing scan codes: {events:x?}");
            }
        }
    }

    /// The input events of keystrokes, built but never sent.
    #[cfg(test)]
    mod tests {
        use windows_sys::Win32::UI::Input::KeyboardAndMouse::{
            INPUT, KEYEVENTF_KEYUP, VK_CONTROL, VK_MENU, VK_RETURN, VK_SHIFT, VK_TAB,
        };

        use super::{Keyboard, Layout};
        use crate::typing::keyboard::{KeyMode, KeyOptions, LineBreak};
        use crate::typing::planner::Action;

        const DOWN: bool = false;
        const UP: bool = true;

        /// The virtual key of every event of `action`'s keystroke, and whether it is a release.
        fn keys(line_break: LineBreak, mode: KeyMode, action: Action) -> Vec<(u16, bool)> {
            let keyboard = Keyboard::new(KeyOptions { mode, line_break }).unwrap();
            let events = keyboard.keystroke(action, &mut Layout(None)).events();
            events
                .map(|event: INPUT| {
                    // SAFETY: keyboard events are written through the `ki` member of the union.
                    let ki = unsafe { event.Anonymous.ki };
                    (ki.wVk, ki.dwFlags & KEYEVENTF_KEYUP != 0)
                })
                .collect()
        }

        #[test]
        fn line_breaks_hold_the_chosen_modifiers_around_enter() {
            let none = LineBreak::default();
            let enter = [(VK_RETURN, DOWN), (VK_RETURN, UP)];
            for mode in [KeyMode::Unicode, KeyMode::KeyCodes] {
                assert_eq!(keys(none, mode, Action::Enter), enter);
                for (line_break, modifier) in [
                    (LineBreak { shift: true, ..none }, VK_SHIFT),
                    (LineBreak { ctrl: true, ..none }, VK_CONTROL),
                    (LineBreak { alt: true, ..none }, VK_MENU),
                ] {
                    let expected = [(modifier, DOWN), enter[0], enter[1], (modifier, UP)];
                    assert_eq!(keys(line_break, mode, Action::Enter), expected, "{line_break:?}");
                }
                // Several modifiers go down in a fixed order and come up in reverse; the Windows
                // key is never pressed.
                let all = LineBreak { ctrl: true, alt: true, shift: true, meta: true };
                #[rustfmt::skip]
                let expected = [
                    (VK_CONTROL, DOWN), (VK_MENU, DOWN), (VK_SHIFT, DOWN), enter[0],
                    enter[1], (VK_SHIFT, UP), (VK_MENU, UP), (VK_CONTROL, UP),
                ];
                assert_eq!(keys(all, mode, Action::Enter), expected);
                // Only Enter gets the modifiers.
                assert_eq!(keys(all, mode, Action::Tab), [(VK_TAB, DOWN), (VK_TAB, UP)]);
            }
        }
    }
}

// ---------------------------------------------------------------------------------------------
// macOS (enigo)
// ---------------------------------------------------------------------------------------------

#[cfg(target_os = "macos")]
pub use self::enigo_backend::Keyboard;

#[cfg(target_os = "macos")]
mod enigo_backend {
    use std::time::Duration;

    use enigo::{Direction, Enigo, Key, Keyboard as _, Settings};

    use super::{Action, KeyOptions, LineBreak, MODIFIER_LEAD, sleep};

    pub struct Keyboard {
        enigo: Enigo,
        options: KeyOptions,
    }

    fn describe(err: enigo::NewConError) -> String {
        format!(
            "AutoKey is not allowed to control the keyboard ({err}).\n\
             Open System Settings → Privacy & Security → Accessibility and enable AutoKey."
        )
    }

    impl Keyboard {
        pub fn new(options: KeyOptions) -> Result<Self, String> {
            let settings = Settings {
                open_prompt_to_get_permissions: true,
                release_keys_when_dropped: true,
                ..Settings::default()
            };
            let enigo = Enigo::new(&settings).map_err(describe)?;
            Ok(Self { enigo, options })
        }

        pub fn perform(&mut self, action: Action, hold: Duration) -> Result<(), String> {
            self.press(action, hold, MODIFIER_LEAD).map_err(describe_failure)
        }

        /// Sends the keystrokes of `actions` straight after each other, without holding keys,
        /// so that the target window applies them all before it redraws.
        pub fn burst(&mut self, actions: &[Action]) -> Result<(), String> {
            for &action in actions {
                self.press(action, Duration::ZERO, Duration::ZERO).map_err(describe_failure)?;
            }
            Ok(())
        }

        /// Presses the key for `action` for `hold`, with modifiers `lead` before and after it.
        fn press(&mut self, action: Action, hold: Duration, lead: Duration) -> enigo::InputResult<()> {
            match action {
                Action::Char(c) => self.type_char(c, hold),
                Action::Enter => {
                    let LineBreak { ctrl, alt, shift, meta } = self.options.line_break;
                    let modifiers: Vec<Key> =
                        [(ctrl, Key::Control), (alt, Key::Option), (shift, Key::Shift), (meta, Key::Meta)]
                            .into_iter()
                            .filter_map(|(held, key)| held.then_some(key))
                            .collect();
                    if modifiers.is_empty() {
                        self.click(Key::Return, hold)
                    } else {
                        self.chord(&modifiers, Key::Return, hold, lead)
                    }
                }
                Action::Tab => self.click(Key::Tab, hold),
                Action::Backspace => self.click(Key::Backspace, hold),
                Action::Left => self.click(Key::LeftArrow, hold),
                Action::Right => self.click(Key::RightArrow, hold),
                // Home and End scroll the document on macOS; ⌘← and ⌘→ go to the line's ends.
                Action::SelectToLineStart => self.chord(&[Key::Meta, Key::Shift], Key::LeftArrow, hold, lead),
                Action::SelectToLineEnd => self.chord(&[Key::Meta, Key::Shift], Key::RightArrow, hold, lead),
            }
        }

        fn type_char(&mut self, c: char, hold: Duration) -> enigo::InputResult<()> {
            // Unicode text events work with every keyboard layout and avoid layout
            // lookups that macOS only allows on the main thread.
            let mut buf = [0u8; 4];
            self.enigo.text(c.encode_utf8(&mut buf))?;
            sleep(hold);
            Ok(())
        }

        fn click(&mut self, key: Key, hold: Duration) -> enigo::InputResult<()> {
            self.enigo.key(key, Direction::Press)?;
            sleep(hold);
            self.enigo.key(key, Direction::Release)
        }

        /// Presses `key` while holding `modifiers`, which go down `lead` before it and up `lead`
        /// after it.
        fn chord(&mut self, modifiers: &[Key], key: Key, hold: Duration, lead: Duration) -> enigo::InputResult<()> {
            for &modifier in modifiers {
                self.enigo.key(modifier, Direction::Press)?;
            }
            sleep(lead);
            let result = self.click(key, hold);
            sleep(lead);
            for &modifier in modifiers.iter().rev() {
                self.enigo.key(modifier, Direction::Release)?;
            }
            result
        }
    }

    fn describe_failure(err: enigo::InputError) -> String {
        format!("Could not send the keystroke: {err}")
    }
}
