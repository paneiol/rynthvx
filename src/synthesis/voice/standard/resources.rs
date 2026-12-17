use super::super::{Result, VoiceError, VoiceFamily};
use super::{StdResources, configuration::require, discovery::Discovered, language::LanguagePack};
use std::{
    fs::File,
    io::Read,
    path::{Path, PathBuf},
};

#[cfg(windows)]
const RENDERER_MAGIC: [u8; 2] = *b"MZ";
#[cfg(target_os = "linux")]
const RENDERER_MAGIC: [u8; 4] = *b"\x7fELF";
#[cfg(target_os = "macos")]
const RENDERER_MAGIC: [u8; 4] = [0xcf, 0xfa, 0xed, 0xfe];

fn file(path: &Path) -> Result<PathBuf> {
    if !path.is_file() {
        return Err(VoiceError::new(format!(
            "STD resource missing: {}. Install the matching std-resources bundle beside the RynthVX executable, then rescan voices.",
            path.display()
        )));
    }
    Ok(path.canonicalize()?)
}
fn resource_root() -> Result<PathBuf> {
    let root = match crate::plugin::resource_directory() {
        Some(resources) => resources.join("std-resources"),
        None => {
            let exe = std::env::current_exe()?;
            let parent = exe
                .parent()
                .ok_or_else(|| VoiceError::new("RynthVX executable has no resource directory"))?;
            #[cfg(target_os = "macos")]
            if parent.ends_with("Contents/MacOS") {
                parent.join("../Resources/std-resources")
            } else {
                parent.join("std-resources")
            }
            #[cfg(not(target_os = "macos"))]
            parent.join("std-resources")
        }
    };
    Ok(root)
}

pub(super) fn resolve(bank: &Discovered) -> Result<StdResources> {
    let settings =
        crate::synthesis::settings::SynthesisSettings::load().map_err(VoiceError::new)?;
    use crate::synthesis::settings::PhonemeVersion;
    let version = if bank.family == VoiceFamily::R1Std {
        PhonemeVersion::R1Std
    } else {
        PhonemeVersion::R2Std
    };
    let roots = settings
        .phoneme_data
        .get(version)
        .map(Path::to_owned)
        .into_iter()
        .chain(settings.phoneme_sources.iter().cloned())
        .chain(crate::synthesis::install::phonemes_folder().ok())
        .chain(settings.scan_roots().into_iter().map(|(_, path)| path))
        .chain(settings.r2_ai_flat_models.clone());
    let pack = LanguagePack::find(roots, &bank.language, &bank.phoneset, bank.family)?;
    if let Some(expected) = bank.embedding_count {
        require(
            expected == pack.base_count,
            "STD phone table and bank embedding sizes differ",
        )?;
    }
    let directory = pack.directory;
    if bank.family == VoiceFamily::R1Std {
        let data = file(
            bank.data
                .as_ref()
                .ok_or_else(|| VoiceError::new("R1 data path missing"))?,
        )?;
        // On iOS the R1 renderer is linked statically into the app binary, so
        // there is no library file beside the executable to probe or dlopen.
        // Use the executable itself as the renderer resource identity (and
        // `Native::load` ignores the path on iOS).
        #[cfg(target_os = "ios")]
        return Ok(StdResources::R1 {
            metadata: bank.path.clone(),
            data,
            language_directory: directory.canonicalize()?,
            renderer_library: std::env::current_exe()?,
        });
        #[cfg(not(target_os = "ios"))]
        {
            let renderer = file(&resource_root()?.join(format!(
                "r1/{}r1_llsm2{}",
                std::env::consts::DLL_PREFIX,
                std::env::consts::DLL_SUFFIX
            )))?;
            let mut input = File::open(&renderer)?;
            let mut magic = [0; RENDERER_MAGIC.len()];
            input.read_exact(&mut magic)?;
            require(
                magic == RENDERER_MAGIC,
                "Invalid R1 renderer library in std-resources",
            )?;
            return Ok(StdResources::R1 {
                metadata: bank.path.clone(),
                data,
                language_directory: directory.canonicalize()?,
                renderer_library: renderer,
            });
        }
    }
    if bank.embedded_pitch {
        return Ok(StdResources::R2 {
            bank: bank.path.clone(),
            classifier_directory: directory.canonicalize()?,
            f0_model: None,
        });
    }
    Ok(StdResources::R2 {
        bank: bank.path.clone(),
        classifier_directory: directory.canonicalize()?,
        f0_model: Some(shared_pitch(&settings)?),
    })
}

pub(crate) fn validate_pitch(path: &Path) -> Result<PathBuf> {
    use crate::synthesis::r2_std::automatic_f0::AutomaticF0;
    if !path.is_file() {
        return Err(VoiceError::new(format!(
            "R2 STD pitch model not found: {}",
            path.display()
        )));
    }
    AutomaticF0::open(path).map_err(|err| {
        VoiceError::new(format!(
            "Cannot load R2 STD pitch model {}: {err}",
            path.display()
        ))
    })?;
    Ok(path.canonicalize()?)
}

pub(super) fn shared_pitch(
    settings: &crate::synthesis::settings::SynthesisSettings,
) -> Result<PathBuf> {
    use crate::synthesis::{install::apps, settings::PhonemeVersion};
    let help = format!(
        "{} > {} > {} > {}: {}",
        crate::i18n::t("Settings"),
        crate::i18n::t("Resources"),
        crate::i18n::t("Pronunciation Models"),
        crate::i18n::t("+ Add File"),
        crate::i18n::t("Select f0.dnni from your Synthesizer V Studio Flat installation."),
    );
    if let Some(path) = &settings.r2_std_pitch_model {
        return validate_pitch(path).map_err(|err| VoiceError::new(format!("{err}. {help}")));
    }

    let bundled = resource_root()?.join("r2/f0.dnni");
    let configured = settings
        .phoneme_data
        .get(PhonemeVersion::R2Std)
        .into_iter()
        .chain(settings.phoneme_sources.iter().map(PathBuf::as_path))
        .chain(settings.r2_ai_flat_models.as_deref())
        .map(|dir| {
            if dir.ends_with("clf-data") || dir.ends_with("clf-data2") {
                dir.parent().unwrap_or(dir)
            } else {
                dir
            }
        });
    let model_folders = crate::synthesis::install::pronunciation_models_root()
        .into_iter()
        .chain(crate::synthesis::advanced_dictionary::registry::sources().unwrap_or_default())
        .filter(|path| path.is_dir());
    let candidates = model_folders
        .map(|dir| dir.join("f0.dnni"))
        .chain(std::iter::once(bundled))
        .chain(configured.map(|dir| dir.join("f0.dnni")))
        .chain(
            apps::flat_resource_folders()
                .into_iter()
                .map(|dir| dir.join("f0.dnni")),
        );
    let mut invalid = None;
    for path in candidates.filter(|path| path.is_file()) {
        match validate_pitch(&path) {
            Ok(model) => return Ok(model),
            Err(error) => invalid = Some(error),
        }
    }
    let reason = invalid.map_or_else(
        || "This R2 STD voice needs a shared pitch model (f0.dnni).".to_owned(),
        |err| err.to_string(),
    );
    Err(VoiceError::new(format!("{reason} {help}")))
}
