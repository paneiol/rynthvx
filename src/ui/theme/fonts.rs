use eframe::egui::{Context, FontData, FontDefinitions, FontFamily};
use std::path::Path;

#[cfg(target_os = "linux")]
mod linux;

#[cfg(target_os = "macos")]
mod macos;

#[cfg(target_os = "ios")]
mod ios;

// Face lookup for the iOS system font collection; desktop builds only compile
// it for the unit tests against local .ttc files.
#[cfg(any(target_os = "ios", test))]
mod cjk;

#[cfg(target_os = "windows")]
mod windows;

#[cfg(target_os = "macos")]
use macos as platform;
#[cfg(target_os = "windows")]
use windows as platform;
#[cfg(target_os = "linux")]
use linux as platform;

mod native;

pub fn install(ctx: &Context) -> Result<(), String> {
    let mut fonts = FontDefinitions::default();
    let result = load(&mut fonts);

    // Preserve the existing Settings face when the editor font is installed.
    let mut proportional = fonts.families[&FontFamily::Proportional].clone();
    if fonts.font_data.contains_key("NativeNoto") {
        proportional.retain(|name| name != "NativeNoto");
        proportional.insert(0, "NativeNoto".into());
    }
    fonts
        .families
        .insert(FontFamily::Name("Settings".into()), proportional);

    let mut heading = fonts.families[&FontFamily::Proportional].clone();
    if fonts.font_data.contains_key("PrimaryBold") {
        heading.insert(0, "PrimaryBold".into());
    }
    fonts
        .families
        .insert(FontFamily::Name("Transport".into()), heading.clone());
    fonts
        .families
        .insert(FontFamily::Name("SectionTitle".into()), heading);
    ctx.set_fonts(fonts);
    result
}

#[cfg(target_os = "ios")]
fn load(fonts: &mut FontDefinitions) -> Result<(), String> {
    // egui's embedded faces have no CJK glyphs, so Japanese text showed as
    // boxes. A system Japanese font found through CoreText is added as a
    // fallback after the embedded faces; a user-supplied editor font still
    // loads through `native` even if the system lookup fails.
    let system = ios::load(fonts);
    native::load(fonts)?;
    system
}

#[cfg(not(target_os = "ios"))]
fn load(fonts: &mut FontDefinitions) -> Result<(), String> {
    let language = crate::i18n::language().key();
    let installed = native::load(fonts);
    #[cfg(any(target_os = "windows", target_os = "linux", target_os = "macos"))]
    let system = platform::load(fonts, language);
    #[cfg(not(any(target_os = "windows", target_os = "linux", target_os = "macos")))]
    let system: Result<Vec<String>, String> = Ok(Vec::new());
    let mut chain = system.as_ref().ok().cloned().unwrap_or_default();
    chain.extend(installed);
    // Keep egui's actual configured families; bundled fonts can differ by build.
    fonts.families.entry(FontFamily::Proportional).or_default().splice(0..0, chain.clone());
    fonts.families.entry(FontFamily::Monospace).or_default().extend(chain);
    #[cfg(windows)]
    for fallback in windows::script_fallbacks(fonts) {
        for family in [FontFamily::Proportional, FontFamily::Monospace] {
            fonts.families.entry(family).or_default().push(fallback.clone());
        }
    }
    system.map(|_| ())
}

pub(super) fn read_font(path: &Path, index: u32) -> Result<FontData, String> {
    let bytes = std::fs::read(path)
        .map_err(|error| format!("Cannot load UI font {}: {error}", path.display()))?;
    Ok(FontData {
        index,
        ..FontData::from_owned(bytes)
    })
}
