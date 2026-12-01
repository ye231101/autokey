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

/// Options that apply while executing a plan.
#[derive(Clone, Copy, Debug)]
pub struct KeyOptions {
    #[cfg_attr(not(windows), allow(dead_code))]
    pub mode: KeyMode,
    /// Press Shift+Enter for line breaks (chat apps send the message on plain Enter).
    pub shift_enter: bool,
}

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
        GetKeyState, GetKeyboardLayout, HKL, INPUT, INPUT_0, INPUT_KEYBOARD, KEYBDINPUT, KEYEVENTF_KEYUP,
        KEYEVENTF_UNICODE, MAPVK_VK_TO_VSC, MapVirtualKeyExW, SendInput, VK_BACK, VK_CAPITAL, VK_CONTROL, VK_MENU,
        VK_RETURN, VK_SHIFT, VK_TAB, VkKeyScanExW,
    };
    use windows_sys::Win32::UI::WindowsAndMessaging::{GetForegroundWindow, GetWindowThreadProcessId};

    use super::{Action, KeyMode, KeyOptions, sleep};

    /// Small pause between a modifier and the key it modifies, like a real finger.
    const MODIFIER_LEAD: Duration = Duration::from_millis(18);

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

    fn key_down(vk: u16, layout: HKL) -> INPUT {
        input(vk, scan_code(vk, layout), 0)
    }

    fn key_up(vk: u16, layout: HKL) -> INPUT {
        input(vk, scan_code(vk, layout), KEYEVENTF_KEYUP)
    }

    impl Keyboard {
        pub fn new(options: KeyOptions) -> Result<Self, String> {
            Ok(Self { options })
        }

        pub fn perform(&mut self, action: Action, hold: Duration) -> Result<(), String> {
            match action {
                Action::Char(c) => match self.options.mode {
                    KeyMode::Unicode => type_unicode(c, hold),
                    KeyMode::KeyCodes => type_key_code(c, hold),
                },
                Action::Enter => press_virtual_key(VK_RETURN, self.options.shift_enter, false, false, hold),
                Action::Tab => press_virtual_key(VK_TAB, false, false, false, hold),
                Action::Backspace => press_virtual_key(VK_BACK, false, false, false, hold),
            }
        }
    }

    fn type_unicode(c: char, hold: Duration) -> Result<(), String> {
        let mut buf = [0u16; 2];
        let units = c.encode_utf16(&mut buf);
        let downs: Vec<INPUT> = units.iter().map(|&u| input(0, u, KEYEVENTF_UNICODE)).collect();
        let ups: Vec<INPUT> = units.iter().map(|&u| input(0, u, KEYEVENTF_UNICODE | KEYEVENTF_KEYUP)).collect();
        send(&downs)?;
        sleep(hold);
        send(&ups)
    }

    fn type_key_code(c: char, hold: Duration) -> Result<(), String> {
        let layout = target_layout();
        let mut buf = [0u16; 2];
        let units = c.encode_utf16(&mut buf);
        if units.len() != 1 {
            return type_unicode(c, hold);
        }
        // SAFETY: VkKeyScanExW has no memory-safety preconditions.
        let scan = unsafe { VkKeyScanExW(units[0], layout) };
        if scan == -1 {
            return type_unicode(c, hold); // not on this keyboard layout
        }
        let vk = (scan as u16) & 0xFF;
        let modifiers = ((scan as u16) >> 8) & 0xFF;
        if modifiers & !0b111 != 0 {
            return type_unicode(c, hold); // needs exotic modifiers (Kana, …)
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
        press_virtual_key(vk, shift, ctrl, alt, hold)
    }

    fn press_virtual_key(vk: u16, shift: bool, ctrl: bool, alt: bool, hold: Duration) -> Result<(), String> {
        let layout = target_layout();
        let modifiers: Vec<u16> = [(ctrl, VK_CONTROL), (alt, VK_MENU), (shift, VK_SHIFT)]
            .into_iter()
            .filter_map(|(on, key)| on.then_some(key))
            .collect();
        for &m in &modifiers {
            send(&[key_down(m, layout)])?;
        }
        if !modifiers.is_empty() {
            sleep(MODIFIER_LEAD);
        }
        send(&[key_down(vk, layout)])?;
        sleep(hold);
        let result = send(&[key_up(vk, layout)]);
        if !modifiers.is_empty() {
            sleep(MODIFIER_LEAD);
        }
        for &m in modifiers.iter().rev() {
            send(&[key_up(m, layout)])?;
        }
        result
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
            GetKeyState, VK_CAPITAL, VK_LSHIFT, VK_PACKET, VK_RSHIFT, VK_SHIFT,
        };
        use windows_sys::Win32::UI::WindowsAndMessaging::{
            CallNextHookEx, GetMessageW, HC_ACTION, KBDLLHOOKSTRUCT, LLKHF_INJECTED, MSG, PostThreadMessageW,
            SetWindowsHookExW, UnhookWindowsHookEx, WH_KEYBOARD_LL, WM_KEYDOWN, WM_KEYUP, WM_QUIT,
        };

        use super::{INPUT_MARKER, Keyboard};
        use crate::typing::keyboard::{KeyMode, KeyOptions};
        use crate::typing::planner::Action;

        /// (message, virtual key, scan code / UTF-16 unit)
        static EVENTS: Mutex<Vec<(u32, u32, u32)>> = Mutex::new(Vec::new());

        unsafe extern "system" fn hook(code: i32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
            if code == HC_ACTION as i32 {
                // SAFETY: for HC_ACTION, lparam points to a KBDLLHOOKSTRUCT.
                let info = unsafe { &*(lparam as *const KBDLLHOOKSTRUCT) };
                if info.dwExtraInfo == INPUT_MARKER && info.flags & LLKHF_INJECTED != 0 {
                    EVENTS.lock().unwrap().push((wparam as u32, info.vkCode, info.scanCode));
                    return 1; // swallow it: no application ever receives this keystroke
                }
            }
            // SAFETY: forwarding to the next hook with the original arguments.
            unsafe { CallNextHookEx(std::ptr::null_mut(), code, wparam, lparam) }
        }

        fn with_hook(send: impl FnOnce()) -> Vec<(u32, u32, u32)> {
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
                let mut kb = Keyboard::new(KeyOptions { mode: KeyMode::Unicode, shift_enter: false }).unwrap();
                for c in "aZ€한🎉".chars() {
                    kb.perform(Action::Char(c), Duration::from_millis(5)).unwrap();
                }
            });
            println!("unicode events: {events:x?}");
            let packet = |msg, unit: u32| (msg, u32::from(VK_PACKET), unit);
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
                let mut kb = Keyboard::new(KeyOptions { mode: KeyMode::KeyCodes, shift_enter: false }).unwrap();
                for c in ['Z', 'é'] {
                    kb.perform(Action::Char(c), Duration::from_millis(5)).unwrap();
                }
            });
            println!("key-code events: {events:x?}");
            // Windows reports the generic Shift key as left Shift (VK_LSHIFT) to hooks.
            let is_shift =
                |vk: u32| vk == u32::from(VK_SHIFT) || vk == u32::from(VK_LSHIFT) || vk == u32::from(VK_RSHIFT);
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

    use super::{Action, KeyOptions, sleep};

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
            let result = match action {
                Action::Char(c) => self.type_char(c, hold),
                Action::Enter if self.options.shift_enter => self.shift_click(Key::Return, hold),
                Action::Enter => self.click(Key::Return, hold),
                Action::Tab => self.click(Key::Tab, hold),
                Action::Backspace => self.click(Key::Backspace, hold),
            };
            result.map_err(|e| format!("Could not send the keystroke: {e}"))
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

        fn shift_click(&mut self, key: Key, hold: Duration) -> enigo::InputResult<()> {
            self.enigo.key(Key::Shift, Direction::Press)?;
            sleep(Duration::from_millis(18));
            let result = self.click(key, hold);
            sleep(Duration::from_millis(18));
            self.enigo.key(Key::Shift, Direction::Release)?;
            result
        }
    }
}
