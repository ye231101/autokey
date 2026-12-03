//! AutoKey – a lightweight desktop auto typer that types like a real person.
//!
//! Runs on Windows and macOS (Apple Silicon and Intel) as a single,
//! self-contained executable.

// Release builds on Windows are GUI apps: no console window.
#![cfg_attr(all(windows, not(debug_assertions)), windows_subsystem = "windows")]

mod app;
mod fonts;
mod hotkeys;
mod instance;
mod platform;
mod runner;
mod settings;
mod theme;
mod tray;
mod typing;
mod widgets;

use std::sync::Arc;

use eframe::egui;

pub const APP_NAME: &str = "AutoKey";
/// The name with the version, e.g. "AutoKey v1.0.0": the main window's title and the tray
/// menu's header.
pub const NAME_AND_VERSION: &str = concat!("AutoKey v", env!("CARGO_PKG_VERSION"));

fn main() {
    // One AutoKey at a time: if it is already running (perhaps in the tray), show it instead.
    let listener = match instance::acquire() {
        instance::Instance::First(listener) => listener,
        instance::Instance::AlreadyRunning => return,
    };
    let settings = settings::Settings::load();
    let icon = eframe::icon_data::from_png_bytes(include_bytes!("../assets/icon.png")).ok().map(Arc::new);

    let mut viewport = egui::ViewportBuilder::default()
        .with_title(NAME_AND_VERSION)
        .with_inner_size([1000.0, 740.0])
        .with_min_inner_size([760.0, 540.0])
        .with_drag_and_drop(true);
    // macOS takes the Dock icon from the app bundle: assets/AutoKey.icns, drawn on Apple's icon
    // grid so it is as big as the system apps' icons. Given an icon here, eframe would swap it at
    // startup for icon.png, which fills its whole square and looks too big in the Dock; an empty
    // icon keeps the bundle's.
    #[cfg(target_os = "macos")]
    {
        viewport = viewport.with_icon(egui::IconData::default());
    }
    #[cfg(not(target_os = "macos"))]
    if let Some(icon) = &icon {
        viewport = viewport.with_icon(Arc::clone(icon));
    }
    if settings.always_on_top {
        viewport = viewport.with_always_on_top();
    }

    let options = eframe::NativeOptions { viewport, centered: true, ..Default::default() };
    let result = runner::run(
        APP_NAME,
        options,
        Box::new(move |cc| Ok(Box::new(app::AutoKeyApp::new(cc, settings, icon, listener)))),
    );
    if let Err(err) = result {
        platform::show_fatal_error(&format!(
            "AutoKey could not open its window.\n\n{err}\n\n\
             AutoKey needs a graphics driver with OpenGL 2.0 or newer."
        ));
        std::process::exit(1);
    }
}
