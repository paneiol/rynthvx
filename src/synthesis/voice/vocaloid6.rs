//! VOCALOID6 voice package support: detection of `v6.yaml` + `bank.json`
//! packages, raw VOCALOID6 model folders (which have neither file and get a
//! small generated package in the app data folder instead), and a safe wrapper
//! over the vendored Freeloid OpenV6 engine (`native/freeloid`). Voicebanks are
//! never bundled.
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, OnceLock};
use freeloid_engine_v6::VoiceBank;
use super::{
    Result, VoiceArtwork, VoiceAvailability, VoiceCatalogEntry, VoiceConfiguration,
    VoiceError, VoiceFamily, VoiceRevision,
};

const CONFIG_FILE: &str = "v6.yaml";
const REGISTRATION_FILE: &str = "bank.json";
const GENERATED_DIRECTORY: &str = "vocaloid6-packages";
const GENERATION_ENV: &str = "RYNTHVX_V6_PACKAGE_DIR";
const SHARED_PITCH: &str = "VOCALOID6.vpit";
const SHARED_TIMING: &str = "VOCALOID6.vtmg";
const DEFAULT_LANGUAGES: i32 = 19;
const STAMP_FILE: &str = "raw-source.txt";
/// Bump when generated packages change shape so existing ones are rebuilt.
const STAMP_GENERATOR: u32 = 1;
const COPIED_FROM_RAW: [&str; 7] = [
    "character.yaml", "icon.png", "standing.png", "banner.png", "portrait.png", "logo.png",
    "profile.png",
];

#[derive(Clone, Debug)]
pub(crate) struct V6Voice {
    /// Identity path on disk (the package directory; for raw model folders this
    /// is the generated package in the app data folder).
    pub directory: PathBuf,
    pub database_id: String,
    pub language_id: i32,
    pub bank: VoiceBank,
    pub configuration: VoiceConfiguration,
}

/// True when the directory directly holds a V6 package configuration.
pub(crate) fn is_bank(path: &Path) -> bool {
    path.is_dir() && path.join(CONFIG_FILE).is_file() && path.join(REGISTRATION_FILE).is_file()
}

/// RynthVX spells the V6 Chinese language "mandarin"; the package label is "chinese".
fn language_name(language_id: i32, fallback: &str) -> &str {
    match language_id {
        0 => "japanese",
        1 => "english",
        4 => "mandarin",
        _ => fallback,
    }
}

fn describe(bank: VoiceBank) -> Option<V6Voice> {
    if !is_bank(&bank.root) {
        return None;
    }
    let language_id = bank.language_id()?;
    let name = if bank.name.is_empty() {
        bank.root.file_name().map_or_else(|| "VOCALOID6".to_owned(), |name| name.to_string_lossy().into_owned())
    } else { bank.name.clone() };
    let language = language_name(language_id, bank.language.as_str()).to_owned();
    let mut configuration = VoiceConfiguration::vocaloid6(
        name.clone(),
        "6.0.0".into(),
        "VOCALOID6".into(),
        language.clone(),
    );
    // The package's `Languages` bitmask may declare more than the default language.
    let mut languages = vec![language];
    for id in bank.language_ids() {
        if matches!(id, 0 | 1 | 4) {
            let label = language_name(id, "");
            if !languages.iter().any(|known| known == label) {
                languages.push(label.to_owned());
            }
        }
    }
    configuration.set_supported_languages(languages);
    Some(V6Voice { directory: bank.root.clone(), database_id: format!("v6:{name}"), language_id, bank, configuration })
}

/// A package directory (`v6.yaml` + `bank.json`) as a voice.
fn package_voice(path: &Path) -> Result<Option<V6Voice>> {
    if !is_bank(path) {
        return Ok(None);
    }
    let bank = path.canonicalize()?;
    let package = VoiceBank::from_voice_path(bank.clone()).ok_or_else(|| {
        VoiceError::new("VOCALOID6 voice package is missing model files or has an invalid v6.yaml / bank.json")
    })?;
    Ok(describe(package))
}

// ---------------------------------------------------------------------------
// Raw VOCALOID6 model folders
//
// A VOCALOID6 installation stores each voicebank as a plain folder of model
// files (`<name>.vtb2`, `<name>.vpit`, `<name>.vtmg`), while banks without
// their own timing or pitch model borrow `VOCALOID6.vtmg` / `VOCALOID6.vpit`
// from the parent `Model` folder. Such folders have no `v6.yaml`/`bank.json`,
// so we describe them from the files themselves and materialize a tiny
// self-contained package (config files + hard links, or copies when linking is
// not possible) under the app data folder. The user's folder is never
// modified.
// ---------------------------------------------------------------------------

struct RawModel {
    /// Stem of the `.vtb2` file; also the timing model name (`TModelName`).
    timbre: String,
    timbre_path: PathBuf,
    /// Pitch model name (`PModelName`); `"VOCALOID6"` when it borrows the shared model.
    pitch_model: String,
    pitch_path: PathBuf,
    timing_path: PathBuf,
}

struct RawScan {
    /// True when the directory holds at least one `.vtb2` model file.
    detected: bool,
    models: Vec<RawModel>,
    warnings: Vec<String>,
}

fn raw_scan(directory: &Path) -> RawScan {
    let mut scan = RawScan { detected: false, models: Vec::new(), warnings: Vec::new() };
    let Ok(entries) = fs::read_dir(directory) else { return scan; };
    let mut timbres: Vec<(String, PathBuf)> = entries
        .flatten()
        .map(|entry| entry.path())
        .filter(|path| path.is_file())
        .filter_map(|path| {
            let extension = path.extension()?.to_str()?;
            if !extension.eq_ignore_ascii_case("vtb2") { return None; }
            let stem = path.file_stem()?.to_string_lossy().into_owned();
            // Skip AppleDouble metadata files (`._name.vtb2`) created by macOS/iOS.
            (!stem.is_empty() && !stem.starts_with("._")).then_some((stem, path))
        })
        .collect();
    if timbres.is_empty() {
        return scan;
    }
    scan.detected = true;
    timbres.sort_by(|left, right| {
        left.0.to_lowercase().cmp(&right.0.to_lowercase()).then_with(|| left.0.cmp(&right.0))
    });
    let mut shared_dirs = vec![directory.to_path_buf()];
    if let Some(parent) = directory.parent() && parent != directory {
        shared_dirs.push(parent.to_path_buf());
    }
    let shared = |name: &str| shared_dirs.iter().map(|dir| dir.join(name)).find(|path| path.is_file());
    for (timbre, timbre_path) in timbres {
        let own_pitch = directory.join(format!("{timbre}.vpit"));
        let (pitch_model, pitch_path) = if own_pitch.is_file() {
            (timbre.clone(), own_pitch)
        } else if let Some(path) = shared(SHARED_PITCH) {
            ("VOCALOID6".to_owned(), path)
        } else {
            scan.warnings.push(format!(
                "{}: {timbre}.vtb2 has no {timbre}.vpit and no shared {SHARED_PITCH} was found next to it",
                directory.display()
            ));
            continue;
        };
        let own_timing = directory.join(format!("{timbre}.vtmg"));
        let timing_path = if own_timing.is_file() {
            own_timing
        } else if let Some(path) = shared(SHARED_TIMING) {
            path
        } else {
            scan.warnings.push(format!(
                "{}: {timbre}.vtb2 has no {timbre}.vtmg and no shared {SHARED_TIMING} was found next to it",
                directory.display()
            ));
            continue;
        };
        scan.models.push(RawModel { timbre, timbre_path, pitch_model, pitch_path, timing_path });
    }
    scan
}

fn parse_character_yaml(text: &str, key: &str) -> Option<String> {
    for line in text.lines() {
        let line = line.trim();
        if line.is_empty() || line.starts_with('#') { continue; }
        let Some((name, value)) = line.split_once(':') else { continue; };
        if !name.trim().eq_ignore_ascii_case(key) { continue; }
        let mut value = value.trim();
        if value.len() >= 2
            && ((value.starts_with('"') && value.ends_with('"'))
                || (value.starts_with('\'') && value.ends_with('\'')))
        {
            value = &value[1..value.len() - 1];
        }
        if !value.is_empty() { return Some(value.to_owned()); }
    }
    None
}

/// Display name stored in a folder's `character.txt` / `character.yaml`.
fn character_name(root: &Path) -> Option<String> {
    if let Ok(text) = fs::read_to_string(root.join("character.txt")) {
        for line in text.lines() {
            if let Some((key, value)) = line.split_once('=')
                && key.trim().eq_ignore_ascii_case("name")
            {
                let value = value.trim();
                if !value.is_empty() { return Some(value.to_owned()); }
            }
        }
    }
    fs::read_to_string(root.join("character.yaml"))
        .ok()
        .and_then(|text| parse_character_yaml(&text, "name"))
}

fn generated_root() -> std::result::Result<PathBuf, String> {
    if let Some(directory) = std::env::var_os(GENERATION_ENV).filter(|value| !value.is_empty()) {
        return Ok(PathBuf::from(directory));
    }
    crate::platform::settings_directory().map(|directory| directory.join(GENERATED_DIRECTORY))
}

fn fnv1a(bytes: &[u8], mut hash: u64) -> u64 {
    for &byte in bytes {
        hash ^= u64::from(byte);
        hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
    }
    hash
}

fn sanitized_component(value: &str) -> String {
    value.chars()
        .map(|ch| if ch.is_ascii_alphanumeric() || matches!(ch, ' ' | '-' | '_') { ch } else { '_' })
        .take(40)
        .collect::<String>()
        .trim_matches(|ch: char| ch == ' ' || ch == '.')
        .to_owned()
}

fn generated_directory(root: &Path, raw: &Path, timbre: &str) -> PathBuf {
    let mut hash = fnv1a(raw.to_string_lossy().as_bytes(), 0xcbf2_9ce4_8422_2325);
    hash = fnv1a(&[0], hash);
    hash = fnv1a(timbre.as_bytes(), hash);
    let folder = raw.file_name().map(|name| name.to_string_lossy().into_owned()).unwrap_or_default();
    let short = sanitized_component(&folder);
    if short.is_empty() {
        root.join(format!("voice-{hash:016x}"))
    } else {
        root.join(format!("{short}-{hash:016x}"))
    }
}

fn bank_id(raw: &Path, timbre: &str, multiple: bool) -> String {
    let id: String = raw
        .file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_default()
        .chars()
        .filter(|ch| ch.is_ascii_alphanumeric())
        .map(|ch| ch.to_ascii_uppercase())
        .take(24)
        .collect();
    if multiple {
        let suffix = fnv1a(timbre.as_bytes(), 0xcbf2_9ce4_8422_2325) as u32;
        let prefix: String = id.chars().take(16).collect();
        return format!("{prefix}{suffix:08X}");
    }
    if id.is_empty() { "BANK".to_owned() } else { id }
}

fn json_string(value: &str) -> String {
    let mut out = String::from("\"");
    for ch in value.chars() {
        match ch {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            ch if (ch as u32) < 0x20 => out.push_str(&format!("\\u{:04x}", ch as u32)),
            ch => out.push(ch),
        }
    }
    out.push('"');
    out
}

fn file_stamp(path: &Path) -> String {
    let metadata = fs::metadata(path).ok();
    let length = metadata.as_ref().map_or(0, |metadata| metadata.len());
    let modified = metadata
        .and_then(|metadata| metadata.modified().ok())
        .and_then(|time| time.duration_since(std::time::UNIX_EPOCH).ok())
        .map_or(0, |elapsed| elapsed.as_nanos());
    format!("{}|{length}|{modified}", path.display())
}

/// Everything that changes what a generated package should contain. When this
/// matches the stamp inside the package directory the existing package is kept.
fn source_stamp(raw: &Path, display: &str, timbre: &str, pitch_model: &str, model: &RawModel) -> String {
    let mut stamp = format!(
        "generator={STAMP_GENERATOR}\nraw={}\ndisplay={display}\ntimbre={timbre}\npitch_model={pitch_model}\ntimbre_file={}\npitch_file={}\ntiming_file={}\n",
        raw.display(),
        file_stamp(&model.timbre_path),
        file_stamp(&model.pitch_path),
        file_stamp(&model.timing_path),
    );
    for name in std::iter::once("character.txt").chain(COPIED_FROM_RAW) {
        stamp.push_str(&file_stamp(&raw.join(name)));
        stamp.push('\n');
    }
    stamp
}

fn generated_package_is_current(directory: &Path, stamp: &str, timbre: &str, pitch_model: &str) -> bool {
    fs::read_to_string(directory.join(STAMP_FILE)).is_ok_and(|stored| stored == stamp)
        && directory.join(CONFIG_FILE).is_file()
        && directory.join(REGISTRATION_FILE).is_file()
        && directory.join("character.txt").is_file()
        && directory.join(format!("{timbre}.vtb2")).is_file()
        && directory.join(format!("{timbre}.vtmg")).is_file()
        && directory.join(format!("{pitch_model}.vpit")).is_file()
}

fn link_or_copy(source: &Path, destination: &Path) -> std::io::Result<()> {
    match fs::hard_link(source, destination) {
        Ok(()) => Ok(()),
        Err(_) => fs::copy(source, destination).map(drop),
    }
}

fn generation_lock() -> &'static Mutex<()> {
    static LOCK: OnceLock<Mutex<()>> = OnceLock::new();
    LOCK.get_or_init(|| Mutex::new(()))
}

fn ensure_generated_package(raw: &Path, base_name: &str, multiple: bool, model: &RawModel) -> std::result::Result<PathBuf, String> {
    let root = generated_root()?;
    let display = if multiple { format!("{base_name} ({})", model.timbre) } else { base_name.to_owned() };
    let stamp = source_stamp(raw, &display, &model.timbre, &model.pitch_model, model);
    let directory = generated_directory(&root, raw, &model.timbre);
    // Serialize generation: voice folders are scanned in parallel.
    let _guard = generation_lock().lock().unwrap_or_else(|poisoned| poisoned.into_inner());
    if generated_package_is_current(&directory, &stamp, &model.timbre, &model.pitch_model) {
        return Ok(directory);
    }
    fs::create_dir_all(&root).map_err(|error| format!("Cannot create {}: {error}", root.display()))?;
    let temporary = root.join(format!(
        ".tmp-{}-{:016x}",
        std::process::id(),
        fnv1a(stamp.as_bytes(), 0xcbf2_9ce4_8422_2325)
    ));
    let _ = fs::remove_dir_all(&temporary);
    let build = || -> std::io::Result<()> {
        fs::create_dir_all(&temporary)?;
        let bank_id = bank_id(raw, &model.timbre, multiple);
        fs::write(
            temporary.join(CONFIG_FILE),
            format!("format_version: 1\nbank_id: {bank_id}\nlanguage_id: 0\n"),
        )?;
        fs::write(
            temporary.join(REGISTRATION_FILE),
            format!(
                "{{\"Components\\\\{bank_id}\":{{\"PModelName\":{},\"TModelName\":{},\"NPIdx\":0,\"Languages\":{DEFAULT_LANGUAGES}}}}}",
                json_string(&model.pitch_model),
                json_string(&model.timbre),
            ),
        )?;
        link_or_copy(&model.timbre_path, &temporary.join(format!("{}.vtb2", model.timbre)))?;
        link_or_copy(&model.pitch_path, &temporary.join(format!("{}.vpit", model.pitch_model)))?;
        link_or_copy(&model.timing_path, &temporary.join(format!("{}.vtmg", model.timbre)))?;
        fs::write(temporary.join("character.txt"), format!("name={display}\n"))?;
        for name in COPIED_FROM_RAW {
            let source = raw.join(name);
            if source.is_file() {
                let _ = fs::copy(&source, temporary.join(name));
            }
        }
        // Artwork paths named in the raw folder's character.yaml.
        if let Ok(yaml) = fs::read_to_string(raw.join("character.yaml")) {
            for key in ["image", "portrait"] {
                if let Some(relative) = parse_character_yaml(&yaml, key) {
                    let relative = Path::new(&relative);
                    if relative.is_relative() && !relative.components().any(|part| matches!(part, std::path::Component::ParentDir)) {
                        let source = raw.join(relative);
                        let target = temporary.join(relative);
                        if source.is_file() && !target.exists() {
                            if let Some(parent) = target.parent() { let _ = fs::create_dir_all(parent); }
                            let _ = fs::copy(&source, &target);
                        }
                    }
                }
            }
        }
        fs::write(temporary.join(STAMP_FILE), &stamp)?;
        Ok(())
    };
    if let Err(error) = build() {
        let _ = fs::remove_dir_all(&temporary);
        return Err(format!("Cannot prepare a VOCALOID6 package for {}: {error}", raw.display()));
    }
    // Swap the new package in by renaming the old one aside first: on Windows a
    // directory holding files another thread has open cannot simply be deleted.
    let backup = root.join(format!(
        ".old-{}-{:016x}",
        std::process::id(),
        fnv1a(directory.to_string_lossy().as_bytes(), 0xcbf2_9ce4_8422_2325)
    ));
    let _ = fs::remove_dir_all(&backup);
    let moved_old = if directory.exists() {
        match fs::rename(&directory, &backup) {
            Ok(()) => true,
            Err(error) => {
                let _ = fs::remove_dir_all(&temporary);
                return Err(format!(
                    "Cannot replace generated VOCALOID6 package {}: {error}",
                    directory.display()
                ));
            }
        }
    } else {
        false
    };
    if let Err(error) = fs::rename(&temporary, &directory) {
        // Restore the previous package when the new one cannot be moved in.
        if moved_old {
            let _ = fs::rename(&backup, &directory);
        }
        let _ = fs::remove_dir_all(&temporary);
        return Err(format!(
            "Cannot install generated VOCALOID6 package {}: {error}",
            directory.display()
        ));
    }
    if moved_old {
        let _ = fs::remove_dir_all(&backup);
    }
    Ok(directory)
}

/// Generated packages (or warnings when there are none) for a raw model folder.
fn raw_packages(directory: &Path) -> Result<Option<(Vec<PathBuf>, Vec<String>)>> {
    if !directory.is_dir() {
        return Ok(None);
    }
    let canonical = directory.canonicalize().unwrap_or_else(|_| directory.to_path_buf());
    let scan = raw_scan(&canonical);
    if !scan.detected {
        return Ok(None);
    }
    let mut warnings = scan.warnings;
    if scan.models.is_empty() {
        return Ok(Some((Vec::new(), warnings)));
    }
    let base_name = character_name(&canonical).unwrap_or_else(|| {
        canonical.file_name().map_or_else(|| "VOCALOID6 voice".to_owned(), |name| name.to_string_lossy().into_owned())
    });
    let multiple = scan.models.len() > 1;
    let mut packages = Vec::new();
    for model in &scan.models {
        match ensure_generated_package(&canonical, &base_name, multiple, model) {
            Ok(package) => packages.push(package),
            Err(error) => warnings.push(error),
        }
    }
    Ok(Some((packages, warnings)))
}

/// The V6 package a path selects: a real package, or the first model of a raw
/// VOCALOID6 model folder (generating its package when needed).
pub(crate) fn native_voice(path: &Path) -> Result<Option<V6Voice>> {
    if is_bank(path) {
        return package_voice(path);
    }
    let Some((packages, warnings)) = raw_packages(path)? else { return Ok(None); };
    let Some(package) = packages.first() else {
        return Err(VoiceError::new(warnings.first().cloned().unwrap_or_else(|| {
            "VOCALOID6 model folder has no renderable .vtb2 model".into()
        })));
    };
    package_voice(package)
}

/// True when `path` names a renderable V6 package or raw model folder.
pub(crate) fn available(path: &Path) -> bool {
    if is_bank(path) {
        return VoiceBank::from_voice_path(path.to_path_buf()).is_some();
    }
    path.is_dir() && !raw_scan(&path.canonicalize().unwrap_or_else(|_| path.to_path_buf())).models.is_empty()
}

/// Catalog entries for a package directory (one entry) or a raw VOCALOID6
/// model folder (one entry per `.vtb2` model).
pub(crate) fn native_entries(path: &Path) -> Result<Option<(Vec<VoiceCatalogEntry>, Vec<String>)>> {
    if is_bank(path) {
        return Ok(package_voice(path)?.map(|voice| (vec![voice.catalog_entry()], Vec::new())));
    }
    let Some((packages, mut warnings)) = raw_packages(path)? else { return Ok(None); };
    let mut entries = Vec::new();
    for package in packages {
        match package_voice(&package) {
            Ok(Some(voice)) => entries.push(voice.catalog_entry()),
            Ok(None) => warnings.push(format!("{}: generated package is not a VOCALOID6 package", package.display())),
            Err(error) => warnings.push(format!("{}: {error}", package.display())),
        }
    }
    Ok(Some((entries, warnings)))
}

impl V6Voice {
    pub fn load(path: &Path) -> Result<Self> {
        native_voice(path)?.ok_or_else(|| {
            VoiceError::new("Select a VOCALOID6 voice package or model folder (v6.yaml + bank.json, or .vtb2 models)")
        })
    }
    pub fn catalog_entry(&self) -> VoiceCatalogEntry {
        let artwork = |path: &Option<PathBuf>| path.as_ref().and_then(|path| VoiceArtwork::from_file(path.clone()).ok());
        VoiceCatalogEntry {
            database_id: self.database_id.clone(),
            revision: VoiceRevision::release(6),
            model_version: Some(self.configuration.model_version),
            family: Some(VoiceFamily::Vocaloid6),
            directory: self.directory.clone(),
            display_name: self.configuration.name.clone(),
            vendor: self.configuration.vendor.clone(),
            localized_names: Default::default(),
            localized_vendors: Default::default(),
            genres: Vec::new(),
            gender: None,
            pitch_range: None,
            languages: self.configuration.supported_languages.clone(),
            icon: artwork(&self.bank.profile),
            portrait: artwork(&self.bank.portrait),
            availability: VoiceAvailability::Loadable,
            configuration: Some(self.configuration.clone()),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::synthesis::voice::VoiceCatalog;

    /// Keeps generated packages of raw-folder tests out of the user's real
    /// app data folder.
    fn test_packages_dir() -> PathBuf {
        static DIR: OnceLock<PathBuf> = OnceLock::new();
        DIR.get_or_init(|| {
            let dir = std::env::temp_dir().join(format!("rynthvx-v6-packages-test-{}", std::process::id()));
            let _ = fs::create_dir_all(&dir);
            // SAFETY: set once before any raw-model test generates a package;
            // no other code in the test binary changes this variable.
            unsafe { std::env::set_var(GENERATION_ENV, &dir) };
            dir
        }).clone()
    }

    fn temp_root(label: &str) -> PathBuf {
        let unique = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos();
        let root = std::env::temp_dir().join(format!("rynthvx-v6-test-{label}-{}-{unique}", std::process::id()));
        fs::create_dir_all(&root).unwrap();
        root
    }

    fn png_header(width: u32, height: u32) -> Vec<u8> {
        let mut bytes = vec![0x89, b'P', b'N', b'G', 0x0d, 0x0a, 0x1a, 0x0a];
        bytes.extend_from_slice(&13u32.to_be_bytes());
        bytes.extend_from_slice(b"IHDR");
        bytes.extend_from_slice(&width.to_be_bytes());
        bytes.extend_from_slice(&height.to_be_bytes());
        bytes.extend_from_slice(&[8, 6, 0, 0, 0, 0, 0, 0, 0]);
        bytes
    }

    fn package(label: &str) -> PathBuf {
        let root = temp_root(label);
        let bank = root.join("Test Voice V6");
        fs::create_dir_all(&bank).unwrap();
        fs::write(bank.join("v6.yaml"), "format_version: 1\nbank_id: TESTBANK\nlanguage_id: 0\n").unwrap();
        fs::write(bank.join("bank.json"), r#"{"Components\\TESTBANK":{"PModelName":"test","TModelName":"test","NPIdx":0}}"#).unwrap();
        fs::write(bank.join("character.txt"), "name=Test Voice (V6)\n").unwrap();
        fs::write(bank.join("test.vtb2"), b"timbre").unwrap();
        fs::write(bank.join("test.vpit"), b"pitch").unwrap();
        fs::write(bank.join("test.vtmg"), b"timing").unwrap();
        root
    }

    #[test]
    fn package_becomes_a_catalog_entry_with_artwork() {
        let root = package("entry");
        let bank = root.join("Test Voice V6");
        fs::write(bank.join("icon.png"), png_header(60, 60)).unwrap();
        fs::write(bank.join("standing.png"), png_header(256, 512)).unwrap();
        let catalog = super::super::VoiceCatalog::scan(&root).unwrap();
        assert_eq!(catalog.entries.len(), 1);
        let entry = &catalog.entries[0];
        assert_eq!(entry.database_id, "v6:Test Voice (V6)");
        assert_eq!(entry.display_name, "Test Voice (V6)");
        assert_eq!(entry.family, Some(VoiceFamily::Vocaloid6));
        assert_eq!(entry.revision, VoiceRevision::release(6));
        assert_eq!(entry.directory, bank.canonicalize().unwrap());
        assert_eq!(entry.languages, ["japanese", "english", "mandarin"]);
        assert!(entry.availability.is_loadable());
        assert!(entry.configuration.as_ref().is_some_and(|config| config.family == VoiceFamily::Vocaloid6));
        let icon = entry.icon.clone().expect("icon.png becomes the catalog icon");
        let portrait = entry.portrait.clone().expect("standing.png becomes the catalog portrait");
        assert!(matches!(icon, VoiceArtwork::File { ref path, .. } if path == &bank.canonicalize().unwrap().join("icon.png")));
        assert!(matches!(portrait, VoiceArtwork::File { ref path, .. } if path == &bank.canonicalize().unwrap().join("standing.png")));
        assert!(available(&bank));
        let voice = native_voice(&bank).unwrap().unwrap();
        assert_eq!(voice.language_id, 0);
        assert!(matches!(VoiceBank::from_voice_path(bank.clone()), Some(bank) if bank.model_paths().is_some()));
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn package_without_models_is_rejected_but_not_mistaken_for_a_bank() {
        let root = package("models");
        let bank = root.join("Test Voice V6");
        fs::remove_file(bank.join("test.vtb2")).unwrap();
        assert!(is_bank(&bank));
        assert!(!available(&bank));
        assert!(native_voice(&bank).is_err());
        assert!(native_voice(&root).unwrap().is_none());
        // Scanning the broken package directly reports the problem instead of hiding it.
        assert!(super::super::VoiceCatalog::scan(&bank).is_err());
        fs::remove_file(bank.join("bank.json")).unwrap();
        assert!(!is_bank(&bank));
        assert!(native_voice(&bank).unwrap().is_none());
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn raw_model_folder_becomes_a_package_without_manifest_files() {
        let _ = test_packages_dir();
        let root = temp_root("raw-single");
        let bank = root.join("Adachi Rei V6 RAW");
        fs::create_dir_all(&bank).unwrap();
        fs::write(bank.join("character.txt"), "name=Adachi Rei\n").unwrap();
        fs::write(bank.join("icon.png"), png_header(60, 60)).unwrap();
        fs::write(bank.join("Adachi_Rei_V6.vtb2"), b"timbre").unwrap();
        fs::write(bank.join("Adachi_Rei_V6.vpit"), b"pitch").unwrap();
        fs::write(bank.join("Adachi_Rei_V6.vtmg"), b"timing").unwrap();
        assert!(!is_bank(&bank));
        assert!(available(&bank));
        let catalog = VoiceCatalog::scan(&bank).unwrap();
        assert_eq!(catalog.entries.len(), 1, "warnings: {:?}", catalog.warnings);
        let entry = &catalog.entries[0];
        assert_eq!(entry.family, Some(VoiceFamily::Vocaloid6));
        assert_eq!(entry.display_name, "Adachi Rei");
        assert_eq!(entry.database_id, "v6:Adachi Rei");
        assert_eq!(entry.languages, ["japanese", "english", "mandarin"]);
        assert!(entry.availability.is_loadable());
        assert_ne!(entry.directory, bank.canonicalize().unwrap());
        assert!(is_bank(&entry.directory), "generated package lives at {}", entry.directory.display());
        assert_eq!(fs::read(entry.directory.join("Adachi_Rei_V6.vtb2")).unwrap(), b"timbre");
        assert_eq!(fs::read(entry.directory.join("Adachi_Rei_V6.vpit")).unwrap(), b"pitch");
        assert_eq!(fs::read(entry.directory.join("Adachi_Rei_V6.vtmg")).unwrap(), b"timing");
        assert!(entry.icon.is_some(), "raw artwork is carried into the generated package");
        let voice = native_voice(&entry.directory).unwrap().unwrap();
        assert_eq!(voice.language_id, 0);
        assert!(voice.bank.model_paths().is_some());
        // Loading the raw folder directly selects the same voice and reuses its package.
        let direct = native_voice(&bank).unwrap().unwrap();
        assert_eq!(direct.directory, entry.directory);
        // Scanning the parent container finds the same single voice.
        let parent = VoiceCatalog::scan(&root).unwrap();
        assert_eq!(parent.entries.len(), 1, "warnings: {:?}", parent.warnings);
        assert_eq!(parent.entries[0].directory, entry.directory);
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn appledouble_copies_of_models_are_not_listed_as_banks() {
        let _ = test_packages_dir();
        let root = temp_root("raw-appledouble");
        let bank = root.join("Adachi Rei V6 RAW");
        fs::create_dir_all(&bank).unwrap();
        fs::write(bank.join("character.txt"), "name=Adachi Rei\n").unwrap();
        fs::write(bank.join("Adachi_Rei_V6.vtb2"), b"timbre").unwrap();
        fs::write(bank.join("Adachi_Rei_V6.vpit"), b"pitch").unwrap();
        fs::write(bank.join("Adachi_Rei_V6.vtmg"), b"timing").unwrap();
        // macOS/iOS metadata companions: tiny files that share the real model's extension.
        fs::write(bank.join("._Adachi_Rei_V6.vtb2"), b"\0\x05\x16\x07").unwrap();
        fs::write(bank.join("._Adachi_Rei_V6.vpit"), b"\0\x05\x16\x07").unwrap();
        let scan = raw_scan(&bank);
        assert!(scan.detected);
        assert_eq!(scan.models.len(), 1, "warnings: {:?}", scan.warnings);
        assert!(scan.warnings.is_empty(), "warnings: {:?}", scan.warnings);
        let catalog = VoiceCatalog::scan(&bank).unwrap();
        assert_eq!(catalog.entries.len(), 1, "warnings: {:?}", catalog.warnings);
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn raw_folder_models_use_own_or_shared_parent_models() {
        let _ = test_packages_dir();
        let root = temp_root("raw-multi");
        let model = root.join("Model");
        let bank = model.join("HATSUNE MIKU V6 RAW");
        fs::create_dir_all(&bank).unwrap();
        fs::write(model.join("VOCALOID6.vpit"), b"shared-pitch").unwrap();
        fs::write(model.join("VOCALOID6.vtmg"), b"shared-timing").unwrap();
        // One model with its own pitch and timing, one relying on the shared parent files.
        fs::write(bank.join("MIKU_ORIGINAL.vtb2"), b"t1").unwrap();
        fs::write(bank.join("MIKU_ORIGINAL.vpit"), b"p1").unwrap();
        fs::write(bank.join("MIKU_ORIGINAL.vtmg"), b"m1").unwrap();
        fs::write(bank.join("MIKU_SOFT.vtb2"), b"t2").unwrap();
        let catalog = VoiceCatalog::scan(&bank).unwrap();
        assert_eq!(catalog.entries.len(), 2, "warnings: {:?}", catalog.warnings);
        let mut names: Vec<_> = catalog.entries.iter().map(|entry| entry.display_name.clone()).collect();
        names.sort();
        assert_eq!(names, ["HATSUNE MIKU V6 RAW (MIKU_ORIGINAL)", "HATSUNE MIKU V6 RAW (MIKU_SOFT)"]);
        let original = catalog.entries.iter().find(|entry| entry.display_name.contains("ORIGINAL")).unwrap();
        let soft = catalog.entries.iter().find(|entry| entry.display_name.contains("SOFT")).unwrap();
        assert_ne!(original.directory, soft.directory);
        assert_eq!(fs::read(soft.directory.join("MIKU_SOFT.vtb2")).unwrap(), b"t2");
        assert_eq!(fs::read(soft.directory.join("VOCALOID6.vpit")).unwrap(), b"shared-pitch");
        assert_eq!(fs::read(soft.directory.join("MIKU_SOFT.vtmg")).unwrap(), b"shared-timing");
        assert_eq!(fs::read(soft.directory.join("character.txt")).unwrap(), b"name=HATSUNE MIKU V6 RAW (MIKU_SOFT)\n");
        let voice = native_voice(&soft.directory).unwrap().unwrap();
        assert_eq!(voice.configuration.name, "HATSUNE MIKU V6 RAW (MIKU_SOFT)");
        // Scanning the parent model directory finds both voices and ignores the shared files.
        let parent = VoiceCatalog::scan(&model).unwrap();
        assert_eq!(parent.entries.len(), 2, "warnings: {:?}", parent.warnings);
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn raw_model_without_timing_anywhere_is_reported_not_rendered() {
        let _ = test_packages_dir();
        let root = temp_root("raw-missing");
        let bank = root.join("asa like");
        fs::create_dir_all(&bank).unwrap();
        fs::write(bank.join("asa.vtb2"), b"t").unwrap();
        fs::write(bank.join("asa.vpit"), b"p").unwrap();
        let catalog = VoiceCatalog::scan(&bank).unwrap();
        assert!(catalog.entries.is_empty());
        assert!(catalog.warnings.iter().any(|warning| warning.contains(SHARED_TIMING)), "warnings: {:?}", catalog.warnings);
        assert!(!available(&bank));
        assert!(native_voice(&bank).is_err());
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn generated_package_is_rebuilt_when_the_raw_model_set_changes() {
        let _ = test_packages_dir();
        let root = temp_root("raw-rebuild");
        let bank = root.join("Rebuild Voice");
        fs::create_dir_all(&bank).unwrap();
        fs::write(bank.join("one.vtb2"), b"timbre1").unwrap();
        fs::write(bank.join("one.vpit"), b"pitch1").unwrap();
        fs::write(bank.join("one.vtmg"), b"timing1").unwrap();
        let first = VoiceCatalog::scan(&bank).unwrap();
        assert_eq!(first.entries.len(), 1);
        let directory = first.entries[0].directory.clone();
        assert_eq!(fs::read(directory.join("one.vtb2")).unwrap(), b"timbre1");
        // A new model in the same folder adds a package, and a changed model is refreshed.
        fs::write(bank.join("two.vtb2"), b"timbre2").unwrap();
        fs::write(bank.join("two.vpit"), b"pitch2").unwrap();
        fs::write(bank.join("two.vtmg"), b"timing2").unwrap();
        fs::write(bank.join("one.vtb2"), b"timbre1-changed").unwrap();
        let second = VoiceCatalog::scan(&bank).unwrap();
        assert_eq!(second.entries.len(), 2, "warnings: {:?}", second.warnings);
        let one = second.entries.iter().find(|entry| entry.display_name.ends_with("(one)")).unwrap();
        assert_eq!(one.directory, directory);
        assert_eq!(fs::read(directory.join("one.vtb2")).unwrap(), b"timbre1-changed");
        // character.txt now carries the multi-model name so the catalog name stays unique.
        assert_eq!(fs::read(directory.join("character.txt")).unwrap(), b"name=Rebuild Voice (one)\n");
        let _ = fs::remove_dir_all(&root);
    }
}
