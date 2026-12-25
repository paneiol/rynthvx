//! Persistent cache of the voice catalog.
//!
//! Scanning voice folders reads configuration, headers and artwork from every
//! bank, which is slow for large libraries and external disks. The last
//! successful scan is stored next to the settings together with a lightweight
//! directory timestamp fingerprint, so the next launch can show the voice list
//! immediately and skip rescanning entirely while the folders are unchanged.

use crate::synthesis::voice::{ConfigurationExtras, VoiceCatalog};
use serde::{Deserialize, Serialize};
use std::{
    fs,
    path::{Path, PathBuf},
    time::UNIX_EPOCH,
};

const VERSION: u32 = 4;
const FILE_NAME: &str = "voice-catalog-cache.json";
const ARTWORK_DIR: &str = "voice-artwork-cache";
const MAX_DIRECTORIES: usize = 50_000;

/// Directory timestamp fingerprint of one resolved scan root.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(super) enum RootStamp {
    /// The root did not exist when it was scanned.
    Missing,
    /// Sorted `(relative directory, modification time in nanoseconds)` pairs.
    Present(Vec<(String, u64)>),
}

#[derive(Serialize, Deserialize)]
pub(super) struct CachedLibrary {
    version: u32,
    /// Stored (configured) roots the catalog was scanned from.
    roots: Vec<PathBuf>,
    /// Roots after resolving saved folder bookmarks at scan time.
    resolved: Vec<PathBuf>,
    /// Fingerprint of the resolved roots, if it could be computed.
    pub(super) stamp: Option<Vec<RootStamp>>,
    pub(super) missing_roots: Vec<PathBuf>,
    pub(super) error: Option<String>,
    pub(super) catalog: VoiceCatalog,
    /// Serde-skipped configuration fields, one slot per catalog entry.
    extras: Vec<Option<ConfigurationExtras>>,
    /// Whether shared duration models existed at scan time. DNNI voice
    /// availability depends on it, so a change makes the cache stale.
    shared_duration_models: bool,
}

fn cache_path() -> Option<PathBuf> {
    let directory = crate::platform::settings_directory().ok()?;
    Some(directory.join(FILE_NAME))
}

/// Loads the cached catalog if it was produced for the same configured and
/// resolved roots. The directory fingerprint is checked separately by the
/// background verifier so startup never waits on the filesystem.
pub(super) fn load(
    roots: &[PathBuf],
    resolved: &[PathBuf],
) -> Option<CachedLibrary> {
    let path = cache_path()?;
    let bytes = fs::read(path).ok()?;
    let mut cache: CachedLibrary = serde_json::from_slice(&bytes).ok()?;
    if cache.version != VERSION || cache.roots != roots || cache.resolved != resolved {
        return None;
    }
    if cache.extras.len() != cache.catalog.entries.len() {
        return None;
    }
    if cache.shared_duration_models != crate::synthesis::duration_models::has_shared_files() {
        return None;
    }
    let extras = std::mem::take(&mut cache.extras);
    for (entry, extra) in cache.catalog.entries.iter_mut().zip(extras) {
        if let (Some(configuration), Some(extra)) = (entry.configuration.as_mut(), extra) {
            configuration.restore_extras(extra);
        }
    }
    Some(cache)
}

/// Saves the catalog together with the roots and their directory fingerprint.
/// Failures are ignored: the cache is only an optimization.
pub(super) fn store(
    catalog: &VoiceCatalog,
    error: Option<&str>,
    missing_roots: &[PathBuf],
    roots: &[PathBuf],
    resolved: &[PathBuf],
    stamp: Option<Vec<RootStamp>>,
) {
    let Some(path) = cache_path() else { return };
    let Some(directory) = path.parent() else { return };
    if fs::create_dir_all(directory).is_err() {
        return;
    }
    let artwork_dir = directory.join(ARTWORK_DIR);
    let mut stored = catalog.clone();
    for entry in &mut stored.entries {
        for artwork in [&mut entry.icon, &mut entry.portrait] {
            let Some(current) = artwork.as_ref() else {
                continue;
            };
            *artwork = current.persist(&artwork_dir);
        }
    }
    let cache = CachedLibrary {
        version: VERSION,
        roots: roots.to_vec(),
        resolved: resolved.to_vec(),
        stamp,
        missing_roots: missing_roots.to_vec(),
        error: error.map(str::to_owned),
        extras: catalog
            .entries
            .iter()
            .map(|entry| entry.configuration.as_ref().map(|c| c.extras()))
            .collect(),
        catalog: stored,
        shared_duration_models: crate::synthesis::duration_models::has_shared_files(),
    };
    let Ok(bytes) = serde_json::to_vec(&cache) else {
        return;
    };
    let _ = crate::storage::atomic_write(&path, &bytes);
}

/// Computes the directory timestamp fingerprint for all resolved roots.
/// Returns `None` when a directory cannot be read or the walk is too large,
/// which makes the next launch fall back to a full scan.
pub(super) fn fingerprint(roots: &[PathBuf]) -> Option<Vec<RootStamp>> {
    let mut stamps = Vec::with_capacity(roots.len());
    let mut budget = MAX_DIRECTORIES;
    for root in roots {
        if !root.is_dir() {
            stamps.push(RootStamp::Missing);
            continue;
        }
        let mut directories = Vec::new();
        if !walk(root, root, 0, &mut budget, &mut directories) {
            return None;
        }
        directories.sort();
        stamps.push(RootStamp::Present(directories));
    }
    Some(stamps)
}

fn walk(
    root: &Path,
    directory: &Path,
    depth: usize,
    budget: &mut usize,
    out: &mut Vec<(String, u64)>,
) -> bool {
    if depth > 16 || *budget == 0 {
        return false;
    }
    *budget -= 1;
    let Ok(metadata) = fs::metadata(directory) else {
        return false;
    };
    let modified = metadata
        .modified()
        .ok()
        .and_then(|time| time.duration_since(UNIX_EPOCH).ok())
        .map_or(0, |elapsed| elapsed.as_nanos() as u64);
    let relative = directory
        .strip_prefix(root)
        .unwrap_or(directory)
        .to_string_lossy()
        .into_owned();
    out.push((relative, modified));
    let Ok(entries) = fs::read_dir(directory) else {
        return false;
    };
    for entry in entries.flatten() {
        // Do not follow directory symlinks: they can form cycles.
        if entry.file_type().is_ok_and(|kind| kind.is_dir())
            && !walk(root, &entry.path(), depth + 1, budget, out)
        {
            return false;
        }
    }
    true
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fingerprint_ignores_missing_roots_and_detects_new_directories() {
        let root = std::env::temp_dir().join(format!(
            "rynthvx-voice-cache-{}",
            uuid::Uuid::new_v4()
        ));
        let missing = root.join("missing");
        let present = root.join("present");
        fs::create_dir_all(present.join("bank/201")).unwrap();
        let first = fingerprint(&[missing.clone(), present.clone()]).unwrap();
        assert_eq!(first[0], RootStamp::Missing);
        assert!(matches!(first[1], RootStamp::Present(_)));
        assert_eq!(fingerprint(&[missing, present.clone()]).unwrap(), first);
        fs::create_dir_all(present.join("bank/205")).unwrap();
        assert_ne!(fingerprint(&[present]).unwrap()[0], first[1]);
        let _ = fs::remove_dir_all(&root);
    }
}
