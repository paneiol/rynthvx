//! RynthVX's own install folders inside its data folder. They are scanned alongside the
//! voice and instrument folders the user configures.
//!
//! On desktop the data folder is the hidden `Library` folder under the user's
//! configuration directory. On iOS it is the app's `Documents` folder, which
//! the Files app exposes ("On My iPad > RynthVX", via `UIFileSharingEnabled`),
//! so users can drop voicebanks, instruments and support files there without
//! a file picker:
//!
//! ```text
//! Documents/Voicebanks/   default voice library
//! Documents/Instruments/  default instrument library
//! Documents/Phonemes/     phoneme tables (clf-data, clf-data2, ...)
//! Documents/Pronunciation Models/  pronunciation models and R2 STD f0.dnni
//! Documents/Duration/     shared duration models (*.dnni)
//! Documents/Scripts/      app scripts (*.js, *.lua)
//! Documents/rooms.drirpack
//! Documents/Exports/      files saved from save dialogs
//! Documents/Imports/      items copied in by the document picker
//! ```

use serde::{Deserialize, Serialize};
use std::path::PathBuf;

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Kind {
    /// R3 voices: `<voice id>/<revision>/*.dnni`.
    R3Voice,
    /// R2 AI voices from `.sfpk` packages: `<voice name>/info.nofs`.
    R2Voice,
    /// Legacy custom-edition AI voices from `.sfpk` packages: `<voice name>/info.nofs`.
    R2FlatVoice,
    /// Instruments: `<instrument id>/<revision>/*.dnni`.
    Instrument,
}

impl Kind {
    pub const VOICES: [Self; 3] = [Self::R3Voice, Self::R2Voice, Self::R2FlatVoice];

    pub fn label(self) -> &'static str {
        match self {
            Self::R3Voice => "R3 AI 2",
            Self::R2Voice => "R2 AI",
            Self::R2FlatVoice => "R2 AI Flat",
            Self::Instrument => "Instruments",
        }
    }

    pub fn is_voice(self) -> bool {
        self != Self::Instrument
    }

    /// The subfolder under [`voices_root`] (voices) or [`root`] (instruments).
    fn folder_name(self) -> &'static str {
        match self {
            Self::R3Voice => "R3 AI 2",
            Self::R2Voice => "R2 AI",
            Self::R2FlatVoice => "R2 AI Flat",
            Self::Instrument => "Instruments",
        }
    }
}

/// The library root: `Library` in the configuration directory on desktop,
/// `Documents` (visible in the Files app) on iOS.
pub fn root() -> Result<PathBuf, String> {
    #[cfg(target_os = "ios")]
    {
        crate::platform::documents_directory()
            .ok_or_else(|| "Cannot locate the app's Documents folder.".to_owned())
    }
    #[cfg(not(target_os = "ios"))]
    {
        crate::platform::config_directory().map(|directory| directory.join("Library"))
    }
}

fn voices_folder_path() -> Result<PathBuf, String> {
    #[cfg(target_os = "ios")]
    let path = root()?.join("Voicebanks");
    #[cfg(not(target_os = "ios"))]
    let path = root()?.join("Voices");
    Ok(path)
}

/// RynthVX's single default voices folder (`Library/Voices` on desktop,
/// `Documents/Voicebanks` on iOS), created on demand.
pub fn voices_root() -> Result<PathBuf, String> {
    let path = voices_folder_path()?;
    std::fs::create_dir_all(&path)
        .map_err(|error| format!("Cannot create library folder {}: {error}", path.display()))?;
    Ok(path)
}

/// RynthVX's phoneme data folder (`Library/Phonemes`, or `Documents/Phonemes`
/// on iOS), which may not exist yet.
pub fn phonemes_folder() -> Result<PathBuf, String> {
    root().map(|root| root.join("Phonemes"))
}

/// RynthVX's phoneme data folder (`Library/Phonemes`), created on demand.
pub fn phonemes_root() -> Result<PathBuf, String> {
    let path = phonemes_folder()?;
    std::fs::create_dir_all(&path)
        .map_err(|error| format!("Cannot create library folder {}: {error}", path.display()))?;
    Ok(path)
}

/// Shared pronunciation models and optional R2 Standard f0.dnni (`Library` or
/// `Documents/Pronunciation Models` on iOS).
pub fn pronunciation_models_root() -> Result<PathBuf, String> {
    let path = root()?.join("Pronunciation Models");
    std::fs::create_dir_all(&path)
        .map_err(|error| format!("Cannot create library folder {}: {error}", path.display()))?;
    Ok(path)
}

/// Where RynthVX keeps its room model pack (`Library/rooms.drirpack`, or
/// `Documents/rooms.drirpack` on iOS).
pub fn room_pack() -> Result<PathBuf, String> {
    root().map(|root| root.join("rooms.drirpack"))
}

/// Where `kind` installs, without creating anything (safe for dry-run plans).
pub(crate) fn folder_path(kind: Kind) -> Result<PathBuf, String> {
    if kind.is_voice() {
        Ok(voices_folder_path()?.join(kind.folder_name()))
    } else {
        Ok(root()?.join(kind.folder_name()))
    }
}

/// The install folder for `kind`, created on demand.
pub fn folder(kind: Kind) -> Result<PathBuf, String> {
    let path = folder_path(kind)?;
    std::fs::create_dir_all(&path)
        .map_err(|error| format!("Cannot create library folder {}: {error}", path.display()))?;
    Ok(path)
}

/// A fresh scratch folder for assembling an install before it is moved into place.
pub(super) fn staging() -> Result<PathBuf, String> {
    let path = root()?.join(".staging").join(uuid::Uuid::new_v4().simple().to_string());
    std::fs::create_dir_all(&path)
        .map_err(|error| format!("Cannot create staging folder {}: {error}", path.display()))?;
    Ok(path)
}

/// Creates the visible iOS `Documents` layout (Voicebanks, Instruments,
/// Phonemes, Pronunciation Models, Duration, Scripts, Exports) so it is ready
/// in the Files app from the first launch. A no-op on desktop, where folders
/// are created on demand in the hidden configuration directory.
pub fn prepare_user_folders() -> Result<(), String> {
    #[cfg(target_os = "ios")]
    {
        let root = root()?;
        for name in [
            "Voicebanks",
            "Instruments",
            "Phonemes",
            "Pronunciation Models",
            "Duration",
            "Scripts",
            "Exports",
        ] {
            let path = root.join(name);
            std::fs::create_dir_all(&path)
                .map_err(|error| format!("Cannot create {}: {error}", path.display()))?;
        }
    }
    Ok(())
}
