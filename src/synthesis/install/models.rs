//! R3 voice and instrument models: `<id>/<revision>/*.dnni`.
//!
//! A model file does not record which voice or instrument it belongs to; that comes only from
//! the `<id>/<revision>` folders it sits in. Files outside that layout are refused rather than
//! installed under an invented ID, which would not match projects that use the bank.

use super::{Installed, Kind, file_name, folders, place, staged};
use crate::synthesis::{
    dnni_kind::{self, DnniKind},
    library_identity,
    voice::{VoiceCatalog, VoiceRevision},
};
use std::path::{Path, PathBuf};

pub(super) fn install_file(path: &Path) -> Result<Installed, String> {
    let kind = model_kind(path)?;
    let name = file_name(path);
    let source = path.parent();
    let id = source
        .and_then(|revision| revision.parent().and_then(|bank| bank_identifier(bank, kind)))
        .ok_or_else(|| {
            crate::lformat!(
                "Can't tell which voice or instrument {} belongs to. Drop the folder named with its ID instead.",
                name
            )
        })?;
    let revision = source
        .and_then(revision_name)
        .expect("bank identity requires a revision folder");
    let source = source.expect("checked above");
    staged(|staging| {
        let assembled = staging.join(&revision);
        std::fs::create_dir_all(&assembled).map_err(|e| e.to_string())?;
        // The model plus the revision's small metadata files; other models stay with the user.
        for entry in std::fs::read_dir(source).map_err(|e| e.to_string())?.filter_map(Result::ok) {
            let file = entry.path();
            let metadata = file.is_file() && !is_model(&file);
            if file == path || metadata {
                std::fs::copy(&file, assembled.join(entry.file_name()))
                    .map_err(|e| format!("Cannot copy {}: {e}", file.display()))?;
            }
        }
        prepare_duration(kind, &assembled)?;
        place(&assembled, &folders::folder(kind)?.join(&id).join(&revision), &name)?;
        Ok(Installed { name: name.clone(), kind })
    })
}

pub(super) fn install_folder(path: &Path) -> Result<Installed, String> {
    let name = file_name(path);
    let source = identify_folder(path).ok_or_else(|| {
        crate::lformat!("{} is not a voice package or model RynthVX can install.", name)
    })?;
    let target = folders::folder(source.kind)?.join(&source.id);
    let fresh: Vec<_> = source
        .revisions
        .iter()
        .filter(|(_, revision)| !target.join(revision).exists())
        .collect();
    if fresh.is_empty() {
        return Err(crate::lformat!("{} is already installed.", name));
    }
    staged(|staging| {
        for (revision, revision_name) in fresh {
            let assembled = staging.join(revision_name);
            super::copy_dir(revision, &assembled)?;
            prepare_duration(source.kind, &assembled)?;
            place(&assembled, &target.join(revision_name), &name)?;
        }
        Ok(Installed { name: name.clone(), kind: source.kind })
    })
}

/// A folder (or single revision) identified as a product and its revisions,
/// together with the canonical library id it installs under.
pub(crate) struct FolderSource {
    pub(crate) kind: Kind,
    pub(crate) id: String,
    pub(crate) revisions: Vec<(PathBuf, String)>,
}

/// Recognises a UUID product folder, a UUID revision folder, and report the
/// canonical id for display-name folders. Display-name folders recover the
/// product id from `meta.json` or the model configuration, so the installed
/// copy always uses the canonical `<id>/<revision>` layout.
pub(crate) fn identify_folder(path: &Path) -> Option<FolderSource> {
    if let Some(id) = identifier(path) {
        let revisions: Vec<(PathBuf, String)> = subfolders(path)
            .into_iter()
            .filter_map(|revision| {
                let name = revision_name(&revision)?;
                Some((revision, name))
            })
            .collect();
        let kind = revisions.iter().find_map(|(revision, _)| folder_kind(revision))?;
        return Some(FolderSource { kind, id, revisions });
    }
    if let Some(revision) = revision_name(path) {
        let bank = path.parent()?;
        let kind = folder_kind(path)?;
        let id = bank_identifier(bank, kind)?;
        return Some(FolderSource {
            kind,
            id,
            revisions: vec![(path.to_owned(), revision)],
        });
    }
    let revisions = library_identity::revision_dirs(path);
    let kind = revisions.iter().find_map(|(revision, _)| folder_kind(revision))?;
    let id = display_bank_identity(path, &revisions, kind);
    let revisions: Vec<(PathBuf, String)> = revisions
        .into_iter()
        .filter(|(revision, _)| folder_kind(revision) == Some(kind))
        .map(|(revision, name)| (revision, name.to_string()))
        .collect();
    Some(FolderSource { kind, id, revisions })
}

/// The canonical product id for a folder: its UUID name when it has one,
/// otherwise the identity recovered from metadata/configuration.
fn bank_identifier(bank: &Path, kind: Kind) -> Option<String> {
    if let Some(id) = identifier(bank) {
        return Some(id);
    }
    let revisions = library_identity::revision_dirs(bank);
    if revisions.is_empty() {
        return None;
    }
    Some(display_bank_identity(bank, &revisions, kind))
}

fn display_bank_identity(bank: &Path, revisions: &[(PathBuf, VoiceRevision)], kind: Kind) -> String {
    if let Some(id) = library_identity::bank_meta_id(bank, revisions) {
        return id.to_string();
    }
    if kind == Kind::R3Voice
        && let Ok(catalog) = VoiceCatalog::scan(bank)
        && let Some(entry) = catalog.entries.first()
        && uuid::Uuid::parse_str(&entry.database_id).is_ok()
    {
        return entry.database_id.clone();
    }
    if kind == Kind::Instrument
        && let Ok(catalog) =
            crate::synthesis::instruments::scan_directory(bank.to_path_buf(), false)
    {
        let id = catalog
            .entries
            .first()
            .map(|entry| entry.selection.database_id.clone())
            .or_else(|| {
                catalog
                    .unavailable
                    .first()
                    .map(|failure| failure.selection.database_id.clone())
            });
        if let Some(id) = id {
            return id;
        }
    }
    let label = if kind.is_voice() { "voice-folder" } else { "instrument-folder" };
    library_identity::synthetic_uuid(label, &[&file_name(bank)]).to_string()
}

fn model_kind(path: &Path) -> Result<Kind, String> {
    match dnni_kind::read(path) {
        Ok(DnniKind::Voice) => Ok(Kind::R3Voice),
        Ok(DnniKind::Instrument) => Ok(Kind::Instrument),
        _ => Err(crate::lformat!("{} is not a voice package or model RynthVX can install.", file_name(path))),
    }
}

/// The kind of the first recognised model in a revision folder.
fn folder_kind(revision: &Path) -> Option<Kind> {
    let mut models: Vec<PathBuf> = std::fs::read_dir(revision)
        .ok()?
        .filter_map(|entry| entry.ok().map(|entry| entry.path()))
        .filter(|path| is_model(path))
        .collect();
    models.sort();
    models.iter().find_map(|path| model_kind(path).ok())
}

fn is_model(path: &Path) -> bool {
    path.is_file() && path.extension().is_some_and(|extension| extension.eq_ignore_ascii_case("dnni"))
}

/// Whether every revision of the product at `path` is already in the library.
pub(super) fn is_installed(path: &Path) -> bool {
    let Some(source) = identify_folder(path) else {
        return false;
    };
    folders::folder(source.kind).is_ok_and(|library| {
        let target = library.join(&source.id);
        source.revisions.iter().all(|(_, revision)| target.join(revision).exists())
    })
}

fn identifier(folder: &Path) -> Option<String> {
    let name = folder.file_name()?.to_str()?;
    uuid::Uuid::parse_str(name).ok().map(|_| name.to_owned())
}

fn revision_name(folder: &Path) -> Option<String> {
    let name = folder.file_name()?.to_str()?;
    name.parse::<VoiceRevision>().ok().map(|_| name.to_owned())
}

fn subfolders(path: &Path) -> Vec<PathBuf> {
    std::fs::read_dir(path)
        .map(|entries| {
            entries
                .filter_map(|entry| entry.ok().map(|entry| entry.path()))
                .filter(|path| path.is_dir())
                .collect()
        })
        .unwrap_or_default()
}

fn prepare_duration(kind: Kind, directory: &Path) -> Result<(), String> {
    if kind == Kind::R3Voice { crate::synthesis::duration_models::prepare_bank(directory)?; }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{SystemTime, UNIX_EPOCH};

    // Only the 12-byte DNNI magic header is needed to classify a model.
    const VOICE_DNNI: &[u8] = &[255, 0, 202, 127, 3, 0, 0, 0, 0, 0, 0, 0];
    const INSTRUMENT_DNNI: &[u8] = &[255, 0, 202, 127, 4, 0, 0, 0, 140, 0, 0, 0];

    fn temp_root(label: &str) -> PathBuf {
        let unique = SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_nanos();
        let root = std::env::temp_dir().join(format!("rynthvx-install-models-{label}-{unique}"));
        std::fs::create_dir_all(&root).unwrap();
        root
    }

    #[test]
    fn display_name_voice_bank_is_identified_from_meta_and_installs_under_its_uuid() {
        let root = temp_root("meta");
        let bank = root.join("Kasane Teto AI 2");
        std::fs::create_dir_all(bank.join("201")).unwrap();
        std::fs::create_dir_all(bank.join("205")).unwrap();
        std::fs::write(bank.join("201/model.dnni"), VOICE_DNNI).unwrap();
        std::fs::write(bank.join("205/model.dnni"), VOICE_DNNI).unwrap();
        std::fs::write(
            bank.join("201/meta.json"),
            r#"{"id":"7618226c-3784-43f1-a36e-2c522359a75b","version_name":"201"}"#,
        )
        .unwrap();

        let source = identify_folder(&bank).unwrap();
        assert_eq!(source.kind, Kind::R3Voice);
        assert_eq!(source.id, "7618226c-3784-43f1-a36e-2c522359a75b");
        let revisions: Vec<_> = source.revisions.iter().map(|(_, name)| name.as_str()).collect();
        assert_eq!(revisions, ["201", "205"]);

        // A single revision folder of the same display-name bank resolves the same id.
        let single = identify_folder(&bank.join("205")).unwrap();
        assert_eq!(single.kind, Kind::R3Voice);
        assert_eq!(single.id, "7618226c-3784-43f1-a36e-2c522359a75b");
        assert_eq!(single.revisions.len(), 1);
        assert_eq!(single.revisions[0].1, "205");

        // A single model file inside that revision also resolves the bank identity.
        assert_eq!(
            bank_identifier(&bank, Kind::R3Voice).unwrap(),
            "7618226c-3784-43f1-a36e-2c522359a75b"
        );
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn display_name_bank_without_meta_gets_a_stable_install_id() {
        let root = temp_root("synthetic");
        let bank = root.join("Some Voice");
        std::fs::create_dir_all(bank.join("201")).unwrap();
        std::fs::create_dir_all(bank.join("205")).unwrap();
        std::fs::write(bank.join("201/model.dnni"), VOICE_DNNI).unwrap();
        std::fs::write(bank.join("205/model.dnni"), VOICE_DNNI).unwrap();

        let first = identify_folder(&bank).unwrap();
        let second = identify_folder(&bank).unwrap();
        assert_eq!(first.kind, Kind::R3Voice);
        assert_eq!(first.id, second.id);
        assert!(uuid::Uuid::parse_str(&first.id).is_ok());

        // UUID-named product folders keep their existing id.
        let uuid_bank = root.join("00000000-0000-4000-8000-000000000001");
        std::fs::create_dir_all(uuid_bank.join("201")).unwrap();
        std::fs::write(uuid_bank.join("201/model.dnni"), VOICE_DNNI).unwrap();
        let named = identify_folder(&uuid_bank).unwrap();
        assert_eq!(named.id, "00000000-0000-4000-8000-000000000001");
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn display_name_instrument_bank_is_recognised() {
        let root = temp_root("instrument");
        let bank = root.join("Roland");
        std::fs::create_dir_all(bank.join("201")).unwrap();
        std::fs::write(bank.join("201/model.dnni"), INSTRUMENT_DNNI).unwrap();

        let source = identify_folder(&bank).unwrap();
        assert_eq!(source.kind, Kind::Instrument);
        assert!(uuid::Uuid::parse_str(&source.id).is_ok());
        assert_eq!(source.revisions.len(), 1);
        assert_eq!(source.revisions[0].1, "201");
        let _ = std::fs::remove_dir_all(&root);
    }
}
