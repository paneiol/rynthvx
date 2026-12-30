mod dnni;
mod identity;
pub(crate) use identity::bank_id;
mod artwork;
pub(super) mod metadata;
mod nofs;
mod resource;
mod flat;
mod names;
mod product;
pub use product::VoiceProductKey;

use std::{
    fs,
    path::{Path, PathBuf},
};

use rayon::prelude::*;
use serde::{Deserialize, Serialize};

use super::{Result, VoiceFamily, VoiceRevision};
use metadata::MetadataIndex;
pub use artwork::VoiceArtwork;

#[derive(Clone, Debug, Serialize, Deserialize)]
pub enum VoiceAvailability {

    Loadable,
    IndependentTiming,
    Unsupported(String),
}

impl VoiceAvailability {
    pub fn is_loadable(&self) -> bool {
        matches!(self, Self::Loadable | Self::IndependentTiming)
    }

    /// Preference between copies of the same product revision: a
    /// self-contained bank beats one that needs shared timing models,
    /// which beats a broken copy.
    pub fn preference(&self) -> u8 {
        match self {
            Self::Loadable => 2,
            Self::IndependentTiming => 1,
            Self::Unsupported(_) => 0,
        }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct VoiceCatalogEntry {
    pub configuration: Option<super::config::VoiceConfiguration>,
    pub database_id: String,
    pub revision: VoiceRevision,
    pub model_version: Option<u8>,
    pub family: Option<VoiceFamily>,
    pub directory: PathBuf,
    pub display_name: String,
    pub vendor: String,
    #[serde(default, skip_serializing_if = "std::collections::BTreeMap::is_empty")]
    pub localized_names: std::collections::BTreeMap<String, String>,
    #[serde(default, skip_serializing_if = "std::collections::BTreeMap::is_empty")]
    pub localized_vendors: std::collections::BTreeMap<String, String>,
    pub genres: Vec<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub gender: Option<String>,
    pub pitch_range: Option<String>,
    pub languages: Vec<String>,
    pub icon: Option<VoiceArtwork>,
    pub portrait: Option<VoiceArtwork>,
    pub availability: VoiceAvailability,
}

impl VoiceCatalogEntry {
    pub fn localized_display_name(&self) -> &str {
        self.localized_names.get(crate::i18n::language().key()).map_or(self.display_name.as_str(), String::as_str)
    }
    pub fn localized_vendor(&self) -> &str {
        self.localized_vendors.get(crate::i18n::language().key()).map_or(self.vendor.as_str(), String::as_str)
    }
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct VoiceCatalog {
    pub entries: Vec<VoiceCatalogEntry>,
    pub warnings: Vec<String>,
}

impl VoiceCatalog {

    pub fn scan(root: &Path) -> Result<Self> {
        let mut catalog = Self::scan_raw(root)?;
        names::localize(root, &mut catalog);
        Ok(catalog)
    }

    fn scan_raw(root: &Path) -> Result<Self> {
        let selected = root.canonicalize()?;
        let root = selected.as_path();
        let mut catalog = Self::default();
        if super::standard::is_profile(root) {
            catalog.entries.push(super::standard::StdVoice::load(root)?.catalog_entry());
            return Ok(catalog);
        }
        if let Some((entry, warnings)) = super::standard::native_entry(root)? {
            catalog.entries.push(entry);
            catalog.warnings.extend(warnings);
            return Ok(catalog);
        }
        if let Some((entries, warnings)) = super::vocaloid7::native_entries(root)? {
            catalog.entries.extend(entries);
            catalog.warnings.extend(warnings);
            return Ok(catalog);
        }
        if let Some((entries, warnings)) = super::vocaloid6::native_entries(root)? {
            catalog.entries.extend(entries);
            catalog.warnings.extend(warnings);
            return Ok(catalog);
        }
        let manifest = if root.is_dir() { root.join("manifest.json") } else { root.to_owned() };
        if super::materialized_flat::is_manifest(&manifest) {
            catalog.entries.push(flat::entry(&manifest)?);
            return Ok(catalog);
        }
        if super::nofs::is_file(root) {
            bank_entry(root, &mut catalog)?;
            return Ok(catalog);
        }
        if let Some(version) = revision_number(root)
            && let Some(parent) = root.parent()
        {
            if let Some(id) = parent
                .file_name()
                .and_then(|name| name.to_str())
                .and_then(|name| uuid::Uuid::parse_str(name).ok())
            {
                let metadata = MetadataIndex::load(parent.parent().unwrap_or(parent));
                catalog.entries.extend(dnni::revision(
                    root.to_owned(),
                    Some(id),
                    version,
                    &metadata,
                ));
                return Ok(catalog);
            }
            if !crate::synthesis::library_identity::revision_dirs(parent).is_empty() {
                let metadata = MetadataIndex::load(parent.parent().unwrap_or(parent));
                catalog.entries.extend(dnni::display_entry(
                    parent,
                    root,
                    version,
                    &metadata,
                ));
                return Ok(catalog);
            }
        }
        if let Some(id) = bank_id(root) {
            let metadata = MetadataIndex::load(root.parent().unwrap_or(root));
            dnni::scan(root, id, &mut catalog, &metadata)?;
            if !catalog.entries.is_empty() {
                return Ok(catalog);
            }
        }
        // A product folder named after the voice (`Kasane Teto AI 2/{201,205}`).
        if !crate::synthesis::library_identity::revision_dirs(root).is_empty() {
            let metadata = MetadataIndex::load(root.parent().unwrap_or(root));
            dnni::scan_display(root, &mut catalog, &metadata);
            return Ok(catalog);
        }
        for path in super::nofs::paths(root)? {
            bank_entry(&path, &mut catalog)?;
        }
        nofs::group_numbered(&mut catalog.entries);
        let metadata = MetadataIndex::load(root);
        let subdirs = child_dirs(root)?;
        const MAX_CONTAINER_DEPTH: usize = 4;
        let results: Vec<_> = subdirs
            .par_iter()
            .with_min_len(8)
            .map(|path| {
                // A category is a container even if it contains a manifest or
                // other bank files alongside the individual singer folders.
                let category = path.file_name().is_some_and(|name| {
                    crate::synthesis::install::Kind::VOICES.iter()
                        .any(|kind| name.eq_ignore_ascii_case(kind.label()))
                });
                if category {
                    scan_container(path, &metadata, MAX_CONTAINER_DEPTH + 1, VoiceCatalog::default())
                } else {
                    scan_bank(path, &metadata, MAX_CONTAINER_DEPTH)
                }
            })
            .collect();
        for found in results {
            catalog.entries.extend(found.entries);
            catalog.warnings.extend(found.warnings);
        }
        // Copies of one revision inside a single root (for example a product
        // folder next to a UUID folder): keep the best copy instead of
        // disabling all of them.
        catalog.entries.sort_by(|left, right| {
            left.database_id
                .cmp(&right.database_id)
                .then_with(|| left.revision.cmp(&right.revision))
                .then_with(|| {
                    right
                        .availability
                        .preference()
                        .cmp(&left.availability.preference())
                })
                .then_with(|| left.directory.cmp(&right.directory))
        });
        catalog.entries.dedup_by(|later, kept| {
            kept.database_id == later.database_id && kept.revision == later.revision
        });
        catalog.entries.sort_by(|left, right| {
            left.display_name.to_lowercase()
                .cmp(&right.display_name.to_lowercase())
                .then_with(||left.display_name.cmp(&right.display_name))
                .then_with(|| left.database_id.cmp(&right.database_id))
                .then_with(|| right.revision.cmp(&left.revision))
        });
        Ok(catalog)
    }
}

fn should_skip_dir(path: &Path) -> bool {
    let Some(name) = path.file_name().and_then(|n| n.to_str()) else {
        return true;
    };
    name.starts_with('.')
        || name.eq_ignore_ascii_case("models")
        || name.eq_ignore_ascii_case("translations")
        || name.eq_ignore_ascii_case("meta")
        || name.eq_ignore_ascii_case("scripts")
        || name.eq_ignore_ascii_case("lua")
        || name.eq_ignore_ascii_case("plugins")
        || name.to_ascii_lowercase().starts_with("clf-data")
        || name.ends_with(".disabled")
}

fn child_dirs(root: &Path) -> std::io::Result<Vec<PathBuf>> {
    let mut dirs = Vec::new();
    for entry in fs::read_dir(root)? {
        let entry = entry?;
        if entry.file_type()?.is_dir() {
            let path = entry.path();
            if !should_skip_dir(&path) {
                dirs.push(path);
            }
        }
    }
    Ok(dirs)
}

fn scan_bank(path: &Path, metadata: &MetadataIndex, remaining: usize) -> VoiceCatalog {
    let mut catalog = VoiceCatalog::default();
    if super::standard::is_profile(path) {
        match super::standard::StdVoice::load(path) {
            Ok(voice) => catalog.entries.push(voice.catalog_entry()),
            Err(error) => catalog.warnings.push(error.to_string()),
        }
        return catalog;
    }
    match super::standard::native_entry(path) {
        Ok(Some((entry, warnings))) => {
            catalog.entries.push(entry);
            catalog.warnings.extend(warnings);
            return catalog;
        }
        Ok(None) => {}
        Err(error) => {
            catalog.warnings.push(format!("{}: {error}", path.display()));
            return catalog;
        }
    }
    match super::vocaloid7::native_entries(path) {
        Ok(Some((entries, warnings))) => {
            catalog.entries.extend(entries);
            catalog.warnings.extend(warnings);
            return catalog;
        }
        Ok(None) => {}
        Err(error) => {
            catalog.warnings.push(format!("{}: {error}", path.display()));
            return catalog;
        }
    }
    match super::vocaloid6::native_entries(path) {
        Ok(Some((entries, warnings))) => {
            catalog.entries.extend(entries);
            catalog.warnings.extend(warnings);
            return catalog;
        }
        Ok(None) => {}
        Err(error) => {
            catalog.warnings.push(format!("{}: {error}", path.display()));
            return catalog;
        }
    }
    let manifest = path.join("manifest.json");
    if super::materialized_flat::is_manifest(&manifest) {
        match flat::entry(&manifest) {
            Ok(entry) => catalog.entries.push(entry),
            Err(error) => catalog.warnings.push(error.to_string()),
        }
        return catalog;
    }
    if let Some(database_id) = bank_id(path)
    {
        if let Err(error) = dnni::scan(path, database_id, &mut catalog, metadata) {
            catalog.warnings.push(format!("{}: {error}", path.display()));
        }
        if !catalog.entries.is_empty() {
            return catalog;
        }
    } else if !crate::synthesis::library_identity::revision_dirs(path).is_empty() {
        dnni::scan_display(path, &mut catalog, metadata);
        if !catalog.entries.is_empty() {
            return catalog;
        }
    }
    scan_container(path, metadata, remaining, catalog)
}

fn revision_number(path: &Path) -> Option<VoiceRevision> {
    path.file_name()
        .and_then(|name| name.to_str())
        .and_then(|name| name.parse::<VoiceRevision>().ok())
}

fn scan_container(
    path: &Path,
    metadata: &MetadataIndex,
    remaining: usize,
    mut catalog: VoiceCatalog,
) -> VoiceCatalog {
    // Loose NOFS files and singer subfolders can coexist in one library.
    match super::nofs::paths(path) {
        Ok(paths) => {
            for path in paths {
                if let Err(error) = bank_entry(&path, &mut catalog) {
                    catalog.warnings.push(format!("{}: {error}", path.display()));
                }
            }
        }
        Err(error) => catalog.warnings.push(format!("Cannot read directory {}: {error}", path.display())),
    }
    nofs::group_numbered(&mut catalog.entries);
    if remaining == 0 {
        return catalog;
    }
    match child_dirs(path) {
        Ok(subdirs) => {
            let local_metadata = MetadataIndex::load(path);
            let child_metadata = if local_metadata.is_empty() { metadata } else { &local_metadata };
            if subdirs.len() >= 4 {
                let nested: Vec<_> = subdirs
                    .par_iter()
                    .with_min_len(4)
                    .map(|subdir| scan_bank(subdir, child_metadata, remaining - 1))
                    .collect();
                for found in nested {
                    catalog.entries.extend(found.entries);
                    catalog.warnings.extend(found.warnings);
                }
            } else {
                for subdir in subdirs {
                    let found = scan_bank(&subdir, child_metadata, remaining - 1);
                    catalog.entries.extend(found.entries);
                    catalog.warnings.extend(found.warnings);
                }
            }
        }
        Err(error) => catalog.warnings.push(format!("Cannot read directory {}: {error}", path.display())),
    }
    catalog
}

/// Direct folder loads have no requested revision. Only choose automatically
/// when all files belong to one product and the latest usable revision is unique.
pub(super) fn preferred_nofs(paths: &[PathBuf]) -> Result<PathBuf> {
    let mut catalog = VoiceCatalog::default();
    for path in paths {
        bank_entry(path, &mut catalog)?;
    }
    nofs::group_numbered(&mut catalog.entries);
    let entries = &catalog.entries;
    let selected = entries.iter()
        .filter(|entry| entry.availability.is_loadable())
        .max_by_key(|entry| entry.revision)
        .ok_or_else(|| super::VoiceError::new("No supported NOFS revision in this directory"))?;
    let product = selected.product_key();
    if entries.iter().any(|entry| entry.product_key() != product)
        || entries.iter().filter(|entry| entry.revision == selected.revision).count() != 1
    {
        return Err(super::VoiceError::new(
            "The SV1 directory contains multiple voices; select an exact revision from the voice list",
        ));
    }
    Ok(selected.directory.clone())
}

fn bank_entry(path:&Path,catalog:&mut VoiceCatalog)->Result<()> {
    match super::standard::native_entry(path)? {
        Some((entry,warnings))=>{catalog.entries.push(entry);catalog.warnings.extend(warnings);},
        None=>catalog.entries.push(nofs::entry(path)?),
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{SystemTime, UNIX_EPOCH};

    #[test]
    fn scans_nested_flat_banks_inside_single_parent_folder_and_skips_models() {
        let unique = SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_nanos();
        let root = std::env::temp_dir().join(format!("rynthvx-nested-scan-{unique}"));
        let flat_bank = root.join("R2 AI Flat").join("Test Singer");
        let models = root.join("models");
        fs::create_dir_all(&flat_bank).unwrap();
        fs::create_dir_all(&models).unwrap();
        fs::write(
            flat_bank.join("info.nofs"),
            r#"{"name":"Test Singer","version":"100","vendor":"Test","language":"english"}"#,
        )
        .unwrap();
        fs::write(models.join("dummy.dnni"), b"not-a-bank").unwrap();

        let catalog = VoiceCatalog::scan(&root).unwrap();
        let _ = fs::remove_dir_all(&root);
        assert_eq!(catalog.entries.len(), 1);
        assert_eq!(catalog.entries[0].display_name, "Test Singer");
    }

    fn display_bank_root(label: &str) -> PathBuf {
        let unique = SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_nanos();
        let root = std::env::temp_dir().join(format!("rynthvx-display-bank-{label}-{unique}"));
        fs::create_dir_all(&root).unwrap();
        root
    }

    #[test]
    fn display_name_voice_bank_recovers_id_from_meta_and_shares_it() {
        let root = display_bank_root("meta");
        let category = root.join("R3 AI 2");
        let bank = category.join("Kasane Teto AI 2");
        fs::create_dir_all(bank.join("201")).unwrap();
        fs::create_dir_all(bank.join("205")).unwrap();
        fs::write(bank.join("201/model.dnni"), b"dummy").unwrap();
        fs::write(bank.join("205/model.dnni"), b"dummy").unwrap();
        fs::write(
            bank.join("201/meta.json"),
            r#"{"id":"7618226c-3784-43f1-a36e-2c522359a75b","name":"Kasane Teto AI 2","version_name":"201"}"#,
        )
        .unwrap();

        let catalog = VoiceCatalog::scan(&category).unwrap();
        assert_eq!(catalog.entries.len(), 2);
        let mut found: Vec<_> = catalog
            .entries
            .iter()
            .map(|entry| (entry.revision.to_string(), entry.database_id.clone()))
            .collect();
        found.sort();
        assert_eq!(
            found,
            [
                ("201".to_owned(), "7618226c-3784-43f1-a36e-2c522359a75b".to_owned()),
                ("205".to_owned(), "7618226c-3784-43f1-a36e-2c522359a75b".to_owned()),
            ]
        );

        // Scanning the product folder or one revision directly yields the same id.
        let whole_bank = VoiceCatalog::scan(&bank).unwrap();
        assert_eq!(whole_bank.entries.len(), 2);
        assert!(whole_bank
            .entries
            .iter()
            .all(|entry| entry.database_id == "7618226c-3784-43f1-a36e-2c522359a75b"));
        let single = VoiceCatalog::scan(&bank.join("205")).unwrap();
        assert_eq!(single.entries.len(), 1);
        assert_eq!(single.entries[0].database_id, "7618226c-3784-43f1-a36e-2c522359a75b");
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn display_name_voice_bank_without_meta_gets_a_stable_synthetic_id() {
        let root = display_bank_root("synthetic");
        let bank = root.join("Some Voice");
        fs::create_dir_all(bank.join("201")).unwrap();
        fs::create_dir_all(bank.join("205")).unwrap();
        fs::write(bank.join("201/model.dnni"), b"dummy").unwrap();
        fs::write(bank.join("205/model.dnni"), b"dummy").unwrap();

        let first = VoiceCatalog::scan(&bank).unwrap();
        let second = VoiceCatalog::scan(&root).unwrap();
        assert_eq!(first.entries.len(), 2);
        assert_eq!(second.entries.len(), 2);
        let id = &first.entries[0].database_id;
        assert!(uuid::Uuid::parse_str(id).is_ok());
        assert!(first.entries.iter().all(|entry| &entry.database_id == id));
        let ids: std::collections::BTreeSet<_> =
            second.entries.iter().map(|entry| entry.database_id.clone()).collect();
        assert_eq!(ids.len(), 1);
        assert!(ids.contains(id));
        let _ = fs::remove_dir_all(&root);
    }
}
