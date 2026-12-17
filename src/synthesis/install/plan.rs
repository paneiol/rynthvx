//! Dry-run canonical install plans shared by local imports and future library
//! sources (PC companion, Internet Archive adapter).
//!
//! A plan describes where an unpacked voice/instrument product will live in
//! the library (`<library>/<product id>/<revision>`) and which files each
//! revision will copy. Building a plan never creates, moves or overwrites
//! anything.

use super::{Kind, file_name, folders, models};
use crate::synthesis::voice::VoiceRevision;
use serde::Serialize;
use std::{
    fs,
    path::{Path, PathBuf},
};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum RevisionStatus {
    /// The target revision folder does not exist yet and will be installed.
    Fresh,
    /// The target revision folder already exists; installation leaves it alone.
    AlreadyInstalled,
}

#[derive(Clone, Debug, Serialize)]
pub struct PlannedFile {
    pub source: PathBuf,
    pub target: PathBuf,
    pub relative: PathBuf,
    pub size: u64,
}

#[derive(Clone, Debug, Serialize)]
pub struct RevisionPlan {
    pub revision: VoiceRevision,
    pub source: PathBuf,
    pub target: PathBuf,
    pub status: RevisionStatus,
    pub files: Vec<PlannedFile>,
    pub bytes: u64,
}

#[derive(Clone, Debug, Serialize)]
pub struct InstallPlan {
    pub kind: Kind,
    pub product_id: String,
    pub target: PathBuf,
    pub revisions: Vec<RevisionPlan>,
    /// Total bytes copied into fresh revisions (already installed ones are skipped).
    pub bytes_to_copy: u64,
}

/// Plans the canonical install of an unpacked product folder (UUID-named or
/// display-name, a single revision folder, or a model's revision folder).
pub fn folder(path: &Path) -> Result<InstallPlan, String> {
    let source = models::identify_folder(path).ok_or_else(|| {
        crate::lformat!(
            "{} is not a voice or instrument folder RynthVX can install.",
            file_name(path)
        )
    })?;
    let library = folders::folder_path(source.kind)?;
    plan_source(&source, &library)
}

fn plan_source(source: &models::FolderSource, library: &Path) -> Result<InstallPlan, String> {
    let target = library.join(&source.id);
    let mut revisions: Vec<RevisionPlan> = Vec::with_capacity(source.revisions.len());
    let mut bytes_to_copy = 0;
    for (directory, revision_name) in &source.revisions {
        let revision = revision_name
            .parse::<VoiceRevision>()
            .map_err(|error| format!("Invalid revision {revision_name}: {error}"))?;
        let revision_target = target.join(revision_name);
        let status = if revision_target.exists() {
            RevisionStatus::AlreadyInstalled
        } else {
            RevisionStatus::Fresh
        };
        let mut files = Vec::new();
        collect_files(directory, &revision_target, Path::new(""), &mut files)?;
        let bytes: u64 = files.iter().map(|file| file.size).sum();
        if status == RevisionStatus::Fresh {
            bytes_to_copy += bytes;
        }
        revisions.push(RevisionPlan {
            revision,
            source: directory.clone(),
            target: revision_target,
            status,
            files,
            bytes,
        });
    }
    revisions.sort_by_key(|revision| revision.revision);
    Ok(InstallPlan {
        kind: source.kind,
        product_id: source.id.clone(),
        target,
        revisions,
        bytes_to_copy,
    })
}

pub(crate) fn collect_files(
    directory: &Path,
    target: &Path,
    relative: &Path,
    files: &mut Vec<PlannedFile>,
) -> Result<(), String> {
    let mut entries: Vec<_> = fs::read_dir(directory)
        .map_err(|error| format!("Cannot read {}: {error}", directory.display()))?
        .filter_map(Result::ok)
        .collect();
    entries.sort_by_key(|entry| entry.file_name());
    for entry in entries {
        let kind = entry
            .file_type()
            .map_err(|error| format!("Cannot inspect {}: {error}", entry.path().display()))?;
        let relative = relative.join(entry.file_name());
        if kind.is_dir() {
            collect_files(&entry.path(), target, &relative, files)?;
        } else if kind.is_file() {
            let size = entry
                .metadata()
                .map_err(|error| format!("Cannot inspect {}: {error}", entry.path().display()))?
                .len();
            files.push(PlannedFile {
                source: entry.path(),
                target: target.join(&relative),
                relative,
                size,
            });
        }
        // Symlinks and other special entries are skipped so a plan never
        // follows a link outside the product folder.
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{SystemTime, UNIX_EPOCH};

    const VOICE_DNNI: &[u8] = &[255, 0, 202, 127, 3, 0, 0, 0, 0, 0, 0, 0];

    fn temp_root(label: &str) -> PathBuf {
        let unique = SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_nanos();
        let root = std::env::temp_dir().join(format!("rynthvx-plan-{label}-{unique}"));
        fs::create_dir_all(&root).unwrap();
        root
    }

    #[test]
    fn display_name_plan_targets_canonical_uuid_layout_and_sums_fresh_files() {
        let root = temp_root("fresh");
        let bank = root.join("Kasane Teto AI 2");
        fs::create_dir_all(bank.join("201")).unwrap();
        fs::create_dir_all(bank.join("205")).unwrap();
        fs::write(bank.join("201/model.dnni"), VOICE_DNNI).unwrap();
        let meta = br#"{"id":"7618226c-3784-43f1-a36e-2c522359a75b","version_name":"201"}"#;
        fs::write(bank.join("201/meta.json"), meta).unwrap();
        fs::write(bank.join("205/model.dnni"), VOICE_DNNI).unwrap();
        fs::write(bank.join("205/extra.txt"), b"note").unwrap();
        let library = root.join("library");

        let source = models::identify_folder(&bank).unwrap();
        let plan = plan_source(&source, &library).unwrap();
        assert_eq!(plan.kind, Kind::R3Voice);
        assert_eq!(plan.product_id, "7618226c-3784-43f1-a36e-2c522359a75b");
        assert_eq!(
            plan.target,
            library.join("7618226c-3784-43f1-a36e-2c522359a75b")
        );
        let revisions: Vec<_> = plan
            .revisions
            .iter()
            .map(|revision| (revision.revision.to_string(), revision.status))
            .collect();
        assert_eq!(
            revisions,
            [
                ("201".to_owned(), RevisionStatus::Fresh),
                ("205".to_owned(), RevisionStatus::Fresh),
            ]
        );
        // Two 12-byte models, meta.json and the 4-byte text; the plan did not
        // create the target library.
        assert_eq!(plan.bytes_to_copy, (12 + meta.len() + 12 + 4) as u64);
        assert!(!library.exists());
        let files: Vec<_> = plan.revisions[1]
            .files
            .iter()
            .map(|file| (file.relative.to_string_lossy().into_owned(), file.size))
            .collect();
        assert_eq!(
            files,
            [("extra.txt".to_owned(), 4), ("model.dnni".to_owned(), 12)]
        );
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn plan_marks_existing_revisions_and_excludes_their_bytes() {
        let root = temp_root("existing");
        let bank = root.join("Some Voice");
        fs::create_dir_all(bank.join("201")).unwrap();
        fs::create_dir_all(bank.join("205")).unwrap();
        fs::write(bank.join("201/model.dnni"), VOICE_DNNI).unwrap();
        fs::write(bank.join("205/model.dnni"), VOICE_DNNI).unwrap();
        fs::write(bank.join("205/extra.bin"), b"0123456789ab").unwrap();
        let library = root.join("library");
        let source = models::identify_folder(&bank).unwrap();
        fs::create_dir_all(library.join(&source.id).join("201")).unwrap();

        let plan = plan_source(&source, &library).unwrap();
        let statuses: Vec<_> = plan
            .revisions
            .iter()
            .map(|revision| (revision.revision.to_string(), revision.status))
            .collect();
        assert_eq!(
            statuses,
            [
                ("201".to_owned(), RevisionStatus::AlreadyInstalled),
                ("205".to_owned(), RevisionStatus::Fresh),
            ]
        );
        assert_eq!(plan.bytes_to_copy, 24);
        assert!(
            plan.revisions[1]
                .files
                .iter()
                .any(|file| file.target == plan.target.join("205").join("model.dnni"))
        );
        let _ = fs::remove_dir_all(&root);
    }
}
