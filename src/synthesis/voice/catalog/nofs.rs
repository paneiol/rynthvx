use std::path::Path;

use super::{VoiceAvailability, VoiceCatalogEntry};
use crate::synthesis::voice::{Result, VoiceFamily, VoiceRevision, nofs};

pub(super) fn entry(path: &Path) -> Result<VoiceCatalogEntry> {
    let icon_path = path
        .parent()
        .map(|directory| directory.join("profile.png"))
        .filter(|path| path.is_file());
    let mut entry = VoiceCatalogEntry {
        configuration: None,
        database_id: nofs::database_id(path)?,
        revision: nofs::filename_revision(path).unwrap_or(VoiceRevision::release(0)),
        model_version: Some(1),
        family: Some(VoiceFamily::Sv1),
        directory: path.to_owned(),
        display_name: path
            .parent()
            .and_then(Path::file_name)
            .unwrap_or_default()
            .to_string_lossy()
            .into_owned(),
        vendor: String::new(),
        localized_names: Default::default(),
        localized_vendors: Default::default(),
        genres: Vec::new(),
        gender: None,
        pitch_range: None,
        languages: Vec::new(),
        icon: icon_path.and_then(|path| super::VoiceArtwork::from_file(path).ok()),
        portrait: path
            .parent()
            .map(|directory| directory.join("background.png"))
            .filter(|path| path.is_file())
            .and_then(|path| super::VoiceArtwork::from_file(path).ok()),
        availability: VoiceAvailability::Loadable,
    };
    if crate::synthesis::voice::flat::is_profile(path) {
        return match super::flat::profile_entry(path) {
            Ok(value) => Ok(value),
            Err(error) => {
                entry.database_id = entry.database_id.replacen("sv1:", "flat:", 1);
                entry.availability = VoiceAvailability::Unsupported(error.to_string());
                Ok(entry)
            }
        };
    }
    let description = nofs::NofsArchive::open(path).and_then(|mut archive| {
        let fields = nofs::metadata(&mut archive)?;
        if let Some(revision) = fields.get(".version").and_then(|v| v.parse().ok()) {
            entry.revision = revision;
        }
        if let Some(name) = fields.get(".name").filter(|v| !v.is_empty()) {
            entry.display_name.clone_from(name);
        }
        if let Some(vendor) = fields.get(".vendor") {
            entry.vendor.clone_from(vendor);
        }
        if let Some(language) = fields.get(".language").filter(|v| !v.is_empty()) {
            entry.languages.push(language.clone());
        }
        nofs::describe_with_metadata(&mut archive, fields)
    });
    if let Err(error) = description {
        entry.availability = VoiceAvailability::Unsupported(error.to_string());
    }
    Ok(entry)
}

/// A damaged numbered archive may have no readable metadata. Group it with
/// its siblings only if the directory identifies a single R2 AI product.
pub(super) fn group_numbered(entries: &mut [VoiceCatalogEntry]) {
    let mut siblings = entries.iter().filter(|entry| {
        entry.family == Some(VoiceFamily::Sv1)
            && entry.database_id.starts_with("sv1:")
            && !entry.vendor.is_empty()
    });
    let Some(first) = siblings.next() else { return };
    if siblings.any(|entry| entry.product_key() != first.product_key()) {
        return;
    }
    let name = first.display_name.clone();
    let vendor = first.vendor.clone();
    for entry in entries {
        if entry.vendor.is_empty()
            && entry.database_id.starts_with("sv1:")
            && nofs::filename_revision(&entry.directory).is_some()
        {
            entry.display_name.clone_from(&name);
            entry.vendor.clone_from(&vendor);
        }
    }
}
