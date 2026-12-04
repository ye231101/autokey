//! Small operating-system specific helpers.

use std::path::{Path, PathBuf};
use std::process::Command;

use eframe::egui;

// ---------------------------------------------------------------------------------------------
// Focus
// ---------------------------------------------------------------------------------------------

/// Opaque identifier of the window that currently has keyboard focus (Windows only).
#[cfg(windows)]
pub fn foreground_window() -> Option<isize> {
    use windows_sys::Win32::UI::WindowsAndMessaging::GetForegroundWindow;
    // SAFETY: GetForegroundWindow has no preconditions.
    let hwnd = unsafe { GetForegroundWindow() };
    (!hwnd.is_null()).then_some(hwnd as isize)
}

#[cfg(not(windows))]
pub fn foreground_window() -> Option<isize> {
    None
}

/// Whether AutoKey itself has the keyboard focus: its window is in front (Windows), or it
/// is the active app (macOS). Keystrokes sent now would go to AutoKey.
#[cfg(windows)]
pub fn foreground_is_own_window() -> bool {
    use windows_sys::Win32::System::Threading::GetCurrentProcessId;
    use windows_sys::Win32::UI::WindowsAndMessaging::{GetForegroundWindow, GetWindowThreadProcessId};
    // SAFETY: plain Win32 queries; `pid` outlives the call.
    unsafe {
        let hwnd = GetForegroundWindow();
        if hwnd.is_null() {
            return false;
        }
        let mut pid = 0u32;
        GetWindowThreadProcessId(hwnd, &mut pid);
        pid == GetCurrentProcessId()
    }
}

#[cfg(target_os = "macos")]
pub fn foreground_is_own_window() -> bool {
    // Called by the typing thread before every keystroke; the pool frees what AppKit returns.
    objc2::rc::autoreleasepool(|_| objc2_app_kit::NSRunningApplication::currentApplication().isActive())
}

/// Gets AutoKey out of the way so keyboard focus returns to the previously used app.
pub fn hide_for_typing(ctx: &egui::Context) {
    #[cfg(target_os = "macos")]
    {
        // Minimising a window does not hand focus to another app on macOS; hiding the app does.
        if let Some(mtm) = objc2::MainThreadMarker::new() {
            objc2_app_kit::NSApplication::sharedApplication(mtm).hide(None);
            return;
        }
    }
    ctx.send_viewport_cmd_to(egui::ViewportId::ROOT, egui::ViewportCommand::Minimized(true));
}

// ---------------------------------------------------------------------------------------------
// Typing target
// ---------------------------------------------------------------------------------------------

/// Friendly name of the application that has keyboard focus – the one AutoKey types into –
/// such as "Google Chrome" or "Microsoft Word". `None` if unknown or if it is AutoKey itself.
/// Callable from any thread.
#[cfg(windows)]
pub fn foreground_app_name() -> Option<String> {
    use std::sync::Mutex;

    use windows_sys::Win32::System::Threading::GetCurrentProcessId;
    use windows_sys::Win32::UI::WindowsAndMessaging::{GetForegroundWindow, GetWindowThreadProcessId};

    /// Looking up a name means reading the program's version information, so remember the last one.
    static LAST: Mutex<Option<(isize, Option<String>)>> = Mutex::new(None);

    // SAFETY: plain Win32 queries; `pid` outlives the call.
    let (hwnd, pid) = unsafe {
        let hwnd = GetForegroundWindow();
        let mut pid = 0u32;
        GetWindowThreadProcessId(hwnd, &mut pid);
        (hwnd, pid)
    };
    if hwnd.is_null() || pid == 0 || pid == unsafe { GetCurrentProcessId() } {
        return None;
    }
    let mut last = LAST.lock().ok()?;
    if let Some((window, name)) = last.as_ref()
        && *window == hwnd as isize
    {
        return name.clone();
    }
    let name = windows_app::name(hwnd, pid);
    *last = Some((hwnd as isize, name.clone()));
    name
}

#[cfg(windows)]
mod windows_app {
    use std::ffi::OsString;
    use std::os::windows::ffi::{OsStrExt, OsStringExt};
    use std::path::{Path, PathBuf};

    use windows_sys::Win32::Foundation::{CloseHandle, HWND};
    use windows_sys::Win32::Storage::FileSystem::{GetFileVersionInfoSizeW, GetFileVersionInfoW, VerQueryValueW};
    use windows_sys::Win32::System::Threading::{
        OpenProcess, PROCESS_NAME_WIN32, PROCESS_QUERY_LIMITED_INFORMATION, QueryFullProcessImageNameW,
    };
    use windows_sys::Win32::UI::WindowsAndMessaging::GetWindowTextW;

    pub fn name(hwnd: HWND, pid: u32) -> Option<String> {
        let path = process_path(pid)?;
        let stem = path.file_stem()?.to_string_lossy().into_owned();
        // Store apps run inside ApplicationFrameHost; their window title is the app name ("Calculator").
        if stem.eq_ignore_ascii_case("ApplicationFrameHost") {
            return window_title(hwnd);
        }
        match file_description(&path) {
            // Generic runtimes (e.g. "Java(TM) Platform SE binary") say little; the title says more.
            Some(description) if description.contains("Platform SE binary") => window_title(hwnd).or(Some(stem)),
            Some(description) => Some(description),
            None => Some(stem),
        }
    }

    fn wide(s: &str) -> Vec<u16> {
        s.encode_utf16().chain(std::iter::once(0)).collect()
    }

    fn window_title(hwnd: HWND) -> Option<String> {
        let mut buf = [0u16; 256];
        // SAFETY: the buffer outlives the call and its length is passed.
        let len = unsafe { GetWindowTextW(hwnd, buf.as_mut_ptr(), buf.len() as i32) };
        (len > 0).then(|| String::from_utf16_lossy(&buf[..len as usize]))
    }

    fn process_path(pid: u32) -> Option<PathBuf> {
        // SAFETY: the handle is checked and closed; the buffer outlives the call.
        unsafe {
            let process = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid);
            if process.is_null() {
                return None;
            }
            let mut buf = vec![0u16; 1024];
            let mut len = buf.len() as u32;
            let ok = QueryFullProcessImageNameW(process, PROCESS_NAME_WIN32, buf.as_mut_ptr(), &mut len);
            CloseHandle(process);
            (ok != 0).then(|| PathBuf::from(OsString::from_wide(&buf[..len as usize])))
        }
    }

    /// The "File description" of a program, which is its display name ("Google Chrome").
    pub(super) fn file_description(path: &Path) -> Option<String> {
        let file: Vec<u16> = path.as_os_str().encode_wide().chain(std::iter::once(0)).collect();
        // SAFETY: all pointers come from the version block, which stays alive (and 4-byte
        // aligned, as `Vec<u32>`) for the whole function; lengths are checked before use.
        unsafe {
            let size = GetFileVersionInfoSizeW(file.as_ptr(), std::ptr::null_mut());
            if size == 0 {
                return None;
            }
            let mut block = vec![0u32; (size as usize).div_ceil(4)];
            if GetFileVersionInfoW(file.as_ptr(), 0, size, block.as_mut_ptr().cast()) == 0 {
                return None;
            }
            let block = block.as_ptr().cast::<std::ffi::c_void>();
            let mut value = std::ptr::null_mut();
            let mut len = 0u32;
            // The first translation tells which language block to read.
            let translation = wide("\\VarFileInfo\\Translation");
            let first = if VerQueryValueW(block, translation.as_ptr(), &mut value, &mut len) != 0 && len >= 4 {
                let pair = value.cast::<u16>();
                Some((pair.read_unaligned(), pair.add(1).read_unaligned()))
            } else {
                None
            };
            for (lang, codepage) in first.into_iter().chain([(0x0409, 0x04B0), (0x0409, 0x04E4)]) {
                let key = wide(&format!("\\StringFileInfo\\{lang:04x}{codepage:04x}\\FileDescription"));
                if VerQueryValueW(block, key.as_ptr(), &mut value, &mut len) != 0 && len > 1 {
                    let text = std::slice::from_raw_parts(value.cast::<u16>(), len as usize);
                    let text = String::from_utf16_lossy(text).trim_end_matches('\0').trim().to_owned();
                    if !text.is_empty() {
                        return Some(text);
                    }
                }
            }
            None
        }
    }
}

#[cfg(target_os = "macos")]
pub fn foreground_app_name() -> Option<String> {
    use objc2_app_kit::{NSRunningApplication, NSWorkspace};
    let app = NSWorkspace::sharedWorkspace().frontmostApplication()?;
    if app == NSRunningApplication::currentApplication() {
        return None;
    }
    app.localizedName().map(|name| name.to_string())
}

/// macOS: shows or hides AutoKey's Dock icon. While AutoKey lives only in the menu bar
/// (its window closed to the tray) a Dock icon would do nothing when clicked.
pub fn set_dock_icon_visible(visible: bool) {
    #[cfg(target_os = "macos")]
    if let Some(mtm) = objc2::MainThreadMarker::new() {
        use objc2_app_kit::{NSApplication, NSApplicationActivationPolicy};
        let app = NSApplication::sharedApplication(mtm);
        let policy =
            if visible { NSApplicationActivationPolicy::Regular } else { NSApplicationActivationPolicy::Accessory };
        app.setActivationPolicy(policy);
        if visible {
            #[allow(deprecated)] // `activate` needs macOS 14; this works on every version
            app.activateIgnoringOtherApps(true);
        }
    }
    #[cfg(not(target_os = "macos"))]
    let _ = visible;
}

// ---------------------------------------------------------------------------------------------
// Floating status panel
// ---------------------------------------------------------------------------------------------

/// Finds a top-level window of this process by its title.
#[cfg(windows)]
fn own_window(title: &str) -> Option<windows_sys::Win32::Foundation::HWND> {
    use windows_sys::Win32::Foundation::{HWND, LPARAM};
    use windows_sys::Win32::System::Threading::GetCurrentProcessId;
    use windows_sys::Win32::UI::WindowsAndMessaging::{EnumWindows, GetWindowTextW, GetWindowThreadProcessId};

    struct Search {
        title: Vec<u16>,
        pid: u32,
        found: HWND,
    }

    unsafe extern "system" fn visit(hwnd: HWND, lparam: LPARAM) -> windows_sys::core::BOOL {
        // SAFETY: `lparam` is the `Search` passed to EnumWindows below, alive for the whole call.
        let search = unsafe { &mut *(lparam as *mut Search) };
        let mut pid = 0;
        // SAFETY: `hwnd` comes from EnumWindows; the buffers outlive the calls.
        unsafe { GetWindowThreadProcessId(hwnd, &mut pid) };
        if pid != search.pid {
            return 1;
        }
        let mut buf = [0u16; 64];
        let len = unsafe { GetWindowTextW(hwnd, buf.as_mut_ptr(), buf.len() as i32) };
        if len > 0 && buf[..len as usize] == search.title[..] {
            search.found = hwnd;
            return 0; // stop
        }
        1
    }

    // SAFETY: EnumWindows calls `visit` with the `Search` that lives on this stack frame.
    unsafe {
        let mut search =
            Search { title: title.encode_utf16().collect(), pid: GetCurrentProcessId(), found: std::ptr::null_mut() };
        EnumWindows(Some(visit), &mut search as *mut Search as LPARAM);
        (!search.found.is_null()).then_some(search.found)
    }
}

/// Turns the window titled `title` into a floating tool panel:
///
/// * **Windows** – clicking it never takes keyboard focus away from the window being
///   typed into (like the on-screen keyboard), it stays out of Alt+Tab, and it gets
///   rounded corners on Windows 11.
/// * **macOS** – clicking it never makes AutoKey the active app or takes the keyboard
///   focus (see `mac_panel`), and it stays visible while AutoKey hides itself for typing.
///
/// Returns `true` once the window was found. Safe to call repeatedly.
#[cfg(windows)]
pub fn prepare_status_panel(title: &str) -> bool {
    style_tool_window(title, true)
}

/// Windows: a small tool window (no taskbar button, not in Alt+Tab) with rounded corners on
/// Windows 11. With `no_activate`, clicking it never takes the keyboard focus.
#[cfg(windows)]
fn style_tool_window(title: &str, no_activate: bool) -> bool {
    use windows_sys::Win32::Graphics::Dwm::{DWMWA_WINDOW_CORNER_PREFERENCE, DWMWCP_ROUND, DwmSetWindowAttribute};
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        GWL_EXSTYLE, GetWindowLongPtrW, SetWindowLongPtrW, WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW,
    };

    let Some(hwnd) = own_window(title) else { return false };
    let extra = if no_activate { WS_EX_NOACTIVATE | WS_EX_TOOLWINDOW } else { WS_EX_TOOLWINDOW };
    // SAFETY: plain Win32 calls on a window of our own process.
    unsafe {
        let style = GetWindowLongPtrW(hwnd, GWL_EXSTYLE);
        let wanted = style | extra as isize;
        if wanted != style {
            SetWindowLongPtrW(hwnd, GWL_EXSTYLE, wanted);
            let corners = DWMWCP_ROUND;
            DwmSetWindowAttribute(
                hwnd,
                DWMWA_WINDOW_CORNER_PREFERENCE as u32,
                (&corners as *const i32).cast(),
                size_of::<i32>() as u32,
            );
        }
        true
    }
}

#[cfg(target_os = "macos")]
pub fn prepare_status_panel(title: &str) -> bool {
    let Some(window) = own_ns_window(title) else { return false };
    // AutoKey hides itself before typing; this window should stay on screen.
    window.setCanHide(false);
    window.setHidesOnDeactivate(false);
    mac_panel::make_non_activating(&window);
    true
}

/// macOS: AutoKey's own window titled `title`. Main thread only.
#[cfg(target_os = "macos")]
fn own_ns_window(title: &str) -> Option<objc2::rc::Retained<objc2_app_kit::NSWindow>> {
    let mtm = objc2::MainThreadMarker::new()?;
    let app = objc2_app_kit::NSApplication::sharedApplication(mtm);
    app.windows().iter().find(|window| window.title().to_string() == title)
}

/// macOS: where the mouse grabbed one of AutoKey's windows (see [`grab_own_window`]).
#[cfg(target_os = "macos")]
#[derive(Clone, Copy, Debug)]
pub struct WindowGrab {
    /// The mouse position on screen when the drag started (points).
    mouse: (f64, f64),
    /// The window's origin (its bottom-left corner) on screen then.
    origin: (f64, f64),
}

/// macOS: starts moving the window titled `title` with the mouse. Used to drag the status
/// panel: the system's window dragging (through winit) leaves a panel that never becomes
/// the key window where it is.
#[cfg(target_os = "macos")]
pub fn grab_own_window(title: &str) -> Option<WindowGrab> {
    let window = own_ns_window(title)?;
    let mouse = objc2_app_kit::NSEvent::mouseLocation();
    let origin = window.frame().origin;
    Some(WindowGrab { mouse: (mouse.x, mouse.y), origin: (origin.x, origin.y) })
}

/// macOS: keeps the point of the window that [`grab_own_window`] grabbed under the mouse.
/// Works with screen positions, so moving the window never feeds back into the next step.
#[cfg(target_os = "macos")]
pub fn drag_own_window(title: &str, grab: WindowGrab) {
    let Some(window) = own_ns_window(title) else { return };
    let mouse = objc2_app_kit::NSEvent::mouseLocation();
    let mut origin = window.frame().origin;
    origin.x = grab.origin.0 + mouse.x - grab.mouse.0;
    origin.y = grab.origin.1 + mouse.y - grab.mouse.1;
    window.setFrameOrigin(origin);
}

/// macOS: makes the status panel work like a floating palette. Clicking a window normally
/// makes its app the active one, and keystrokes go to the active app – so clicking the panel
/// (a button, or to drag it) would take the keystrokes away from the app being typed into,
/// and typing pauses to prevent exactly that.
///
/// A non-activating `NSPanel` behaves right, but winit 0.30 only creates plain windows, and
/// giving the window another class at runtime breaks the key-value observing that AppKit
/// and winit use on it (AutoKey quit when the panel closed). So the panel's window keeps its
/// class: it is marked, and winit's window class answers two questions differently for it.
#[cfg(target_os = "macos")]
mod mac_panel {
    use std::ffi::c_void;
    use std::mem;
    use std::ptr;
    use std::sync::OnceLock;

    use objc2::runtime::{AnyClass, AnyObject, Bool, Imp, Method, NSObjectProtocol, Sel};
    use objc2::{ffi, msg_send, sel};
    use objc2_app_kit::NSWindow;

    /// Signature of `canBecomeKeyWindow` and `canBecomeMainWindow`.
    type CanBecome = extern "C-unwind" fn(&AnyObject, Sel) -> Bool;

    /// winit's own implementations, which the replacements keep using for every other window.
    static WINIT_CAN_BECOME_KEY: OnceLock<CanBecome> = OnceLock::new();
    static WINIT_CAN_BECOME_MAIN: OnceLock<CanBecome> = OnceLock::new();

    /// The address of this is the key of the mark on the panel's window.
    static PANEL_MARK: u8 = 0;

    /// Makes winit's `window` a panel: clicking it never makes AutoKey the active app, and it
    /// never becomes the key (or main) window, so keystrokes keep going to the app being typed
    /// into. Safe to call repeatedly.
    pub fn make_non_activating(window: &NSWindow) {
        let object: &AnyObject = window;
        if is_panel(object) || !replace_winit_methods() {
            return;
        }
        let pointer = ptr::from_ref(object).cast_mut();
        // SAFETY: the window is marked with itself, unretained; the mark only has to be non-null,
        // and the runtime removes it together with the window.
        unsafe { ffi::objc_setAssociatedObject(pointer, mark_key(), pointer, ffi::OBJC_ASSOCIATION_ASSIGN) };
        // What non-activating panels do: clicks on the window no longer activate AutoKey
        // (a private method of NSWindow).
        let prevents_activation = sel!(_setPreventsActivation:);
        if window.respondsToSelector(prevents_activation) {
            // SAFETY: `-[NSWindow _setPreventsActivation:(BOOL)]`, which exists as just checked.
            let _: () = unsafe { msg_send![window, _setPreventsActivation: true] };
        }
    }

    fn mark_key() -> *const c_void {
        ptr::from_ref(&PANEL_MARK).cast()
    }

    /// Whether `window` is the status panel's window (see `make_non_activating`).
    fn is_panel(window: &AnyObject) -> bool {
        // SAFETY: only reads the mark; `window` is a live object.
        !unsafe { ffi::objc_getAssociatedObject(window, mark_key()) }.is_null()
    }

    /// Makes winit's window class answer "no" to `canBecomeKeyWindow` and `canBecomeMainWindow`
    /// for the panel; every other window still gets winit's answer. Done once. Returns `false`
    /// if winit's class doesn't implement both methods itself: NSWindow's are left alone, as
    /// every window in the process uses them.
    fn replace_winit_methods() -> bool {
        static REPLACED: OnceLock<bool> = OnceLock::new();
        *REPLACED.get_or_init(|| {
            let Some(class) = AnyClass::get(c"WinitWindow") else { return false };
            let own_method = |sel: Sel| {
                let method = class.instance_method(sel)?;
                let inherited = class.superclass().and_then(|superclass| superclass.instance_method(sel));
                (!inherited.is_some_and(|inherited| ptr::eq(inherited, method))).then_some(method)
            };
            let (Some(key), Some(main)) = (own_method(sel!(canBecomeKeyWindow)), own_method(sel!(canBecomeMainWindow)))
            else {
                return false;
            };
            replace(key, can_become_key, &WINIT_CAN_BECOME_KEY);
            replace(main, can_become_main, &WINIT_CAN_BECOME_MAIN);
            true
        })
    }

    /// Keeps `method`'s implementation in `winit` and puts `replacement` in its place.
    fn replace(method: &Method, replacement: CanBecome, winit: &OnceLock<CanBecome>) {
        // SAFETY: winit implements both methods as `-(BOOL)method` (no arguments), which is the
        // signature of `CanBecome`, and so are the replacements. They answer like winit's for
        // every window but the panel, which only refuses to become the key or main window.
        unsafe {
            let _ = winit.set(mem::transmute::<Imp, CanBecome>(method.implementation()));
            method.set_implementation(mem::transmute::<CanBecome, Imp>(replacement));
        }
    }

    extern "C-unwind" fn can_become_key(this: &AnyObject, cmd: Sel) -> Bool {
        answer(this, cmd, &WINIT_CAN_BECOME_KEY)
    }

    extern "C-unwind" fn can_become_main(this: &AnyObject, cmd: Sel) -> Bool {
        answer(this, cmd, &WINIT_CAN_BECOME_MAIN)
    }

    fn answer(window: &AnyObject, cmd: Sel, winit: &OnceLock<CanBecome>) -> Bool {
        if is_panel(window) {
            return Bool::NO;
        }
        winit.get().map_or(Bool::YES, |winit| winit(window, cmd))
    }
}

/// Makes the window titled `title` look like a menu: no taskbar button, not in Alt+Tab, and
/// rounded corners on Windows 11. Returns `true` once the window was found.
pub fn prepare_popup(title: &str) -> bool {
    #[cfg(windows)]
    {
        style_tool_window(title, false)
    }
    #[cfg(not(windows))]
    {
        let _ = title;
        true
    }
}

/// Windows: moves the window titled `title` by (`dx`, `dy`) physical pixels without
/// activating it. Used to drag the status panel, which never takes focus – and the system's
/// window dragging (through winit) only works for focused windows.
#[cfg(windows)]
pub fn move_own_window_by(title: &str, dx: i32, dy: i32) {
    use windows_sys::Win32::Foundation::RECT;
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        GetWindowRect, SWP_NOACTIVATE, SWP_NOSIZE, SWP_NOZORDER, SetWindowPos,
    };

    let Some(hwnd) = own_window(title) else { return };
    // SAFETY: plain Win32 calls on a window of our own process; `rect` outlives the call.
    unsafe {
        let mut rect = RECT { left: 0, top: 0, right: 0, bottom: 0 };
        if GetWindowRect(hwnd, &mut rect) != 0 {
            let flags = SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE;
            SetWindowPos(hwnd, std::ptr::null_mut(), rect.left + dx, rect.top + dy, 0, 0, flags);
        }
    }
}

// ---------------------------------------------------------------------------------------------
// Screen capture
// ---------------------------------------------------------------------------------------------

/// Keeps the window titled `title` out of screenshots, screen recordings, screen sharing and
/// remote access apps (`hide`), or lets them see it again. Either way the window shows on this
/// computer's own screen. Returns `true` once the window was found; works on hidden windows.
///
/// * **Windows** – `WDA_EXCLUDEFROMCAPTURE`: every capture through the system leaves the window
///   out (it needs Windows 10 version 2004; older versions show a black box instead). Remote
///   Desktop is not a capture: it draws the window for the remote user like any other.
/// * **macOS** – `NSWindowSharingNone`. Since macOS 15.4, apps that capture through
///   ScreenCaptureKit, as most screen sharing apps do, ignore it.
#[cfg(windows)]
pub fn hide_from_capture(title: &str, hide: bool) -> bool {
    use windows_sys::Win32::UI::WindowsAndMessaging::{SetWindowDisplayAffinity, WDA_EXCLUDEFROMCAPTURE, WDA_NONE};

    let Some(hwnd) = own_window(title) else { return false };
    let affinity = if hide { WDA_EXCLUDEFROMCAPTURE } else { WDA_NONE };
    // SAFETY: a plain Win32 call on a top-level window of our own process.
    unsafe { SetWindowDisplayAffinity(hwnd, affinity) };
    true
}

#[cfg(target_os = "macos")]
pub fn hide_from_capture(title: &str, hide: bool) -> bool {
    use objc2_app_kit::NSWindowSharingType;

    let Some(window) = own_ns_window(title) else { return false };
    window.setSharingType(if hide { NSWindowSharingType::None } else { NSWindowSharingType::ReadOnly });
    true
}

// ---------------------------------------------------------------------------------------------
// Permissions
// ---------------------------------------------------------------------------------------------

#[cfg(target_os = "macos")]
#[link(name = "ApplicationServices", kind = "framework")]
unsafe extern "C" {
    safe fn AXIsProcessTrusted() -> bool;
}

/// macOS: whether AutoKey may post keyboard events (Accessibility permission).
pub fn accessibility_trusted() -> bool {
    #[cfg(target_os = "macos")]
    {
        AXIsProcessTrusted()
    }
    #[cfg(not(target_os = "macos"))]
    {
        true
    }
}

/// macOS: shows the system permission prompt and opens the Accessibility settings.
pub fn request_accessibility() {
    #[cfg(target_os = "macos")]
    {
        let settings = enigo::Settings { open_prompt_to_get_permissions: true, ..enigo::Settings::default() };
        let _ = enigo::Enigo::new(&settings);
        let _ = Command::new("open")
            .arg("x-apple.systempreferences:com.apple.preference.security?Privacy_Accessibility")
            .spawn();
    }
}

// ---------------------------------------------------------------------------------------------
// Files and folders
// ---------------------------------------------------------------------------------------------

#[cfg(not(windows))]
fn home_dir() -> Option<PathBuf> {
    std::env::var_os("HOME").filter(|h| !h.is_empty()).map(PathBuf::from)
}

/// Folder where AutoKey keeps its settings.
pub fn config_dir() -> Option<PathBuf> {
    #[cfg(windows)]
    let base = std::env::var_os("APPDATA").filter(|v| !v.is_empty()).map(PathBuf::from);
    #[cfg(target_os = "macos")]
    let base = home_dir().map(|h| h.join("Library").join("Application Support"));
    base.map(|b| b.join("AutoKey"))
}

/// Opens a folder in the system file manager.
pub fn open_folder(path: &Path) {
    let _ = std::fs::create_dir_all(path);
    #[cfg(windows)]
    let program = "explorer";
    #[cfg(target_os = "macos")]
    let program = "open";
    let _ = Command::new(program).arg(path).spawn();
}

// ---------------------------------------------------------------------------------------------
// Fatal errors
// ---------------------------------------------------------------------------------------------

/// Shows an error even when no window could be created (e.g. missing OpenGL).
pub fn show_fatal_error(message: &str) {
    eprintln!("AutoKey: {message}");

    #[cfg(windows)]
    {
        use windows_sys::Win32::UI::WindowsAndMessaging::{MB_ICONERROR, MB_OK, MessageBoxW};
        let wide = |s: &str| s.encode_utf16().chain(std::iter::once(0)).collect::<Vec<u16>>();
        let (text, title) = (wide(message), wide("AutoKey"));
        // SAFETY: both buffers are valid, NUL-terminated UTF-16 strings.
        unsafe {
            MessageBoxW(std::ptr::null_mut(), text.as_ptr(), title.as_ptr(), MB_OK | MB_ICONERROR);
        }
    }

    #[cfg(target_os = "macos")]
    {
        let escaped = message.replace('\\', "\\\\").replace('"', "\\\"");
        let script = format!("display alert \"AutoKey could not start\" message \"{escaped}\" as critical");
        let _ = Command::new("osascript").args(["-e", &script]).status();
    }
}

#[cfg(test)]
mod tests {
    #[cfg(windows)]
    #[test]
    fn the_taskbar_is_named_after_its_app() {
        use windows_sys::Win32::UI::WindowsAndMessaging::{FindWindowW, GetWindowThreadProcessId};
        let class: Vec<u16> = "Shell_TrayWnd\0".encode_utf16().collect();
        // SAFETY: plain Win32 queries with valid, NUL-terminated input.
        let (hwnd, pid) = unsafe {
            let hwnd = FindWindowW(class.as_ptr(), std::ptr::null());
            let mut pid = 0u32;
            GetWindowThreadProcessId(hwnd, &mut pid);
            (hwnd, pid)
        };
        if hwnd.is_null() {
            return; // no desktop session (e.g. a CI machine)
        }
        let name = super::windows_app::name(hwnd, pid).expect("no name for the taskbar's app");
        // The friendly description ("Windows Explorer"), not just the program file name.
        assert!(!name.eq_ignore_ascii_case("explorer"), "{name}");
    }

    #[cfg(windows)]
    #[test]
    fn windows_can_be_hidden_from_screen_capture() {
        use std::ptr::{null, null_mut};

        use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
        use windows_sys::Win32::UI::WindowsAndMessaging::{
            CreateWindowExW, DestroyWindow, GetWindowDisplayAffinity, SetWindowDisplayAffinity, WDA_EXCLUDEFROMCAPTURE,
            WDA_NONE, WS_OVERLAPPEDWINDOW,
        };

        let title = "AutoKey capture test";
        let wide = |s: &str| s.encode_utf16().chain(std::iter::once(0)).collect::<Vec<u16>>();
        let (class, name) = (wide("STATIC"), wide(title));
        // SAFETY: plain Win32 calls with valid, NUL-terminated input, on a window of this test
        // that is never shown (nothing appears on screen) and is destroyed at the end.
        unsafe {
            let hwnd = CreateWindowExW(
                0,
                class.as_ptr(),
                name.as_ptr(),
                WS_OVERLAPPEDWINDOW,
                0,
                0,
                320,
                200,
                null_mut(),
                null_mut(),
                GetModuleHandleW(null()),
                null(),
            );
            assert!(!hwnd.is_null(), "no test window");
            let affinity = || {
                let mut affinity = u32::MAX;
                GetWindowDisplayAffinity(hwnd, &mut affinity);
                affinity
            };
            // Without desktop composition (e.g. on a build server) no window can be hidden.
            let supported = SetWindowDisplayAffinity(hwnd, WDA_EXCLUDEFROMCAPTURE) != 0
                && SetWindowDisplayAffinity(hwnd, WDA_NONE) != 0;
            if supported {
                assert!(super::hide_from_capture(title, true));
                assert_eq!(affinity(), WDA_EXCLUDEFROMCAPTURE);
                assert!(super::hide_from_capture(title, false));
                assert_eq!(affinity(), WDA_NONE);
            }
            DestroyWindow(hwnd);
        }
        assert!(!super::hide_from_capture(title, true), "found a window that no longer exists");
    }

    #[cfg(windows)]
    #[test]
    fn program_descriptions_are_read_from_version_info() {
        let windir = std::env::var("WINDIR").unwrap_or_else(|_| r"C:\Windows".into());
        let notepad = std::path::Path::new(&windir).join("System32").join("notepad.exe");
        assert_eq!(super::windows_app::file_description(&notepad).as_deref(), Some("Notepad"));
    }
}
