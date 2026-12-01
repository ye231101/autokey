//! System tray icon with a small menu – **Show** and **Exit**. Clicking the icon shows
//! AutoKey; closing the main window hides AutoKey here instead of quitting.
//!
//! The icon comes from the `tray-icon` crate (notification area on Windows, menu bar on
//! macOS). A right click asks the app to open its own menu, drawn in AutoKey's theme
//! (see `app.rs`).

use std::sync::{Arc, Mutex};

use eframe::egui;

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum TrayAction {
    Show,
    /// Open the tray menu here: the pointer on Windows, the bottom-left corner of the menu bar
    /// icon on macOS (physical screen pixels, from the top-left).
    Menu {
        x: f64,
        y: f64,
    },
}

/// Delivers actions to the UI thread and wakes it up. Also used by [`crate::instance`].
#[derive(Clone)]
pub struct ActionSender {
    queue: Arc<Mutex<Vec<TrayAction>>>,
    ctx: egui::Context,
}

impl ActionSender {
    pub fn send(&self, action: TrayAction) {
        if let Ok(mut queue) = self.queue.lock() {
            queue.push(action);
        }
        self.ctx.request_repaint();
    }
}

pub struct Tray {
    sender: ActionSender,
    native: Option<native::Native>,
}

impl Tray {
    pub fn new(ctx: &egui::Context, icon: Option<&egui::IconData>) -> Self {
        let sender = ActionSender { queue: Arc::default(), ctx: ctx.clone() };
        let native = native::Native::create(sender.clone(), icon);
        Self { sender, native }
    }

    /// Whether the tray icon exists (creating it can fail).
    pub fn is_available(&self) -> bool {
        self.native.is_some()
    }

    pub fn sender(&self) -> ActionSender {
        self.sender.clone()
    }

    /// Actions requested since the last call.
    pub fn poll(&self) -> Vec<TrayAction> {
        self.sender.queue.lock().map(|mut queue| queue.drain(..).collect()).unwrap_or_default()
    }
}

/// Downscales a square RGBA icon by an integer factor, weighting colours by alpha so the
/// transparent corners do not darken the edges.
fn downscale(icon: &egui::IconData, size: u32) -> egui::IconData {
    let factor = (icon.width / size.max(1)).max(1) as usize;
    let (src_w, out_w, out_h) = (icon.width as usize, icon.width as usize / factor, icon.height as usize / factor);
    let mut rgba = Vec::with_capacity(out_w * out_h * 4);
    for oy in 0..out_h {
        for ox in 0..out_w {
            let (mut sum, mut alpha) = ([0u64; 3], 0u64);
            for y in oy * factor..(oy + 1) * factor {
                for x in ox * factor..(ox + 1) * factor {
                    let p = &icon.rgba[(y * src_w + x) * 4..][..4];
                    let a = u64::from(p[3]);
                    for (s, &c) in sum.iter_mut().zip(&p[..3]) {
                        *s += u64::from(c) * a;
                    }
                    alpha += a;
                }
            }
            let n = (factor * factor) as u64;
            for s in sum {
                rgba.push(s.checked_div(alpha).unwrap_or(0) as u8);
            }
            rgba.push((alpha / n) as u8);
        }
    }
    egui::IconData { rgba, width: out_w as u32, height: out_h as u32 }
}

// ---------------------------------------------------------------------------------------------
// Windows and macOS
// ---------------------------------------------------------------------------------------------

mod native {
    use eframe::egui::IconData;
    use tray_icon::{MouseButton, MouseButtonState, TrayIcon, TrayIconBuilder, TrayIconEvent};

    use super::{ActionSender, TrayAction};

    pub struct Native {
        _icon: TrayIcon,
    }

    impl Native {
        pub fn create(sender: ActionSender, icon: Option<&IconData>) -> Option<Self> {
            // No native menu: a left click shows AutoKey, a right click opens AutoKey's own
            // menu, drawn in the app's theme.
            TrayIconEvent::set_event_handler(Some(move |event: TrayIconEvent| {
                if let TrayIconEvent::Click { button, button_state: MouseButtonState::Up, position, rect, .. } = event {
                    match button {
                        MouseButton::Left => sender.send(TrayAction::Show),
                        // Where the system would open the icon's menu: at the pointer on
                        // Windows, under the menu bar icon on macOS.
                        MouseButton::Right if cfg!(target_os = "macos") => sender.send(TrayAction::Menu {
                            x: rect.position.x,
                            y: rect.position.y + f64::from(rect.size.height),
                        }),
                        MouseButton::Right => sender.send(TrayAction::Menu { x: position.x, y: position.y }),
                        MouseButton::Middle => {}
                    }
                }
            }));

            let tray = TrayIconBuilder::new().with_tooltip("AutoKey").with_icon(tray_image(icon)?).build().ok()?;
            Some(Self { _icon: tray })
        }
    }

    /// The multi-size icon embedded in AutoKey.exe (resource 1) at the system's small-icon
    /// size gives the sharpest result in the notification area.
    #[cfg(windows)]
    fn tray_image(icon: Option<&IconData>) -> Option<tray_icon::Icon> {
        use windows_sys::Win32::UI::WindowsAndMessaging::{GetSystemMetrics, SM_CXSMICON};
        // SAFETY: GetSystemMetrics has no preconditions.
        let size = unsafe { GetSystemMetrics(SM_CXSMICON) }.max(16) as u32;
        tray_icon::Icon::from_resource(1, Some((size, size))).ok().or_else(|| rgba_image(icon?))
    }

    #[cfg(target_os = "macos")]
    fn tray_image(icon: Option<&IconData>) -> Option<tray_icon::Icon> {
        rgba_image(icon?)
    }

    fn rgba_image(icon: &IconData) -> Option<tray_icon::Icon> {
        let small = super::downscale(icon, 64);
        tray_icon::Icon::from_rgba(small.rgba, small.width, small.height).ok()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn downscale_keeps_colour_and_averages_alpha() {
        // 4×4 opaque red with a fully transparent black left half in the second 2×2 block.
        let mut rgba = Vec::new();
        for _y in 0..4 {
            for x in 0..4 {
                if x == 2 { rgba.extend([0, 0, 0, 0]) } else { rgba.extend([255, 0, 0, 255]) }
            }
        }
        let small = downscale(&egui::IconData { rgba, width: 4, height: 4 }, 2);
        assert_eq!((small.width, small.height), (2, 2));
        assert_eq!(&small.rgba[..4], &[255, 0, 0, 255]); // fully opaque block
        assert_eq!(&small.rgba[4..8], &[255, 0, 0, 127]); // half transparent, still pure red
    }
}
