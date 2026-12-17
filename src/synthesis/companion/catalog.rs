//! Builds the companion's catalog from explicitly shared library folders.
//!
//! Product folders may be UUID-named or display-name folders (see
//! `library_identity`); the scanner recovers the same canonical product ids the
//! app uses for installation. Only product metadata and revision file lists
//! are exposed; clients never supply or receive arbitrary filesystem paths.

use super::protocol::{PROTOCOL_VERSION, SourceCatalog, SourceFile, SourceProduct, SourceRevision, safe_relative_path};
use crate::synthesis::voice::{VoiceCatalog, VoiceRevision};
use crate::synthesis::{install, instruments};
use std::collections::{BTreeMap, HashMap};
use std::{
    fs::File,
    io::Read,
    path::{Path, PathBuf},
    sync::Arc,
};

pub(crate) type RevisionKey = (install::Kind, String, VoiceRevision);

pub(crate) struct BuiltCatalog {
    pub(crate) catalog: SourceCatalog,
    pub(crate) revision_dirs: BTreeMap<RevisionKey, PathBuf>,
}

struct Candidate {
    folder: PathBuf,
    source: install::models::FolderSource,
    canonical_name: bool,
}

/// Builds the catalog for `roots` without touching the network.
pub fn build_catalog(roots: &[PathBuf], server_name: &str) -> SourceCatalog {
    build_catalog_with_dirs(roots, server_name).catalog
}

pub(crate) fn build_catalog_with_dirs(roots: &[PathBuf], server_name: &str) -> BuiltCatalog {
    let mut warnings = Vec::new();
    let mut candidates: Vec<Candidate> = Vec::new();
    for root in roots {
        if !root.is_dir() {
            warnings.push(format!("Shared folder {} does not exist.", root.display()));
            continue;
        }
        let mut folders = Vec::new();
        collect_product_folders(root, 0, &mut folders);
        for folder in folders {
            let Some(source) = install::models::identify_folder(&folder) else {
                continue;
            };
            if !matches!(source.kind, install::Kind::R3Voice | install::Kind::Instrument) {
                continue;
            }
            let canonical_name = folder
                .file_name()
                .and_then(|name| name.to_str())
                .is_some_and(|name| uuid::Uuid::parse_str(name).is_ok());
            candidates.push(Candidate { folder, source, canonical_name });
        }
    }
    // Canonical UUID folders win over display-name copies of the same product.
    candidates.sort_by(|left, right| {
        (!left.canonical_name, &left.folder).cmp(&(!right.canonical_name, &right.folder))
    });

    let mut products: Vec<SourceProduct> = Vec::new();
    let mut revision_dirs: BTreeMap<RevisionKey, PathBuf> = BTreeMap::new();
    let mut index: HashMap<(install::Kind, String), usize> = HashMap::new();
    for candidate in candidates {
        let key = (candidate.source.kind, candidate.source.id.clone());
        if let Some(&existing) = index.get(&key) {
            // Merge revisions a duplicate folder provides that the first copy lacks.
            let mut added = Vec::new();
            for (directory, revision_name) in &candidate.source.revisions {
                let Ok(revision) = revision_name.parse::<VoiceRevision>() else {
                    continue;
                };
                if products[existing].revision(revision).is_some() {
                    continue;
                }
                if let Some((_, files, bytes)) =
                    hash_revision(directory, revision, &mut warnings)
                {
                    products[existing].revisions.push(SourceRevision {
                        revision,
                        bytes,
                        files,
                    });
                    added.push((revision, directory.clone()));
                }
            }
            for (revision, directory) in added {
                revision_dirs.insert((key.0, key.1.clone(), revision), directory);
            }
            if !candidate.source.revisions.is_empty() {
                warnings.push(format!(
                    "{}: duplicate copy of {}; already covered revisions were skipped.",
                    candidate.folder.display(),
                    products[existing].name
                ));
            }
            continue;
        }
        match scan_product(&candidate, &mut warnings) {
            Ok((product, dirs)) => {
                let mut product = product;
                product.revisions.sort_by_key(|revision| revision.revision);
                for (revision, directory) in dirs {
                    revision_dirs.insert((product.kind, product.id.clone(), revision), directory);
                }
                index.insert(key, products.len());
                products.push(product);
            }
            Err(error) => warnings.push(format!("{}: {error}", candidate.folder.display())),
        }
    }
    products.sort_by(|left, right| {
        (left.name.to_lowercase(), &left.id).cmp(&(right.name.to_lowercase(), &right.id))
    });
    BuiltCatalog {
        catalog: SourceCatalog {
            protocol: PROTOCOL_VERSION,
            server_name: server_name.to_owned(),
            products,
            warnings,
        },
        revision_dirs,
    }
}

fn collect_product_folders(root: &Path, depth: usize, out: &mut Vec<PathBuf>) {
    if depth > 3 {
        return;
    }
    if install::models::identify_folder(root).is_some() {
        out.push(root.to_path_buf());
        return;
    }
    let Ok(entries) = std::fs::read_dir(root) else {
        return;
    };
    let mut children: Vec<PathBuf> = entries
        .filter_map(Result::ok)
        .filter(|entry| entry.file_type().is_ok_and(|kind| kind.is_dir()))
        .map(|entry| entry.path())
        .filter(|path| {
            !path
                .file_name()
                .and_then(|name| name.to_str())
                .is_some_and(|name| name.starts_with('.'))
        })
        .collect();
    children.sort();
    for child in children {
        // Revision folders are handled by their product's identity.
        if child
            .file_name()
            .and_then(|name| name.to_str())
            .is_some_and(|name| name.parse::<VoiceRevision>().is_ok())
        {
            continue;
        }
        collect_product_folders(&child, depth + 1, out);
    }
}

fn scan_product(
    candidate: &Candidate,
    warnings: &mut Vec<String>,
) -> Result<(SourceProduct, Vec<(VoiceRevision, PathBuf)>), String> {
    let source = &candidate.source;
    let folder_name = candidate
        .folder
        .file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_else(|| source.id.clone());
    let mut name = folder_name.clone();
    let mut vendor = String::new();
    let mut family = None;
    let mut languages = Vec::new();
    let mut icon: Option<Arc<[u8]>> = None;

    match source.kind {
        install::Kind::Instrument => {
            if let Ok(catalog) = instruments::scan_directory(candidate.folder.clone(), false) {
                if let Some(entry) = catalog
                    .entries
                    .iter()
                    .find(|entry| entry.selection.database_id == source.id)
                    .or_else(|| catalog.entries.first())
                {
                    name = entry.name.clone();
                    vendor = entry.vendor.clone();
                    icon = artwork_bytes(entry.artwork.as_ref());
                }
            }
        }
        _ => {
            if let Ok(catalog) = VoiceCatalog::scan(&candidate.folder) {
                if let Some(entry) = catalog
                    .entries
                    .iter()
                    .find(|entry| entry.database_id == source.id && entry.availability.is_loadable())
                    .or_else(|| catalog.entries.iter().find(|entry| entry.database_id == source.id))
                {
                    name = entry.display_name.clone();
                    vendor = entry.vendor.clone();
                    family = entry.family.map(|family| format!("{family:?}"));
                    languages = entry.languages.clone();
                    icon = artwork_bytes(entry.icon.as_ref());
                }
            }
        }
    }
    if name.trim().is_empty() {
        name = folder_name;
    }

    let mut revisions = Vec::new();
    let mut dirs = Vec::new();
    for (directory, revision_name) in &source.revisions {
        let Ok(revision) = revision_name.parse::<VoiceRevision>() else {
            warnings.push(format!(
                "{}: skipped revision folder {} with an unrecognised name.",
                candidate.folder.display(),
                revision_name
            ));
            continue;
        };
        if let Some((_, files, bytes)) = hash_revision(directory, revision, warnings) {
            revisions.push(SourceRevision {
                revision,
                bytes,
                files,
            });
            dirs.push((revision, directory.clone()));
        }
    }
    if revisions.is_empty() {
        return Err("no readable model revisions".to_owned());
    }
    let has_icon = icon.is_some();
    Ok((
        SourceProduct {
            kind: source.kind,
            id: source.id.clone(),
            name,
            vendor,
            family,
            languages,
            has_icon,
            revisions,
            icon,
        },
        dirs,
    ))
}

fn hash_revision(
    directory: &Path,
    revision: VoiceRevision,
    warnings: &mut Vec<String>,
) -> Option<(VoiceRevision, Vec<SourceFile>, u64)> {
    let mut planned = Vec::new();
    if let Err(error) = install::plan::collect_files(directory, Path::new(""), Path::new(""), &mut planned) {
        warnings.push(format!("{directory:?}: {error}"));
        return None;
    }
    let mut files = Vec::with_capacity(planned.len());
    let mut bytes = 0u64;
    for file in planned {
        let relative = file
            .relative
            .components()
            .map(|component| component.as_os_str().to_string_lossy())
            .collect::<Vec<_>>()
            .join("/");
        if safe_relative_path(&relative).is_none() {
            warnings.push(format!("{directory:?}: skipped unsupported file name {relative:?}"));
            continue;
        }
        let hash = match blake3_file(&file.source) {
            Ok(hash) => hash,
            Err(error) => {
                warnings.push(format!("{}: {error}", file.source.display()));
                continue;
            }
        };
        bytes += file.size;
        files.push(SourceFile {
            path: relative,
            size: file.size,
            blake3: hash,
        });
    }
    files.sort_by(|left, right| left.path.cmp(&right.path));
    Some((revision, files, bytes))
}

pub(crate) fn blake3_file(path: &Path) -> Result<String, String> {
    let mut file =
        File::open(path).map_err(|error| format!("Cannot read {}: {error}", path.display()))?;
    let mut hasher = blake3::Hasher::new();
    let mut buffer = [0u8; 64 * 1024];
    loop {
        let read = file
            .read(&mut buffer)
            .map_err(|error| format!("Cannot read {}: {error}", path.display()))?;
        if read == 0 {
            break;
        }
        hasher.update(&buffer[..read]);
    }
    Ok(hasher.finalize().to_hex().to_string())
}

fn artwork_bytes(artwork: Option<&crate::synthesis::voice::VoiceArtwork>) -> Option<Arc<[u8]>> {
    match artwork? {
        crate::synthesis::voice::VoiceArtwork::File { bytes, .. }
        | crate::synthesis::voice::VoiceArtwork::Embedded { bytes, .. } => Some(bytes.clone()),
    }
}
