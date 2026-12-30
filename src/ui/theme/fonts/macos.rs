//! macOS UI font lookup.
//!
//! macOS ships one sans-serif family per CJK language (PingFang SC/TC/HK,
//! Hiragino Sans, Apple SD Gothic Neo), so the interface language picks the
//! primary family and the remaining families are kept as script fallbacks.
//! Faces inside a collection are resolved through the `name` table instead of
//! hard-coded indices, because Apple changes the collections between releases.

use eframe::egui::{epaint::text::VariationCoords, FontData, FontDefinitions, FontTweak};
use std::path::{Path, PathBuf};

const SYSTEM_FONT_DIRS: [&str; 2] = ["/System/Library/Fonts", "/System/Library/Fonts/Supplemental"];

#[derive(Clone, Copy, PartialEq, Eq)]
enum Family {
    PingFang(&'static str),
    HiraginoSansGb,
    HiraginoSans,
    AppleSdGothicNeo,
    System,
}

impl Family {
    /// Font file identity, used to avoid loading the same collection twice.
    fn file_id(self) -> &'static str {
        match self {
            Self::PingFang(_) => "PingFang",
            Self::HiraginoSansGb => "HiraginoSansGB",
            Self::HiraginoSans => "HiraginoSans",
            Self::AppleSdGothicNeo => "AppleSdGothicNeo",
            Self::System => "System",
        }
    }

    fn load(self, bold: bool) -> Result<FontData, String> {
        match self {
            Self::PingFang(name) => {
                let path = pingfang_path().ok_or_else(|| "PingFang.ttc was not found".to_owned())?;
                load_face(&path, name, if bold { "Semibold" } else { "Regular" })
            }
            Self::HiraginoSansGb => load_face(
                &system_font_path(&["Hiragino Sans GB.ttc"])?,
                "Hiragino Sans GB",
                if bold { "W6" } else { "W3" },
            ),
            Self::HiraginoSans => {
                let suffix = if bold { "W6" } else { "W3" };
                let sans = format!("ヒラギノ角ゴシック {suffix}.ttc");
                let (path, family) = if let Ok(path) = system_font_path(&[sans.as_str()]) {
                    (path, "Hiragino Sans")
                } else {
                    let legacy = format!("ヒラギノ角ゴ ProN {suffix}.ttc");
                    (
                        system_font_path(&[legacy.as_str()])?,
                        "Hiragino Kaku Gothic ProN",
                    )
                };
                load_face(&path, family, suffix)
            }
            Self::AppleSdGothicNeo => load_face(
                &system_font_path(&["AppleSDGothicNeo.ttc"])?,
                "Apple SD Gothic Neo",
                if bold { "Bold" } else { "Regular" },
            ),
            Self::System => {
                // SF Pro is a variable font; headings pick the semibold weight
                // through its `wght` axis.
                let path = system_font_path(&["SFNS.ttf"])?;
                let bytes = std::fs::read(&path)
                    .map_err(|error| format!("Cannot load UI font {}: {error}", path.display()))?;
                let mut font = FontData::from_owned(bytes);
                if bold {
                    font.tweak = FontTweak {
                        coords: VariationCoords::new([(b"wght", 600.0)]),
                        ..FontTweak::default()
                    };
                }
                Ok(font)
            }
        }
    }
}

pub(super) fn load(fonts: &mut FontDefinitions, language: &str) -> Result<Vec<String>, String> {
    let (primary, family) = primary_font(language)?;
    fonts.font_data.insert("Primary".into(), primary.into());
    if let Ok(bold) = family.load(true) {
        fonts.font_data.insert("PrimaryBold".into(), bold.into());
    }

    let mut chain = vec!["Primary".to_owned()];
    // The optional Noto CJK font already covers Chinese, Japanese and Korean.
    // Without it, register at most one additional system collection, rather
    // than eagerly retaining large TTCs for every language at startup.
    if !fonts.font_data.contains_key("NativeNoto") {
        let fallback_candidates = [
            ("FallbackPingFang", Family::PingFang("PingFang SC")),
            ("FallbackHiraginoSans", Family::HiraginoSans),
            ("FallbackAppleSDGothicNeo", Family::AppleSdGothicNeo),
        ];
        for (name, fallback) in fallback_candidates {
            if fallback.file_id() != family.file_id()
                && let Ok(font) = fallback.load(false) {
                fonts.font_data.insert(name.into(), font.into());
                chain.push(name.to_owned());
                break;
            }
        }
    }
    Ok(chain)
}

fn primary_candidates(language: &str) -> Vec<Family> {
    if language == "zh-tw" {
        vec![
            Family::PingFang("PingFang TC"),
            Family::PingFang("PingFang SC"),
            Family::HiraginoSansGb,
        ]
    } else if language.starts_with("zh-hk") || language.starts_with("zh-mo") {
        vec![
            Family::PingFang("PingFang HK"),
            Family::PingFang("PingFang TC"),
            Family::PingFang("PingFang SC"),
            Family::HiraginoSansGb,
        ]
    } else if language.starts_with("zh") {
        vec![
            Family::PingFang("PingFang SC"),
            Family::PingFang("PingFang TC"),
            Family::HiraginoSansGb,
        ]
    } else if language.starts_with("ja") {
        vec![
            Family::HiraginoSans,
            Family::HiraginoSansGb,
            Family::PingFang("PingFang SC"),
        ]
    } else if language.starts_with("ko") {
        vec![
            Family::AppleSdGothicNeo,
            Family::PingFang("PingFang SC"),
            Family::HiraginoSansGb,
        ]
    } else {
        vec![
            Family::System,
            Family::PingFang("PingFang SC"),
            Family::HiraginoSansGb,
        ]
    }
}

fn primary_font(language: &str) -> Result<(FontData, Family), String> {
    let mut attempted = Vec::new();
    for family in primary_candidates(language).into_iter().chain([Family::System]) {
        match family.load(false) {
            Ok(font) => return Ok((font, family)),
            Err(error) => attempted.push(error),
        }
    }
    Err(format!(
        "No UI font found for {language}: {}",
        attempted.join("; ")
    ))
}

fn load_face(path: &Path, family: &str, style: &str) -> Result<FontData, String> {
    let bytes = std::fs::read(path)
        .map_err(|error| format!("Cannot load UI font {}: {error}", path.display()))?;
    let index = face_index(&bytes, family, style)
        .ok_or_else(|| format!("{} has no {family} {style} face", path.display()))?;
    Ok(FontData {
        index,
        ..FontData::from_owned(bytes)
    })
}

fn system_font_path(candidates: &[&str]) -> Result<PathBuf, String> {
    for name in candidates {
        for directory in SYSTEM_FONT_DIRS {
            let path = Path::new(directory).join(name);
            if path.is_file() {
                return Ok(path);
            }
        }
    }
    Err(format!("{} was not found", candidates[0]))
}

/// PingFang ships as a downloadable asset; its location differs between macOS
/// releases (including nested `<hash>.asset/AssetData` directories).
fn pingfang_path() -> Option<PathBuf> {
    let candidates = [
        PathBuf::from("/System/Library/Fonts/PingFang.ttc"),
        PathBuf::from("/System/Library/Fonts/Supplemental/PingFang.ttc"),
    ];
    if let Some(path) = candidates.into_iter().find(|path| path.is_file()) {
        return Some(path);
    }
    static ASSET: std::sync::OnceLock<Option<PathBuf>> = std::sync::OnceLock::new();
    ASSET.get_or_init(|| asset_pingfang_paths().into_iter().find(|path| path.is_file())).clone()
}

fn asset_pingfang_paths() -> Vec<PathBuf> {
    let root = Path::new("/System/Library/AssetsV2");
    let Ok(entries) = std::fs::read_dir(root) else {
        return Vec::new();
    };
    let mut assets: Vec<PathBuf> = entries
        .flatten()
        .map(|entry| entry.path())
        .filter(|path| {
            path.is_dir()
                && path
                    .file_name()
                    .and_then(|name| name.to_str())
                    .is_some_and(|name| name.starts_with("com_apple_MobileAsset_Font"))
        })
        .collect();
    assets.sort();
    let mut found = Vec::new();
    for asset in assets {
        collect_pingfang(&asset, 3, &mut found);
    }
    found
}

fn collect_pingfang(directory: &Path, depth: usize, found: &mut Vec<PathBuf>) {
    let candidate = directory.join("AssetData").join("PingFang.ttc");
    if candidate.is_file() {
        found.push(candidate);
    }
    if depth == 0 {
        return;
    }
    let Ok(entries) = std::fs::read_dir(directory) else {
        return;
    };
    let mut children: Vec<PathBuf> = entries
        .flatten()
        .map(|entry| entry.path())
        .filter(|path| path.is_dir())
        .collect();
    children.sort();
    for child in children {
        collect_pingfang(&child, depth - 1, found);
    }
}

// --- TrueType collection `name` table lookup -------------------------------

fn face_index(bytes: &[u8], family: &str, style: &str) -> Option<u32> {
    let offsets: Vec<usize> = if bytes.starts_with(b"ttcf") {
        let count = read_u32(bytes, 8)? as usize;
        if count > bytes.len().saturating_sub(12) / 4 {
            return None;
        }
        let mut offsets = Vec::with_capacity(count);
        for index in 0..count {
            offsets.push(read_u32(bytes, 12 + index * 4)? as usize);
        }
        offsets
    } else {
        vec![0]
    };
    offsets
        .iter()
        .position(|&offset| {
            let (face_family, face_style) = face_names(bytes, offset);
            face_family.as_deref() == Some(family) && face_style.as_deref() == Some(style)
        })
        .map(|index| index as u32)
}

fn face_names(bytes: &[u8], offset: usize) -> (Option<String>, Option<String>) {
    let mut typographic = (None, None);
    let mut legacy = (None, None);
    let Some(table) = name_table_offset(bytes, offset) else {
        return (None, None);
    };
    let Some(count) = read_u16(bytes, table + 2) else {
        return (None, None);
    };
    let Some(storage) = read_u16(bytes, table + 4).map(|value| table + usize::from(value)) else {
        return (None, None);
    };
    for index in 0..usize::from(count) {
        let record = table + 6 + index * 12;
        let (
            Some(platform),
            Some(language),
            Some(name),
            Some(length),
            Some(position),
        ) = (
            read_u16(bytes, record),
            read_u16(bytes, record + 4),
            read_u16(bytes, record + 6),
            read_u16(bytes, record + 8),
            read_u16(bytes, record + 10),
        )
        else {
            continue;
        };
        if !(platform == 0 || (platform == 3 && language == 0x409)) {
            continue;
        }
        let start = storage + usize::from(position);
        let Some(text) = bytes.get(start..start + usize::from(length)) else {
            continue;
        };
        let Some(text) = decode_utf16_be(text) else {
            continue;
        };
        match name {
            16 => typographic.0 = Some(text),
            17 => typographic.1 = Some(text),
            1 => legacy.0 = Some(text),
            2 => legacy.1 = Some(text),
            _ => {}
        }
    }
    (typographic.0.or(legacy.0), typographic.1.or(legacy.1))
}

fn name_table_offset(bytes: &[u8], offset: usize) -> Option<usize> {
    let count = read_u16(bytes, offset + 4)?;
    for index in 0..usize::from(count) {
        let record = offset + 12 + index * 16;
        if bytes.get(record..record + 4)? == b"name" {
            return Some(read_u32(bytes, record + 8)? as usize);
        }
    }
    None
}

fn read_u16(bytes: &[u8], offset: usize) -> Option<u16> {
    Some(u16::from_be_bytes(
        bytes.get(offset..offset + 2)?.try_into().ok()?,
    ))
}

fn read_u32(bytes: &[u8], offset: usize) -> Option<u32> {
    Some(u32::from_be_bytes(
        bytes.get(offset..offset + 4)?.try_into().ok()?,
    ))
}

fn decode_utf16_be(bytes: &[u8]) -> Option<String> {
    if bytes.len() % 2 != 0 {
        return None;
    }
    let units: Vec<u16> = bytes
        .chunks_exact(2)
        .map(|pair| u16::from_be_bytes([pair[0], pair[1]]))
        .collect();
    String::from_utf16(&units).ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pingfang_faces_resolve_by_name() {
        let Some(path) = pingfang_path() else {
            return;
        };
        let bytes = std::fs::read(path).unwrap();
        for (family, style) in [
            ("PingFang SC", "Regular"),
            ("PingFang SC", "Semibold"),
            ("PingFang TC", "Regular"),
            ("PingFang HK", "Regular"),
        ] {
            assert!(
                face_index(&bytes, family, style).is_some(),
                "missing {family} {style}"
            );
        }
    }

    #[test]
    fn every_language_loads_its_primary_and_fallbacks() {
        for language in ["zh-cn", "zh-tw", "ja-jp", "ko-kr", "en-us"] {
            let mut fonts = FontDefinitions::default();
            let chain = load(&mut fonts, language)
                .unwrap_or_else(|error| panic!("{language}: {error}"));
            assert_eq!(chain[0], "Primary");
            assert!(chain.len() <= 2, "{language}: loaded too many font collections");
            for name in &chain {
                assert!(fonts.font_data.contains_key(name), "{language}: missing {name}");
            }
        }
        let mut fonts = FontDefinitions::default();
        load(&mut fonts, "en-us").unwrap();
        assert_eq!(fonts.font_data["PrimaryBold"].index, 0);
        assert!(
            !fonts.font_data["PrimaryBold"].variation_axes().is_empty(),
            "SF Pro should expose its variable weight axis"
        );
    }

    #[test]
    fn single_face_fonts_resolve_to_zero() {
        let Ok(path) = system_font_path(&["SFNS.ttf"]) else {
            return;
        };
        let bytes = std::fs::read(path).unwrap();
        assert_eq!(face_index(&bytes, "System Font", "Regular"), Some(0));
    }
}
