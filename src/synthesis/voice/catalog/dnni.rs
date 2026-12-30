use super::{
    VoiceAvailability, VoiceCatalog, VoiceCatalogEntry, metadata::MetadataIndex, resource,
};
use crate::synthesis::voice::{Result, VoiceFamily, VoiceRevision, format::FormatContext};
use std::{
    fs,
    path::{Path, PathBuf},
};

pub(super) fn scan(
    database: &Path,
    database_id: uuid::Uuid,
    catalog: &mut VoiceCatalog,
    metadata: &MetadataIndex,
) -> Result<()> {
    let revisions = match fs::read_dir(database) {
        Ok(revisions) => revisions,
        Err(error) => {
            catalog
                .warnings
                .push(format!("Could not read voice {database_id}: {error}"));
            return Ok(());
        }
    };
    for revision in revisions {
        let revision = revision?;
        if !revision.file_type()?.is_dir() {
            continue;
        }
        let Ok(version) = revision
            .file_name()
            .to_string_lossy()
            .parse::<VoiceRevision>()
        else {
            continue;
        };
        catalog.entries.extend(self::revision(
            revision.path(),
            Some(database_id),
            version,
            metadata,
        ));
    }
    Ok(())
}

/// Scans a product folder named after the voice (not a UUID). The identity is
/// taken from `meta.json` when present, otherwise derived from the DNNI
/// configuration, and shared by every revision in the folder.
pub(super) fn scan_display(
    database: &Path,
    catalog: &mut VoiceCatalog,
    metadata: &MetadataIndex,
) {
    let revisions = crate::synthesis::library_identity::revision_dirs(database);
    if revisions.is_empty() {
        return;
    }
    let mut resolved = crate::synthesis::library_identity::bank_meta_id(database, &revisions);
    let mut entries = Vec::new();
    for (path, version) in &revisions {
        let entry = self::revision(path.clone(), resolved, *version, metadata);
        if resolved.is_none()
            && let Some(entry) = &entry
            && entry.family.is_some()
        {
            resolved = entry.database_id.parse::<uuid::Uuid>().ok();
        }
        entries.extend(entry);
    }
    let chosen = resolved.unwrap_or_else(|| display_folder_id(database));
    for entry in &mut entries {
        entry.database_id = chosen.to_string();
    }
    catalog.entries.extend(entries);
}

/// Scans one revision folder of a display-name voice product.
pub(super) fn display_entry(
    bank: &Path,
    directory: &Path,
    version: VoiceRevision,
    metadata: &MetadataIndex,
) -> Option<VoiceCatalogEntry> {
    let revisions = crate::synthesis::library_identity::revision_dirs(bank);
    let mut resolved = crate::synthesis::library_identity::bank_meta_id(bank, &revisions);
    let mut entry = self::revision(directory.to_owned(), resolved, version, metadata)?;
    if resolved.is_none() && entry.family.is_some() {
        resolved = entry.database_id.parse::<uuid::Uuid>().ok();
    }
    entry.database_id = resolved.unwrap_or_else(|| display_folder_id(bank)).to_string();
    Some(entry)
}

fn display_folder_id(bank: &Path) -> uuid::Uuid {
    let name = bank
        .file_name()
        .and_then(|name| name.to_str())
        .unwrap_or_default();
    crate::synthesis::library_identity::synthetic_uuid("voice-folder", &[name])
}

pub(super) fn revision(
    directory: PathBuf,
    database_id: Option<uuid::Uuid>,
    version: VoiceRevision,
    metadata: &MetadataIndex,
) -> Option<VoiceCatalogEntry> {
    if crate::synthesis::dnni_kind::instrument_directory(&directory) {
        return None;
    }
    let mut entry = VoiceCatalogEntry {
        configuration: None,
        database_id: database_id.map(|id| id.to_string()).unwrap_or_default(),
        revision: version,
        model_version: None,
        family: None,
        directory,
        display_name: database_id.map(|id| id.to_string()).unwrap_or_default(),
        vendor: String::new(),
        localized_names: Default::default(),
        localized_vendors: Default::default(),
        genres: Vec::new(),
        gender: None,
        pitch_range: None,
        languages: Vec::new(),
        icon: None,
        portrait: None,
        availability: VoiceAvailability::Loadable,
    };
    match resource::configuration(&entry.directory, &FormatContext::dnni_v3()) {
        Ok(configuration) => {
            entry.configuration = Some(configuration.metadata);
            entry.model_version = Some(configuration.model_version);
            let family = if configuration.model_version == 1 {
                VoiceFamily::Sv2Compatible
            } else {
                VoiceFamily::Sv2
            };
            entry.family = Some(family);
            let missing = configuration.models.missing(configuration.model_version);
            if configuration.version.parse::<VoiceRevision>().ok() != Some(version) {
                entry.availability =
                    VoiceAvailability::Unsupported("Voice configuration revision does not match its directory revision".to_owned());
            } else if missing == ["Duration"] {
                use crate::synthesis::duration_models;
                // Do not load the whole bank here (its single .dnni is often
                // 100+ MB) just to test a shared duration model. That made
                // scanning libraries of many voices over an external disk
                // read gigabytes and take minutes. The voice loader runs the
                // exact compatibility check when the voice is actually used
                // and copies the matching shared model then.
                let provider_installed = duration_models::module_path().is_ok();
                entry.availability = if duration_models::has_shared_files()
                    || (family == VoiceFamily::Sv2Compatible && provider_installed)
                {
                    VoiceAvailability::Loadable
                } else if configuration.model_version == 2 && provider_installed {
                    VoiceAvailability::IndependentTiming
                } else {
                    VoiceAvailability::Unsupported(duration_models::MISSING.to_owned())
                };
            } else if !missing.is_empty() {
                entry.availability = VoiceAvailability::Unsupported(format!(
                    "Local {} model is missing; the installed files cannot synthesize on this device",
                    missing.join("、")
                ));
            }
            entry.display_name = configuration.name;
            entry.vendor = configuration.vendor;
            if database_id.is_none() {
                entry.database_id = crate::synthesis::library_identity::synthetic_uuid(
                    "voice",
                    &[&entry.vendor, &entry.display_name],
                )
                .to_string();
            }
            entry.languages = configuration.languages;
            entry.icon = configuration.icon;
            entry.portrait = configuration.portrait;
            if let Some(display) = metadata.lookup(&entry.display_name, &entry.vendor) {
                entry.genres.clone_from(&display.genres);
                entry.gender.clone_from(&display.gender);
                entry.pitch_range.clone_from(&display.pitch_range);

                if !display.languages.is_empty() {
                    entry.languages.clone_from(&display.languages);
                }
                if entry.icon.is_none() {
                    entry.icon = display
                        .icon_path
                        .clone()
                        .and_then(|path| super::VoiceArtwork::from_file(path).ok());
                }
            }
        }
        Err(error) => {
            entry.availability = VoiceAvailability::Unsupported(error.to_string());
            if database_id.is_none() {
                let folder = entry
                    .directory
                    .parent()
                    .and_then(Path::file_name)
                    .and_then(|name| name.to_str())
                    .unwrap_or_default()
                    .to_owned();
                entry.database_id = crate::synthesis::library_identity::synthetic_uuid(
                    "voice-folder",
                    &[&folder],
                )
                .to_string();
            }
        }
    }
    Some(entry)
}
