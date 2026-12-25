//! The main window, the settings window, and the glue between the UI, the
//! typing engine and the global hotkeys.

use std::hash::{DefaultHasher, Hash, Hasher};
use std::net::TcpListener;
use std::sync::Arc;
use std::time::{Duration, Instant};

use eframe::egui::{
    self, Align, Color32, ComboBox, CornerRadius, FontId, Layout, Margin, RichText, ScrollArea, Stroke, TextEdit,
    TextFormat, TextStyle, UserAttentionType, ViewportBuilder, ViewportClass, ViewportCommand, ViewportId, WindowLevel,
    text::LayoutJob, vec2,
};

use crate::hotkeys::{ALT_LABEL, CTRL_LABEL, HotkeyAction, HotkeyKey, Hotkeys, META_LABEL, Shortcut};
use crate::platform;
use crate::settings::{DEFAULT_FONT_SIZE, MAX_FONT_SIZE, MAX_START_DELAY, MIN_FONT_SIZE, Settings, ThemeMode};
use crate::theme::{self, Colors};
use crate::tray::{Tray, TrayAction};
use crate::typing::engine::format_duration;
use crate::typing::planner::{normalize, source_offset};
use crate::typing::profile::{MAX_TYPO_RATE, MAX_WPM, MIN_WPM};
use crate::typing::{
    self, CodeEditor, Engine, KeyMode, KeyOptions, LineBreak, PRESETS, PauseReason, Phase, PlanOptions, Rng, RunConfig,
    Status, matching_preset,
};
use crate::widgets::{self, Button, ButtonKind, Icon, Tone};

/// Largest file that can be dropped onto the window.
const MAX_FILE_BYTES: usize = 8 * 1024 * 1024;

#[derive(Clone, Copy, PartialEq, Eq)]
enum Trigger {
    Button,
    Hotkey,
}

/// State of the floating status panel.
#[derive(Default)]
struct StatusPanel {
    /// Inner size and outer position, chosen when the panel opens.
    geometry: Option<(egui::Vec2, Option<egui::Pos2>)>,
    /// The user closed it; it comes back with the next run.
    dismissed: bool,
    /// After typing finishes or fails, the result stays on screen until then.
    linger_until: Option<Instant>,
    /// The user dragged it, so its position is remembered.
    moved_by_user: bool,
    /// Where the mouse grabbed the panel while it is being dragged.
    grab: Option<PanelGrab>,
    /// Last time the native window was prepared (see `platform::prepare_status_panel`).
    prepared_at: Option<Instant>,
}

/// Where the mouse grabbed the status panel: the point of the panel under the mouse
/// (Windows, in points), or the mouse and panel positions on screen (macOS).
#[cfg(windows)]
type PanelGrab = egui::Pos2;
#[cfg(target_os = "macos")]
type PanelGrab = platform::WindowGrab;

/// AutoKey's tray menu (right click on the tray icon), drawn in the app's own theme.
struct TrayMenu {
    /// Where the tray icon was clicked (physical screen pixels).
    click: (f64, f64),
    /// Inner size and outer position, chosen when the menu opens.
    geometry: Option<(egui::Vec2, egui::Pos2)>,
    /// Item highlighted by the mouse or the arrow keys.
    selected: Option<usize>,
    /// The menu had the keyboard focus; losing it (a click elsewhere) closes the menu.
    was_focused: bool,
    /// The pointer has been over the menu.
    was_hovered: bool,
    opened: Instant,
    focus_requested: bool,
    prepared: bool,
}

impl TrayMenu {
    /// A menu that never gets the focus (the system refused to activate it) cannot see a
    /// click elsewhere, so it closes when the pointer leaves it, or after this long.
    const UNFOCUSED_TIMEOUT: Duration = Duration::from_secs(5);

    fn at(x: f64, y: f64) -> Self {
        Self {
            click: (x, y),
            geometry: None,
            selected: None,
            was_focused: false,
            was_hovered: false,
            opened: Instant::now(),
            focus_requested: false,
            prepared: false,
        }
    }
}

/// Cached duration estimate for the current text and typing style.
struct Estimate {
    key: u64,
    chars: usize,
    words: usize,
    secs: f64,
    wpm: f64,
    typos: usize,
}

pub struct AutoKeyApp {
    /// The settings. Their `text` stays empty while AutoKey runs: the editor owns the text.
    settings: Settings,
    text: String,
    /// Counts the changes to `text`, so the estimate knows when it is out of date
    /// without looking at the (possibly very long) text every frame.
    text_rev: u64,
    /// Last state written to disk: the settings (with an empty `text`) and the remembered text.
    saved: Settings,
    saved_text: String,
    save_due: Option<Instant>,
    save_error: Option<String>,
    engine: Engine,
    hotkeys: Hotkeys,
    settings_open: bool,
    /// Size and position of the settings window, chosen when it opens (centred on the main window).
    settings_geometry: Option<(egui::Vec2, Option<egui::Pos2>)>,
    icon: Option<Arc<egui::IconData>>,
    logo: Option<egui::TextureHandle>,
    applied_style: Option<(ThemeMode, [u8; 3], u32)>,
    /// Theme last sent to the native title bars (main window, settings window).
    title_bar: [Option<ThemeMode>; 2],
    window_level: Option<bool>,
    estimate: Option<Estimate>,
    /// Long texts: the estimate key still waiting to be planned, and since when it is unchanged.
    estimate_pending: Option<(u64, Instant)>,
    notice: Option<(String, Instant)>,
    accessibility_ok: bool,
    accessibility_checked: Instant,
    /// Keyboard focus of the main window, the settings window, the status panel and the tray menu.
    focus: [bool; 4],
    /// Which of those windows are hidden from screen capture (see `protect_window`).
    capture_hidden: [bool; 4],
    panel: StatusPanel,
    tray: Tray,
    /// "Exit" was chosen: let the window close for real.
    quitting: bool,
    /// The main window is hidden in the tray.
    in_tray: bool,
    /// AutoKey's own tray menu, while it is open.
    tray_menu: Option<TrayMenu>,
    /// Engine phase seen in the previous frame, to react to changes.
    last_phase: Phase,
}

impl AutoKeyApp {
    pub fn new(
        cc: &eframe::CreationContext<'_>,
        mut settings: Settings,
        icon: Option<Arc<egui::IconData>>,
        instance_listener: Option<TcpListener>,
    ) -> Self {
        let ctx = &cc.egui_ctx;
        crate::fonts::install(ctx);
        theme::apply(ctx, &settings);

        let logo = icon.as_ref().map(|icon| {
            let image =
                egui::ColorImage::from_rgba_unmultiplied([icon.width as usize, icon.height as usize], &icon.rgba);
            ctx.load_texture("autokey-logo", image, egui::TextureOptions::LINEAR)
        });

        let tray = Tray::new(ctx, icon.as_deref());
        if let Some(listener) = instance_listener {
            // AutoKey was started again: show this window instead.
            let sender = tray.sender();
            crate::instance::listen(listener, move || sender.send(TrayAction::Show));
        }

        // The settings file holds the remembered text; from now on the editor owns it.
        let saved_text = std::mem::take(&mut settings.text);
        let text = saved_text.clone();
        Self {
            saved: settings.clone(),
            saved_text,
            text,
            text_rev: 0,
            save_due: None,
            save_error: None,
            engine: Engine::new(ctx.clone()),
            hotkeys: Hotkeys::new(ctx),
            settings_open: false,
            settings_geometry: None,
            icon,
            logo,
            applied_style: Some((settings.theme, settings.accent, settings.font_size.to_bits())),
            title_bar: [None, None],
            window_level: Some(settings.always_on_top),
            estimate: None,
            estimate_pending: None,
            notice: None,
            accessibility_ok: platform::accessibility_trusted(),
            accessibility_checked: Instant::now(),
            focus: [false; 4],
            capture_hidden: [false; 4],
            panel: StatusPanel::default(),
            tray,
            quitting: false,
            in_tray: false,
            tray_menu: None,
            last_phase: Phase::Idle,
            settings,
        }
    }

    // -----------------------------------------------------------------------------------------
    // Actions
    // -----------------------------------------------------------------------------------------

    fn plan_options(&self) -> PlanOptions {
        PlanOptions { code_editor: self.settings.code_editor }
    }

    fn show_notice(&mut self, text: impl Into<String>) {
        self.notice = Some((text.into(), Instant::now()));
    }

    fn start(&mut self, ctx: &egui::Context, trigger: Trigger) {
        if self.engine.phase().is_active() {
            return;
        }
        if normalize(&self.text).is_empty() {
            self.show_notice("There is nothing to type yet. Paste or write some text first.");
            return;
        }
        if !platform::accessibility_trusted() {
            self.accessibility_ok = false;
            platform::request_accessibility();
            self.show_notice(
                "Allow AutoKey in System Settings → Privacy & Security → Accessibility, then start again.",
            );
            return;
        }

        let plan =
            typing::build_plan(&self.text, &self.settings.profile, self.plan_options(), &mut Rng::from_entropy());
        let start_delay = match trigger {
            // Give the window manager a moment to hide AutoKey and re-focus the previous window.
            Trigger::Button if self.settings.hide_while_typing => self.settings.start_delay.max(0.5),
            Trigger::Button => self.settings.start_delay,
            // The user is already in the target window; just give them time to release the keys.
            Trigger::Hotkey if self.settings.start_hotkey.has_modifiers() => 0.8,
            Trigger::Hotkey => 0.4,
        };
        let config = RunConfig {
            start_delay: Duration::from_secs_f32(start_delay),
            keys: KeyOptions { mode: self.settings.key_mode, line_break: self.settings.line_break },
            guard_focus: self.settings.pause_on_focus_change,
        };
        if trigger == Trigger::Button && self.settings.hide_while_typing {
            self.hide(ctx);
        }
        self.panel.dismissed = false;
        self.panel.linger_until = None;
        self.engine.start(plan, config);
    }

    fn resume_from_button(&mut self, ctx: &egui::Context) {
        let countdown = if self.settings.hide_while_typing {
            self.hide(ctx);
            0.8
        } else {
            self.settings.start_delay.max(1.0)
        };
        self.engine.resume(Duration::from_secs_f32(countdown));
    }

    /// The window's close button hides AutoKey in the tray; it keeps running (hotkeys,
    /// typing, status panel) until "Exit" is chosen in the tray menu.
    fn handle_close_button(&mut self, ctx: &egui::Context) {
        if !ctx.input(|i| i.viewport().close_requested()) || self.quitting {
            return;
        }
        if self.tray.is_available() {
            ctx.send_viewport_cmd(ViewportCommand::CancelClose);
            self.hide_to_tray(ctx);
        }
        // Without a tray icon there would be no way back, so the window closes and AutoKey quits.
    }

    fn handle_tray(&mut self, ctx: &egui::Context) {
        for action in self.tray.poll() {
            match action {
                TrayAction::Show => {
                    self.close_tray_menu();
                    self.show_main_window(ctx);
                }
                TrayAction::Menu { x, y } => self.tray_menu = Some(TrayMenu::at(x, y)),
            }
        }
    }

    /// Quits for real (tray menu "Exit").
    fn exit_app(&mut self, ctx: &egui::Context) {
        self.quitting = true;
        self.engine.stop();
        ctx.send_viewport_cmd_to(ViewportId::ROOT, ViewportCommand::Close);
    }

    fn close_tray_menu(&mut self) {
        self.tray_menu = None;
        self.focus[3] = false;
    }

    /// AutoKey's own tray menu: a small window at the tray icon, in the app's theme.
    fn tray_menu_window(&mut self, ctx: &egui::Context, frame: &eframe::Frame, status: &Status) {
        let Some(mut menu) = self.tray_menu.take() else { return };
        let (size, position) = *menu.geometry.get_or_insert_with(|| {
            let size = TRAY_MENU_SIZE * self.settings.font_size / 14.0;
            (size, tray_menu_position(menu.click, size, &monitors_physical(frame), TRAY_MENU_SLIDES_LEFT))
        });

        let mut builder = ViewportBuilder::default()
            .with_title(TRAY_MENU_TITLE)
            .with_inner_size(size)
            .with_position(position)
            .with_decorations(false)
            .with_resizable(false)
            .with_window_level(WindowLevel::AlwaysOnTop)
            .with_taskbar(false)
            .with_active(true);
        if let Some(icon) = &self.icon {
            builder = builder.with_icon(Arc::clone(icon));
        }

        let (builder, opens) = self.capture_safe(ctx, tray_menu_viewport(), builder);
        let mut choice = None;
        let mut close = false;
        ctx.show_viewport_immediate(tray_menu_viewport(), builder, |ui, _class| {
            self.protect_window(ui.ctx(), 3, TRAY_MENU_TITLE, opens);
            let focused = ui.input(|i| i.viewport().focused);
            self.focus[3] = focused == Some(true);
            if focused == Some(true) {
                menu.was_focused = true;
            } else if menu.was_focused && focused == Some(false) {
                close = true; // clicked somewhere else
            }
            if !menu.focus_requested {
                ui.ctx().send_viewport_cmd(ViewportCommand::Focus);
                menu.focus_requested = true;
            }
            if !menu.was_focused {
                if ui.input(|i| i.pointer.has_pointer()) {
                    menu.was_hovered = true;
                } else if menu.was_hovered || menu.opened.elapsed() > TrayMenu::UNFOCUSED_TIMEOUT {
                    close = true;
                }
                ui.ctx().request_repaint_after(Duration::from_millis(250));
            }
            let (up, down, enter, escape) = ui.input(|i| {
                (
                    i.key_pressed(egui::Key::ArrowUp),
                    i.key_pressed(egui::Key::ArrowDown),
                    i.key_pressed(egui::Key::Enter) || i.key_pressed(egui::Key::Space),
                    i.key_pressed(egui::Key::Escape),
                )
            });
            let count = TRAY_MENU_ITEMS.len();
            if down {
                menu.selected = Some(menu.selected.map_or(0, |i| (i + 1) % count));
            } else if up {
                menu.selected = Some(menu.selected.map_or(count - 1, |i| (i + count - 1) % count));
            }
            if enter {
                choice = menu.selected;
            }
            if escape {
                close = true;
            }
            let c = theme::colors(ui);
            egui::CentralPanel::default().frame(tray_menu_frame(&c)).show(ui, |ui| {
                if let Some(item) = self.tray_menu_contents(ui, status, &mut menu.selected) {
                    choice = Some(item);
                }
            });
        });
        if !menu.prepared {
            menu.prepared = platform::prepare_popup(TRAY_MENU_TITLE);
        }
        match choice {
            Some(0) => {
                close = true;
                self.show_main_window(ctx);
            }
            Some(1) => {
                close = true;
                self.exit_app(ctx);
            }
            _ => {}
        }
        if close {
            self.focus[3] = false;
        } else {
            self.tray_menu = Some(menu);
        }
    }

    /// Header (logo, name and what AutoKey is doing) and the menu items.
    /// Returns the item that was clicked.
    fn tray_menu_contents(&self, ui: &mut egui::Ui, status: &Status, selected: &mut Option<usize>) -> Option<usize> {
        let c = theme::colors(ui);
        let s = self.settings.font_size / 14.0;
        ui.spacing_mut().item_spacing.y = (2.0 * s).round();
        ui.add_space(3.0 * s);
        ui.horizontal(|ui| {
            ui.add_space(6.0 * s);
            if let Some(logo) = &self.logo {
                widgets::logo(ui, logo, (28.0 * s).round());
            }
            ui.add_space(2.0 * s);
            ui.vertical(|ui| {
                ui.spacing_mut().item_spacing.y = 0.0;
                let bold = FontId::new(ui.style().text_styles[&TextStyle::Body].size, crate::fonts::bold());
                ui.label(RichText::new(crate::NAME_AND_VERSION).font(bold).color(c.text));
                let line = tray_status_line(status, &c);
                ui.add(
                    egui::Label::new(RichText::new(line).text_style(TextStyle::Small).color(c.text_weak)).truncate(),
                );
            });
        });
        ui.add_space(5.0 * s);
        let (line, _) = ui.allocate_exact_size(egui::vec2(ui.available_width(), 1.0), egui::Sense::hover());
        ui.painter().rect_filled(line, CornerRadius::ZERO, c.border);
        ui.add_space(4.0 * s);
        // Like a native menu, the pointer moves the highlight, and moving off the items clears it.
        let before = *selected;
        let pointer_moved = ui.input(|i| i.pointer.is_moving() || i.events.contains(&egui::Event::PointerGone));
        let mut clicked = None;
        let mut hovered = None;
        for (i, (icon, label)) in TRAY_MENU_ITEMS.iter().enumerate() {
            let response = widgets::menu_item(ui, *icon, label, *selected == Some(i));
            if response.hovered() {
                hovered = Some(i);
            }
            if response.clicked() {
                clicked = Some(i);
            }
        }
        if hovered.is_some() || pointer_moved {
            *selected = hovered;
        }
        if *selected != before {
            ui.ctx().request_repaint(); // redraw the item that lost the highlight
        }
        clicked
    }

    fn hide_to_tray(&mut self, ctx: &egui::Context) {
        self.in_tray = true;
        self.settings_open = false;
        self.focus[0] = false;
        self.focus[1] = false;
        ctx.send_viewport_cmd_to(ViewportId::ROOT, ViewportCommand::Visible(false));
        platform::set_dock_icon_visible(false);
    }

    /// Shows the main window again (also restores it if it was minimised) and brings it to the front.
    fn show_main_window(&mut self, ctx: &egui::Context) {
        self.in_tray = false;
        platform::set_dock_icon_visible(true);
        ctx.send_viewport_cmd_to(ViewportId::ROOT, ViewportCommand::Visible(true));
        ctx.send_viewport_cmd_to(ViewportId::ROOT, ViewportCommand::Minimized(false));
        ctx.send_viewport_cmd_to(ViewportId::ROOT, ViewportCommand::Focus);
    }

    /// Moves AutoKey out of the way so keystrokes reach the previously used window.
    fn hide(&mut self, ctx: &egui::Context) {
        self.settings_open = false;
        self.focus = [false; 4];
        self.engine.set_app_focused(false);
        platform::hide_for_typing(ctx);
    }

    /// Draws attention to AutoKey (taskbar flash / Dock bounce) when typing needs the user,
    /// without stealing focus from the window being typed into.
    fn on_phase_change(&mut self, ctx: &egui::Context, phase: Phase) {
        // Keep the result on the status panel for a moment. Stopping closes the panel at once:
        // the user ended typing themselves, so there is nothing left to report.
        if matches!(phase, Phase::Finished | Phase::Failed) {
            self.panel.linger_until = Some(Instant::now() + PANEL_LINGER);
            ctx.request_repaint_after(PANEL_LINGER + Duration::from_millis(50));
        }
        if self.focus.contains(&true) {
            return;
        }
        let attention = match phase {
            Phase::Failed => Some(UserAttentionType::Critical),
            Phase::Finished => Some(UserAttentionType::Informational),
            Phase::Paused if self.engine.status().pause_reason != Some(PauseReason::User) => {
                Some(UserAttentionType::Informational)
            }
            _ => None,
        };
        if let Some(kind) = attention {
            ctx.send_viewport_cmd_to(ViewportId::ROOT, ViewportCommand::RequestUserAttention(kind));
        }
    }

    fn on_hotkey(&mut self, ctx: &egui::Context, action: HotkeyAction) {
        let phase = self.engine.phase();
        match action {
            HotkeyAction::StartPause => match phase {
                Phase::Countdown => self.engine.stop(),
                Phase::Typing => self.engine.pause(),
                Phase::Paused => self.engine.resume(Duration::from_millis(350)),
                _ => self.start(ctx, Trigger::Hotkey),
            },
            HotkeyAction::Stop => {
                if phase.is_active() {
                    self.engine.stop();
                }
            }
            HotkeyAction::HideFromCapture => {
                self.settings.hide_from_capture = !self.settings.hide_from_capture;
                // Said only while screen sharing can't see AutoKey (see `logic`).
                if self.settings.hide_from_capture {
                    let key = self.settings.hide_hotkey.map(|key| key.label()).unwrap_or_default();
                    self.show_notice(format!("{HIDDEN_NOTICE} Press {key} again to turn this off."));
                }
            }
        }
    }

    /// If a default hotkey is already used by another app, switches to a free alternative.
    /// Hotkeys the user picked themselves are left alone.
    fn replace_taken_default_hotkey(&mut self, action: HotkeyAction) {
        let (start, stop, hide) = (self.settings.start_hotkey, self.settings.stop_hotkey, self.settings.hide_hotkey);
        let (current, other, default, what) = match action {
            HotkeyAction::StartPause => (start, stop, Shortcut::default_start(), "start / pause"),
            HotkeyAction::Stop => (stop, start, Shortcut::default_stop(), "stop"),
            HotkeyAction::HideFromCapture => return, // no default: the user picked it
        };
        if current != default {
            return;
        }
        let Some(free) = Shortcut::fallbacks(action)
            .into_iter()
            .find(|s| *s != other && Some(*s) != hide && self.hotkeys.is_free(*s))
        else {
            return;
        };
        if action == HotkeyAction::StartPause {
            self.settings.start_hotkey = free;
        } else {
            self.settings.stop_hotkey = free;
        }
        self.show_notice(format!(
            "{} is already used by another app, so AutoKey uses {} to {what}. You can change it in Settings.",
            current.label(),
            free.label()
        ));
    }

    fn paste_from_clipboard(&mut self) {
        match arboard::Clipboard::new().and_then(|mut clipboard| clipboard.get_text()) {
            Ok(text) if !text.is_empty() => {
                self.text = text;
                self.text_rev += 1;
            }
            _ => self.show_notice("The clipboard does not contain any text."),
        }
    }

    fn load_dropped_files(&mut self, ctx: &egui::Context) {
        let files = ctx.input(|i| i.raw.dropped_files.clone());
        let Some(file) = files.first() else { return };
        if self.engine.phase().is_active() {
            return;
        }
        let name = file.path().file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
        match file.bytes() {
            Ok(bytes) if bytes.len() > MAX_FILE_BYTES => self.show_notice(format!("{name} is too large to type.")),
            Ok(bytes) if bytes.contains(&0) => self.show_notice(format!("{name} does not look like a text file.")),
            Ok(bytes) => {
                self.text = String::from_utf8_lossy(&bytes).into_owned();
                self.text_rev += 1;
                self.engine.reset();
                self.show_notice(format!("Loaded {name}."));
            }
            Err(err) => self.show_notice(format!("Could not open {name}: {err}")),
        }
    }

    // -----------------------------------------------------------------------------------------
    // Background bookkeeping
    // -----------------------------------------------------------------------------------------

    fn apply_appearance(&mut self, ctx: &egui::Context) {
        let key = (self.settings.theme, self.settings.accent, self.settings.font_size.to_bits());
        if self.applied_style != Some(key) {
            theme::apply(ctx, &self.settings);
            self.applied_style = Some(key);
            self.title_bar = [None, None];
        }
        if self.window_level != Some(self.settings.always_on_top) {
            let level = if self.settings.always_on_top { WindowLevel::AlwaysOnTop } else { WindowLevel::Normal };
            ctx.send_viewport_cmd_to(ViewportId::ROOT, ViewportCommand::WindowLevel(level));
            self.window_level = Some(self.settings.always_on_top);
        }
    }

    /// Before a child window (settings, status panel, tray menu) is drawn: whether it opens in
    /// this frame, and its builder. With "Hide from screen sharing" on, a new window opens hidden
    /// on Windows, as it can only be hidden from screen capture once it exists; `protect_window`
    /// then shows it.
    fn capture_safe(&self, ctx: &egui::Context, id: ViewportId, builder: ViewportBuilder) -> (ViewportBuilder, bool) {
        let opens = !ctx.embed_viewports() && !ctx.input(|i| i.raw.viewports.contains_key(&id));
        let builder =
            if opens && opens_hidden(self.settings.hide_from_capture) { builder.with_visible(false) } else { builder };
        (builder, opens)
    }

    /// Hides the window titled `title` (`slot` in `capture_hidden`) from screen capture, or
    /// shows it again, as "Hide from screen sharing" says. Called in every frame of the window;
    /// `opens`: the window was created in this frame (see `capture_safe`).
    fn protect_window(&mut self, ctx: &egui::Context, slot: usize, title: &str, opens: bool) {
        let hide = self.settings.hide_from_capture;
        if opens {
            self.capture_hidden[slot] = false; // new windows start out visible to screen capture
        }
        if self.capture_hidden[slot] != hide && platform::hide_from_capture(title, hide) {
            self.capture_hidden[slot] = hide;
        }
        if opens && opens_hidden(hide) {
            ctx.send_viewport_cmd(ViewportCommand::Visible(true));
        }
    }

    /// The text that belongs in the settings file: none unless "Remember text" is on.
    fn remembered_text(&self) -> &str {
        if self.settings.remember_text { &self.text } else { "" }
    }

    /// The settings as they belong in the settings file.
    fn snapshot(&self) -> Settings {
        Settings { text: self.remembered_text().to_owned(), ..self.settings.clone() }
    }

    /// Whether the settings file is out of date. Runs every frame, so it compares in place
    /// instead of copying the (possibly long) text.
    fn unsaved(&self) -> bool {
        self.settings != self.saved || self.remembered_text() != self.saved_text
    }

    /// Saves settings shortly after they change.
    fn autosave(&mut self, ctx: &egui::Context) {
        if !self.unsaved() {
            self.save_due = None;
            return;
        }
        let now = Instant::now();
        let due = *self.save_due.get_or_insert(now + Duration::from_millis(700));
        if now >= due {
            let mut snapshot = self.snapshot();
            self.save_error = snapshot.save().err().map(|e| format!("Settings could not be saved: {e}"));
            self.saved_text = std::mem::take(&mut snapshot.text);
            self.saved = snapshot;
            self.save_due = None;
        } else {
            ctx.request_repaint_after(due - now);
        }
    }

    fn check_accessibility(&mut self, ctx: &egui::Context) {
        if self.accessibility_ok || !cfg!(target_os = "macos") {
            return;
        }
        if self.accessibility_checked.elapsed() >= Duration::from_secs(2) {
            self.accessibility_ok = platform::accessibility_trusted();
            self.accessibility_checked = Instant::now();
        }
        ctx.request_repaint_after(Duration::from_secs(2));
    }

    fn refresh_estimate(&mut self, ctx: &egui::Context) {
        let mut hasher = DefaultHasher::new();
        let p = &self.settings.profile;
        (self.text_rev, p.humanize, p.correct_typos, self.settings.code_editor).hash(&mut hasher);
        for v in [p.wpm, p.variation, p.typo_rate, p.pauses, p.rhythm] {
            v.to_bits().hash(&mut hasher);
        }
        let key = hasher.finish();
        if self.estimate.as_ref().is_some_and(|e| e.key == key) {
            return;
        }
        // Long texts take a moment to plan: wait until the text and the typing style stop
        // changing (typing in the editor, dragging a slider) before planning again.
        if self.text.len() > 50_000 {
            let settle = Duration::from_millis(350);
            let since = match self.estimate_pending {
                Some((pending, since)) if pending == key => since,
                _ => {
                    let now = Instant::now();
                    self.estimate_pending = Some((key, now));
                    now
                }
            };
            let left = settle.saturating_sub(since.elapsed());
            if !left.is_zero() {
                ctx.request_repaint_after(left);
                return;
            }
        }
        self.estimate_pending = None;
        let plan =
            typing::build_plan(&self.text, &self.settings.profile, self.plan_options(), &mut Rng::seeded(0xA170));
        self.estimate = Some(Estimate {
            key,
            chars: plan.chars,
            words: self.text.split_whitespace().count(),
            secs: plan.total_secs,
            wpm: plan.effective_wpm(),
            typos: plan.typos,
        });
    }

    // -----------------------------------------------------------------------------------------
    // Main window
    // -----------------------------------------------------------------------------------------

    fn header(&mut self, ui: &mut egui::Ui) {
        let c = theme::colors(ui);
        let frame = egui::Frame::new().fill(c.bg).inner_margin(Margin { left: 20, right: 20, top: 14, bottom: 8 });
        egui::Panel::top("header").frame(frame).show_separator_line(false).show(ui, |ui| {
            ui.horizontal(|ui| {
                let s = ui.style().text_styles[&TextStyle::Body].size / 14.0;
                if let Some(logo) = &self.logo {
                    widgets::logo(ui, logo, (38.0 * s).round());
                    ui.add_space(4.0);
                }
                ui.vertical(|ui| {
                    ui.spacing_mut().item_spacing.y = 0.0;
                    ui.label(RichText::new("AutoKey").text_style(TextStyle::Heading).color(c.text));
                    widgets::caption(ui, "Types your text like a real person");
                });
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if Button::new("Settings").icon(Icon::Settings).show(ui).clicked() {
                        self.open_settings(ui.ctx());
                    }
                });
            });
        });
    }

    fn control_bar(&mut self, ui: &mut egui::Ui, status: &Status) {
        let c = theme::colors(ui);
        let frame = egui::Frame::new().fill(c.bg).inner_margin(Margin { left: 20, right: 20, top: 8, bottom: 18 });
        egui::Panel::bottom("controls").frame(frame).show_separator_line(false).show(ui, |ui| {
            widgets::card(ui, |ui| {
                let ctx = ui.ctx().clone();
                let message = self.status_message(status);
                egui::Sides::new().shrink_left().wrap().show(
                    ui,
                    |ui| {
                        let (label, color) = phase_badge(status.phase, &c);
                        widgets::status_pill(ui, label, color);
                        let color = if status.phase == Phase::Failed { c.danger } else { c.text };
                        ui.add(egui::Label::new(RichText::new(message).color(color)).wrap());
                    },
                    |ui| self.control_buttons(ui, &ctx, status),
                );

                if status.phase != Phase::Idle {
                    ui.add_space(4.0);
                    ui.horizontal(|ui| {
                        let pct = format!("{:.0} %", status.fraction() * 100.0);
                        let pct_w = 52.0 * ui.style().text_styles[&TextStyle::Body].size / 14.0;
                        ui.allocate_ui_with_layout(
                            vec2(ui.available_width() - pct_w, ui.spacing().interact_size.y * 0.6),
                            Layout::left_to_right(Align::Center),
                            |ui| widgets::progress_bar(ui, status.fraction()),
                        );
                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            ui.label(RichText::new(pct).color(c.text_weak));
                        });
                    });
                }

                ui.add_space(2.0);
                self.hotkey_hint(ui, &c);
            });
        });
    }

    fn status_message(&self, status: &Status) -> String {
        match status.phase {
            Phase::Idle => match &self.estimate {
                Some(e) if e.chars > 0 => format!(
                    "Ready to type {} characters · takes about {} (≈ {:.0} WPM with pauses{})",
                    group_digits(e.chars),
                    format_duration(Duration::from_secs_f64(e.secs)),
                    e.wpm,
                    match e.typos {
                        0 => String::new(),
                        1 => " and 1 typo".to_owned(),
                        n => format!(" and {n} typos"),
                    }
                ),
                _ => "Add the text you want AutoKey to type.".to_owned(),
            },
            Phase::Countdown => {
                let secs = status.countdown.ceil().max(1.0);
                if self.settings.hide_while_typing {
                    format!("Starting in {secs:.0} s…")
                } else {
                    format!("Starting in {secs:.0} s – click into the window where the text should go.")
                }
            }
            Phase::Typing => {
                let into = status.target.as_ref().map(|t| format!(" into “{t}”")).unwrap_or_default();
                let mut msg = format!(
                    "Typing{into} · {} of {} characters · {} left",
                    group_digits(status.done),
                    group_digits(status.total),
                    format_duration(status.remaining)
                );
                match status.typos_fixed {
                    0 => {}
                    1 => msg.push_str(" · 1 typo fixed"),
                    n => msg.push_str(&format!(" · {n} typos fixed")),
                }
                msg
            }
            Phase::Paused | Phase::Finished | Phase::Stopped | Phase::Failed => status.message.clone(),
        }
    }

    fn control_buttons(&mut self, ui: &mut egui::Ui, ctx: &egui::Context, status: &Status) {
        let min_w = 132.0 * ui.style().text_styles[&TextStyle::Body].size / 14.0;
        match status.phase {
            Phase::Countdown => {
                if Button::new("Cancel").icon(Icon::Stop).large().min_width(min_w).show(ui).clicked() {
                    self.engine.stop();
                }
            }
            Phase::Typing => {
                if Button::new("Pause")
                    .icon(Icon::Pause)
                    .kind(ButtonKind::Primary)
                    .large()
                    .min_width(min_w)
                    .show(ui)
                    .clicked()
                {
                    self.engine.pause();
                }
                if Button::new("Stop").icon(Icon::Stop).kind(ButtonKind::Danger).large().show(ui).clicked() {
                    self.engine.stop();
                }
            }
            Phase::Paused => {
                if Button::new("Resume")
                    .icon(Icon::Play)
                    .kind(ButtonKind::Primary)
                    .large()
                    .min_width(min_w)
                    .show(ui)
                    .clicked()
                {
                    self.resume_from_button(ctx);
                }
                if Button::new("Stop").icon(Icon::Stop).kind(ButtonKind::Danger).large().show(ui).clicked() {
                    self.engine.stop();
                }
            }
            Phase::Idle | Phase::Finished | Phase::Stopped | Phase::Failed => {
                let ready = self.estimate.as_ref().is_some_and(|e| e.chars > 0);
                let start = Button::new("Start typing")
                    .icon(Icon::Play)
                    .kind(ButtonKind::Primary)
                    .large()
                    .min_width(min_w)
                    .enabled(ready)
                    .show(ui);
                let start = if self.hotkeys_active() {
                    start.on_hover_text(format!("Or press {} in any app", self.settings.start_hotkey.label()))
                } else {
                    start
                };
                if start.clicked() {
                    self.start(ctx, Trigger::Button);
                }
                let c = theme::colors(ui);
                ComboBox::from_id_salt("countdown")
                    .selected_text(format!("{:.0} s", self.settings.start_delay))
                    .width(64.0 * ui.style().text_styles[&TextStyle::Body].size / 14.0)
                    .show_ui(ui, |ui| {
                        for secs in [0.0, 1.0, 2.0, 3.0, 4.0, 5.0, 7.0, 10.0] {
                            ui.selectable_value(&mut self.settings.start_delay, secs, format!("{secs:.0} s"));
                        }
                    })
                    .response
                    .on_hover_text("Time to click into the target window before the first keystroke");
                ui.label(RichText::new("Countdown").color(c.text_weak));
            }
        }
    }

    fn hotkeys_active(&self) -> bool {
        self.settings.hotkeys_enabled && self.hotkeys.available()
    }

    fn hotkey_hint(&self, ui: &mut egui::Ui, c: &Colors) {
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing.x = 5.0;
            if !self.hotkeys_active() {
                widgets::caption(
                    ui,
                    "Global hotkeys are off. Turn them on in Settings to control typing from any app.",
                );
                return;
            }
            let weak = |text: &str| RichText::new(text).text_style(TextStyle::Small).color(c.text_weak);
            ui.label(weak("Hotkeys:"));
            widgets::keycap(ui, &self.settings.start_hotkey.label());
            ui.label(weak("start / pause"));
            ui.label(weak("·"));
            widgets::keycap(ui, &self.settings.stop_hotkey.label());
            if self.settings.escape_stops {
                ui.label(weak("or"));
                widgets::keycap(ui, "Esc");
            }
            ui.label(weak("stop"));
        });
    }

    fn side_panel(&mut self, ui: &mut egui::Ui, status: &Status) {
        let c = theme::colors(ui);
        let s = ui.style().text_styles[&TextStyle::Body].size / 14.0;
        let width = (318.0 * s).round().min(ui.available_width() * 0.5).max(250.0);
        let frame = egui::Frame::new().fill(c.bg).inner_margin(Margin { left: 0, right: 20, top: 4, bottom: 4 });
        egui::Panel::right("typing-style")
            .frame(frame)
            .resizable(false)
            .exact_size(width)
            .show_separator_line(false)
            .show(ui, |ui| {
                // The card fills the panel, so it is exactly as tall as the "Text to type" box
                // beside it; when the window is too short, the controls scroll inside the card.
                widgets::card(ui, |ui| {
                    ScrollArea::vertical().id_salt("side-scroll").auto_shrink(false).show(ui, |ui| {
                        ui.add_enabled_ui(!status.phase.is_active(), |ui| self.style_card(ui));
                    });
                });
            });
    }

    fn style_card(&mut self, ui: &mut egui::Ui) {
        widgets::card_title(ui, "Typing style");
        let current = matching_preset(&self.settings.profile);
        ComboBox::from_id_salt("preset")
            .selected_text(current.map_or("Custom", |i| PRESETS[i].name))
            .width(ui.available_width())
            .show_ui(ui, |ui| {
                for (i, preset) in PRESETS.iter().enumerate() {
                    let response =
                        ui.selectable_label(current == Some(i), preset.name).on_hover_text(preset.description);
                    if response.clicked() {
                        self.settings.profile = preset.profile();
                    }
                }
            });
        widgets::caption(ui, current.map_or("Your own mix of the settings below.", |i| PRESETS[i].description));
        ui.add_space(4.0);

        let p = &mut self.settings.profile;
        widgets::toggle_row(ui, "Human-like typing", Some("Varied speed, typos and pauses"), &mut p.humanize);
        ui.add_space(2.0);
        widgets::slider_row(
            ui,
            "Speed",
            &format!("{:.0} WPM", p.wpm),
            &mut p.wpm,
            MIN_WPM..=MAX_WPM,
            1.0,
            Some("Average typing speed in words per minute (a word is 5 keystrokes)."),
        );
        if !p.humanize {
            widgets::caption(ui, "Types at a constant speed without mistakes or pauses.");
            return;
        }
        let mut percent = p.typo_rate * 100.0;
        let typos = widgets::slider_row(
            ui,
            "Typos",
            &format!("{percent:.1} %"),
            &mut percent,
            0.0..=MAX_TYPO_RATE * 100.0,
            0.5,
            Some("Share of letters that get mistyped: neighbouring keys, swapped, doubled or missed letters."),
        );
        if typos.changed() {
            p.typo_rate = percent / 100.0;
        }
        widgets::toggle_row(ui, "Fix typos", Some("Correct mistakes with Backspace"), &mut p.correct_typos);
        ui.add_space(2.0);
        widgets::slider_row(
            ui,
            "Pauses",
            amount_label(p.pauses),
            &mut p.pauses,
            0.0..=1.0,
            0.05,
            Some("Thinking pauses between words, after sentences and at new paragraphs."),
        );
        widgets::slider_row(
            ui,
            "Rhythm",
            rhythm_label(p.rhythm),
            &mut p.rhythm,
            0.0..=1.0,
            0.05,
            Some("Bursts of fluent typing and gradual slow-downs, like a real typist."),
        );
        widgets::slider_row(
            ui,
            "Variation",
            amount_label(p.variation),
            &mut p.variation,
            0.0..=1.0,
            0.05,
            Some("How uneven the time between individual keystrokes is."),
        );
    }

    fn main_panel(&mut self, ui: &mut egui::Ui, status: &Status) {
        let c = theme::colors(ui);
        let frame = egui::Frame::new().fill(c.bg).inner_margin(Margin { left: 20, right: 10, top: 4, bottom: 4 });
        egui::CentralPanel::default().frame(frame).show(ui, |ui| {
            self.banners(ui);
            let editor_frame = egui::Frame::new()
                .fill(c.surface)
                .stroke(Stroke::new(1.0, c.border))
                .corner_radius(CornerRadius::same(12))
                .inner_margin(Margin::same(EDITOR_MARGIN));
            editor_frame.show(ui, |ui| {
                ui.set_min_size(ui.available_size());
                self.editor(ui, status, &c);
            });
        });
    }

    fn banners(&mut self, ui: &mut egui::Ui) {
        let mut shown = false;
        if !self.accessibility_ok {
            if widgets::banner(
                ui,
                Tone::Warning,
                "AutoKey needs the Accessibility permission to type into other apps.",
                Some("Grant access"),
            ) {
                platform::request_accessibility();
            }
            shown = true;
        }
        if let Some(err) = &self.save_error {
            widgets::banner(ui, Tone::Danger, err, None);
            shown = true;
        }
        if let Some((text, since)) = self.notice.clone() {
            let ttl = Duration::from_secs(6);
            if since.elapsed() < ttl {
                if widgets::banner(ui, Tone::Info, &text, Some("OK")) {
                    self.notice = None;
                }
                ui.ctx().request_repaint_after(ttl.saturating_sub(since.elapsed()));
                shown = true;
            } else {
                self.notice = None;
            }
        }
        if shown {
            ui.add_space(4.0);
        }
    }

    fn editor(&mut self, ui: &mut egui::Ui, status: &Status, c: &Colors) {
        let active = status.phase.is_active();
        ui.horizontal(|ui| {
            widgets::card_title(ui, "Text to type");
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                let can_edit = !active;
                if Button::new("Clear")
                    .icon(Icon::Clear)
                    .kind(ButtonKind::Ghost)
                    .enabled(can_edit && !self.text.is_empty())
                    .show(ui)
                    .clicked()
                {
                    self.text.clear();
                    self.text_rev += 1;
                    self.engine.reset();
                }
                if Button::new("Paste")
                    .icon(Icon::Paste)
                    .kind(ButtonKind::Ghost)
                    .enabled(can_edit)
                    .show(ui)
                    .on_hover_text("Replace the text with what is on the clipboard")
                    .clicked()
                {
                    self.paste_from_clipboard();
                    self.engine.reset();
                }
                if let Some(e) = &self.estimate {
                    let words =
                        if e.words == 1 { "1 word".to_owned() } else { format!("{} words", group_digits(e.words)) };
                    let chars = if e.chars == 1 {
                        "1 character".to_owned()
                    } else {
                        format!("{} characters", group_digits(e.chars))
                    };
                    widgets::caption(ui, &format!("{words} · {chars}"));
                }
            });
        });
        // A line across the whole card marks the top of the text field. It sits as far below
        // the header as the header sits below the top of the card.
        let margin = f32::from(EDITOR_MARGIN);
        ui.add_space((margin - ui.spacing().item_spacing.y).max(0.0));
        let (line, _) = ui.allocate_exact_size(vec2(ui.available_width(), 1.0), egui::Sense::hover());
        ui.painter().hline(line.x_range().expand(margin), line.center().y, Stroke::new(1.0, c.border_strong));
        ui.add_space(2.0);

        let typed_until = if active { source_offset(&self.text, status.done) } else { 0 };
        let font = TextStyle::Body.resolve(ui.style());
        let row_height = ui.fonts_mut(|f| f.row_height(&font));
        let available = ui.available_height();
        let rows = ((available - 8.0) / row_height).floor().max(3.0) as usize;
        let (typed_color, rest_color) = (c.accent_text, if active { c.text_weak } else { c.text });

        let mut layouter = |ui: &egui::Ui, buffer: &dyn egui::TextBuffer, wrap_width: f32| {
            let text = buffer.as_str();
            let split = typed_until.min(text.len());
            let mut job = LayoutJob::default();
            if split > 0 {
                job.append(
                    &text[..split],
                    0.0,
                    TextFormat { font_id: font.clone(), color: typed_color, ..Default::default() },
                );
            }
            job.append(
                &text[split..],
                0.0,
                TextFormat { font_id: font.clone(), color: rest_color, ..Default::default() },
            );
            job.wrap.max_width = wrap_width;
            ui.fonts_mut(|f| f.layout_job(job))
        };

        ScrollArea::vertical().id_salt("editor-scroll").auto_shrink(false).show(ui, |ui| {
            let mut edit = TextEdit::multiline(&mut self.text)
                .id_salt("editor")
                .frame(egui::Frame::NONE)
                .desired_width(f32::INFINITY)
                .desired_rows(rows)
                .lock_focus(true)
                .interactive(!active)
                .hint_text("Paste or type the text you want AutoKey to type for you…\n\nTip: you can also drop a text file here.");
            if active {
                edit = edit.layouter(&mut layouter);
            }
            let response = ui.add(edit);
            if response.changed() {
                self.text_rev += 1;
                self.engine.reset();
            }
        });
    }

    fn drop_overlay(&self, ui: &mut egui::Ui) {
        let hovering = ui.input(|i| !i.raw.hovered_files.is_empty());
        if !hovering {
            return;
        }
        let c = theme::colors(ui);
        let rect = ui.max_rect().shrink(12.0);
        let painter =
            ui.ctx().layer_painter(egui::LayerId::new(egui::Order::Foreground, egui::Id::unique("drop-overlay")));
        painter.rect(
            rect,
            CornerRadius::same(16),
            c.accent_soft.gamma_multiply(0.92),
            Stroke::new(2.0, c.accent),
            egui::StrokeKind::Inside,
        );
        painter.text(
            rect.center(),
            egui::Align2::CENTER_CENTER,
            "Drop a text file to load it",
            FontId::new(20.0, crate::fonts::bold()),
            c.accent_text,
        );
    }

    // -----------------------------------------------------------------------------------------
    // Settings window
    // -----------------------------------------------------------------------------------------

    fn panel_wanted(&self, phase: Phase) -> bool {
        self.settings.show_status_panel
            && !self.panel.dismissed
            && (phase.is_active() || self.panel.linger_until.is_some_and(|until| Instant::now() < until))
    }

    /// The floating status panel: a small always-on-top window with progress and controls.
    fn status_panel_window(&mut self, ctx: &egui::Context, frame: &eframe::Frame, status: &Status) {
        let (size, position) = match self.panel.geometry {
            Some(geometry) => geometry,
            None => {
                let size = PANEL_SIZE * self.settings.font_size / 14.0;
                let (monitor, monitors) = monitor_rects(frame);
                let saved =
                    self.settings.status_panel_pos.map(|[x, y]| egui::pos2(x, y)).filter(|pos| {
                        monitors.iter().any(|m| m.contains(egui::Rect::from_min_size(*pos, size).center()))
                    });
                let position = saved.or_else(|| monitor.map(|m| default_panel_position(m, size)));
                self.panel.geometry = Some((size, position));
                (size, position)
            }
        };
        let mut builder = ViewportBuilder::default()
            .with_title(PANEL_TITLE)
            .with_inner_size(size)
            .with_decorations(false)
            .with_resizable(false)
            .with_window_level(WindowLevel::AlwaysOnTop)
            .with_taskbar(false)
            .with_active(false);
        if let Some(position) = position {
            builder = builder.with_position(position);
        }
        if let Some(icon) = &self.icon {
            builder = builder.with_icon(Arc::clone(icon));
        }
        let (builder, opens) = self.capture_safe(ctx, panel_viewport(), builder);
        ctx.show_viewport_immediate(panel_viewport(), builder, |ui, _class| {
            self.protect_window(ui.ctx(), 2, PANEL_TITLE, opens);
            self.focus[2] = ui.input(|i| i.viewport().focused.unwrap_or(false));
            if self.panel.moved_by_user
                && let Some(rect) = ui.input(|i| i.viewport().outer_rect)
            {
                let pos = [rect.min.x.round(), rect.min.y.round()];
                if self.settings.status_panel_pos != Some(pos) {
                    self.settings.status_panel_pos = Some(pos);
                }
            }
            // The whole panel is a drag handle; the buttons drawn on top stay clickable.
            let drag = ui.interact(ui.max_rect(), egui::Id::unique("status-panel-drag"), egui::Sense::click_and_drag());
            if drag.drag_started_by(egui::PointerButton::Primary) {
                self.begin_panel_drag(drag.interact_pointer_pos());
            } else if drag.dragged_by(egui::PointerButton::Primary) {
                self.continue_panel_drag(ui.ctx(), drag.interact_pointer_pos());
            }
            if drag.drag_stopped() {
                self.panel.grab = None;
            }
            // The normal arrow over the panel, like over any window. On Windows the move cursor
            // shows while the panel is dragged; macOS keeps the arrow, as for any window dragged.
            if cfg!(windows) && self.panel.grab.is_some() {
                ui.ctx().set_cursor_icon(egui::CursorIcon::Move);
            }
            let c = theme::colors(ui);
            egui::CentralPanel::default()
                .frame(status_panel_frame(&c))
                .show(ui, |ui| self.status_panel_contents(ui, status));
        });
        // Make sure the panel never steals focus and stays visible while AutoKey hides itself.
        if self.panel.prepared_at.is_none_or(|at| at.elapsed() > Duration::from_secs(1))
            && platform::prepare_status_panel(PANEL_TITLE)
        {
            self.panel.prepared_at = Some(Instant::now());
        }
    }

    /// Starts dragging the status panel by the mouse. The panel never takes the focus, and the
    /// system's window dragging (through winit) only moves focused windows, so AutoKey moves
    /// the panel itself (see `continue_panel_drag`).
    fn begin_panel_drag(&mut self, pointer: Option<egui::Pos2>) {
        self.panel.moved_by_user = true;
        #[cfg(windows)]
        {
            self.panel.grab = pointer;
        }
        #[cfg(target_os = "macos")]
        {
            let _ = pointer;
            self.panel.grab = platform::grab_own_window(PANEL_TITLE);
        }
    }

    /// Keeps the grabbed point of the panel under the mouse.
    fn continue_panel_drag(&mut self, ctx: &egui::Context, pointer: Option<egui::Pos2>) {
        #[cfg(windows)]
        if let (Some(grab), Some(pointer)) = (self.panel.grab, pointer) {
            let delta = (pointer - grab) * ctx.pixels_per_point();
            let (dx, dy) = (delta.x.round() as i32, delta.y.round() as i32);
            if dx != 0 || dy != 0 {
                platform::move_own_window_by(PANEL_TITLE, dx, dy);
            }
        }
        #[cfg(target_os = "macos")]
        {
            let _ = (ctx, pointer);
            if let Some(grab) = self.panel.grab {
                platform::drag_own_window(PANEL_TITLE, grab);
            }
        }
    }

    fn close_status_panel(&mut self) {
        self.focus[2] = false;
        self.panel.geometry = None;
        self.panel.moved_by_user = false;
        self.panel.grab = None;
        self.panel.prepared_at = None;
    }

    /// Status dot and title, details, progress bar and hotkey hints.
    fn status_panel_contents(&mut self, ui: &mut egui::Ui, status: &Status) {
        let c = theme::colors(ui);
        let s = self.settings.font_size / 14.0;
        ui.spacing_mut().item_spacing.y = (5.0 * s).round();
        let (title, dot) = panel_title(status, &c);
        let title_font = FontId::new(ui.style().text_styles[&TextStyle::Body].size, crate::fonts::bold());

        ui.horizontal(|ui| {
            let size = (9.0 * s).round();
            let (rect, _) =
                ui.allocate_exact_size(egui::vec2(size, ui.spacing().interact_size.y), egui::Sense::hover());
            ui.painter().circle_filled(rect.center(), size / 2.0, dot);
            ui.add_space(2.0 * s);
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                self.status_panel_buttons(ui, status.phase);
                ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                    ui.add(egui::Label::new(RichText::new(title).font(title_font).color(c.text)).truncate());
                });
            });
        });

        let (text, tooltip) = panel_details(status);
        let color = if status.phase == Phase::Failed { c.danger } else { c.text_weak };
        let small = |text: String| RichText::new(text).text_style(TextStyle::Small).color(color);
        let details = |ui: &mut egui::Ui| ui.add(egui::Label::new(small(text)).truncate());
        let label = match panel_time_left(status) {
            // The time left goes at the end of the line; the details give way if space is short.
            Some(time_left) => {
                let height = ui.text_style_height(&TextStyle::Small);
                egui::Sides::new().height(height).shrink_left().show(ui, details, |ui| ui.label(small(time_left))).0
            }
            None => details(ui),
        };
        if let Some(tooltip) = tooltip {
            label.on_hover_text(tooltip);
        }
        widgets::progress_bar(ui, status.fraction());
        if let Some(hints) = self.panel_hints(status.phase) {
            ui.label(RichText::new(hints).text_style(TextStyle::Small).color(c.text_weak));
        }
    }

    fn status_panel_buttons(&mut self, ui: &mut egui::Ui, phase: Phase) {
        match phase {
            Phase::Typing => {
                if Button::icon_only(Icon::Stop, "Stop").show(ui).clicked() {
                    self.engine.stop();
                }
                if Button::icon_only(Icon::Pause, "Pause").show(ui).clicked() {
                    self.engine.pause();
                }
            }
            Phase::Paused => {
                if Button::icon_only(Icon::Stop, "Stop").show(ui).clicked() {
                    self.engine.stop();
                }
                if Button::icon_only(Icon::Play, "Resume").kind(ButtonKind::Primary).show(ui).clicked() {
                    self.resume_from_panel();
                }
            }
            Phase::Countdown => {
                if Button::icon_only(Icon::Stop, "Cancel").show(ui).clicked() {
                    self.engine.stop();
                }
            }
            Phase::Idle | Phase::Finished | Phase::Stopped | Phase::Failed => {
                if Button::icon_only(Icon::Clear, "Close").kind(ButtonKind::Ghost).show(ui).clicked() {
                    self.panel.dismissed = true;
                }
            }
        }
    }

    /// The hotkeys that work right now, e.g. "F7 pause · Esc stop".
    fn panel_hints(&self, phase: Phase) -> Option<String> {
        if matches!(phase, Phase::Finished | Phase::Failed) {
            return Some("Closes in a few seconds".to_owned());
        }
        if !self.hotkeys_active() {
            return None;
        }
        let (start, stop) = (self.settings.start_hotkey.label(), self.settings.stop_hotkey.label());
        let esc = self.settings.escape_stops;
        match phase {
            Phase::Countdown if esc => Some(format!("{start} or Esc cancel")),
            Phase::Countdown => Some(format!("{start} cancel")),
            Phase::Typing if esc => Some(format!("{start} pause · Esc stop")),
            Phase::Typing => Some(format!("{start} pause · {stop} stop")),
            Phase::Paused => Some(format!("{start} resume · {stop} stop")),
            _ => None,
        }
    }

    /// Resumes from the status panel. The panel never takes the focus, so the window being
    /// typed into is normally still active. If AutoKey is the active app all the same (macOS,
    /// when the panel could not be made non-activating), the user gets time to click back.
    fn resume_from_panel(&mut self) {
        let in_front = cfg!(target_os = "macos") && platform::foreground_is_own_window();
        let countdown = if in_front { self.settings.start_delay.max(2.0) } else { 0.3 };
        self.engine.resume(Duration::from_secs_f32(countdown));
    }

    /// Opens the settings window, or brings it to the front if it is already open.
    fn open_settings(&mut self, ctx: &egui::Context) {
        if self.settings_open {
            ctx.send_viewport_cmd_to(settings_viewport(), ViewportCommand::Minimized(false));
            ctx.send_viewport_cmd_to(settings_viewport(), ViewportCommand::Focus);
        } else {
            self.settings_open = true;
        }
    }

    fn settings_window(&mut self, ctx: &egui::Context) {
        // Chosen once per opening and then kept, so the window can be moved freely afterwards.
        let (size, position) = match self.settings_geometry {
            Some(geometry) => geometry,
            None => {
                let geometry = centered_on_main_window(ctx);
                if geometry.1.is_some() {
                    self.settings_geometry = Some(geometry);
                }
                geometry
            }
        };
        let mut builder = ViewportBuilder::default()
            .with_title(SETTINGS_TITLE)
            .with_inner_size(size)
            .with_min_inner_size(SETTINGS_MIN_SIZE);
        if let Some(position) = position {
            builder = builder.with_position(position);
        }
        if let Some(icon) = &self.icon {
            builder = builder.with_icon(Arc::clone(icon));
        }
        if self.settings.always_on_top {
            builder = builder.with_always_on_top();
        }
        let (builder, opens) = self.capture_safe(ctx, settings_viewport(), builder);
        let mut close = false;
        ctx.show_viewport_immediate(settings_viewport(), builder, |ui, class| {
            self.protect_window(ui.ctx(), 1, SETTINGS_TITLE, opens);
            if ui.input(|i| i.viewport().close_requested()) {
                close = true;
            }
            self.focus[1] = ui.input(|i| i.viewport().focused.unwrap_or(false));
            if self.title_bar[1] != Some(self.settings.theme) {
                theme::sync_title_bar(ui.ctx(), self.settings.theme);
                self.title_bar[1] = Some(self.settings.theme);
            }
            if class == ViewportClass::EmbeddedWindow {
                ScrollArea::vertical().show(ui, |ui| self.settings_contents(ui));
                return;
            }
            let c = theme::colors(ui);
            let frame = egui::Frame::new().fill(c.bg).inner_margin(Margin::same(18));
            egui::CentralPanel::default().frame(frame).show(ui, |ui| {
                ScrollArea::vertical().auto_shrink(false).show(ui, |ui| {
                    ui.set_width(ui.available_width() - 6.0);
                    self.settings_contents(ui);
                });
            });
        });
        if close {
            self.settings_open = false;
        }
    }

    fn settings_contents(&mut self, ui: &mut egui::Ui) {
        let gap = 12.0;

        widgets::card(ui, |ui| {
            widgets::card_title(ui, "Appearance");
            ui.label("Theme");
            widgets::segmented(
                ui,
                &mut self.settings.theme,
                &[
                    (ThemeMode::System, Some(Icon::Monitor), "System"),
                    (ThemeMode::Light, Some(Icon::Sun), "Light"),
                    (ThemeMode::Dark, Some(Icon::Moon), "Dark"),
                ],
            );
            ui.add_space(6.0);
            ui.label("Accent colour");
            widgets::accent_picker(ui, &mut self.settings.accent);
            ui.add_space(6.0);
            widgets::slider_row(
                ui,
                "Font size",
                &format!("{:.0} pt", self.settings.font_size),
                &mut self.settings.font_size,
                MIN_FONT_SIZE..=MAX_FONT_SIZE,
                1.0,
                None,
            );
            ui.horizontal(|ui| {
                widgets::caption(ui, "Preview:");
                ui.label("The quick brown fox jumps over the lazy dog.");
                if self.settings.font_size != DEFAULT_FONT_SIZE {
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        if Button::new("Reset").kind(ButtonKind::Ghost).show(ui).clicked() {
                            self.settings.font_size = DEFAULT_FONT_SIZE;
                        }
                    });
                }
            });
        });
        ui.add_space(gap);

        widgets::card(ui, |ui| {
            widgets::card_title(ui, "Typing");
            widgets::slider_row(
                ui,
                "Countdown before typing",
                &format!("{:.0} s", self.settings.start_delay),
                &mut self.settings.start_delay,
                0.0..=MAX_START_DELAY,
                1.0,
                Some("Time to switch to the target window after pressing Start."),
            );
            widgets::toggle_row(
                ui,
                "Hide AutoKey while typing",
                Some("Minimises AutoKey so focus returns to the window you used before"),
                &mut self.settings.hide_while_typing,
            );
            widgets::toggle_row(
                ui,
                "Show floating status panel",
                Some("A small always-on-top panel with progress, Pause and Stop while AutoKey types"),
                &mut self.settings.show_status_panel,
            );
            if cfg!(windows) {
                widgets::toggle_row(
                    ui,
                    "Pause when the active window changes",
                    Some("Prevents typing into the wrong window if you click elsewhere"),
                    &mut self.settings.pause_on_focus_change,
                );
            }
            ui.add_space(4.0);
            ui.label("Line breaks");
            line_break_editor(ui, &mut self.settings.line_break);
            widgets::caption(ui, LINE_BREAK_HINT);
            ui.add_space(4.0);
            ui.label("Code editors");
            widgets::segmented(
                ui,
                &mut self.settings.code_editor,
                &[
                    (CodeEditor::Off, None, "Off"),
                    (CodeEditor::Exact, None, "Exact"),
                    (CodeEditor::SkipIndentation, None, "Skip indent"),
                ],
            );
            widgets::caption(
                ui,
                match self.settings.code_editor {
                    CodeEditor::Off => {
                        "Types the text as it is. Code editors may add indentation and closing brackets of their own."
                    }
                    CodeEditor::Exact => {
                        "Code comes out exactly as written in editors such as VS Code and Sublime Text. Each new \
                         line starts right at its own indentation, like the editor's auto-indent, and brackets \
                         and tags the editor adds by itself are cleared in the same instant. Start at the \
                         beginning of an empty line."
                    }
                    CodeEditor::SkipIndentation => {
                        "Leaves out the indentation at the start of lines and lets the editor indent them, \
                         for editors such as Vim."
                    }
                },
            );
            if cfg!(windows) {
                ui.add_space(4.0);
                ui.label("Keystroke method");
                widgets::segmented(
                    ui,
                    &mut self.settings.key_mode,
                    &[(KeyMode::Unicode, None, "Unicode"), (KeyMode::KeyCodes, None, "Key codes")],
                );
                widgets::caption(
                    ui,
                    match self.settings.key_mode {
                        KeyMode::Unicode => "Works with every keyboard layout, language and input method.",
                        KeyMode::KeyCodes => {
                            "Sends real key presses with Shift/AltGr. Use this for remote desktops, virtual machines and games."
                        }
                    },
                );
            }
        });
        ui.add_space(gap);

        widgets::card(ui, |ui| {
            widgets::card_title(ui, "Hotkeys");
            if !self.hotkeys.available() {
                widgets::banner(ui, Tone::Warning, self.hotkeys.error.as_deref().unwrap_or_default(), None);
                return;
            }
            widgets::toggle_row(
                ui,
                "Global hotkeys",
                Some("Control AutoKey while another app is in front"),
                &mut self.settings.hotkeys_enabled,
            );
            ui.add_enabled_ui(self.settings.hotkeys_enabled, |ui| {
                shortcut_editor(ui, "Start / pause / resume", "start-hotkey", &mut self.settings.start_hotkey);
                shortcut_editor(ui, "Stop", "stop-hotkey", &mut self.settings.stop_hotkey);
                widgets::toggle_row(
                    ui,
                    "Esc stops typing",
                    Some("Esc is only captured while AutoKey is typing"),
                    &mut self.settings.escape_stops,
                );
                optional_shortcut_editor(
                    ui,
                    "Hide from screen sharing on / off",
                    "hide-hotkey",
                    &mut self.settings.hide_hotkey,
                );
            });
            if self.settings.hotkeys_enabled {
                if self.settings.start_hotkey == self.settings.stop_hotkey {
                    widgets::banner(ui, Tone::Warning, "Start and Stop need different hotkeys.", None);
                } else if self.settings.hide_hotkey_clashes() {
                    widgets::banner(ui, Tone::Warning, "Hiding from screen sharing needs a hotkey of its own.", None);
                } else if let Some(err) = &self.hotkeys.error {
                    widgets::banner(ui, Tone::Warning, err, None);
                }
            }
        });
        ui.add_space(gap);

        widgets::card(ui, |ui| {
            widgets::card_title(ui, "Window & privacy");
            widgets::toggle_row(ui, "Keep AutoKey on top", None, &mut self.settings.always_on_top);
            widgets::toggle_row(
                ui,
                "Hide from screen sharing",
                Some(HIDE_FROM_CAPTURE_HINT),
                &mut self.settings.hide_from_capture,
            );
            widgets::toggle_row(
                ui,
                "Remember text between sessions",
                Some("Stored only on this computer, in the settings file"),
                &mut self.settings.remember_text,
            );
        });
        ui.add_space(gap);

        widgets::card(ui, |ui| {
            widgets::card_title(ui, "About");
            ui.horizontal(|ui| {
                if let Some(logo) = &self.logo {
                    widgets::logo(ui, logo, 44.0);
                }
                ui.label(
                    RichText::new(format!("AutoKey {}", env!("CARGO_PKG_VERSION")))
                        .font(FontId::new(ui.style().text_styles[&TextStyle::Body].size, crate::fonts::bold())),
                );
            });
            ui.add_space(4.0);
            ui.horizontal_wrapped(|ui| {
                if Button::new("Open settings folder").show(ui).clicked()
                    && let Some(dir) = platform::config_dir()
                {
                    platform::open_folder(&dir);
                }
                if Button::new("Reset all settings").kind(ButtonKind::Danger).show(ui).clicked() {
                    self.settings = Settings::default();
                }
            });
        });
        ui.add_space(4.0);
    }
}

impl eframe::App for AutoKeyApp {
    fn logic(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        self.apply_appearance(ctx);
        self.handle_close_button(ctx);
        self.handle_tray(ctx);

        // Keep the engine informed whether AutoKey itself has keyboard focus.
        let root_focused = ctx.input(|i| {
            let vp = i.viewport();
            vp.focused.unwrap_or(false) && !vp.minimized.unwrap_or(false)
        });
        self.focus[0] = root_focused;
        if root_focused {
            self.in_tray = false; // a focused window is clearly on screen
        }
        self.engine.set_app_focused(self.focus.contains(&true));

        for action in self.hotkeys.configure(&wanted_hotkeys(&self.settings)) {
            self.replace_taken_default_hotkey(action);
        }
        let phase = self.engine.phase();
        self.hotkeys.set_escape_active(
            self.settings.hotkeys_enabled
                && self.settings.escape_stops
                && matches!(phase, Phase::Countdown | Phase::Typing),
        );
        for action in self.hotkeys.poll() {
            self.on_hotkey(ctx, action);
        }
        // After the hotkeys, which may have just turned it on, so this frame is hidden already.
        // eframe shows the main window after its first frame: it is hidden before it appears.
        // Once screen sharing can see AutoKey again, the message about hiding goes away.
        if !self.settings.hide_from_capture
            && self.notice.as_ref().is_some_and(|(text, _)| text.starts_with(HIDDEN_NOTICE))
        {
            self.notice = None;
        }
        self.protect_window(ctx, 0, crate::NAME_AND_VERSION, false);
        let phase = self.engine.phase();
        if phase != self.last_phase {
            self.on_phase_change(ctx, phase);
            self.last_phase = phase;
        }
        if phase.is_active() {
            ctx.request_repaint_after(Duration::from_millis(250));
        }
        // The status panel is drawn by the main window's UI pass, which eframe skips while
        // the main window is minimised or hidden – unless a visible child window (the panel)
        // already exists. Ask for one full pass so the panel can appear.
        if (self.panel_wanted(phase) && self.panel.geometry.is_none())
            || self.tray_menu.as_ref().is_some_and(|menu| menu.geometry.is_none())
        {
            ctx.send_viewport_cmd_to(ViewportId::ROOT, ViewportCommand::RequestPaintWhileHidden);
        }
        self.check_accessibility(ctx);
        self.autosave(ctx);
    }

    fn ui(&mut self, ui: &mut egui::Ui, frame: &mut eframe::Frame) {
        let ctx = ui.ctx().clone();
        if self.title_bar[0] != Some(self.settings.theme) {
            theme::sync_title_bar(&ctx, self.settings.theme);
            self.title_bar[0] = Some(self.settings.theme);
        }
        self.load_dropped_files(&ctx);
        self.refresh_estimate(&ctx);
        let status = self.engine.status();

        // While the main window is minimised or in the tray, this only runs to keep the
        // status panel updated.
        if !self.in_tray && ui.input(|i| i.viewport().minimized) != Some(true) {
            self.header(ui);
            self.control_bar(ui, &status);
            self.side_panel(ui, &status);
            self.main_panel(ui, &status);
            self.drop_overlay(ui);
        }

        if self.settings_open {
            self.settings_window(&ctx);
        }
        // Forget the settings window's state once it is closed (also when it closed just now).
        if !self.settings_open {
            self.focus[1] = false;
            self.title_bar[1] = None;
            self.settings_geometry = None;
        }
        // Re-read the status: a button in this frame may just have started typing, and the
        // panel must open now, before the main window hides itself.
        let panel_status = self.engine.status();
        if self.panel_wanted(panel_status.phase) {
            self.status_panel_window(&ctx, frame, &panel_status);
        } else {
            self.close_status_panel();
        }
        if self.tray_menu.is_some() {
            self.tray_menu_window(&ctx, frame, &panel_status);
        }
        self.engine.set_app_focused(self.focus.contains(&true));
    }

    fn on_exit(&mut self, _gl: Option<&eframe::glow::Context>) {
        self.engine.stop();
        if self.unsaved() {
            let _ = self.snapshot().save();
        }
    }
}

/// Padding inside the "Text to type" card.
const EDITOR_MARGIN: i8 = 14;

/// Window title of the floating status panel (also used to find its native window).
const PANEL_TITLE: &str = "AutoKey Status";
/// Size of the status panel at the default 14 pt font.
const PANEL_SIZE: egui::Vec2 = egui::vec2(400.0, 106.0);
/// How long the panel keeps showing the result after typing finishes or fails.
const PANEL_LINGER: Duration = Duration::from_secs(5);

fn panel_viewport() -> ViewportId {
    ViewportId::from_hash_of("autokey-status-panel")
}

fn status_panel_frame(c: &Colors) -> egui::Frame {
    egui::Frame::new().fill(c.surface).stroke(Stroke::new(1.0, c.border_strong)).inner_margin(Margin::symmetric(14, 10))
}

/// Panel title and status-dot colour, e.g. ("Typing into “Google Chrome”", accent).
fn panel_title(status: &Status, c: &Colors) -> (String, Color32) {
    match status.phase {
        Phase::Idle => (String::new(), c.text_weak),
        Phase::Countdown => (format!("Starting in {:.0} s…", status.countdown.ceil().max(1.0)), c.warning),
        Phase::Typing => {
            (status.target.as_ref().map_or_else(|| "Typing…".to_owned(), |t| format!("Typing into “{t}”")), c.accent)
        }
        Phase::Paused => {
            let title = match status.pause_reason {
                Some(PauseReason::WindowChanged) => "Paused – you switched windows",
                Some(PauseReason::AutoKeyFocused) => "Paused – AutoKey is in front",
                _ => "Paused",
            };
            (title.to_owned(), c.warning)
        }
        Phase::Finished => ("Done".to_owned(), c.success),
        Phase::Stopped => ("Stopped".to_owned(), c.text_weak),
        Phase::Failed => ("Couldn't type".to_owned(), c.danger),
    }
}

/// Second line of the panel, plus the full text for its tooltip when it may be cut off.
fn panel_details(status: &Status) -> (String, Option<String>) {
    let progress = format!(
        "{:.0}% · {} of {} characters",
        status.fraction() * 100.0,
        group_digits(status.done),
        group_digits(status.total)
    );
    match status.phase {
        Phase::Idle => (String::new(), None),
        Phase::Countdown => match &status.target {
            Some(target) => (format!("{} characters into “{target}”", group_digits(status.total)), None),
            None => (format!("{} characters", group_digits(status.total)), None),
        },
        Phase::Typing => (progress, None),
        Phase::Paused => match status.pause_reason {
            Some(PauseReason::WindowChanged | PauseReason::AutoKeyFocused) => {
                let text = match &status.target {
                    Some(target) => format!("Click back into “{target}”, then press Resume"),
                    None => "Click back into your text, then press Resume".to_owned(),
                };
                (text.clone(), Some(text))
            }
            _ => (progress, None),
        },
        Phase::Finished | Phase::Stopped | Phase::Failed => (status.message.clone(), Some(status.message.clone())),
    }
}

/// Time left, shown at the end of the panel's second line while typing, e.g. "1 min 27 s left".
fn panel_time_left(status: &Status) -> Option<String> {
    (status.phase == Phase::Typing).then(|| format!("{} left", format_duration(status.remaining)))
}

/// The monitor showing the main window and all monitors, in points.
fn monitor_rects(frame: &eframe::Frame) -> (Option<egui::Rect>, Vec<egui::Rect>) {
    let Some(window) = frame.winit_window() else { return (None, Vec::new()) };
    let rect = |scale: f64, x: i32, y: i32, width: u32, height: u32| {
        let scale = scale as f32;
        egui::Rect::from_min_size(
            egui::pos2(x as f32 / scale, y as f32 / scale),
            egui::vec2(width as f32 / scale, height as f32 / scale),
        )
    };
    let current = window.current_monitor().map(|m| {
        let (pos, size) = (m.position(), m.size());
        rect(m.scale_factor(), pos.x, pos.y, size.width, size.height)
    });
    let all = window
        .available_monitors()
        .map(|m| {
            let (pos, size) = (m.position(), m.size());
            rect(m.scale_factor(), pos.x, pos.y, size.width, size.height)
        })
        .collect();
    (current, all)
}

/// Window title of the tray menu (also used to find its native window).
const TRAY_MENU_TITLE: &str = "AutoKey Menu";
/// Size of the tray menu at the default 14 pt font.
const TRAY_MENU_SIZE: egui::Vec2 = egui::vec2(256.0, 132.0);
const TRAY_MENU_ITEMS: [(Icon, &str); 2] = [(Icon::Window, "Show"), (Icon::Power, "Exit")];

fn tray_menu_viewport() -> ViewportId {
    ViewportId::from_hash_of("autokey-tray-menu")
}

fn tray_menu_frame(c: &Colors) -> egui::Frame {
    egui::Frame::new().fill(c.surface).stroke(Stroke::new(1.0, c.border_strong)).inner_margin(Margin::same(6))
}

/// What AutoKey is doing, for the tray menu's header.
fn tray_status_line(status: &Status, c: &Colors) -> String {
    let (title, _) = panel_title(status, c);
    match status.phase {
        Phase::Idle => "Ready".to_owned(),
        // Percentage first, so a long app name is what gets shortened.
        Phase::Typing => format!("{:.0}% · {title}", status.fraction() * 100.0),
        _ => title,
    }
}

/// All monitors: rectangle in physical pixels and scale factor.
fn monitors_physical(frame: &eframe::Frame) -> Vec<(egui::Rect, f32)> {
    let Some(window) = frame.winit_window() else { return Vec::new() };
    window
        .available_monitors()
        .map(|m| {
            let (pos, size) = (m.position(), m.size());
            let rect = egui::Rect::from_min_size(
                egui::pos2(pos.x as f32, pos.y as f32),
                egui::vec2(size.width as f32, size.height as f32),
            );
            (rect, m.scale_factor() as f32)
        })
        .collect()
}

/// How the tray menu avoids the right edge of the screen, like the system's own menus:
/// Windows opens it to the left of the pointer, macOS slides it left under the menu bar icon.
const TRAY_MENU_SLIDES_LEFT: bool = cfg!(target_os = "macos");

/// Where the tray menu opens (outer top-left, in points) for a right click at `anchor`
/// (physical pixels): towards the middle of the screen – up from a taskbar at the bottom,
/// down from a menu bar at the top – and always fully on screen.
fn tray_menu_position(
    anchor: (f64, f64),
    size: egui::Vec2,
    monitors: &[(egui::Rect, f32)],
    slide_left: bool,
) -> egui::Pos2 {
    let point = egui::pos2(anchor.0 as f32, anchor.1 as f32);
    let Some(&(monitor, scale)) = monitors.iter().find(|(rect, _)| rect.contains(point)) else {
        return (point - size).round(); // unknown screen: assume a taskbar at the bottom right
    };
    let click = egui::pos2(point.x / scale, point.y / scale);
    let area = egui::Rect::from_min_max(
        egui::pos2(monitor.min.x / scale, monitor.min.y / scale),
        egui::pos2(monitor.max.x / scale, monitor.max.y / scale),
    );
    let x = if click.x + size.x <= area.right() || slide_left { click.x } else { click.x - size.x };
    let y = if click.y + size.y > area.bottom() { click.y - size.y } else { click.y };
    egui::pos2(
        x.clamp(area.left(), (area.right() - size.x).max(area.left())),
        y.clamp(area.top(), (area.bottom() - size.y).max(area.top())),
    )
    .round()
}

/// Bottom-right corner of the screen, clear of the taskbar / Dock.
fn default_panel_position(monitor: egui::Rect, size: egui::Vec2) -> egui::Pos2 {
    let bottom = if cfg!(target_os = "macos") { 96.0 } else { 72.0 };
    egui::pos2(monitor.right() - size.x - 24.0, monitor.bottom() - size.y - bottom).round()
}

/// Preferred and smallest size of the settings window.
const SETTINGS_SIZE: egui::Vec2 = egui::vec2(520.0, 680.0);
const SETTINGS_MIN_SIZE: egui::Vec2 = egui::vec2(420.0, 380.0);

/// Window title of the settings window (also used to find its native window).
const SETTINGS_TITLE: &str = "AutoKey Settings";

fn settings_viewport() -> ViewportId {
    ViewportId::from_hash_of("autokey-settings")
}

/// Start of the message shown when the hotkey turns "Hide from screen sharing" on.
const HIDDEN_NOTICE: &str = "AutoKey is hidden from screen sharing now.";

/// What "Hide from screen sharing" does (see `platform::hide_from_capture`).
#[cfg(windows)]
const HIDE_FROM_CAPTURE_HINT: &str =
    "Keeps AutoKey out of screenshots, recordings and remote access apps, except Remote Desktop";
#[cfg(target_os = "macos")]
const HIDE_FROM_CAPTURE_HINT: &str =
    "Keeps AutoKey out of screenshots and recordings, but many apps ignore this since macOS 15.4";

/// Which keys apps want for a line break (see `line_break_editor`).
#[cfg(windows)]
const LINE_BREAK_HINT: &str = "Enter alone suits most apps. Chat apps like Slack, Teams or Discord send the message \
     on Enter and need Shift+Enter. In spreadsheet cells, Excel needs Alt+Enter, and Google Sheets and LibreOffice \
     Calc need Ctrl+Enter.";
#[cfg(target_os = "macos")]
const LINE_BREAK_HINT: &str = "Return alone suits most apps. Chat apps like Slack, Teams or Discord send the message \
     on Return and need Shift+Return. In spreadsheet cells, Excel needs Control+Option+Return, and Google Sheets and \
     LibreOffice Calc need Command+Return.";

/// Whether child windows open hidden until they are hidden from screen capture (see
/// `AutoKeyApp::capture_safe`). Only on Windows: on macOS, showing a window later would make
/// it the key window, which the status panel must never be.
fn opens_hidden(hide_from_capture: bool) -> bool {
    cfg!(windows) && hide_from_capture
}

/// Size and position that centre the settings window on the main window.
///
/// Must be called while the main window is being drawn. The settings window is never
/// made taller than the main window, so its title bar always stays on screen. Without
/// a known main-window position, the system places it.
fn centered_on_main_window(ctx: &egui::Context) -> (egui::Vec2, Option<egui::Pos2>) {
    match ctx.input(|i| (i.viewport().outer_rect, i.viewport().inner_rect)) {
        (Some(outer), Some(inner)) => {
            let (size, top_left) = centered_geometry(outer, inner);
            (size, Some(top_left))
        }
        _ => (SETTINGS_SIZE, None),
    }
}

/// Inner size and outer top-left corner of a settings window centred on a main window
/// with the given outer (frame included) and inner (content) rectangles.
fn centered_geometry(outer: egui::Rect, inner: egui::Rect) -> (egui::Vec2, egui::Pos2) {
    // The settings window gets the same frame (title bar, borders) as the main window.
    let chrome = outer.size() - inner.size();
    let height = SETTINGS_SIZE.y.min(outer.height() - chrome.y).max(SETTINGS_MIN_SIZE.y);
    let size = egui::vec2(SETTINGS_SIZE.x, height);
    let top_left = outer.center() - (size + chrome) / 2.0;
    (size, top_left.round())
}

/// Editor for one global hotkey: modifier toggles and a key.
fn shortcut_editor(ui: &mut egui::Ui, label: &str, id: &str, shortcut: &mut Shortcut) {
    ui.add_space(2.0);
    ui.label(label);
    ui.horizontal_wrapped(|ui| {
        modifier_chips(ui, shortcut);
        ComboBox::from_id_salt(id).selected_text(shortcut.key.label()).width(110.0).show_ui(ui, |ui| {
            for key in HotkeyKey::ALL {
                ui.selectable_value(&mut shortcut.key, key, key.label());
            }
        });
    });
}

/// Editor for a global hotkey that may be left unset: its key can be "None".
fn optional_shortcut_editor(ui: &mut egui::Ui, label: &str, id: &str, shortcut: &mut Option<Shortcut>) {
    ui.add_space(2.0);
    ui.label(label);
    ui.horizontal_wrapped(|ui| {
        // Without a key, the modifiers are off and wait for one.
        let none = Shortcut { ctrl: false, alt: false, shift: false, meta: false, ..Shortcut::default() };
        let mut edited = shortcut.unwrap_or(none);
        ui.add_enabled_ui(shortcut.is_some(), |ui| modifier_chips(ui, &mut edited));
        let mut key = shortcut.map(|shortcut| shortcut.key);
        ComboBox::from_id_salt(id).selected_text(key.map_or("None", HotkeyKey::label)).width(110.0).show_ui(ui, |ui| {
            ui.selectable_value(&mut key, None, "None");
            for choice in HotkeyKey::ALL {
                ui.selectable_value(&mut key, Some(choice), choice.label());
            }
        });
        *shortcut = key.map(|key| Shortcut { key, ..edited });
    });
}

/// The modifier toggles of a hotkey editor, and the "+" before its key.
fn modifier_chips(ui: &mut egui::Ui, shortcut: &mut Shortcut) {
    widgets::chip(ui, &mut shortcut.ctrl, CTRL_LABEL);
    widgets::chip(ui, &mut shortcut.alt, ALT_LABEL);
    widgets::chip(ui, &mut shortcut.shift, "Shift");
    widgets::chip(ui, &mut shortcut.meta, META_LABEL);
    ui.label("+");
}

/// Editor for the keys of a line break: toggles for the modifiers held down with Enter.
fn line_break_editor(ui: &mut egui::Ui, line_break: &mut LineBreak) {
    ui.horizontal_wrapped(|ui| {
        widgets::chip(ui, &mut line_break.ctrl, CTRL_LABEL);
        widgets::chip(ui, &mut line_break.alt, ALT_LABEL);
        widgets::chip(ui, &mut line_break.shift, "Shift");
        if cfg!(target_os = "macos") {
            widgets::chip(ui, &mut line_break.meta, META_LABEL);
        }
        ui.label("+");
        ui.label(if cfg!(target_os = "macos") { "Return" } else { "Enter" });
    });
}

/// The global hotkeys to register: none while they are off, and none that clash.
fn wanted_hotkeys(settings: &Settings) -> Vec<(Shortcut, HotkeyAction)> {
    let (start, stop) = (settings.start_hotkey, settings.stop_hotkey);
    let mut hotkeys = Vec::new();
    if !settings.hotkeys_enabled {
        return hotkeys;
    }
    if start != stop {
        hotkeys.extend([(start, HotkeyAction::StartPause), (stop, HotkeyAction::Stop)]);
    }
    if let Some(hide) = settings.hide_hotkey.filter(|_| !settings.hide_hotkey_clashes()) {
        hotkeys.push((hide, HotkeyAction::HideFromCapture));
    }
    hotkeys
}

fn phase_badge(phase: Phase, c: &Colors) -> (&'static str, Color32) {
    match phase {
        Phase::Idle => ("Ready", c.accent),
        Phase::Countdown => ("Starting", c.warning),
        Phase::Typing => ("Typing", c.success),
        Phase::Paused => ("Paused", c.warning),
        Phase::Finished => ("Done", c.success),
        Phase::Stopped => ("Stopped", c.text_weak),
        Phase::Failed => ("Error", c.danger),
    }
}

fn amount_label(v: f32) -> &'static str {
    match v {
        v if v < 0.05 => "None",
        v if v < 0.3 => "Low",
        v if v < 0.6 => "Medium",
        v if v < 0.85 => "High",
        _ => "Very high",
    }
}

fn rhythm_label(v: f32) -> &'static str {
    match v {
        v if v < 0.05 => "Steady",
        v if v < 0.35 => "Calm",
        v if v < 0.7 => "Natural",
        _ => "Lively",
    }
}

/// `12345` → `12,345`.
fn group_digits(n: usize) -> String {
    let digits = n.to_string();
    let mut out = String::with_capacity(digits.len() + digits.len() / 3);
    for (i, ch) in digits.chars().enumerate() {
        if i > 0 && (digits.len() - i).is_multiple_of(3) {
            out.push(',');
        }
        out.push(ch);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::{SETTINGS_SIZE, centered_geometry, group_digits, wanted_hotkeys};
    use crate::hotkeys::{HotkeyAction, HotkeyKey, Shortcut};
    use crate::settings::Settings;
    use eframe::egui::{Rect, pos2, vec2};

    #[test]
    fn only_hotkeys_that_are_on_and_distinct_are_registered() {
        use HotkeyAction::{HideFromCapture, StartPause, Stop};
        let actions = |settings: &Settings| wanted_hotkeys(settings).into_iter().map(|(_, a)| a).collect::<Vec<_>>();
        let own_key = Shortcut { key: HotkeyKey::F12, ..Shortcut::default_start() };

        let mut settings = Settings::default();
        assert_eq!(actions(&settings), [StartPause, Stop]);
        settings.hide_hotkey = Some(own_key);
        assert_eq!(actions(&settings), [StartPause, Stop, HideFromCapture]);
        // A hide hotkey that is also Stop is left out; Start and Stop still work.
        settings.hide_hotkey = Some(settings.stop_hotkey);
        assert_eq!(actions(&settings), [StartPause, Stop]);
        // Start and Stop on one key turn both off; the hide hotkey still works.
        settings.hide_hotkey = Some(own_key);
        settings.stop_hotkey = settings.start_hotkey;
        assert_eq!(actions(&settings), [HideFromCapture]);
        settings.hotkeys_enabled = false;
        assert!(actions(&settings).is_empty());
    }

    #[test]
    fn digits_are_grouped() {
        assert_eq!(group_digits(7), "7");
        assert_eq!(group_digits(1234), "1,234");
        assert_eq!(group_digits(1234567), "1,234,567");
    }

    /// A main window with a Windows-style frame: 8 px borders and a 31 px title bar.
    fn main_window(x: f32, y: f32, w: f32, h: f32) -> (Rect, Rect) {
        let outer = Rect::from_min_size(pos2(x, y), vec2(w + 16.0, h + 39.0));
        let inner = Rect::from_min_size(pos2(x + 8.0, y + 31.0), vec2(w, h));
        (outer, inner)
    }

    #[test]
    fn settings_window_is_centred_on_the_main_window() {
        for (x, y) in [(0.0, 0.0), (300.0, 120.0), (-1500.0, 40.0)] {
            let (outer, inner) = main_window(x, y, 1000.0, 740.0);
            let (size, top_left) = centered_geometry(outer, inner);
            assert_eq!(size, SETTINGS_SIZE);
            let settings_outer = Rect::from_min_size(top_left, size + (outer.size() - inner.size()));
            assert!((settings_outer.center() - outer.center()).length() <= 1.0, "{settings_outer:?} vs {outer:?}");
        }
    }

    #[test]
    fn tray_menu_opens_towards_the_middle_of_the_screen() {
        use super::tray_menu_position;
        let size = vec2(232.0, 132.0);
        let full_hd = (Rect::from_min_size(pos2(0.0, 0.0), vec2(1920.0, 1080.0)), 1.0);
        // Windows taskbar at the bottom right: the menu opens up and to the left of the pointer.
        assert_eq!(tray_menu_position((1880.0, 1060.0), size, &[full_hd], false), pos2(1648.0, 928.0));
        // ... and to the right of it where there is room (taskbar on the left).
        assert_eq!(tray_menu_position((30.0, 1000.0), size, &[full_hd], false), pos2(30.0, 868.0));
        // macOS menu bar on a Retina screen (scale 2): the menu opens under the icon, slid left
        // just enough to stay on screen.
        let retina = (Rect::from_min_size(pos2(0.0, 0.0), vec2(3024.0, 1964.0)), 2.0);
        assert_eq!(tray_menu_position((2600.0, 48.0), size, &[retina], true), pos2(1280.0, 24.0));
        assert_eq!(tray_menu_position((2000.0, 48.0), size, &[retina], true), pos2(1000.0, 24.0));
        // A second screen to the left of the main one.
        let left = (Rect::from_min_size(pos2(-1920.0, 0.0), vec2(1920.0, 1080.0)), 1.0);
        assert_eq!(tray_menu_position((-100.0, 1060.0), size, &[full_hd, left], false), pos2(-332.0, 928.0));
    }

    #[test]
    fn settings_window_never_rises_above_a_short_main_window() {
        let (outer, inner) = main_window(200.0, 50.0, 760.0, 540.0);
        let (size, top_left) = centered_geometry(outer, inner);
        assert_eq!(size.y, 540.0, "the window shrinks to the main window's height");
        assert!(top_left.y >= outer.top(), "title bar above the main window: {top_left:?}");
        assert!((top_left.x + (size.x + 16.0) / 2.0 - outer.center().x).abs() <= 1.0);
    }
}
