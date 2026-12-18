//! Stable product identities for library folders whose name is not a product UUID.
//!
//! Official layouts store each product under `Voicebanks/R3 AI 2/<uuid>/<revision>`
//! or `Instruments/<uuid>/<revision>`. Users often drop the same product under a
//! display-name folder such as `Voicebanks/R3 AI 2/Kasane Teto AI 2/<revision>`.
//! The scanners accept both layouts: the product id is recovered from `meta.json`
//! (when present) or derived deterministically from the model configuration
//! (vendor and name), so the same library always yields the same ids.

use std::{
    fs,
    path::{Path, PathBuf},
};

use serde::Deserialize;

use super::voice::VoiceRevision;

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
pub(crate) fn synthetic_uuid(kind: &str, parts: &[&str]) -> uuid::Uuid {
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
pub(crate) fn meta_json_id(dir: &Path, revision: Option<&str>) -> Option<uuid::Uuid> {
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
        && name != revision
    {
        return None;
    }
    Some(id)
}

/// Revision folders (`201`, `205`, `201b1`, ...) directly under a product folder
/// that contain at least one DNNI model, sorted oldest to newest.
pub(crate) fn revision_dirs(bank: &Path) -> Vec<(PathBuf, VoiceRevision)> {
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
pub(crate) fn has_dnni_file(dir: &Path) -> bool {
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

/// Product id of a bank folder: the folder's own UUID when it has one,
/// otherwise the id recorded in `meta.json` (bank root or any revision).
///
/// Voice loading uses this too, so a display-name bank resolves to the same
/// identity as the catalog entry instead of its folder name.
pub(crate) fn bank_id(bank: &Path) -> Option<uuid::Uuid> {
    if let Some(name) = bank.file_name().and_then(|name| name.to_str())
        && let Ok(id) = uuid::Uuid::parse_str(name.trim())
    {
        return Some(id);
    }
    bank_meta_id(bank, &revision_dirs(bank))
}

/// Deterministic fallback id when a bank has neither a UUID folder nor
/// `meta.json`: derived from the model's vendor and display name when they are
/// known, and from the folder name as a last resort.
pub(crate) fn fallback_bank_id(bank: &Path, vendor: Option<&str>, name: Option<&str>) -> uuid::Uuid {
    match (vendor, name) {
        (Some(vendor), Some(name)) => synthetic_uuid("voice", &[vendor, name]),
        _ => {
            let folder = bank
                .file_name()
                .and_then(|name| name.to_str())
                .unwrap_or_default();
            synthetic_uuid("voice-folder", &[folder])
        },
    }
}

/// Product id from the product folder's `meta.json` or from one of its revision
/// folders' `meta.json` files (whose `version_name` must match its folder).
pub(crate) fn bank_meta_id(bank: &Path, revisions: &[(PathBuf, VoiceRevision)]) -> Option<uuid::Uuid> {
    if let Some(id) = meta_json_id(bank, None) {
        return Some(id);
    }
    revisions
        .iter()
        .find_map(|(path, revision)| meta_json_id(path, Some(&revision.to_string())))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{SystemTime, UNIX_EPOCH};

    fn temp_dir(label: &str) -> PathBuf {
        let unique = SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_nanos();
        let dir = std::env::temp_dir().join(format!("rynthvx-identity-{label}-{unique}"));
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn synthetic_ids_are_stable_and_metadata_only() {
        let first = synthetic_uuid("voice", &[" AHS Co., Ltd. ", "Kasane Teto AI 2"]);
        let second = synthetic_uuid("voice", &["ahs co., ltd.", "kasane teto ai 2"]);
        assert_eq!(first, second);
        assert_ne!(first, synthetic_uuid("instrument", &["AHS Co., Ltd.", "Kasane Teto AI 2"]));
        assert_ne!(first, synthetic_uuid("voice", &["AHS Co., Ltd.", "Another Voice"]));
        assert_eq!(uuid::Uuid::parse_str(&first.to_string()).unwrap(), first);
        assert_eq!(first.get_version_num(), 8);
        assert_eq!(first.get_variant(), uuid::Variant::RFC4122);
    }

    #[test]
    fn meta_json_id_checks_the_revision_name() {
        let dir = temp_dir("meta");
        fs::write(
            dir.join("meta.json"),
            r#"{"id":"7618226c-3784-43f1-a36e-2c522359a75b","version_name":"201"}"#,
        )
        .unwrap();
        assert_eq!(
            meta_json_id(&dir, Some("201")).unwrap().to_string(),
            "7618226c-3784-43f1-a36e-2c522359a75b"
        );
        assert!(meta_json_id(&dir, Some("205")).is_none());
        assert!(meta_json_id(&dir, None).is_some());
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn loading_a_display_name_bank_resolves_the_catalog_identity() {
        let root = temp_dir("bank-load");
        let bank = root.join("Kasane Teto AI 2");
        let revision = bank.join("205");
        fs::create_dir_all(&revision).unwrap();
        fs::write(revision.join("model.dnni"), b"").unwrap();
        fs::write(
            revision.join("meta.json"),
            r#"{"id":"7618226c-3784-43f1-a36e-2c522359a75b","version_name":"205"}"#,
        )
        .unwrap();
        assert_eq!(
            bank_id(&bank).unwrap().to_string(),
            "7618226c-3784-43f1-a36e-2c522359a75b"
        );
        assert_eq!(
            fallback_bank_id(&bank, Some("AHS Co., Ltd."), Some("Kasane Teto AI 2")),
            synthetic_uuid("voice", &["AHS Co., Ltd.", "Kasane Teto AI 2"])
        );
        assert_eq!(
            fallback_bank_id(&bank, None, None),
            synthetic_uuid("voice-folder", &["Kasane Teto AI 2"])
        );

        // Canonical UUID banks keep their existing identity.
        let canonical = root
            .join("7618226c-3784-43f1-a36e-2c522359a75b")
            .join("205");
        fs::create_dir_all(&canonical).unwrap();
        assert_eq!(
            bank_id(canonical.parent().unwrap()).unwrap().to_string(),
            "7618226c-3784-43f1-a36e-2c522359a75b"
        );
        fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn revision_dirs_requires_revision_names_and_dnni_files() {
        let bank = temp_dir("bank");
        for name in ["201", "205", "notes"] {
            fs::create_dir_all(bank.join(name)).unwrap();
            fs::write(bank.join(name).join("model.dnni"), b"").unwrap();
        }
        fs::create_dir_all(bank.join("206")).unwrap();
        let found: Vec<_> = revision_dirs(&bank)
            .into_iter()
            .map(|(_, revision)| revision.to_string())
            .collect();
        assert_eq!(found, ["201", "205"]);
        fs::remove_dir_all(&bank).unwrap();
    }

    #[test]
    fn bank_meta_id_falls_back_to_a_matching_revision() {
        let bank = temp_dir("bank-meta");
        let rev = bank.join("205");
        fs::create_dir_all(&rev).unwrap();
        fs::write(
            rev.join("meta.json"),
            r#"{"id":"7618226c-3784-43f1-a36e-2c522359a75b","version_name":"205"}"#,
        )
        .unwrap();
        let revisions = vec![(rev, "205".parse().unwrap())];
        assert_eq!(
            bank_meta_id(&bank, &revisions).unwrap().to_string(),
            "7618226c-3784-43f1-a36e-2c522359a75b"
        );
        fs::remove_dir_all(&bank).unwrap();
    }
}
