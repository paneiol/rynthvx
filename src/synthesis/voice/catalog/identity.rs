//! Resolve the same product id for discovery, installation and rendering.
//! Adapted from paneiol/rynthvx a1619ec7 and 8bf9825a.

use std::{
    fs,
    path::{Path, PathBuf},
};

use serde::Deserialize;

use crate::synthesis::voice::{VoiceRevision, format::FormatContext};

const MAX_META_BYTES: u64 = 64 * 1024;

#[derive(Deserialize)]
struct ProductMeta {
    id: Option<String>,
    #[serde(default)]
    version_name: Option<String>,
}

/// A deterministic UUID for a product that carries no product id in its files.
///
/// The same kind and metadata always map to the same id, regardless of the
/// folder name, drive or device. The version/variant bits mark it as a
/// name-derived identifier rather than an official product UUID.
fn synthetic_uuid(kind: &str, parts: &[&str]) -> uuid::Uuid {
    let mut input = String::from("rynthvx:");
    input.push_str(kind);
    for part in parts {
        input.push('\n');
        input.push_str(part.trim().to_lowercase().as_str());
    }
    let hash = xxhash_rust::xxh3::xxh3_128(input.as_bytes());
    let mut bytes = hash.to_le_bytes();
    bytes[6] = (bytes[6] & 0x0f) | 0x80;
    bytes[8] = (bytes[8] & 0x3f) | 0x80;
    uuid::Uuid::from_bytes(bytes)
}

/// The product id stored in `dir/meta.json`, when present and valid.
///
/// `revision` is the expected revision folder name; a `version_name` in the
/// metadata that contradicts it makes that `meta.json` unusable for this
/// revision (for example after copying one revision's metadata into another).
fn meta_json_id(dir: &Path, revision: Option<VoiceRevision>) -> Option<uuid::Uuid> {
    let path = dir.join("meta.json");
    let metadata = fs::metadata(&path).ok()?;
    if !metadata.is_file() || metadata.len() > MAX_META_BYTES {
        return None;
    }
    let bytes = fs::read(&path).ok()?;
    let meta: ProductMeta = serde_json::from_slice(&bytes).ok()?;
    let id = uuid::Uuid::parse_str(meta.id?.trim()).ok()?;
    if let Some(revision) = revision
        && let Some(name) = meta
            .version_name
            .as_deref()
            .map(str::trim)
            .filter(|name| !name.is_empty())
        && name.parse::<VoiceRevision>().ok() != Some(revision)
    {
        return None;
    }
    Some(id)
}

/// Revision folders (`201`, `205`, `201b1`, ...) directly under a product folder
/// that contain at least one DNNI model, sorted oldest to newest.
fn revision_dirs(bank: &Path) -> Vec<(PathBuf, VoiceRevision)> {
    let Ok(entries) = fs::read_dir(bank) else {
        return Vec::new();
    };
    let mut revisions: Vec<(PathBuf, VoiceRevision)> = entries
        .filter_map(Result::ok)
        .filter(|entry| entry.file_type().map(|kind| kind.is_dir()).unwrap_or(false))
        .filter_map(|entry| {
            let path = entry.path();
            let revision = entry.file_name().to_str()?.parse::<VoiceRevision>().ok()?;
            has_dnni_file(&path).then_some((path, revision))
        })
        .collect();
    revisions.sort_by_key(|(_, revision)| *revision);
    revisions
}

/// Whether `dir` directly contains a DNNI model file.
fn has_dnni_file(dir: &Path) -> bool {
    fs::read_dir(dir).is_ok_and(|entries| {
        entries.filter_map(Result::ok).any(|entry| {
            entry.file_type().is_ok_and(|kind| kind.is_file())
                && entry
                    .path()
                    .extension()
                    .and_then(|extension| extension.to_str())
                    .is_some_and(|extension| extension.eq_ignore_ascii_case("dnni"))
        })
    })
}

/// A folder with metadata alone may be a revision, so require actual
/// revision subdirectories before treating a named folder as a product.
pub(crate) fn bank_id(bank: &Path) -> Option<uuid::Uuid> {
    if let Some(id) = bank
        .file_name()
        .and_then(|name| name.to_str())
        .and_then(|name| uuid::Uuid::parse_str(name).ok())
    {
        return Some(id);
    }
    let revisions = revision_dirs(bank);
    if revisions.is_empty() {
        return None;
    }
    if let Some(id) = meta_json_id(bank, None) {
        return Some(id);
    }
    for (path, revision) in &revisions {
        if let Some(id) = meta_json_id(path, Some(*revision)) {
            return Some(id);
        }
    }
    // Use one deterministic revision across every entry and direct load.
    // A loose timing model alone must never create a voice in the catalog.
    revisions.iter().find_map(|(path, revision)| {
        let config = super::resource::configuration(path, &FormatContext::dnni_v3()).ok()?;
        (config.version.parse::<VoiceRevision>().ok() == Some(*revision))
            .then(|| synthetic_uuid("voice", &[&config.vendor, &config.name]))
    })
}
