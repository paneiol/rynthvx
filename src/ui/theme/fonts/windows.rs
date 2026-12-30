//! Preserve the established Windows UI metrics and CJK fallback order.
use eframe::egui::FontDefinitions;
use std::path::PathBuf;

pub(super) fn load(fonts: &mut FontDefinitions, _language: &str) -> Result<Vec<String>, String> {
    let root = std::env::var_os("WINDIR").ok_or_else(|| {
        crate::i18n::t("WINDIR is missing; unable to load the Chinese font").to_owned()
    })?;
    let directory = PathBuf::from(root).join("Fonts");
    fonts.font_data.insert("Primary".into(), super::read_font(&directory.join("msyh.ttc"), 0)?.into());
    if let Ok(bold) = super::read_font(&directory.join("msyhbd.ttc"), 0) {
        fonts.font_data.insert("PrimaryBold".into(), bold.into());
    }
    Ok(vec!["Primary".to_owned()])
}

pub(super) fn script_fallbacks(fonts: &mut FontDefinitions) -> Vec<String> {
    let Some(root) = std::env::var_os("WINDIR") else { return Vec::new() };
    let directory = PathBuf::from(root).join("Fonts");
    let mut names = Vec::new();
    for (name, file) in [("JapaneseFallback", "meiryo.ttc"), ("KoreanFallback", "malgun.ttf")] {
        if let Ok(font) = super::read_font(&directory.join(file), 0) {
            fonts.font_data.insert(name.into(), font.into());
            names.push(name.to_owned());
        }
    }
    names
}
