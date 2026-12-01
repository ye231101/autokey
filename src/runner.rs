//! Runs eframe on AutoKey's own event loop, to work around a bug in eframe 0.37.
//!
//! When the event loop wakes up (`new_events`), eframe looks for windows that are due a
//! repaint, and paints hidden ones right there – without making the event loop available,
//! which egui needs to open a new window. So when AutoKey is hidden in the tray and the status
//! panel or the tray menu has to open, its window cannot be created and egui panics ("the user
//! callback was never called"). Every other event loop callback makes the event loop
//! available, and eframe answers an outdated repaint request with nothing but that same check
//! for due repaints – so [`EventLoopFix`] hands `new_events` to eframe as one of those.

use std::cell::Cell;
use std::sync::Mutex;
use std::time::Instant;

use eframe::UserEvent;
use eframe::egui::ViewportId;
use winit::application::ApplicationHandler;
use winit::event::{DeviceEvent, DeviceId, StartCause, WindowEvent};
use winit::event_loop::{ActiveEventLoop, EventLoop};
use winit::platform::run_on_demand::EventLoopExtRunOnDemand as _;
use winit::window::WindowId;

/// Runs the app until its main window closes. Fails if the window could not be opened.
pub fn run(app_name: &str, options: eframe::NativeOptions, app_creator: eframe::AppCreator<'_>) -> Result<(), String> {
    // eframe tells why it could not open the window only in its log.
    if log::set_logger(&LAST_ERROR).is_ok() {
        log::set_max_level(log::LevelFilter::Error);
    }
    // eframe creates the app once its window and OpenGL are ready.
    let opened = Cell::new(false);
    let opened_ref = &opened;
    let app_creator: eframe::AppCreator<'_> = Box::new(move |cc: &eframe::CreationContext<'_>| {
        opened_ref.set(true);
        app_creator(cc)
    });

    let mut event_loop = EventLoop::<UserEvent>::with_user_event().build().map_err(|err| err.to_string())?;
    let mut app = EventLoopFix(eframe::create_native(app_name, options, app_creator, &event_loop));
    event_loop.run_app_on_demand(&mut app).map_err(|err| err.to_string())?;
    drop(app);

    if opened.get() {
        Ok(())
    } else {
        Err(LAST_ERROR.take().unwrap_or_else(|| "The window could not be created.".to_owned()))
    }
}

/// eframe's event loop handler, except that `new_events` runs with the event loop available.
struct EventLoopFix<A>(A);

impl<A: ApplicationHandler<UserEvent>> ApplicationHandler<UserEvent> for EventLoopFix<A> {
    fn new_events(&mut self, event_loop: &ActiveEventLoop, _cause: StartCause) {
        // A repaint request from a pass that never happens (eframe counts passes up from 0):
        // eframe drops the request, then checks for due repaints, as `new_events` would.
        let outdated = UserEvent::RequestRepaint {
            viewport_id: ViewportId::ROOT,
            when: Instant::now(),
            cumulative_pass_nr: u64::MAX - 1,
        };
        self.0.user_event(event_loop, outdated);
    }

    fn resumed(&mut self, event_loop: &ActiveEventLoop) {
        self.0.resumed(event_loop);
    }

    fn user_event(&mut self, event_loop: &ActiveEventLoop, event: UserEvent) {
        self.0.user_event(event_loop, event);
    }

    fn window_event(&mut self, event_loop: &ActiveEventLoop, window_id: WindowId, event: WindowEvent) {
        self.0.window_event(event_loop, window_id, event);
    }

    fn device_event(&mut self, event_loop: &ActiveEventLoop, device_id: DeviceId, event: DeviceEvent) {
        self.0.device_event(event_loop, device_id, event);
    }

    fn about_to_wait(&mut self, event_loop: &ActiveEventLoop) {
        self.0.about_to_wait(event_loop);
    }

    fn suspended(&mut self, event_loop: &ActiveEventLoop) {
        self.0.suspended(event_loop);
    }

    fn exiting(&mut self, event_loop: &ActiveEventLoop) {
        self.0.exiting(event_loop);
    }

    fn memory_warning(&mut self, event_loop: &ActiveEventLoop) {
        self.0.memory_warning(event_loop);
    }
}

/// Keeps the last error that was logged.
struct LastError(Mutex<Option<String>>);

static LAST_ERROR: LastError = LastError(Mutex::new(None));

impl LastError {
    fn take(&self) -> Option<String> {
        let message = self.0.lock().ok()?.take()?;
        Some(message.trim_start_matches("Exiting because of error: ").to_owned())
    }
}

impl log::Log for LastError {
    fn enabled(&self, metadata: &log::Metadata<'_>) -> bool {
        metadata.level() <= log::Level::Error
    }

    fn log(&self, record: &log::Record<'_>) {
        if self.enabled(record.metadata())
            && let Ok(mut last) = self.0.lock()
        {
            *last = Some(record.args().to_string());
        }
    }

    fn flush(&self) {}
}
