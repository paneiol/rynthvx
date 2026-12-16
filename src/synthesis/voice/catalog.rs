mod dnni;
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
use serde::Serialize;

use super::{Result, VoiceFamily, VoiceRevision};
use metadata::MetadataIndex;
pub use artwork::VoiceArtwork;

#[derive(Clone, Debug, Serialize)]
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

#[derive(Clone, Debug, Serialize)]
pub struct VoiceCatalogEntry {
    pub configuration: Option<super::config::VoiceConfiguration>,
    pub database_id: String,
    pub revision: VoiceRevision,
    pub model_version: Option<u8>,
    pub family: Option<VoiceFamily>,
    pub directory: PathBuf,
    pub display_name: String,
    pub vendor: String,
    #[serde(skip)]
    pub localized_names: std::collections::BTreeMap<String, String>,
    #[serde(skip)]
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

#[derive(Clone, Debug, Default, Serialize)]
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

    /// Collapse copies of the same voicebank product and `revision` found
    /// in several scan roots to a single entry. Copies can carry different
    /// database ids (a managed-library copy next to its source, an SV2
    /// revision installed separately, ...), so the key is the product key,
    /// not the database id alone.
    ///
    /// The most self-contained loadable copy wins (scan roots are ordered:
    /// managed library first, then user sources in the order added, and
    /// equal copies keep the earliest). A broken copy never shadows a
    /// later loadable one; if every copy is unsupported, the first is kept
    /// so the failure stays visible. Winners keep their relative scan
    /// order. Different revisions are different editions and are kept.
    pub fn dedup_entries(entries: Vec<VoiceCatalogEntry>) -> Vec<VoiceCatalogEntry> {
        use std::collections::{HashMap, HashSet};
        let mut best: HashMap<(VoiceProductKey, VoiceRevision), usize> = HashMap::new();
        for (index, entry) in entries.iter().enumerate() {
            let key = (entry.product_key(), entry.revision);
            match best.get(&key) {
                None => {
                    best.insert(key, index);
                }
                Some(&current)
                    if entry.availability.preference()
                        > entries[current].availability.preference() =>
                {
                    best.insert(key, index);
                }
                Some(_) => {}
            }
        }
        let winners: HashSet<usize> = best.into_values().collect();
        entries
            .into_iter()
            .enumerate()
            .filter(|(index, _)| winners.contains(index))
            .map(|(_, entry)| entry)
            .collect()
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
        let manifest = if root.is_dir() { root.join("manifest.json") } else { root.to_owned() };
        if super::materialized_flat::is_manifest(&manifest) {
            catalog.entries.push(flat::entry(&manifest)?);
            return Ok(catalog);
        }
        if super::nofs::is_file(root) {
            bank_entry(root, &mut catalog)?;
            return Ok(catalog);
        }
        if let Some(parent) = root.parent()
            && let Some(version) = root.file_name().and_then(|name| name.to_str())
                .and_then(|name| name.parse::<VoiceRevision>().ok())
            && let Some(id) = parent.file_name().and_then(|name| name.to_str())
                .and_then(|name| uuid::Uuid::parse_str(name).ok())
        {
            let metadata = MetadataIndex::load(parent.parent().unwrap_or(parent));
            catalog.entries.extend(dnni::revision(root.to_owned(), id, version, &metadata));
            return Ok(catalog);
        }
        if let Some(id) = root.file_name().and_then(|n| n.to_str()).and_then(|n| uuid::Uuid::parse_str(n).ok()) {
            let metadata = MetadataIndex::load(root.parent().unwrap_or(root));
            dnni::scan(root, id, &mut catalog, &metadata)?;
            if !catalog.entries.is_empty() {
                return Ok(catalog);
            }
        }
        for path in super::nofs::paths(root)? {
            bank_entry(&path, &mut catalog)?;
        }
        let metadata = MetadataIndex::load(root);
        let subdirs = child_dirs(root)?;
        const MAX_CONTAINER_DEPTH: usize = 4;
        let results: Vec<_> = subdirs
            .par_iter()
            .with_min_len(8)
            .map(|path| {
                // A library category is a scan root in its own right. A copied
                // Flat data tree can use all four levels before the singer folder.
                let category = path.file_name().is_some_and(|name| {
                    crate::synthesis::install::Kind::VOICES.iter()
                        .any(|kind| name.eq_ignore_ascii_case(kind.label()))
                });
                scan_bank(path, &metadata, MAX_CONTAINER_DEPTH + usize::from(category))
            })
            .collect();
        for found in results {
            catalog.entries.extend(found.entries);
            catalog.warnings.extend(found.warnings);
        }
        let mut counts = std::collections::BTreeMap::new();
        for entry in &catalog.entries {
            *counts
                .entry((entry.database_id.clone(), entry.revision))
                .or_insert(0usize) += 1;
        }
        for entry in &mut catalog.entries {
            if counts[&(entry.database_id.clone(), entry.revision)] > 1 {
                entry.availability = VoiceAvailability::Unsupported(
                    "Multiple files have the same voice revision; remove duplicates and refresh".to_owned(),
                );
            }
        }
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
    let manifest = path.join("manifest.json");
    if super::materialized_flat::is_manifest(&manifest) {
        match flat::entry(&manifest) {
            Ok(entry) => catalog.entries.push(entry),
            Err(error) => catalog.warnings.push(error.to_string()),
        }
        return catalog;
    }
    if let Some(database_id) = path
        .file_name()
        .and_then(|name| name.to_str())
        .and_then(|name| uuid::Uuid::parse_str(name).ok())
    {
        if let Err(error) = dnni::scan(path, database_id, &mut catalog, metadata) {
            catalog.warnings.push(format!("{}: {error}", path.display()));
        }
        if !catalog.entries.is_empty() {
            return catalog;
        }
    }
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

    fn dedup_entry(id: &str, revision: &str, directory: &str, loadable: bool) -> VoiceCatalogEntry {
        VoiceCatalogEntry {
            configuration: None,
            database_id: id.to_owned(),
            revision: revision.parse().unwrap(),
            model_version: None,
            family: None,
            directory: PathBuf::from(directory),
            display_name: id.to_owned(),
            vendor: String::new(),
            localized_names: Default::default(),
            localized_vendors: Default::default(),
            genres: Vec::new(),
            gender: None,
            pitch_range: None,
            languages: Vec::new(),
            icon: None,
            portrait: None,
            availability: if loadable {
                VoiceAvailability::Loadable
            } else {
                VoiceAvailability::Unsupported("broken".into())
            },
        }
    }

    #[test]
    fn dedup_keeps_first_loadable_copy_and_each_revision() {
        let entries = VoiceCatalog::dedup_entries(vec![
            dedup_entry("bank-a", "205", "first-source/bank-a/205", true),
            dedup_entry("bank-a", "205", "second-source/bank-a/205", true),
            dedup_entry("bank-a", "201", "first-source/bank-a/201", true),
            dedup_entry("bank-b", "205", "first-source/bank-b/205", true),
        ]);
        // Vec order is scan order (caller's root order): the first copy wins,
        // the other revision and the other bank are kept as separate entries.
        let kept: Vec<_> = entries
            .iter()
            .map(|e| (e.database_id.clone(), e.revision.to_string(), e.directory.to_string_lossy().into_owned()))
            .collect();
        assert_eq!(
            kept,
            [
                ("bank-a".to_owned(), "205".to_owned(), "first-source/bank-a/205".to_owned()),
                ("bank-a".to_owned(), "201".to_owned(), "first-source/bank-a/201".to_owned()),
                ("bank-b".to_owned(), "205".to_owned(), "first-source/bank-b/205".to_owned()),
            ]
        );
    }

    #[test]
    fn dedup_skips_broken_copy_when_a_loadable_one_exists() {
        let entries = VoiceCatalog::dedup_entries(vec![
            dedup_entry("bank-a", "205", "broken/bank-a/205", false),
            dedup_entry("bank-a", "205", "working/bank-a/205", true),
        ]);
        assert_eq!(entries.len(), 1);
        assert_eq!(entries[0].directory, PathBuf::from("working/bank-a/205"));
        assert!(entries[0].availability.is_loadable());

        // Every copy broken: keep the first so the failure stays visible.
        let entries = VoiceCatalog::dedup_entries(vec![
            dedup_entry("bank-a", "205", "broken-1/bank-a/205", false),
            dedup_entry("bank-a", "205", "broken-2/bank-a/205", false),
        ]);
        assert_eq!(entries.len(), 1);
        assert_eq!(entries[0].directory, PathBuf::from("broken-1/bank-a/205"));
    }

    #[test]
    fn dedup_collapses_sv2_copies_with_different_database_ids() {
        fn sv2(id: &str, revision: &str, directory: &str, availability: VoiceAvailability) -> VoiceCatalogEntry {
            let mut entry = dedup_entry(id, revision, directory, true);
            entry.family = Some(super::super::VoiceFamily::Sv2);
            entry.display_name = "Kasane Teto AI 2".to_owned();
            entry.vendor = "AHS Co., Ltd.".to_owned();
            entry.availability = availability;
            entry
        }
        // The 201 bank is installed twice under different database ids (one
        // copy relying on shared timing models) next to the 205 revision:
        // one entry per revision survives, keeping the loadable 201 copy.
        let entries = VoiceCatalog::dedup_entries(vec![
            sv2("id-a", "201", "a/201", VoiceAvailability::IndependentTiming),
            sv2("id-b", "201", "b/201", VoiceAvailability::Loadable),
            sv2("id-c", "205", "c/205", VoiceAvailability::Loadable),
        ]);
        let kept: Vec<_> = entries
            .iter()
            .map(|e| (e.database_id.clone(), e.revision.to_string()))
            .collect();
        assert_eq!(
            kept,
            [
                ("id-b".to_owned(), "201".to_owned()),
                ("id-c".to_owned(), "205".to_owned()),
            ]
        );
    }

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
}
