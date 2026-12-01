//! Uses the operating system's own UI font (Segoe UI on Windows, San Francisco on
//! macOS) so AutoKey looks at home on every platform without bundling large font
//! files. egui's built-in fonts remain as fallbacks, and `eframe`'s system font
//! provider adds CJK/Arabic/… glyphs on demand.

use std::path::PathBuf;
use std::sync::Arc;

use eframe::egui::epaint::text::VariationCoords;
use eframe::egui::{self, FontData, FontDefinitions, FontFamily, FontTweak};

/// Font family used for headings and buttons.
pub fn bold() -> FontFamily {
    FontFamily::Name("bold".into())
}

struct Face {
    path: PathBuf,
    index: u32,
    /// Weight to request from a variable font.
    weight: Option<f32>,
}

impl Face {
    fn plain(path: impl Into<PathBuf>) -> Self {
        Self { path: path.into(), index: 0, weight: None }
    }

    fn load(&self) -> Option<FontData> {
        let bytes = std::fs::read(&self.path).ok()?;
        let mut data = FontData::from_blob(Arc::new(bytes), self.index);
        if let Some(weight) = self.weight
            && data.variation_axes().iter().any(|axis| axis.tag == "wght")
        {
            data = data.tweak(FontTweak { coords: VariationCoords::new([(b"wght", weight)]), ..FontTweak::default() });
        }
        Some(data)
    }
}

/// (regular, semibold) candidates for this platform, best first.
fn candidates() -> (Vec<Face>, Vec<Face>) {
    #[cfg(windows)]
    {
        let fonts = PathBuf::from(std::env::var_os("WINDIR").unwrap_or_else(|| "C:\\Windows".into())).join("Fonts");
        (vec![Face::plain(fonts.join("segoeui.ttf"))], vec![Face::plain(fonts.join("seguisb.ttf"))])
    }
    #[cfg(target_os = "macos")]
    {
        let sf = "/System/Library/Fonts/SFNS.ttf";
        (
            vec![Face::plain(sf), Face::plain("/System/Library/Fonts/Helvetica.ttc")],
            vec![Face { path: sf.into(), index: 0, weight: Some(590.0) }],
        )
    }
}

/// Installs the fonts. Call once at start-up.
pub fn install(ctx: &egui::Context) {
    let mut defs = FontDefinitions::default();
    let (regular, semibold) = candidates();

    let fallbacks = defs.families.get(&FontFamily::Proportional).cloned().unwrap_or_default();
    let mut proportional = Vec::new();
    if let Some(data) = regular.iter().find_map(Face::load) {
        defs.font_data.insert("system-ui".into(), Arc::new(data));
        proportional.push("system-ui".to_owned());
    }
    let mut bold_family = Vec::new();
    if let Some(data) = semibold.iter().find_map(Face::load) {
        defs.font_data.insert("system-ui-bold".into(), Arc::new(data));
        bold_family.push("system-ui-bold".to_owned());
    }
    proportional.extend(fallbacks);
    bold_family.extend(proportional.iter().cloned());

    defs.families.insert(FontFamily::Proportional, proportional);
    defs.families.insert(bold(), bold_family);
    ctx.set_fonts(defs);
}
