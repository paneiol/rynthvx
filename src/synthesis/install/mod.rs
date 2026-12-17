//! Installs dropped voice and instrument banks into RynthVX's library folders.
//!
//! Voice-local duration DNNI files are retained. A compatible shared duration model
//! is copied into DNNI banks that need one.

mod folders;
mod removal;
pub use removal::{Product, library_roots};
pub(crate) mod models;
mod package;
pub mod plan;
pub mod apps;
mod zip;

pub use folders::{
    Kind, folder, phonemes_folder, phonemes_root, prepare_user_folders, pronunciation_models_root,
    room_pack, root, voices_root,
};
pub(crate) use folders::folder_path;
use std::path::{Path, PathBuf};

pub struct Installed {
    pub name: String,
    pub kind: Kind,
}

pub fn install(path: &Path) -> Result<Installed, String> {
    let extension = path
        .extension()
        .map(|extension| extension.to_string_lossy().to_ascii_lowercase());
    match extension.as_deref() {
        _ if path.is_dir() => install_folder(path),
        Some("sfpk" | "svpk") => package::install_archive(path),
        Some("dnni") => models::install_file(path),
        _ => Err(crate::lformat!("{} is not a voice package or model RynthVX can install.", file_name(path))),
    }
}

fn install_folder(path: &Path) -> Result<Installed, String> {
    if is_voice_package(path) {
        return package::install_folder(path);
    }
    models::install_folder(path)
}

/// Whether installing the folder `path` would add nothing new to the library.
fn is_installed(path: &Path) -> bool {
    if is_voice_package(path) {
        return package::is_installed(path);
    }
    models::is_installed(path)
}

fn is_voice_package(path: &Path) -> bool {
    path.join("info.nofs").is_file() || path.join("voice.nofs").is_file()
}

fn file_name(path: &Path) -> String {
    path.file_name().unwrap_or(path.as_os_str()).to_string_lossy().into_owned()
}

/// Installs an already verified, unpacked revision folder into the library
/// folder for `kind` (`<library>/<product id>/<revision>`), preparing duration
/// models for R3 voices first. Used by the companion download queue after all
/// files of the revision were checked; interrupted downloads never reach here.
pub fn place_staged_revision(
    kind: Kind,
    id: &str,
    revision: &str,
    staged: &Path,
    library: &Path,
) -> Result<PathBuf, String> {
    if id.is_empty() || id.contains(['/', '\\', '\0']) || revision.is_empty() || revision.contains(['/', '\\', '\0']) {
        return Err("Invalid product or revision name.".to_owned());
    }
    let target = library.join(id).join(revision);
    if target.exists() {
        return Err(crate::lformat!("{} revision {} is already installed.", id, revision));
    }
    if !staged.is_dir() {
        return Err(format!("Staged revision {} is missing.", staged.display()));
    }
    if kind == Kind::R3Voice {
        crate::synthesis::duration_models::prepare_bank(staged)?;
    }
    let parent = target.parent().expect("target has a product parent");
    std::fs::create_dir_all(parent)
        .map_err(|error| format!("Cannot create {}: {error}", parent.display()))?;
    if std::fs::rename(staged, &target).is_ok() {
        return Ok(target);
    }
    // Different volumes: copy into place, then remove the staged copy.
    if let Err(error) = copy_dir(staged, &target) {
        let _ = std::fs::remove_dir_all(&target);
        return Err(error);
    }
    let _ = std::fs::remove_dir_all(staged);
    Ok(target)
}

/// Moves a fully assembled `source` into place at `target`, refusing to overwrite.
fn place(source: &Path, target: &Path, name: &str) -> Result<(), String> {
    if target.exists() {
        return Err(crate::lformat!("{} is already installed.", name));
    }
    if let Some(parent) = target.parent() {
        std::fs::create_dir_all(parent).map_err(|e| format!("Cannot create {}: {e}", parent.display()))?;
    }
    std::fs::rename(source, target).map_err(|e| format!("Cannot move {} into the library: {e}", name))
}

/// Runs `assemble` in a staging folder, removing it afterwards whatever the outcome.
fn staged<T>(assemble: impl FnOnce(&Path) -> Result<T, String>) -> Result<T, String> {
    let staging = folders::staging()?;
    let result = assemble(&staging);
    let _ = std::fs::remove_dir_all(&staging);
    result
}

fn copy_dir(source: &Path, target: &Path) -> Result<(), String> {
    std::fs::create_dir_all(target).map_err(|e| format!("Cannot create {}: {e}", target.display()))?;
    for entry in std::fs::read_dir(source).map_err(|e| format!("Cannot read {}: {e}", source.display()))? {
        let entry = entry.map_err(|e| e.to_string())?;
        let destination: PathBuf = target.join(entry.file_name());
        if entry.file_type().map_err(|e| e.to_string())?.is_dir() {
            copy_dir(&entry.path(), &destination)?;
        } else {
            std::fs::copy(entry.path(), &destination)
                .map_err(|e| format!("Cannot copy {}: {e}", entry.path().display()))?;
        }
    }
    Ok(())
}
