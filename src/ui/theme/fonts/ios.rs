//! iOS system CJK font lookup.
//!
//! CoreText resolves the installed Japanese font and returns its file path and
//! PostScript name (`rynthvx_ios_cjk_font_info` in `Bridge.m`). System fonts
//! are `.ttc` collections, so the matching face index is looked up with
//! `skrifa`, the same font reader egui uses for shaping.

use eframe::egui::{FontData, FontDefinitions, FontFamily};
use std::{
    ffi::{CStr, c_char},
    path::Path,
};

const MAX_FONT_BYTES: u64 = 128 * 1024 * 1024;

unsafe extern "C" {
    fn rynthvx_ios_cjk_font_info() -> *mut c_char;
    fn rynthvx_ios_free_string(value: *mut c_char);
}

pub(super) fn load(fonts: &mut FontDefinitions) -> Result<(), String> {
    let font = system_font()?;
    fonts.font_data.insert("Chinese".into(), font.into());
    for family in [FontFamily::Proportional, FontFamily::Monospace] {
        let faces = fonts.families.entry(family).or_default();
        if !faces.iter().any(|face| face == "Chinese") {
            faces.push("Chinese".into());
        }
    }
    Ok(())
}

fn system_font() -> Result<FontData, String> {
    // SAFETY: the bridge returns either NULL or a malloc'd NUL-terminated
    // UTF-8 string that is released with the matching free function.
    let raw = unsafe { rynthvx_ios_cjk_font_info() };
    if raw.is_null() {
        return Err("No Japanese system font was found on this device".into());
    }
    let info = unsafe { CStr::from_ptr(raw) }.to_string_lossy().into_owned();
    // SAFETY: `raw` came from `rynthvx_ios_cjk_font_info` and is not used again.
    unsafe { rynthvx_ios_free_string(raw) };
    let (path, postscript) = info
        .split_once('\n')
        .ok_or_else(|| format!("Invalid CJK font description from CoreText: {info:?}"))?;
    let path = Path::new(path);
    let length = std::fs::metadata(path)
        .map_err(|error| format!("Cannot read CJK font {}: {error}", path.display()))?
        .len();
    if length > MAX_FONT_BYTES {
        return Err(format!(
            "CJK font {} is unexpectedly large ({length} bytes)",
            path.display()
        ));
    }
    let bytes = std::fs::read(path)
        .map_err(|error| format!("Cannot read CJK font {}: {error}", path.display()))?;
    let index = super::cjk::face_index(&bytes, postscript).ok_or_else(|| {
        format!(
            "No Japanese face named {postscript} in {}",
            path.display()
        )
    })?;
    Ok(FontData {
        index,
        ..FontData::from_owned(bytes)
    })
}
