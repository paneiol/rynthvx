use eframe::egui::FontDefinitions;
use std::path::PathBuf;

/// Registers optional fonts that come from the voicebank installation and
/// returns the names appended to the UI fallback chain.
pub(super) fn load(fonts: &mut FontDefinitions) -> Vec<String> {
    let mut names = Vec::new();
    if let Some(path) = editor_font() {
        if let Ok(font) = super::read_font(&path, 0) {
            fonts.font_data.insert("NativeNoto".into(), font.into());
            names.push("NativeNoto".to_owned());
        }
    }
    #[cfg(target_os = "windows")]
    if let Some(root) = std::env::var_os("WINDIR") {
        let path = PathBuf::from(root).join("Fonts/tahoma.ttf");
        if path.is_file() {
            if let Ok(font) = super::read_font(&path, 0) {
                fonts
                    .font_data
                    .insert("NativeWindowsSans".into(), font.into());
                names.push("NativeWindowsSans".to_owned());
            }
        }
    }
    names
}

fn editor_font() -> Option<PathBuf> {
    let mut paths = Vec::new();
    if let Ok(settings) = crate::synthesis::settings::SynthesisSettings::load() {
        for version in crate::synthesis::settings::PhonemeVersion::ALL {
            if let Some(dir) = settings.phoneme_data.get(version) {
                paths.push(dir.join("fonts/NotoSansCJKjp-Regular.otf"));
                if let Some(root) = dir.parent() {
                    paths.push(root.join("fonts/NotoSansCJKjp-Regular.otf"));
                }
            }
        }
    }
    #[cfg(target_os = "windows")]
    for variable in ["ProgramW6432", "ProgramFiles"] {
        if let Some(root) = std::env::var_os(variable) {
            paths.push(
                PathBuf::from(root)
                    .join("Synthesizer V Studio 2 Pro/fonts/NotoSansCJKjp-Regular.otf"),
            );
        }
    }
    paths.into_iter().find(|path| path.is_file())
}
