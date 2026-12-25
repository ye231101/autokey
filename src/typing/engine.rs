//! Executes a typing plan on a background thread and reports progress to the UI.

use std::sync::atomic::{AtomicBool, AtomicU8, AtomicU32, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use eframe::egui;

use super::keyboard::{KeyOptions, Keyboard};
use super::planner::Plan;
use crate::platform;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Phase {
    #[default]
    Idle,
    Countdown,
    Typing,
    Paused,
    Finished,
    Stopped,
    Failed,
}

impl Phase {
    pub fn is_active(self) -> bool {
        matches!(self, Phase::Countdown | Phase::Typing | Phase::Paused)
    }
}

#[derive(Clone, Debug, Default)]
pub struct Status {
    pub phase: Phase,
    /// Pause reason, error description or completion summary.
    pub message: String,
    /// Seconds left in the current countdown.
    pub countdown: f32,
    /// Characters of the source text typed so far.
    pub done: usize,
    pub total: usize,
    /// Estimated time left.
    pub remaining: Duration,
    /// Typos that were made and fixed so far.
    pub typos_fixed: usize,
    /// Why typing is paused (only while paused).
    pub pause_reason: Option<PauseReason>,
    /// The app that receives the keystrokes, e.g. "Google Chrome" (if known).
    pub target: Option<String>,
}

/// Why typing is paused.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PauseReason {
    /// The user paused (button or hotkey).
    User,
    /// Another window became active.
    WindowChanged,
    /// One of AutoKey's own windows became active.
    AutoKeyFocused,
}

impl PauseReason {
    /// Full explanation, shown in the main window.
    pub fn message(self) -> &'static str {
        match self {
            PauseReason::User => "Paused.",
            PauseReason::WindowChanged => {
                "The active window changed, so typing was paused. Click back into the target window and resume."
            }
            PauseReason::AutoKeyFocused => {
                "AutoKey itself is the active window. Click into the window you want to type in, then resume."
            }
        }
    }
}

impl Status {
    pub fn fraction(&self) -> f32 {
        if self.total == 0 { 0.0 } else { (self.done as f32 / self.total as f32).clamp(0.0, 1.0) }
    }
}

#[derive(Clone, Copy, Debug)]
pub struct RunConfig {
    /// Countdown before the first keystroke.
    pub start_delay: Duration,
    pub keys: KeyOptions,
    /// Pause automatically when another window becomes active (Windows only).
    pub guard_focus: bool,
}

const RUN: u8 = 0;
const PAUSE: u8 = 1;
const STOP: u8 = 2;

struct Shared {
    control: AtomicU8,
    /// Countdown (ms) to run after the next resume, so the user can click back into the target.
    resume_delay_ms: AtomicU32,
    /// Whether one of AutoKey's own windows has keyboard focus (updated by the UI).
    app_focused: AtomicBool,
    status: Mutex<Status>,
    ctx: egui::Context,
}

impl Shared {
    fn status(&self) -> MutexGuard<'_, Status> {
        self.status.lock().unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    fn update(&self, f: impl FnOnce(&mut Status)) {
        f(&mut self.status());
        self.ctx.request_repaint();
    }

    fn control(&self) -> u8 {
        self.control.load(Ordering::SeqCst)
    }
}

pub struct Engine {
    shared: Arc<Shared>,
    worker: Option<JoinHandle<()>>,
}

impl Engine {
    pub fn new(ctx: egui::Context) -> Self {
        Self {
            shared: Arc::new(Shared {
                control: AtomicU8::new(STOP),
                resume_delay_ms: AtomicU32::new(0),
                app_focused: AtomicBool::new(false),
                status: Mutex::new(Status::default()),
                ctx,
            }),
            worker: None,
        }
    }

    pub fn status(&self) -> Status {
        self.shared.status().clone()
    }

    pub fn phase(&self) -> Phase {
        self.shared.status().phase
    }

    pub fn start(&mut self, plan: Plan, config: RunConfig) {
        self.stop_and_join();
        self.shared.control.store(RUN, Ordering::SeqCst);
        self.shared.resume_delay_ms.store(0, Ordering::SeqCst);
        *self.shared.status() = Status {
            phase: Phase::Countdown,
            countdown: config.start_delay.as_secs_f32(),
            total: plan.chars,
            remaining: Duration::from_secs_f64(plan.total_secs),
            ..Status::default()
        };
        let shared = Arc::clone(&self.shared);
        let spawned = thread::Builder::new()
            .name("autokey-typing".into())
            .spawn(move || Worker::new(&shared, config.guard_focus).run(&plan, config));
        match spawned {
            Ok(handle) => self.worker = Some(handle),
            Err(err) => self.shared.update(|s| {
                s.phase = Phase::Failed;
                s.message = format!("Could not start the typing thread: {err}");
            }),
        }
    }

    pub fn pause(&self) {
        let _ = self.shared.control.compare_exchange(RUN, PAUSE, Ordering::SeqCst, Ordering::SeqCst);
    }

    /// Continues after a pause, optionally after a countdown.
    pub fn resume(&self, countdown: Duration) {
        let ms = countdown.as_millis().min(u128::from(u32::MAX)) as u32;
        self.shared.resume_delay_ms.store(ms, Ordering::SeqCst);
        let _ = self.shared.control.compare_exchange(PAUSE, RUN, Ordering::SeqCst, Ordering::SeqCst);
    }

    pub fn stop(&self) {
        self.shared.control.store(STOP, Ordering::SeqCst);
    }

    pub fn set_app_focused(&self, focused: bool) {
        self.shared.app_focused.store(focused, Ordering::SeqCst);
    }

    /// Clears a finished/stopped/failed status back to idle.
    pub fn reset(&self) {
        let mut status = self.shared.status();
        if !status.phase.is_active() {
            *status = Status::default();
        }
    }

    fn stop_and_join(&mut self) {
        self.stop();
        if let Some(handle) = self.worker.take() {
            let _ = handle.join();
        }
    }
}

impl Drop for Engine {
    fn drop(&mut self) {
        self.stop_and_join();
    }
}

enum Flow {
    Go,
    Stop,
}

/// Makes sure keystrokes only go to the window the user picked.
struct FocusGuard {
    enabled: bool,
    target: Option<isize>,
}

impl FocusGuard {
    fn capture(&mut self) {
        self.target = platform::foreground_window();
    }

    fn problem(&self, shared: &Shared) -> Option<PauseReason> {
        if shared.app_focused.load(Ordering::SeqCst) || platform::foreground_is_own_window() {
            return Some(PauseReason::AutoKeyFocused);
        }
        if self.enabled
            && let (Some(target), Some(now)) = (self.target, platform::foreground_window())
            && target != now
        {
            return Some(PauseReason::WindowChanged);
        }
        None
    }
}

struct Worker<'a> {
    shared: &'a Shared,
    guard: FocusGuard,
    paused_for: Duration,
    target_checked: Option<Instant>,
}

impl<'a> Worker<'a> {
    fn new(shared: &'a Shared, guard_focus: bool) -> Self {
        Self {
            shared,
            guard: FocusGuard { enabled: guard_focus, target: None },
            paused_for: Duration::ZERO,
            target_checked: None,
        }
    }

    fn run(mut self, plan: &Plan, config: RunConfig) {
        if let Flow::Stop = self.countdown(config.start_delay) {
            return self.finish(Phase::Stopped, "Cancelled before typing started.".into());
        }
        let mut keyboard = match Keyboard::new(config.keys) {
            Ok(keyboard) => keyboard,
            Err(err) => return self.finish(Phase::Failed, err),
        };

        self.guard.capture();
        self.shared.update(|s| {
            s.phase = Phase::Typing;
            s.message.clear();
            s.pause_reason = None;
        });

        let started = Instant::now();
        let mut planned = 0.0f64;
        let mut typos_fixed = 0;
        let mut next = 0;
        while next < plan.steps.len() {
            // A step, and the steps chained to it: one burst that goes out at once.
            let chained = plan.steps[next + 1..].iter().take_while(|s| s.chained).count();
            let burst = &plan.steps[next..=next + chained];
            next += burst.len();
            let step = &burst[0];
            if let Flow::Stop = self.wait(Duration::from_secs_f32(step.delay)) {
                return self.stopped(plan, started);
            }
            while let Some(reason) = self.guard.problem(self.shared) {
                if self.shared.control.compare_exchange(RUN, PAUSE, Ordering::SeqCst, Ordering::SeqCst).is_err()
                    && self.shared.control() == STOP
                {
                    return self.stopped(plan, started);
                }
                if let Flow::Stop = self.paused(reason) {
                    return self.stopped(plan, started);
                }
            }
            self.refresh_target();
            let sent = if burst.len() == 1 {
                keyboard.perform(step.action, Duration::from_secs_f32(step.hold))
            } else {
                keyboard.burst(&burst.iter().map(|s| s.action).collect::<Vec<_>>())
            };
            if let Err(err) = sent {
                return self.finish(Phase::Failed, err);
            }
            typos_fixed += burst.iter().filter(|s| s.fixes_typo).count();
            planned += burst.iter().map(|s| f64::from(s.delay + s.hold)).sum::<f64>();
            let progress = burst[burst.len() - 1].progress;
            self.shared.update(|s| {
                s.done = progress as usize;
                s.remaining = Duration::from_secs_f64((plan.total_secs - planned).max(0.0));
                s.typos_fixed = typos_fixed;
            });
        }

        let elapsed = started.elapsed().saturating_sub(self.paused_for);
        let into = self.shared.status().target.as_ref().map(|t| format!(" into “{t}”")).unwrap_or_default();
        let summary = format!(
            "Typed {} characters{into} in {}{}.",
            plan.chars,
            format_duration(elapsed),
            match typos_fixed {
                0 => String::new(),
                1 => " (1 typo fixed)".into(),
                n => format!(" ({n} typos fixed)"),
            }
        );
        self.shared.update(|s| {
            s.done = s.total;
            s.remaining = Duration::ZERO;
        });
        self.finish(Phase::Finished, summary);
    }

    /// Keeps the name of the app receiving the keystrokes up to date (at most twice a second).
    /// While AutoKey itself is in front the last known name is kept.
    fn refresh_target(&mut self) {
        if self.target_checked.is_some_and(|at| at.elapsed() < Duration::from_millis(500)) {
            return;
        }
        self.target_checked = Some(Instant::now());
        if let Some(name) = platform::foreground_app_name()
            && self.shared.status().target.as_ref() != Some(&name)
        {
            self.shared.update(|s| s.target = Some(name));
        }
    }

    fn stopped(self, plan: &Plan, started: Instant) {
        let done = self.shared.status().done;
        let elapsed = started.elapsed().saturating_sub(self.paused_for);
        self.finish(
            Phase::Stopped,
            format!("Stopped after {done} of {} characters ({}).", plan.chars, format_duration(elapsed)),
        );
    }

    fn finish(self, phase: Phase, message: String) {
        self.shared.update(|s| {
            s.phase = phase;
            s.message = message;
            s.countdown = 0.0;
        });
    }

    fn countdown(&mut self, length: Duration) -> Flow {
        let end = Instant::now() + length;
        loop {
            if self.shared.control() == STOP {
                return Flow::Stop;
            }
            let left = end.saturating_duration_since(Instant::now());
            self.refresh_target();
            self.shared.update(|s| {
                s.phase = Phase::Countdown;
                s.countdown = left.as_secs_f32();
            });
            if left.is_zero() {
                return Flow::Go;
            }
            thread::sleep(left.min(Duration::from_millis(50)));
        }
    }

    /// Sleeps for `duration`, honouring pause and stop requests.
    fn wait(&mut self, duration: Duration) -> Flow {
        let mut deadline = Instant::now() + duration;
        loop {
            match self.shared.control() {
                STOP => return Flow::Stop,
                PAUSE => {
                    let left = deadline.saturating_duration_since(Instant::now());
                    if let Flow::Stop = self.paused(PauseReason::User) {
                        return Flow::Stop;
                    }
                    deadline = Instant::now() + left;
                    continue;
                }
                _ => {}
            }
            let now = Instant::now();
            if now >= deadline {
                return Flow::Go;
            }
            thread::sleep((deadline - now).min(Duration::from_millis(10)));
        }
    }

    /// Blocks while paused. Returns `Flow::Stop` if the user stopped typing meanwhile.
    fn paused(&mut self, reason: PauseReason) -> Flow {
        let since = Instant::now();
        self.shared.update(|s| {
            s.phase = Phase::Paused;
            s.message = reason.message().to_owned();
            s.pause_reason = Some(reason);
        });
        loop {
            match self.shared.control() {
                STOP => return Flow::Stop,
                RUN => break,
                _ => thread::sleep(Duration::from_millis(25)),
            }
        }
        let delay = Duration::from_millis(u64::from(self.shared.resume_delay_ms.swap(0, Ordering::SeqCst)));
        if !delay.is_zero()
            && let Flow::Stop = self.countdown(delay)
        {
            return Flow::Stop;
        }
        self.paused_for += since.elapsed();
        self.guard.capture();
        self.shared.update(|s| {
            s.phase = Phase::Typing;
            s.message.clear();
            s.pause_reason = None;
        });
        Flow::Go
    }
}

/// Formats a duration in words: `9 s`, `1 min 52 s`, `2 min`, `1 h 5 min`.
/// Seconds are left out from one hour on, where they no longer matter.
pub fn format_duration(d: Duration) -> String {
    let secs = d.as_secs_f64().round() as u64;
    let (h, m, s) = (secs / 3600, (secs / 60) % 60, secs % 60);
    match (h, m, s) {
        (0, 0, s) => format!("{s} s"),
        (0, m, 0) => format!("{m} min"),
        (0, m, s) => format!("{m} min {s} s"),
        (h, 0, _) => format!("{h} h"),
        (h, m, _) => format!("{h} h {m} min"),
    }
}

#[cfg(test)]
mod tests {
    use super::format_duration;
    use std::time::Duration;

    #[test]
    fn durations_are_written_in_words() {
        let f = |secs| format_duration(Duration::from_secs(secs));
        assert_eq!(f(0), "0 s");
        assert_eq!(f(9), "9 s");
        assert_eq!(f(112), "1 min 52 s");
        assert_eq!(f(120), "2 min");
        assert_eq!(f(309), "5 min 9 s");
        assert_eq!(f(3600), "1 h");
        assert_eq!(f(3909), "1 h 5 min");
        assert_eq!(format_duration(Duration::from_millis(59_600)), "1 min"); // rounds to the nearest second
    }
}

/// End-to-end test of the Windows keystroke backend through the real engine.
///
/// It opens its own edit window, makes it the active window and types into it.
/// The focus guard is on, so if the test window ever loses focus, typing pauses
/// and the test aborts – keystrokes never reach other applications.
///
/// Run with: `cargo test --release windows_end_to_end -- --ignored --nocapture`
#[cfg(all(test, windows))]
mod windows_end_to_end {
    use std::time::{Duration, Instant};

    use windows_sys::Win32::System::Threading::{AttachThreadInput, GetCurrentThreadId};
    use windows_sys::Win32::UI::Input::KeyboardAndMouse::SetFocus;
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        BringWindowToTop, CreateWindowExW, DestroyWindow, DispatchMessageW, ES_MULTILINE, ES_WANTRETURN,
        GetForegroundWindow, GetWindowTextLengthW, GetWindowTextW, GetWindowThreadProcessId, MSG, PM_REMOVE,
        PeekMessageW, SW_SHOW, SetForegroundWindow, ShowWindow, TranslateMessage, WS_OVERLAPPEDWINDOW, WS_VISIBLE,
    };

    use super::{Engine, Phase, RunConfig};
    use crate::typing::keyboard::{KeyMode, KeyOptions, LineBreak};
    use crate::typing::planner::{PlanOptions, build_plan};
    use crate::typing::profile::TypingProfile;
    use crate::typing::rng::Rng;

    fn wide(s: &str) -> Vec<u16> {
        s.encode_utf16().chain(std::iter::once(0)).collect()
    }

    fn pump() {
        // SAFETY: standard Win32 message loop on the thread that owns the window.
        unsafe {
            let mut msg: MSG = std::mem::zeroed();
            while PeekMessageW(&mut msg, std::ptr::null_mut(), 0, 0, PM_REMOVE) != 0 {
                TranslateMessage(&msg);
                DispatchMessageW(&msg);
            }
        }
    }

    fn run(mode: KeyMode, text: &str, humanize: bool) -> Option<String> {
        // SAFETY: creating, focusing, reading and destroying our own window.
        unsafe {
            let class = wide("EDIT");
            let title = wide("AutoKey keyboard test");
            let style = WS_OVERLAPPEDWINDOW | WS_VISIBLE | (ES_MULTILINE | ES_WANTRETURN) as u32;
            let hwnd = CreateWindowExW(
                0,
                class.as_ptr(),
                title.as_ptr(),
                style,
                200,
                200,
                640,
                360,
                std::ptr::null_mut(),
                std::ptr::null_mut(),
                std::ptr::null_mut(),
                std::ptr::null(),
            );
            assert!(!hwnd.is_null(), "could not create the test window");
            ShowWindow(hwnd, SW_SHOW);
            // Become the active window (attach to the current foreground thread's input queue briefly).
            let foreground = GetForegroundWindow();
            let fg_thread = GetWindowThreadProcessId(foreground, std::ptr::null_mut());
            let me = GetCurrentThreadId();
            if fg_thread != 0 && fg_thread != me {
                AttachThreadInput(me, fg_thread, 1);
            }
            BringWindowToTop(hwnd);
            SetForegroundWindow(hwnd);
            SetFocus(hwnd);
            if fg_thread != 0 && fg_thread != me {
                AttachThreadInput(me, fg_thread, 0);
            }
            let settle = Instant::now();
            while settle.elapsed() < Duration::from_millis(400) {
                pump();
                std::thread::sleep(Duration::from_millis(10));
            }
            if GetForegroundWindow() != hwnd {
                println!("skipped: the test window could not become the active window");
                DestroyWindow(hwnd);
                return None;
            }

            let profile = TypingProfile {
                humanize,
                wpm: 220.0,
                variation: 0.4,
                typo_rate: if humanize { 0.12 } else { 0.0 },
                correct_typos: true,
                pauses: 0.0,
                rhythm: 0.3,
            };
            let plan = build_plan(text, &profile, PlanOptions::default(), &mut Rng::seeded(7));
            println!("{:?}: {} keystrokes, {} typos planned", mode, plan.steps.len(), plan.typos);
            let mut engine = Engine::new(eframe::egui::Context::default());
            engine.start(
                plan,
                RunConfig {
                    start_delay: Duration::from_millis(200),
                    keys: KeyOptions { mode, line_break: LineBreak::default() },
                    guard_focus: true,
                },
            );
            let deadline = Instant::now() + Duration::from_secs(60);
            loop {
                pump();
                let status = engine.status();
                match status.phase {
                    Phase::Finished => break,
                    Phase::Paused => {
                        engine.stop();
                        DestroyWindow(hwnd);
                        panic!("typing paused (the test window lost focus): {}", status.message);
                    }
                    Phase::Failed | Phase::Stopped => {
                        DestroyWindow(hwnd);
                        panic!("typing ended early: {}", status.message);
                    }
                    _ => {}
                }
                assert!(Instant::now() < deadline, "timed out");
                std::thread::sleep(Duration::from_millis(5));
            }
            // Let the edit control process the last messages.
            for _ in 0..20 {
                pump();
                std::thread::sleep(Duration::from_millis(5));
            }
            let len = GetWindowTextLengthW(hwnd);
            let mut buf = vec![0u16; len as usize + 1];
            let n = GetWindowTextW(hwnd, buf.as_mut_ptr(), buf.len() as i32);
            DestroyWindow(hwnd);
            pump();
            Some(String::from_utf16_lossy(&buf[..n as usize]))
        }
    }

    #[test]
    #[ignore]
    fn windows_end_to_end() {
        let text = "Hello, World! The quick brown fox (#42) jumps.\nCafé naïve – 한국어 ✓ 🎉\tdone.";
        let expected = text.replace('\n', "\r\n");
        for (mode, humanize) in [(KeyMode::Unicode, true), (KeyMode::KeyCodes, true), (KeyMode::Unicode, false)] {
            let Some(typed) = run(mode, text, humanize) else { return };
            println!("{mode:?} typed: {typed:?}");
            assert_eq!(typed, expected, "{mode:?} (humanize: {humanize})");
        }
    }
}
