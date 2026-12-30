//! Picks the face that draws CJK text inside a font file or `.ttc`
//! collection. Shared by the iOS loader and unit tests, so the collection
//! index handling is exercised on desktop too.

use skrifa::MetadataProvider;
use skrifa::charmap::Charmap;
use skrifa::raw::{FileRef, FontRef};
use skrifa::string::StringId;

/// Characters a fallback face must draw: hiragana, kanji, katakana, long mark.
pub(super) const SAMPLE: [char; 4] = ['あ', '漢', 'ア', 'ー'];

/// Returns the collection index of the face named `postscript`, or the first
/// face that covers Japanese characters when the name cannot be matched.
pub(super) fn face_index(bytes: &[u8], postscript: &str) -> Option<u32> {
    let file = FileRef::new(bytes).ok()?;
    let mut fallback = None;
    for (index, font) in file.fonts().enumerate() {
        let Ok(font) = font else { continue };
        let named = font
            .localized_strings(StringId::POSTSCRIPT_NAME)
            .any(|name| name.to_string() == postscript);
        if named {
            return Some(index as u32);
        }
        if fallback.is_none() && covers_japanese(&font) {
            fallback = Some(index as u32);
        }
    }
    fallback
}

pub(super) fn covers_japanese(font: &FontRef<'_>) -> bool {
    let charmap = Charmap::new(font);
    SAMPLE.iter().all(|ch| charmap.map(*ch).is_some())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Collections with several faces, used to check that the index is the
    /// collection position and not the first face that happens to match.
    fn collection_candidates() -> Vec<&'static str> {
        #[cfg(windows)]
        {
            vec![
                r"C:\Windows\Fonts\YuGothM.ttc",
                r"C:\Windows\Fonts\msyh.ttc",
            ]
        }
        #[cfg(target_os = "macos")]
        {
            vec!["/System/Library/Fonts/PingFang.ttc"]
        }
        #[cfg(not(any(windows, target_os = "macos")))]
        {
            Vec::new()
        }
    }

    #[test]
    fn finds_japanese_face_by_postscript_name_and_coverage() {
        for path in collection_candidates() {
            if !std::path::Path::new(path).is_file() {
                continue;
            }
            let bytes = std::fs::read(path).unwrap();
            let file = FileRef::new(&bytes).unwrap();
            let faces: Vec<_> = file.fonts().filter_map(Result::ok).collect();
            assert!(!faces.is_empty(), "{path} has no faces");
            for (index, face) in faces.iter().enumerate() {
                let postscript = face
                    .localized_strings(StringId::POSTSCRIPT_NAME)
                    .next()
                    .expect("PostScript name")
                    .to_string();
                assert_eq!(
                    face_index(&bytes, &postscript),
                    Some(index as u32),
                    "{path} face {index} ({postscript})"
                );
            }
            let japanese = faces.iter().position(covers_japanese);
            if let Some(index) = japanese {
                let expected = faces[index]
                    .localized_strings(StringId::POSTSCRIPT_NAME)
                    .next()
                    .unwrap()
                    .to_string();
                assert_eq!(face_index(&bytes, &expected), Some(index as u32));
            }
        }
    }

    #[test]
    fn falls_back_to_a_face_covering_japanese_when_name_is_unknown() {
        for path in collection_candidates() {
            if !std::path::Path::new(path).is_file() {
                continue;
            }
            let bytes = std::fs::read(path).unwrap();
            let file = FileRef::new(&bytes).unwrap();
            let faces: Vec<_> = file.fonts().filter_map(Result::ok).collect();
            let Some(expected) = faces.iter().position(covers_japanese) else {
                continue;
            };
            assert_eq!(
                face_index(&bytes, "NoSuchFont-PostScriptName"),
                Some(expected as u32),
                "{path}"
            );
        }
    }
}
