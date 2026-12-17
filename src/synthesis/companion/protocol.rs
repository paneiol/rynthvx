//! Wire format shared by the PC companion server and the iOS library client.
//!
//! The companion only exposes catalog metadata, icons and files that belong to
//! products in the shared library roots; clients never send filesystem paths.
//! Every authenticated request carries the pairing token in
//! `Authorization: Bearer <token>`.

use serde::{Deserialize, Serialize};
use std::sync::Arc;

use crate::synthesis::install::Kind;
use crate::synthesis::voice::VoiceRevision;

pub const PROTOCOL_VERSION: u32 = 1;

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct ServerInfo {
    pub name: String,
    pub protocol: u32,
    pub version: String,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct SourceCatalog {
    pub protocol: u32,
    pub server_name: String,
    pub products: Vec<SourceProduct>,
    #[serde(default)]
    pub warnings: Vec<String>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct SourceProduct {
    pub kind: Kind,
    pub id: String,
    pub name: String,
    #[serde(default)]
    pub vendor: String,
    #[serde(default)]
    pub family: Option<String>,
    #[serde(default)]
    pub languages: Vec<String>,
    #[serde(default)]
    pub has_icon: bool,
    pub revisions: Vec<SourceRevision>,
    /// Icon bytes for the server's own catalog; never serialized to clients.
    #[serde(skip)]
    pub icon: Option<Arc<[u8]>>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct SourceRevision {
    pub revision: VoiceRevision,
    pub bytes: u64,
    pub files: Vec<SourceFile>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct SourceFile {
    /// Relative path inside the revision folder, `/`-separated.
    pub path: String,
    pub size: u64,
    /// Lower-case hex BLAKE3 digest of the file contents.
    pub blake3: String,
}

impl SourceProduct {
    pub fn revision(&self, revision: VoiceRevision) -> Option<&SourceRevision> {
        self.revisions.iter().find(|item| item.revision == revision)
    }
}

/// Validates a relative `/`-separated file path received from a server.
/// Rejects absolute paths, drive/root prefixes, empty segments and `..`.
pub fn safe_relative_path(path: &str) -> Option<Vec<&str>> {
    if path.is_empty() || path.starts_with('/') || path.contains('\\') || path.contains('\0') {
        return None;
    }
    let segments: Vec<&str> = path.split('/').collect();
    segments
        .iter()
        .all(|segment| !segment.is_empty() && *segment != "." && *segment != "..")
        .then_some(segments)
}

/// Removes formatting characters and upper-cases a pairing code typed by the
/// user, so `a1b2-c3d4-e5f6-7890` and `A1B2C3D4E5F67890` are the same token.
pub fn normalize_token(input: &str) -> String {
    input
        .chars()
        .filter(|character| character.is_ascii_alphanumeric())
        .map(|character| character.to_ascii_uppercase())
        .collect()
}

/// Creates a random pairing token (64 bits of a UUID v4).
pub fn generate_token() -> String {
    let uuid = uuid::Uuid::new_v4();
    uuid.simple().to_string()[..16].to_ascii_uppercase()
}

/// Formats a normalized token in groups of four characters for display.
pub fn format_token(token: &str) -> String {
    let token = normalize_token(token);
    token
        .as_bytes()
        .chunks(4)
        .map(|chunk| std::str::from_utf8(chunk).unwrap_or_default())
        .collect::<Vec<_>>()
        .join("-")
}

pub fn kind_key(kind: Kind) -> &'static str {
    match kind {
        Kind::R3Voice => "r3_voice",
        Kind::R2Voice => "r2_voice",
        Kind::R2FlatVoice => "r2_flat_voice",
        Kind::Instrument => "instrument",
    }
}

pub fn kind_from_key(key: &str) -> Option<Kind> {
    match key {
        "r3_voice" => Some(Kind::R3Voice),
        "r2_voice" => Some(Kind::R2Voice),
        "r2_flat_voice" => Some(Kind::R2FlatVoice),
        "instrument" => Some(Kind::Instrument),
        _ => None,
    }
}

/// Percent-encodes one path segment for a request URL.
pub fn encode_segment(segment: &str) -> String {
    let mut out = String::with_capacity(segment.len());
    for byte in segment.bytes() {
        if byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_' | b'.' | b'~') {
            out.push(byte as char);
        } else {
            out.push('%');
            out.push_str(&format!("{byte:02X}"));
        }
    }
    out
}

pub fn encode_relative_path(path: &str) -> String {
    path.split('/').map(encode_segment).collect::<Vec<_>>().join("/")
}

pub fn decode_segment(segment: &str) -> Result<String, String> {
    let bytes = segment.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut index = 0;
    while index < bytes.len() {
        match bytes[index] {
            b'%' => {
                let hex = bytes
                    .get(index + 1..index + 3)
                    .ok_or_else(|| "Invalid percent escape".to_owned())?;
                let text = std::str::from_utf8(hex).map_err(|_| "Invalid percent escape")?;
                let value =
                    u8::from_str_radix(text, 16).map_err(|_| "Invalid percent escape".to_owned())?;
                out.push(value);
                index += 3;
            }
            byte => {
                out.push(byte);
                index += 1;
            }
        }
    }
    String::from_utf8(out).map_err(|_| "Invalid UTF-8 in path".to_owned())
}

pub fn file_path(kind: Kind, id: &str, revision: VoiceRevision, path: &str) -> String {
    format!(
        "/v1/products/{}/{}/revisions/{}/files/{}",
        kind_key(kind),
        encode_segment(id),
        encode_segment(&revision.to_string()),
        encode_relative_path(path)
    )
}

pub fn icon_path(kind: Kind, id: &str) -> String {
    format!("/v1/products/{}/{}/icon", kind_key(kind), encode_segment(id))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn relative_paths_are_validated() {
        assert_eq!(
            safe_relative_path("nested/file name.dnni"),
            Some(vec!["nested", "file name.dnni"])
        );
        for bad in ["", "/etc/passwd", "../secret", "a/../../b", "a//b", "a\\b", "a/./b"] {
            assert!(safe_relative_path(bad).is_none(), "{bad:?} should be rejected");
        }
    }

    #[test]
    fn percent_encoding_round_trips_unicode_and_spaces() {
        let path = "sub dir/日本語 %file.dnni";
        let encoded = encode_relative_path(path);
        assert!(!encoded.contains(' '));
        let decoded: Vec<String> = encoded
            .split('/')
            .map(|segment| decode_segment(segment).unwrap())
            .collect();
        assert_eq!(decoded.join("/"), path);
    }
}
