//! Embedded VOCALOID6 (`v6`) synthesis runtime for Freeloid.
#![allow(dead_code)] // Ported synthesis modules expose the complete reference surface.
//!
//! The crate exposes an engine-neutral catalog/import contract
//! ([`scan_voice_choices`], [`install_voice_choice`]), a per-voice runtime
//! ([`V6Engine`]) with phrase rendering and caching, and phrase timing helpers
//! used by the Freeloid editor adapter.

mod base64;
mod error;
mod fft;
mod frame_driver;
mod frame_synth;
mod g2p;
mod json;
mod local_voice;
mod md5;
mod model_file;
mod networks;
mod parallel;
mod phoneme_conversion;
mod phonemizer;
mod pitch_model;
mod score_features;
mod speakers;
mod speex_resampler;
mod synthesizer;
mod tables;
mod timing;
mod types;
mod util;
mod voice_package;
mod vpit_features;
mod vsm_pitch;
mod vtmg_model;

use std::collections::{HashMap, VecDeque};
use std::fs;
use std::hash::{Hash, Hasher};
use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, OnceLock};

use anyhow::{Context, Result, ensure};
use freeloid_engine_api::{
    EngineSetting, EngineSettingValue, EngineSettingsContext, EngineVoiceSettings,
    KeyboardPreviewRequest, KeyboardReference, VoiceChoice, VoiceProviderInstall,
    VoiceProviderProgress, VoiceProviderProgressCallback, VoiceProviderScan,
};

use crate::local_voice::{LocalRenderResult, V6LocalVoice, V6Score, V6ScoreNote};

/// Engine identifier used by Freeloid's engine registry.
pub const ENGINE_ID: &str = "v6";
/// User-visible engine name.
pub const ENGINE_NAME: &str = "VOCALOID6";
/// Native sample rate of the VOCALOID6 synthesis runtime.
pub const SAMPLE_RATE: u32 = 44100;

/// Leading/trailing phrase edge silence shared with the editor phrase contract.
pub const PHRASE_EDGE_SILENCE_SECONDS: f64 = 0.1;
const PHRASE_MAX_GAP_SECONDS: f64 = 0.2;
const PHRASE_MAX_DURATION_SECONDS: f64 = 30.0;
const TICKS_PER_SECOND: f64 = 960.0;
const PHRASE_CACHE_BYTES: usize = 128 * 1024 * 1024;
const PHRASE_CACHE_ENTRIES: usize = 128;
const ENGINE_CACHE_ENTRIES: usize = 8;

const MAX_ARCHIVE_ENTRIES: usize = 4096;
const MAX_ARCHIVE_ENTRY_BYTES: u64 = 512 * 1024 * 1024;
const MAX_ARCHIVE_TOTAL_BYTES: u64 = 2 * 1024 * 1024 * 1024;

// ---------------------------------------------------------------------------
// Voicebank metadata and catalog
// ---------------------------------------------------------------------------

/// An installed VOCALOID6 voice package.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct VoiceBank {
    /// Package directory (the directory containing `v6.yaml`).
    pub root: PathBuf,
    /// Path handed back to the engine when rendering this voice.
    pub voice_path: PathBuf,
    /// Display name from `character.txt` / `character.yaml`, or the folder name.
    pub name: String,
    /// Package registration id from `v6.yaml`.
    pub bank_id: String,
    /// Language label derived from `v6.yaml`.
    pub language: String,
    /// Square icon shown in the voice picker.
    pub profile: Option<PathBuf>,
    /// Portrait/standing artwork shown in the editor.
    pub portrait: Option<PathBuf>,
}

fn package_language_label(language_id: i32) -> &'static str {
    match language_id {
        0 => "japanese",
        1 => "english",
        4 => "chinese",
        _ => "japanese",
    }
}

fn package_model_paths(
    package: &voice_package::VoicePackage,
) -> (PathBuf, PathBuf, PathBuf) {
    let directory = PathBuf::from(package.model_directory());
    let timbre = directory.join(format!("{}.vtb2", package.registration.timbre_model));
    let pitch_named = directory.join(format!("{}.vpit", package.registration.pitch_model));
    let pitch = if pitch_named.is_file() {
        pitch_named
    } else {
        directory.join("VOCALOID6.vpit")
    };
    let timing_named = directory.join(format!("{}.vtmg", package.registration.timbre_model));
    let timing = if timing_named.is_file() {
        timing_named
    } else {
        directory.join("VOCALOID6.vtmg")
    };
    (timbre, pitch, timing)
}

fn package_is_renderable(package: &voice_package::VoicePackage) -> bool {
    let (timbre, pitch, timing) = package_model_paths(package);
    timbre.is_file() && pitch.is_file() && timing.is_file()
}

fn parse_character_yaml(text: &str, key: &str) -> Option<String> {
    for line in text.lines() {
        let line = line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let Some((name, value)) = line.split_once(':') else {
            continue;
        };
        if !name.trim().eq_ignore_ascii_case(key) {
            continue;
        }
        let mut value = value.trim();
        if value.len() >= 2
            && ((value.starts_with('"') && value.ends_with('"'))
                || (value.starts_with('\'') && value.ends_with('\'')))
        {
            value = &value[1..value.len() - 1];
        }
        if !value.is_empty() {
            return Some(value.to_owned());
        }
    }
    None
}

fn character_name(root: &Path) -> Option<String> {
    if let Ok(text) = fs::read_to_string(root.join("character.txt")) {
        for line in text.lines() {
            if let Some((key, value)) = line.split_once('=')
                && key.trim().eq_ignore_ascii_case("name")
            {
                let value = value.trim();
                if !value.is_empty() {
                    return Some(value.to_owned());
                }
            }
        }
    }
    fs::read_to_string(root.join("character.yaml"))
        .ok()
        .and_then(|text| parse_character_yaml(&text, "name"))
}

fn resolve_artwork(root: &Path, yaml: &str, key: &str, fallbacks: &[&str]) -> Option<PathBuf> {
    let candidates = parse_character_yaml(yaml, key)
        .into_iter()
        .chain(fallbacks.iter().map(|name| (*name).to_owned()));
    for candidate in candidates {
        let path = Path::new(&candidate);
        let full = if path.is_absolute() {
            path.to_path_buf()
        } else {
            root.join(path)
        };
        if full.is_file() {
            return Some(full);
        }
    }
    None
}

impl VoiceBank {
    /// Paths of the timbre, pitch and timing model files this package renders with.
    pub fn model_paths(&self) -> Option<(PathBuf, PathBuf, PathBuf)> {
        let package = voice_package::load_voice_package(&self.root.to_string_lossy()).ok()?;
        Some(package_model_paths(&package))
    }

    /// VOCALOID6 language id from `v6.yaml` (0 Japanese, 1 English, 4 Chinese).
    pub fn language_id(&self) -> Option<i32> {
        let package = voice_package::load_voice_package(&self.root.to_string_lossy()).ok()?;
        Some(package.config.language_id)
    }

    /// Every language id (0 JP, 1 EN, 4 ZH) the package's `Languages` bitmask declares.
    /// The `v6.yaml` default language comes first so it stays the voice's default.
    pub fn language_ids(&self) -> Vec<i32> {
        let Some(package) = voice_package::load_voice_package(&self.root.to_string_lossy()).ok() else {
            return Vec::new();
        };
        let default = package.config.language_id;
        let mut ids = package_language_ids(&package);
        if let Some(position) = ids.iter().position(|id| *id == default) {
            ids.remove(position);
        }
        ids.insert(0, default);
        ids
    }

    /// Reads a voice package from a directory (or any file inside it).
    pub fn from_voice_path(voice_path: PathBuf) -> Option<Self> {
        let root = if voice_path.is_file() {
            voice_path.parent()?.to_path_buf()
        } else {
            voice_path
        };
        if !root.join("v6.yaml").is_file() || !root.join("bank.json").is_file() {
            return None;
        }
        let package = voice_package::load_voice_package(&root.to_string_lossy()).ok()?;
        if !package_is_renderable(&package) {
            return None;
        }
        let name = character_name(&root).unwrap_or_else(|| {
            root.file_name()
                .map(|name| name.to_string_lossy().into_owned())
                .unwrap_or_else(|| "VOCALOID6 voice".into())
        });
        let yaml = fs::read_to_string(root.join("character.yaml")).unwrap_or_default();
        let profile = resolve_artwork(&root, &yaml, "image", &["icon.png"]);
        let portrait = resolve_artwork(
            &root,
            &yaml,
            "portrait",
            &["standing.png", "banner.png", "portrait.png", "logo.png"],
        );
        Some(Self {
            voice_path: root.clone(),
            root,
            name,
            bank_id: package.config.bank_id,
            language: package_language_label(package.config.language_id).to_owned(),
            profile,
            portrait,
        })
    }

    fn choice(&self, engine_id: &str) -> VoiceChoice {
        VoiceChoice {
            engine_id: engine_id.to_owned(),
            name: self.name.clone(),
            root_path: self.root.clone(),
            voice_path: self.voice_path.clone(),
            subtitle: "VOCALOID6 voicebank".into(),
            artwork_path: self.profile.clone().or_else(|| self.portrait.clone()),
            default_phonemizer: None,
        }
    }
}

fn collect_package_dirs(path: &Path, depth: usize, output: &mut Vec<PathBuf>) {
    if depth > 6 || output.len() >= 4096 {
        return;
    }
    let Ok(metadata) = fs::symlink_metadata(path) else {
        return;
    };
    let kind = metadata.file_type();
    if kind.is_symlink() {
        return;
    }
    if !kind.is_dir() {
        return;
    }
    if path.join("v6.yaml").is_file() && path.join("bank.json").is_file() {
        output.push(path.to_path_buf());
        return;
    }
    let Ok(entries) = fs::read_dir(path) else {
        return;
    };
    for entry in entries.flatten().take(4097) {
        if entry.file_name().to_string_lossy().starts_with('.') {
            continue;
        }
        let Ok(kind) = entry.file_type() else {
            continue;
        };
        if kind.is_dir() {
            collect_package_dirs(&entry.path(), depth + 1, output);
        }
    }
}

fn install_time(path: &Path) -> std::time::SystemTime {
    path.metadata()
        .and_then(|metadata| metadata.modified())
        .unwrap_or(std::time::SystemTime::UNIX_EPOCH)
}

/// Scans an installed voicebank root for VOCALOID6 packages.
pub fn scan_voice_banks(root: &Path) -> Vec<VoiceBank> {
    let mut dirs = Vec::new();
    if root.is_dir() {
        collect_package_dirs(root, 0, &mut dirs);
    }
    dirs.sort();
    dirs.dedup();
    let mut banks = dirs
        .into_iter()
        .filter_map(VoiceBank::from_voice_path)
        .collect::<Vec<_>>();
    banks.sort_by_key(|bank| install_time(&bank.root));
    banks
}

/// Engine-neutral catalog scan for Freeloid's voice picker.
pub fn scan_voice_choices(
    root: &Path,
    progress: &mut VoiceProviderProgressCallback,
) -> std::result::Result<VoiceProviderScan, String> {
    let banks = scan_voice_banks(root);
    let total = banks.len();
    let voices = banks
        .into_iter()
        .enumerate()
        .map(|(index, bank)| {
            progress(VoiceProviderProgress {
                completed: index,
                total,
                stage: "Indexing VOCALOID6 voices".into(),
            });
            bank.choice(ENGINE_ID)
        })
        .collect();
    Ok(VoiceProviderScan {
        voices,
        warnings: Vec::new(),
    })
}

pub fn voice_name_matches(voice_name: &str, root_path: &Path, identity: &str) -> bool {
    voice_name.eq_ignore_ascii_case(identity)
        || root_path
            .file_name()
            .is_some_and(|file| file.to_string_lossy().eq_ignore_ascii_case(identity))
}

pub fn voice_path_matches(root_path: &Path, voice_path: &Path, identity: &str) -> bool {
    root_path.to_string_lossy() == identity || voice_path.to_string_lossy() == identity
}

/// Per-track VOCALOID6 settings persisted with the project.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct TrackSettings {
    /// Selected language name (`japanese`, `english`, `chinese`); `None` means auto.
    pub language: Option<String>,
    /// Selected speaker row index; `None` uses the bank's registered `NPIdx`.
    pub speaker: Option<i32>,
}

/// Converts a language name from the inspector into a VOCALOID6 language id.
pub fn language_id_from_name(name: &str) -> Option<i32> {
    let name = name.trim().to_ascii_lowercase();
    if name.is_empty() {
        return None;
    }
    if name.contains("japanese") || matches!(name.as_str(), "ja" | "jp") {
        Some(0)
    } else if name.contains("english") || name == "en" {
        Some(1)
    } else if name.contains("chinese") || name.contains("mandarin") || matches!(name.as_str(), "zh" | "zh-cn") {
        Some(4)
    } else {
        None
    }
}

/// Display label shown in the language selector.
pub fn language_label(language: &str) -> &'static str {
    match language_id_from_name(language) {
        Some(0) => "Japanese",
        Some(1) => "English",
        Some(4) => "Chinese",
        _ => "Voice language",
    }
}

fn package_language_ids(package: &voice_package::VoicePackage) -> Vec<i32> {
    let mut ids = Vec::new();
    for id in [0, 1, 4] {
        if package.registration.languages & (1 << id) != 0 {
            ids.push(id);
        }
    }
    if ids.is_empty() {
        ids.push(package.config.language_id);
    }
    ids
}

/// Normalizes editor lyrics into VOCALOID6 phrase notation.
fn normalize_phrase_lyric(lyric: &str) -> String {
    let lyric = lyric.trim();
    if lyric.starts_with('+') {
        return lyric.to_owned();
    }
    if matches!(lyric, "-" | "–" | "—" | "－" | "ー" | "~" | "～") {
        return "+".to_owned();
    }
    if lyric.is_empty() || !lyric.chars().any(char::is_alphanumeric) {
        return "a".to_owned();
    }
    lyric.to_owned()
}

/// Reads the languages and speaker rows available in a VOCALOID6 voice package.
pub fn voice_settings(path: &Path) -> Result<EngineVoiceSettings> {
    let package = voice_package::load_voice_package(&path.to_string_lossy())
        .map_err(|error| anyhow::anyhow!(error.0))?;
    let languages = package_language_ids(&package)
        .into_iter()
        .map(|id| package_language_label(id).to_owned())
        .collect();
    let voices = crate::speakers::available(&package.model_directory(), &package.registration)
        .map_err(|error| anyhow::anyhow!(error.0))?
        .into_iter()
        .map(|speaker| speaker.name)
        .collect();
    Ok(EngineVoiceSettings {
        languages,
        styles: Vec::new(),
        voices,
        model_version: None,
    })
}

/// Describes the language and voice selectors for a VOCALOID6 track.
pub fn describe_track_settings(
    settings: &TrackSettings,
    context: &EngineSettingsContext,
) -> Vec<EngineSetting> {
    let language_options = std::iter::once((None, "Auto".to_owned()))
        .chain(
            context
                .languages
                .iter()
                .map(|language| (Some(language.clone()), language_label(language).to_owned())),
        )
        .collect();
    let mut output = vec![EngineSetting {
        id: "v6.language".into(),
        label: "Language".into(),
        value: EngineSettingValue::Choice {
            selected: settings.language.clone(),
            options: language_options,
        },
        help: context
            .scan_pending
            .then(|| "Reading supported languages and voices from this voice…".into()),
        placeholder: None,
    }];
    if !context.voices.is_empty() {
        let voice_options = std::iter::once((None, "Default".to_owned()))
            .chain(
                context
                    .voices
                    .iter()
                    .enumerate()
                    .map(|(row, label)| (Some(row.to_string()), label.clone())),
            )
            .collect();
        output.push(EngineSetting {
            id: "v6.speaker".into(),
            label: "Voice".into(),
            value: EngineSettingValue::Choice {
                selected: settings.speaker.map(|row| row.to_string()),
                options: voice_options,
            },
            help: None,
            placeholder: None,
        });
    }
    output
}

pub fn apply_track_setting(
    settings: &mut TrackSettings,
    id: &str,
    value: EngineSettingValue,
) -> bool {
    match (id, value) {
        ("v6.language", EngineSettingValue::Choice { selected, .. }) => {
            if settings.language == selected {
                return false;
            }
            settings.language = selected;
        }
        ("v6.speaker", EngineSettingValue::Choice { selected, .. }) => {
            let speaker = match selected.as_deref() {
                Some(value) => match value.parse::<i32>() {
                    Ok(row) => Some(row),
                    Err(_) => return false,
                },
                None => None,
            };
            if settings.speaker == speaker {
                return false;
            }
            settings.speaker = speaker;
        }
        _ => return false,
    }
    true
}

// ---------------------------------------------------------------------------
// Voicebank ZIP import
// ---------------------------------------------------------------------------

fn is_render_entry(name: &str) -> bool {
    let base = Path::new(name)
        .file_name()
        .and_then(|name| name.to_str())
        .unwrap_or("")
        .to_ascii_lowercase();
    matches!(
        base.as_str(),
        "v6.yaml"
            | "bank.json"
            | "character.txt"
            | "character.yaml"
            | "character.yml"
            | "icon.png"
            | "standing.png"
            | "banner.png"
    ) || base.ends_with(".vtb2")
        || base.ends_with(".vpit")
        || base.ends_with(".vtmg")
}

/// Returns true when the ZIP archive contains a VOCALOID6 package (`v6.yaml`).
pub fn archive_is_v6(archive_path: &Path) -> bool {
    let Ok(file) = fs::File::open(archive_path) else {
        return false;
    };
    let Ok(mut archive) = zip::ZipArchive::new(file) else {
        return false;
    };
    (0..archive.len()).any(|index| {
        archive.by_index(index).is_ok_and(|entry| {
            Path::new(entry.name())
                .file_name()
                .is_some_and(|name| name.eq_ignore_ascii_case("v6.yaml"))
        })
    })
}

/// Extracts only render-relevant files from a VOCALOID6 voicebank ZIP.
fn unpack_v6_zip(archive_path: &Path, destination: &Path) -> Result<Vec<PathBuf>> {
    ensure!(!destination.exists(), "destination already exists");
    fs::create_dir_all(destination)?;
    let result = (|| -> Result<Vec<PathBuf>> {
        let file = fs::File::open(archive_path).context("open VOCALOID6 voicebank ZIP")?;
        let mut archive =
            zip::ZipArchive::new(file).context("invalid VOCALOID6 voicebank ZIP")?;
        ensure!(
            archive.len() <= MAX_ARCHIVE_ENTRIES,
            "too many entries in VOCALOID6 voicebank ZIP"
        );
        let mut total_written = 0u64;
        for index in 0..archive.len() {
            let mut entry = archive.by_index(index)?;
            if entry.is_dir() {
                continue;
            }
            let name = entry.name().to_owned();
            if !is_render_entry(&name) {
                continue;
            }
            let enclosed = entry
                .enclosed_name()
                .context("unsafe path in VOCALOID6 voicebank ZIP")?;
            ensure!(
                entry.size() <= MAX_ARCHIVE_ENTRY_BYTES,
                "VOCALOID6 voicebank entry exceeds size limit"
            );
            let mut bytes =
                Vec::with_capacity(entry.size().min(16 * 1024 * 1024) as usize);
            entry
                .by_ref()
                .take(MAX_ARCHIVE_ENTRY_BYTES + 1)
                .read_to_end(&mut bytes)?;
            ensure!(
                bytes.len() as u64 <= MAX_ARCHIVE_ENTRY_BYTES,
                "VOCALOID6 voicebank entry exceeds size limit"
            );
            total_written = total_written.saturating_add(bytes.len() as u64);
            ensure!(
                total_written <= MAX_ARCHIVE_TOTAL_BYTES,
                "VOCALOID6 voicebank archive exceeds total size limit"
            );
            let output = destination.join(&enclosed);
            if let Some(parent) = output.parent() {
                fs::create_dir_all(parent)?;
            }
            fs::write(&output, bytes)?;
        }
        let mut packages = Vec::new();
        collect_package_dirs(destination, 0, &mut packages);
        ensure!(!packages.is_empty(), "ZIP has no VOCALOID6 voicebank (v6.yaml + bank.json)");
        Ok(packages)
    })();
    if result.is_err() {
        let _ = fs::remove_dir_all(destination);
    }
    result
}

fn unique_staging(banks_directory: &Path) -> PathBuf {
    loop {
        let nonce = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap_or_default()
            .as_nanos();
        let path = banks_directory.join(format!(
            ".v6-import-{}-{nonce}",
            std::process::id()
        ));
        if !path.exists() {
            return path;
        }
    }
}

fn safe_folder_name(stem: &str) -> String {
    let cleaned: String = stem
        .chars()
        .filter(|ch| {
            !ch.is_control()
                && !matches!(ch, '/' | '\\' | ':' | '*' | '?' | '"' | '<' | '>' | '|')
        })
        .collect();
    let cleaned = cleaned.trim().trim_matches('.').trim();
    if cleaned.is_empty() {
        "voicebank".into()
    } else {
        cleaned.to_owned()
    }
}

/// Installs a VOCALOID6 voicebank ZIP into `banks_directory`.
///
/// Returns the installed (or already installed) packages and whether the
/// archive was already present.
pub fn install_voice_archive_with_status(
    archive: &Path,
    banks_directory: &Path,
) -> Result<(Vec<VoiceBank>, bool)> {
    fs::create_dir_all(banks_directory).context("create VOCALOID6 voice directory")?;
    let staging = unique_staging(banks_directory);
    let result = (|| -> Result<(Vec<VoiceBank>, bool)> {
        let package_dirs =
            unpack_v6_zip(archive, &staging).context("unpack VOCALOID6 voicebank archive")?;
        let staged_banks = package_dirs
            .iter()
            .filter_map(|path| VoiceBank::from_voice_path(path.clone()))
            .collect::<Vec<_>>();
        ensure!(!staged_banks.is_empty(), "archive has no renderable VOCALOID6 voicebank");

        let existing = scan_voice_banks(banks_directory);
        if staged_banks
            .iter()
            .all(|bank| existing.iter().any(|present| present.bank_id == bank.bank_id))
        {
            let first = existing
                .into_iter()
                .find(|bank| bank.bank_id == staged_banks[0].bank_id)
                .context("installed VOCALOID6 voicebank disappeared")?;
            return Ok((vec![first], true));
        }

        let stem = archive
            .file_stem()
            .map(|stem| stem.to_string_lossy().into_owned())
            .unwrap_or_else(|| "voicebank".into());
        let base = format!("v6-{}", safe_folder_name(&stem));
        let mut destination = banks_directory.join(&base);
        let mut suffix = 2;
        while destination.exists() {
            destination = banks_directory.join(format!("{base} ({suffix})"));
            suffix += 1;
        }
        fs::rename(&staging, &destination).context("install VOCALOID6 voicebank")?;
        let mut installed = scan_voice_banks(&destination);
        ensure!(!installed.is_empty(), "installed VOCALOID6 voicebank is not readable");
        installed.sort_by_key(|bank| bank.root.clone());
        Ok((installed, false))
    })();
    if staging.is_dir() {
        let _ = fs::remove_dir_all(&staging);
    }
    result
}

/// Engine-neutral voicebank install entry point for Freeloid.
pub fn install_voice_choice(
    archive: &Path,
    banks_directory: &Path,
    progress: &mut VoiceProviderProgressCallback,
) -> std::result::Result<VoiceProviderInstall, String> {
    progress(VoiceProviderProgress {
        completed: 0,
        total: 1,
        stage: "Installing VOCALOID6 voicebank".into(),
    });
    let (banks, already_installed) = install_voice_archive_with_status(archive, banks_directory)
        .map_err(|error| format!("{error:#}"))?;
    let first = banks.first().context("no VOCALOID6 voicebank installed").map_err(|e| e.to_string())?;
    progress(VoiceProviderProgress {
        completed: 1,
        total: 1,
        stage: if already_installed {
            "VOCALOID6 voicebank already installed".into()
        } else {
            "VOCALOID6 voicebank installed".into()
        },
    });
    Ok(VoiceProviderInstall {
        voice: first.choice(ENGINE_ID),
        already_installed,
    })
}

// ---------------------------------------------------------------------------
// Phrase contract
// ---------------------------------------------------------------------------

/// One monophonic score note on the engine's 480-ticks-per-quarter grid, for
/// [`V6Engine::render_score`]. Notes are phonemized in place when `phonemes` is empty.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct ScoreNote {
    pub start_tick: i64,
    pub duration_tick: i64,
    pub pitch: i32,
    pub lyric: String,
    pub phonemes: String,
    pub language_id: i32,
}

/// A note that survived phonemization (rests and breaths are dropped).
#[derive(Clone, Debug, PartialEq)]
pub struct RenderedScoreNote {
    pub start_tick: i64,
    pub duration_tick: i64,
    pub pitch: i32,
    pub phonemes: String,
    pub language_id: i32,
}

/// Result of [`V6Engine::render_score`]. `samples` still include the engine's
/// 0.5 s preroll before tick 0; `pitches` are MIDI note numbers every
/// `pitch_frame_ms` milliseconds, with `-1.0` for unvoiced frames. `positions`
/// holds, per surviving note, the tick offsets of each phoneme token plus the
/// note end tick.
#[derive(Clone, Debug, Default)]
pub struct ScoreRender {
    pub samples: Vec<f32>,
    pub pitch_frame_ms: f64,
    pub pitches: Vec<f32>,
    pub notes: Vec<RenderedScoreNote>,
    pub positions: Vec<Vec<i32>>,
}

/// Neutral score-note payload handed to the VOCALOID6 engine.
#[derive(Clone, Debug, PartialEq)]
pub struct PhraseNoteInput {
    pub lyric: String,
    pub manual_phones: Option<String>,
    pub start_seconds: f64,
    pub end_seconds: f64,
    pub silence_before_seconds: f64,
    pub pitch: i32,
}

/// One validated phrase note with timings relative to the phrase start.
#[derive(Clone, Debug, PartialEq)]
pub struct PhraseNote {
    pub lyric: String,
    pub manual_phones: Option<String>,
    pub seconds: f64,
    pub silence_before_seconds: f64,
    pub start_offset_seconds: f64,
    pub end_offset_seconds: f64,
    pub pitch: i32,
    pub language_id: i32,
}

#[derive(Clone, Debug)]
pub struct PreparedPhrase {
    pub language: String,
    pub notes: Vec<PhraseNote>,
    pub warnings: Vec<String>,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct PhraseTiming {
    pub start_seconds: f64,
    pub end_seconds: f64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PhraseAudioOrigin {
    pub output_start_frame: u64,
    pub source_offset_frames: usize,
}

pub struct PhraseRender {
    pub samples: Arc<[f32]>,
    pub generated: bool,
}

pub struct LivePhraseRender {
    pub samples: Arc<[f32]>,
    pub sample_rate: u32,
    pub generated: bool,
}

/// Splits tempo-mapped notes into phrases at long gaps or length limits.
pub fn phrase_ranges(notes: &[PhraseTiming]) -> Vec<std::ops::Range<usize>> {
    let mut ranges = Vec::new();
    let mut first = 0;
    while first < notes.len() {
        let mut end = first + 1;
        while end < notes.len() {
            let gap_seconds = notes[end].start_seconds - notes[end - 1].end_seconds;
            let phrase_seconds = notes[end].end_seconds - notes[first].start_seconds;
            if gap_seconds >= PHRASE_MAX_GAP_SECONDS
                || phrase_seconds >= PHRASE_MAX_DURATION_SECONDS
            {
                break;
            }
            end += 1;
        }
        ranges.push(first..end);
        first = end;
    }
    ranges
}

/// Places a phrase after removing its leading edge silence.
pub fn phrase_audio_origin(
    phrase_start_ms: f64,
    output_rate: u32,
    source_rate: u32,
) -> PhraseAudioOrigin {
    let start_frame =
        ((phrase_start_ms - PHRASE_EDGE_SILENCE_SECONDS * 1000.0) * output_rate as f64 / 1000.0)
            .round() as i64;
    let clipped_output_frames = start_frame.saturating_neg().max(0) as u64;
    let output_start_frame = start_frame.max(0) as u64;
    let source_offset_frames = (clipped_output_frames as f64 * source_rate as f64
        / output_rate.max(1) as f64)
        .round() as usize;
    PhraseAudioOrigin {
        output_start_frame,
        source_offset_frames,
    }
}

/// Frame at which a phrase (including its trailing edge silence) has elapsed.
pub fn phrase_barrier_end_frame(end_frame: u64, sample_rate: u32) -> u64 {
    end_frame.saturating_add((PHRASE_EDGE_SILENCE_SECONDS * f64::from(sample_rate)).round() as u64)
}

// ---------------------------------------------------------------------------
// Engine runtime and caches
// ---------------------------------------------------------------------------

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
struct PhraseCacheKey {
    first: u64,
    second: u64,
}

struct PairHasher {
    first: std::collections::hash_map::DefaultHasher,
    second: std::collections::hash_map::DefaultHasher,
}

impl PairHasher {
    fn new(domain: &str) -> Self {
        let mut first = std::collections::hash_map::DefaultHasher::new();
        let mut second = std::collections::hash_map::DefaultHasher::new();
        domain.hash(&mut first);
        0x517c_c1b7_2722_0a95_u64.hash(&mut first);
        domain.hash(&mut second);
        0x9e37_79b9_7f4a_7c15_u64.hash(&mut second);
        Self { first, second }
    }

    fn put<T: Hash + ?Sized>(&mut self, value: &T) {
        value.hash(&mut self.first);
        value.hash(&mut self.second);
    }

    fn finish(self) -> PhraseCacheKey {
        PhraseCacheKey {
            first: self.first.finish(),
            second: self.second.finish(),
        }
    }
}

fn phrase_cache_key(notes: &[PhraseNote]) -> PhraseCacheKey {
    let mut hasher = PairHasher::new("v6-phrase-v1");
    hasher.put(&(notes.len() as u64));
    for note in notes {
        hasher.put(&note.lyric);
        hasher.put(&note.manual_phones);
        hasher.put(&note.seconds.to_bits());
        hasher.put(&note.silence_before_seconds.to_bits());
        hasher.put(&note.start_offset_seconds.to_bits());
        hasher.put(&note.end_offset_seconds.to_bits());
        hasher.put(&note.pitch);
        hasher.put(&note.language_id);
    }
    hasher.finish()
}

struct PhraseCache {
    entries: HashMap<PhraseCacheKey, Arc<[f32]>>,
    order: VecDeque<PhraseCacheKey>,
    bytes: usize,
    max_bytes: usize,
    max_entries: usize,
}

impl Default for PhraseCache {
    fn default() -> Self {
        Self {
            entries: HashMap::new(),
            order: VecDeque::new(),
            bytes: 0,
            max_bytes: PHRASE_CACHE_BYTES,
            max_entries: PHRASE_CACHE_ENTRIES,
        }
    }
}

impl PhraseCache {
    fn get(&mut self, key: &PhraseCacheKey) -> Option<Arc<[f32]>> {
        let value = self.entries.get(key).cloned()?;
        if let Some(index) = self.order.iter().position(|entry| entry == key) {
            self.order.remove(index);
        }
        self.order.push_back(*key);
        Some(value)
    }

    fn insert(&mut self, key: PhraseCacheKey, samples: Arc<[f32]>) {
        let bytes = samples.len().saturating_mul(std::mem::size_of::<f32>());
        if bytes > self.max_bytes || self.max_entries == 0 {
            return;
        }
        if let Some(previous) = self.entries.remove(&key) {
            self.bytes = self
                .bytes
                .saturating_sub(previous.len().saturating_mul(std::mem::size_of::<f32>()));
            self.order.retain(|entry| *entry != key);
        }
        self.bytes = self.bytes.saturating_add(bytes);
        self.entries.insert(key, samples);
        self.order.push_back(key);
        while self.bytes > self.max_bytes || self.entries.len() > self.max_entries {
            let Some(oldest) = self.order.pop_front() else {
                break;
            };
            if let Some(previous) = self.entries.remove(&oldest) {
                self.bytes = self
                    .bytes
                    .saturating_sub(previous.len().saturating_mul(std::mem::size_of::<f32>()));
            }
        }
    }
}

fn detect_phrase_language(
supported: &[i32],
default_language_id: i32,
notes: &[PhraseNoteInput],
preceding_notes: &[PhraseNoteInput],
) -> i32 {
let candidates = supported
        .iter()
        .map(|id| package_language_label(*id))
        .collect::<Vec<_>>();
    let is_neutral = |lyric: &str| {
        let lyric = lyric.trim();
        lyric.starts_with('+')
            || matches!(lyric, "-" | "–" | "—" | "－" | "ー" | "~" | "～")
            || phonemizer::is_rest(0, None, lyric)
    };
    fn clue(note: &PhraseNoteInput) -> freeloid_g2p::language::LyricClue<'_> {
        freeloid_g2p::language::LyricClue {
            lyric: &note.lyric,
            phoneme: note.manual_phones.as_deref(),
            disabled: false,
        }
    }
    let phrase_has_lyrics = notes.iter().any(|note| {
        !is_neutral(&note.lyric)
            || note
                .manual_phones
                .as_deref()
                .is_some_and(|phones| !is_neutral(phones))
    });
    let mut clues: Vec<freeloid_g2p::language::LyricClue<'_>> = Vec::new();
    if !phrase_has_lyrics {
        let preceding = preceding_notes
            .iter()
            .rev()
            .filter(|note| !is_neutral(&note.lyric))
            .take(8)
            .collect::<Vec<_>>();
        clues.extend(preceding.into_iter().rev().map(clue));
    }
    clues.extend(notes.iter().map(clue));
    let detected = freeloid_g2p::language::detect_language(
        &clues,
        &candidates,
        None,
        is_neutral,
        |lyric, language| {
            language_id_from_name(language)
                .is_some_and(|id| g2p::assign(lyric, None, id, &[false]).is_ok())
        },
    );
    detected
        .and_then(language_id_from_name)
        .unwrap_or(default_language_id)
}


/// Loaded VOCALOID6 voice package with a phrase cache.
pub struct V6Engine {
    package: voice_package::VoicePackage,
    model_directory: String,
    default_language_id: i32,
    default_language: String,
    np_idx: i32,
    voices: Mutex<HashMap<i32, Arc<V6LocalVoice>>>,
    phrase_cache: Mutex<PhraseCache>,
}

impl V6Engine {
    /// Loads and validates a voice package directory with its default speaker.
    pub fn load(path: &Path) -> Result<Self> {
        Self::load_with_speaker(path, None)
    }

    /// Loads a voice package with an optional speaker row override.
    pub fn load_with_speaker(path: &Path, speaker: Option<i32>) -> Result<Self> {
        let package = voice_package::load_voice_package(&path.to_string_lossy())
            .map_err(|error| anyhow::anyhow!(error.0))?;
        ensure!(
            package_is_renderable(&package),
            "VOCALOID6 voice package is missing model files"
        );
        let model_directory = package.model_directory();
        let np_idx = match speaker {
            Some(row) => crate::speakers::np_idx(&model_directory, &package.registration, row)
                .map_err(|error| anyhow::anyhow!(error.0))?,
            None => package.registration.np_idx,
        };
        let language_id = package.config.language_id;
        let voice = V6LocalVoice::new(
            &model_directory,
            &package.registration,
            language_id,
            Some(np_idx),
        )
        .map_err(|error| anyhow::anyhow!(error.0))?;
        let mut voices = HashMap::new();
        voices.insert(language_id, Arc::new(voice));
        Ok(Self {
            package,
            model_directory,
            default_language_id: language_id,
            default_language: package_language_label(language_id).to_owned(),
            np_idx,
            voices: Mutex::new(voices),
            phrase_cache: Mutex::new(PhraseCache::default()),
        })
    }

    pub fn sample_rate(&self) -> u32 {
        SAMPLE_RATE
    }

    pub fn language(&self) -> &str {
        &self.default_language
    }

    /// Language ids (0 JP, 1 EN, 4 ZH) this package's `Languages` bitmask supports.
    pub fn language_ids(&self) -> Vec<i32> {
        package_language_ids(&self.package)
    }

    /// Renders a monophonic tick score, phonemizing notes whose `phonemes` are
    /// empty with the engine's own G2P, and returns the audio together with its
    /// f0 contour and per-note phoneme positions.
    pub fn render_score(
        &self,
        tempo_bpm: f64,
        language_id: i32,
        notes: &[ScoreNote],
    ) -> Result<ScoreRender> {
        ensure!(!notes.is_empty(), "VOCALOID6 score has no notes");
        let mut score = V6Score {
            tempo_bpm,
            language_id,
            notes: notes
                .iter()
                .map(|note| V6ScoreNote {
                    start_tick: note.start_tick,
                    duration_tick: note.duration_tick,
                    pitch: note.pitch,
                    lyric: note.lyric.clone(),
                    phonemes: note.phonemes.clone(),
                    language_id: Some(note.language_id),
                    ..V6ScoreNote::default()
                })
                .collect(),
            ..V6Score::default()
        };
        phonemizer::phonemize_score(&mut score).map_err(|error| anyhow::anyhow!(error.0))?;
        if score.notes.is_empty() {
            let tick = 60.0 / (tempo_bpm * 480.0);
            let last_end = notes
                .iter()
                .map(|note| note.start_tick + note.duration_tick)
                .max()
                .unwrap_or(0);
            let frames =
                ((local_voice::PREROLL_SECONDS + last_end as f64 * tick) * SAMPLE_RATE as f64)
                    .round()
                    .max(0.0) as usize;
            return Ok(ScoreRender {
                samples: vec![0.0; frames],
                pitch_frame_ms: 5.0,
                pitches: Vec::new(),
                notes: Vec::new(),
                positions: Vec::new(),
            });
        }
        let voice_language = score
            .notes
            .first()
            .and_then(|note| note.language_id)
            .unwrap_or(language_id);
        let voice = self.voice_for(voice_language)?;
        let rendered = voice.render(&score).map_err(|error| anyhow::anyhow!(error.0))?;
        let positions = voice
            .phoneme_positions(&score)
            .map_err(|error| anyhow::anyhow!(error.0))?;
        Ok(ScoreRender {
            samples: rendered.samples,
            pitch_frame_ms: rendered.pitch.frame_ms,
            pitches: rendered.pitch.pitches,
            notes: score
                .notes
                .iter()
                .map(|note| RenderedScoreNote {
                    start_tick: note.start_tick,
                    duration_tick: note.duration_tick,
                    pitch: note.pitch,
                    phonemes: note.phonemes.clone(),
                    language_id: note.language_id.unwrap_or(voice_language),
                })
                .collect(),
            positions,
        })
    }

    fn voice_for(&self, language_id: i32) -> Result<Arc<V6LocalVoice>> {
        {
            let voices = self
                .voices
                .lock()
                .map_err(|_| anyhow::anyhow!("VOCALOID6 voice cache is unavailable"))?;
            if let Some(voice) = voices.get(&language_id) {
                return Ok(Arc::clone(voice));
            }
        }
        let voice = Arc::new(
            V6LocalVoice::new(
                &self.model_directory,
                &self.package.registration,
                language_id,
                Some(self.np_idx),
            )
            .map_err(|error| anyhow::anyhow!(error.0))?,
        );
        let mut voices = self
            .voices
            .lock()
            .map_err(|_| anyhow::anyhow!("VOCALOID6 voice cache is unavailable"))?;
        Ok(Arc::clone(
            voices.entry(language_id).or_insert_with(|| Arc::clone(&voice)),
        ))
    }

    fn detect_language(
        &self,
        notes: &[PhraseNoteInput],
        preceding_notes: &[PhraseNoteInput],
    ) -> i32 {
        detect_phrase_language(
            &package_language_ids(&self.package),
            self.default_language_id,
            notes,
            preceding_notes,
        )
    }

    /// Validates neutral phrase notes and normalises their timings.
    pub fn prepare_phrase(&self, notes: &[PhraseNoteInput]) -> Result<PreparedPhrase> {
        self.prepare_phrase_with_language(notes, &[], Some(&self.default_language))
    }

    /// Prepares a phrase using explicit language or `None` for auto-detection.
    pub fn prepare_phrase_with_language(
        &self,
        notes: &[PhraseNoteInput],
        preceding_notes: &[PhraseNoteInput],
        selected_language: Option<&str>,
    ) -> Result<PreparedPhrase> {
        ensure!(!notes.is_empty(), "VOCALOID6 phrase has no notes");
        let supported = package_language_ids(&self.package);
        let language_id = if let Some(name) = selected_language {
            let id = language_id_from_name(name)
                .ok_or_else(|| anyhow::anyhow!("Unknown VOCALOID6 language: {name}"))?;
            ensure!(
                supported.contains(&id),
                "VOCALOID6 voice does not support language {name:?}"
            );
            id
        } else {
            self.detect_language(notes, preceding_notes)
        };
        let language = package_language_label(language_id).to_owned();
        let first_start = notes[0].start_seconds;
        let mut prepared = Vec::with_capacity(notes.len());
        let mut warnings = Vec::new();
        for (index, note) in notes.iter().enumerate() {
            ensure!(
                note.start_seconds.is_finite()
                    && note.end_seconds.is_finite()
                    && note.end_seconds > note.start_seconds
                    && note.silence_before_seconds.is_finite()
                    && note.silence_before_seconds >= 0.0,
                "VOCALOID6 note {} has invalid tempo-mapped timing",
                index
            );
            ensure!(
                (0..=127).contains(&note.pitch),
                "VOCALOID6 note {} pitch must be 0-127",
                index
            );
            ensure!(
                note.start_seconds + 1e-9 >= first_start,
                "VOCALOID6 phrase notes must be ordered by start time"
            );
            let lyric = note.lyric.trim();
            let lyric = if lyric.is_empty() {
                if index == 0 {
                    warnings.push("empty lyric rendered as 'a'".to_owned());
                }
                "a".to_owned()
            } else {
                normalize_phrase_lyric(lyric)
            };
            let manual_phones = note
                .manual_phones
                .as_deref()
                .map(str::trim)
                .filter(|phones| !phones.is_empty())
                .map(str::to_owned);
            prepared.push(PhraseNote {
                lyric,
                manual_phones,
                seconds: note.end_seconds - note.start_seconds,
                silence_before_seconds: note.silence_before_seconds,
                start_offset_seconds: note.start_seconds - first_start,
                end_offset_seconds: note.end_seconds - first_start,
                pitch: note.pitch,
                language_id,
            });
        }
        Ok(PreparedPhrase {
            language,
            notes: prepared,
            warnings,
        })
    }

    fn score_for_phrase(&self, notes: &[PhraseNote]) -> Result<V6Score> {
        let tempo_bpm = 60.0 * TICKS_PER_SECOND / 480.0;
        let language_id = notes
            .first()
            .map(|note| note.language_id)
            .unwrap_or(self.default_language_id);
        let mut score = V6Score {
            tempo_bpm,
            language_id,
            ..V6Score::default()
        };
        let mut previous_end_tick = 0i64;
        for note in notes {
            let start_seconds = PHRASE_EDGE_SILENCE_SECONDS + note.start_offset_seconds;
            let end_seconds = PHRASE_EDGE_SILENCE_SECONDS + note.end_offset_seconds;
            let mut start_tick = (start_seconds * TICKS_PER_SECOND).round() as i64;
            let mut end_tick = (end_seconds * TICKS_PER_SECOND).round() as i64;
            start_tick = start_tick.max(previous_end_tick).max(0);
            if end_tick <= start_tick {
                end_tick = start_tick + 1;
            }
            previous_end_tick = end_tick;
            let mut score_note = V6ScoreNote {
                start_tick,
                duration_tick: end_tick - start_tick,
                pitch: note.pitch.clamp(0, 127),
                language_id: Some(note.language_id),
                ..V6ScoreNote::default()
            };
            if let Some(phones) = &note.manual_phones {
                score_note.phonemes = phones.clone();
            } else {
                score_note.lyric = note.lyric.clone();
            }
            score.notes.push(score_note);
        }
        Ok(score)
    }

    /// Renders phrase notes to mono 44.1 kHz samples starting at
    /// `first_note.start - PHRASE_EDGE_SILENCE_SECONDS`.
    pub fn render_phrase(&self, notes: &[PhraseNote]) -> Result<Arc<[f32]>> {
        ensure!(!notes.is_empty(), "VOCALOID6 phrase has no notes");
        let language_id = notes
            .first()
            .map(|note| note.language_id)
            .unwrap_or(self.default_language_id);
        let mut score = self.score_for_phrase(notes)?;
        phonemizer::phonemize_score(&mut score)
            .map_err(|error| anyhow::anyhow!(error.0))?;
        if score.notes.is_empty() {
            let last_end = notes
                .last()
                .map(|note| note.end_offset_seconds + PHRASE_EDGE_SILENCE_SECONDS)
                .unwrap_or(PHRASE_EDGE_SILENCE_SECONDS)
                .max(0.0);
            let frames = (last_end * SAMPLE_RATE as f64).round() as usize;
            return Ok(vec![0.0f32; frames].into());
        }
        let voice = self.voice_for(language_id)?;
        let LocalRenderResult { samples, .. } = voice
            .render(&score)
            .map_err(|error| anyhow::anyhow!(error.0))?;
        let preroll = (local_voice::PREROLL_SECONDS * SAMPLE_RATE as f64).round() as usize;
        ensure!(samples.len() > preroll, "VOCALOID6 produced too few samples");
        Ok(Arc::from(&samples[preroll..]))
    }

    /// Renders a phrase, reusing cached PCM when possible.
    pub fn render_phrase_cached(&self, notes: &[PhraseNote]) -> Result<PhraseRender> {
        let key = phrase_cache_key(notes);
        {
            let mut cache = self
                .phrase_cache
                .lock()
                .map_err(|_| anyhow::anyhow!("VOCALOID6 phrase cache is unavailable"))?;
            if let Some(samples) = cache.get(&key) {
                return Ok(PhraseRender {
                    samples,
                    generated: false,
                });
            }
        }
        let samples = self.render_phrase(notes)?;
        let mut cache = self
            .phrase_cache
            .lock()
            .map_err(|_| anyhow::anyhow!("VOCALOID6 phrase cache is unavailable"))?;
        if let Some(existing) = cache.get(&key) {
            return Ok(PhraseRender {
                samples: existing,
                generated: false,
            });
        }
        cache.insert(key, samples.clone());
        Ok(PhraseRender {
            samples,
            generated: true,
        })
    }

    pub fn cached_phrase(&self, notes: &[PhraseNote]) -> Result<Option<Arc<[f32]>>> {
        let key = phrase_cache_key(notes);
        let mut cache = self
            .phrase_cache
            .lock()
            .map_err(|_| anyhow::anyhow!("VOCALOID6 phrase cache is unavailable"))?;
        Ok(cache.get(&key))
    }

    /// Renders a live phrase for streaming playback.
    pub fn render_live_phrase(&self, notes: &[PhraseNote]) -> Result<LivePhraseRender> {
        let phrase = self.render_phrase_cached(notes)?;
        Ok(LivePhraseRender {
            samples: phrase.samples,
            sample_rate: SAMPLE_RATE,
            generated: phrase.generated,
        })
    }
}

#[derive(Default)]
struct EngineCache {
    entries: HashMap<EngineCacheKey, (u64, Arc<V6Engine>)>,
    order: VecDeque<EngineCacheKey>,
}

fn engine_cache() -> &'static Mutex<EngineCache> {
    static CACHE: OnceLock<Mutex<EngineCache>> = OnceLock::new();
    CACHE.get_or_init(|| Mutex::new(EngineCache::default()))
}

fn file_stamp(hasher: &mut std::collections::hash_map::DefaultHasher, path: &Path) {
    path.hash(hasher);
    match fs::metadata(path) {
        Ok(metadata) => {
            metadata.len().hash(hasher);
            metadata
                .modified()
                .ok()
                .and_then(|time| time.duration_since(std::time::UNIX_EPOCH).ok())
                .map(|time| time.as_nanos())
                .hash(hasher);
        }
        Err(_) => 0u64.hash(hasher),
    }
}

fn voice_model_stamp(path: &Path) -> u64 {
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    "v6-voice-stamp".hash(&mut hasher);
    file_stamp(&mut hasher, &path.join("v6.yaml"));
    file_stamp(&mut hasher, &path.join("bank.json"));
    if let Ok(package) = voice_package::load_voice_package(&path.to_string_lossy()) {
        let (timbre, pitch, timing) = package_model_paths(&package);
        file_stamp(&mut hasher, &timbre);
        file_stamp(&mut hasher, &pitch);
        file_stamp(&mut hasher, &timing);
    }
    hasher.finish()
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
struct EngineCacheKey {
    path: PathBuf,
    speaker: Option<i32>,
}

fn touch_engine_cache(cache: &mut EngineCache, key: &EngineCacheKey) {
    cache.order.retain(|entry| entry != key);
    cache.order.push_back(key.clone());
}

/// Loads and caches a voice package for editor integrations.
pub fn load_cached(path: &Path) -> Result<Arc<V6Engine>> {
    load_cached_with_speaker(path, None)
}

/// Loads and caches a voice package with an optional speaker row selection.
pub fn load_cached_with_speaker(
    path: &Path,
    speaker: Option<i32>,
) -> Result<Arc<V6Engine>> {
    let key = EngineCacheKey {
        path: path.to_path_buf(),
        speaker,
    };
    let stamp = voice_model_stamp(path);
    {
        let mut cache = engine_cache()
            .lock()
            .map_err(|_| anyhow::anyhow!("VOCALOID6 model cache is unavailable"))?;
        if let Some((cached_stamp, engine)) = cache.entries.get(&key)
            && *cached_stamp == stamp
        {
            let engine = Arc::clone(engine);
            touch_engine_cache(&mut cache, &key);
            return Ok(engine);
        }
        if cache.entries.remove(&key).is_some() {
            cache.order.retain(|entry| entry != &key);
        }
    }
    let engine = Arc::new(
        V6Engine::load_with_speaker(path, speaker).context("load VOCALOID6 voice")?,
    );
    let mut cache = engine_cache()
        .lock()
        .map_err(|_| anyhow::anyhow!("VOCALOID6 model cache is unavailable"))?;
    if let Some((cached_stamp, existing)) = cache.entries.get(&key)
        && *cached_stamp == stamp
    {
        let existing = Arc::clone(existing);
        touch_engine_cache(&mut cache, &key);
        return Ok(existing);
    }
    cache
        .entries
        .insert(key.clone(), (stamp, engine.clone()));
    touch_engine_cache(&mut cache, &key);
    while cache.entries.len() > ENGINE_CACHE_ENTRIES {
        let Some(oldest) = cache.order.pop_front() else {
            break;
        };
        cache.entries.remove(&oldest);
    }
    Ok(engine)
}

/// Renders a short vowel through the voice for the keyboard preview.
pub fn render_keyboard_preview(
    request: &KeyboardPreviewRequest,
) -> std::result::Result<KeyboardReference, String> {
    render_keyboard_preview_inner(request).map_err(|error| format!("{error:#}"))
}

fn render_keyboard_preview_inner(request: &KeyboardPreviewRequest) -> Result<KeyboardReference> {
    ensure!((0..=127).contains(&request.tone), "preview tone must be 0-127");
    let speaker = match request.speaker.as_deref() {
        Some(value) if !value.trim().is_empty() => Some(
            value
                .trim()
                .parse::<i32>()
                .map_err(|_| anyhow::anyhow!("invalid VOCALOID6 speaker row {value:?}"))?,
        ),
        _ => None,
    };
    let engine = load_cached_with_speaker(&request.voicebank_path, speaker)?;
    let input = PhraseNoteInput {
        lyric: "a".into(),
        manual_phones: None,
        start_seconds: 0.0,
        end_seconds: 0.8,
        silence_before_seconds: 0.0,
        pitch: request.tone,
    };
    let prepared = match request.language.as_deref() {
        Some(language) if !language.trim().is_empty() => {
            engine.prepare_phrase_with_language(&[input], &[], Some(language))?
        }
        _ => engine.prepare_phrase(&[input])?,
    };
    let samples = engine.render_phrase(&prepared.notes)?;
    let start = (PHRASE_EDGE_SILENCE_SECONDS * SAMPLE_RATE as f64).round() as usize;
    let end = (start + (1.05 * SAMPLE_RATE as f64).round() as usize).min(samples.len());
    ensure!(start < end, "VOCALOID6 keyboard preview rendered no audio");
    Ok(KeyboardReference {
        samples: samples[start..end].to_vec(),
        sample_rate: SAMPLE_RATE,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;
    use zip::write::SimpleFileOptions;

    fn fixture_zip(path: &Path, layout: &[(&str, &[u8])]) {
        let file = fs::File::create(path).unwrap();
        let mut archive = zip::ZipWriter::new(file);
        for (name, bytes) in layout {
            archive
                .start_file(*name, SimpleFileOptions::default())
                .unwrap();
            archive.write_all(bytes).unwrap();
        }
        archive.finish().unwrap();
    }

    fn fixture_package() -> Vec<(String, Vec<u8>)> {
        let v6yaml = b"format_version: 1\nbank_id: TESTBANK\nlanguage_id: 0\n";
        let bank = br#"{"Components\\TESTBANK":{"PModelName":"test","TModelName":"test","NPIdx":0,"TIdxs1":0}}"#;
        let character = b"name=Test Voice (V6)\n";
        vec![
            ("TEST_V6/v6.yaml".into(), v6yaml.to_vec()),
            ("TEST_V6/bank.json".into(), bank.to_vec()),
            ("TEST_V6/character.txt".into(), character.to_vec()),
            ("TEST_V6/test.vtb2".into(), b"timbre".to_vec()),
            ("TEST_V6/test.vpit".into(), b"pitch".to_vec()),
            ("TEST_V6/test.vtmg".into(), b"timing".to_vec()),
            ("TEST_V6/VOCALOID6.vpit".into(), b"fallback".to_vec()),
            ("TEST_V6/VOCALOID6.vpn2".into(), b"ignored".to_vec()),
            ("TEST_V6/Explib/expa2.ddb".into(), b"ignored".to_vec()),
            ("TEST_V6/AttackReleaseLib/x/dvqm.dat".into(), b"ignored".to_vec()),
            ("TEST_V6/StylePreset/Editor/a.vsstyle".into(), b"ignored".to_vec()),
            ("TEST_V6/icon.png".into(), b"icon".to_vec()),
        ]
    }

    #[test]
    fn phrase_ranges_split_at_gap_and_duration_limits() {
        let notes = [
            PhraseTiming {
                start_seconds: 0.0,
                end_seconds: 10.0,
            },
            PhraseTiming {
                start_seconds: 10.1,
                end_seconds: 20.0,
            },
            PhraseTiming {
                start_seconds: 20.1,
                end_seconds: 29.9,
            },
            PhraseTiming {
                start_seconds: 30.3,
                end_seconds: 31.0,
            },
        ];
        assert_eq!(phrase_ranges(&notes), [0..3, 3..4]);
    }

    #[test]
    fn phrase_audio_origin_trims_edge_silence_and_clips_preroll() {
        assert_eq!(
            phrase_audio_origin(150.0, 1_000, 2_000),
            PhraseAudioOrigin {
                output_start_frame: 50,
                source_offset_frames: 0,
            }
        );
        assert_eq!(
            phrase_audio_origin(50.0, 1_000, 2_000),
            PhraseAudioOrigin {
                output_start_frame: 0,
                source_offset_frames: 100,
            }
        );
    }

    #[test]
    fn embedded_english_dictionary_loads() {
        let syllables =
            g2p::syllables("hello", 1).unwrap();
        assert!(syllables.is_some_and(|syllables| !syllables.is_empty()));
    }

    #[test]
    fn japanese_long_o_from_ou_and_oo_is_an_extension() {
        assert_eq!(
            g2p::syllables("keshou", 0).unwrap().unwrap(),
            ["k e", "S o", "-"]
        );
        assert_eq!(
            g2p::syllables("shoujo", 0).unwrap().unwrap(),
            ["S o", "-", "dZ o"]
        );
        assert_eq!(
            g2p::syllables("ookii", 0).unwrap().unwrap(),
            ["o", "-", "k' i", "i"]
        );
        // Kana input goes through the same mora normalisation and is joined
        // into one pronunciation string.
        assert_eq!(
            g2p::syllables("けしょう", 0).unwrap().unwrap(),
            ["k e S o -"]
        );
        assert_eq!(
            g2p::syllables("おおきい", 0).unwrap().unwrap(),
            ["o - k' i i"]
        );
    }

    #[test]
    fn zip_import_extracts_only_render_files() {
        let root = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("../../target/work")
            .join(format!("v6-import-test-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        fs::create_dir_all(&root).unwrap();
        let archive = root.join("TEST_V6.zip");
        let layout = fixture_package();
        let refs: Vec<(&str, &[u8])> = layout
            .iter()
            .map(|(name, bytes)| (name.as_str(), bytes.as_slice()))
            .collect();
        fixture_zip(&archive, &refs);
        assert!(archive_is_v6(&archive));
        let banks_dir = root.join("voicebanks");
        let (banks, already) =
            install_voice_archive_with_status(&archive, &banks_dir).unwrap();
        assert!(!already);
        assert_eq!(banks.len(), 1);
        assert_eq!(banks[0].name, "Test Voice (V6)");
        assert_eq!(banks[0].language, "japanese");
        assert!(banks[0].profile.is_some());
        let installed = &banks[0].root;
        assert!(installed.join("TEST_V6/test.vtb2").is_file() || installed.join("test.vtb2").is_file());
        let all_files: Vec<PathBuf> = walk_files(&banks_dir);
        assert!(!all_files.iter().any(|path| path.extension().is_some_and(|ext| ext == "vpn2")));
        assert!(!all_files.iter().any(|path| path.components().any(|c| c.as_os_str() == "Explib")));
        assert!(!all_files.iter().any(|path| path.components().any(|c| c.as_os_str() == "AttackReleaseLib")));
        assert!(!all_files.iter().any(|path| path.extension().is_some_and(|ext| ext == "vsstyle")));

        // Reinstalling the same archive reports it as already installed and
        // leaves no temporary staging directories behind.
        let (again, already) =
            install_voice_archive_with_status(&archive, &banks_dir).unwrap();
        assert!(already);
        assert_eq!(again[0].bank_id, "TESTBANK");
        assert!(!fs::read_dir(&banks_dir)
            .unwrap()
            .flatten()
            .any(|entry| entry.file_name().to_string_lossy().starts_with('.')));
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn zip_import_supports_shared_v6_base_collections() {
        let root = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("../../target/work")
            .join(format!("v6-collection-test-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        fs::create_dir_all(&root).unwrap();
        let archive = root.join("COLLECTION.zip");
        let layout: Vec<(String, Vec<u8>)> = vec![
            (
                "BANK_A/v6.yaml".into(),
                b"format_version: 1\nbank_id: BANKA\nlanguage_id: 0\nmodel_directory: ../V6_Base\n".to_vec(),
            ),
            (
                "BANK_A/bank.json".into(),
                br#"{"Components\\BANKA":{"PModelName":"SHARED","TModelName":"SHARED"}}"#.to_vec(),
            ),
            (
                "BANK_B/v6.yaml".into(),
                b"format_version: 1\nbank_id: BANKB\nlanguage_id: 1\nmodel_directory: ../V6_Base\n".to_vec(),
            ),
            (
                "BANK_B/bank.json".into(),
                br#"{"Components\\BANKB":{"PModelName":"SHARED","TModelName":"SHARED"}}"#.to_vec(),
            ),
            ("V6_Base/SHARED.vtb2".into(), b"timbre".to_vec()),
            ("V6_Base/SHARED.vpit".into(), b"pitch".to_vec()),
            ("V6_Base/VOCALOID6.vtmg".into(), b"timing".to_vec()),
        ];
        let refs: Vec<(&str, &[u8])> = layout
            .iter()
            .map(|(name, bytes)| (name.as_str(), bytes.as_slice()))
            .collect();
        fixture_zip(&archive, &refs);
        let banks_dir = root.join("voicebanks");
        let (banks, _) = install_voice_archive_with_status(&archive, &banks_dir).unwrap();
        assert_eq!(banks.len(), 2);
        let names: Vec<&str> = {
            let mut names: Vec<&str> = banks.iter().map(|bank| bank.language.as_str()).collect();
            names.sort();
            names
        };
        assert_eq!(names, ["english", "japanese"]);
        let _ = fs::remove_dir_all(&root);
    }

    fn walk_files(root: &Path) -> Vec<PathBuf> {
        fn visit(path: &Path, out: &mut Vec<PathBuf>) {
            let Ok(entries) = fs::read_dir(path) else {
                return;
            };
            for entry in entries.flatten() {
                let path = entry.path();
                if path.is_dir() {
                    visit(&path, out);
                } else {
                    out.push(path);
                }
            }
        }
        let mut out = Vec::new();
        visit(root, &mut out);
        out
    }
    #[test]
    fn auto_language_detection_matches_shared_rules() {
        let input = |lyric: &str| PhraseNoteInput {
            lyric: lyric.to_owned(),
            manual_phones: None,
            start_seconds: 0.0,
            end_seconds: 1.0,
            silence_before_seconds: 0.0,
            pitch: 60,
        };
        let detect = |notes: &[PhraseNoteInput], preceding: &[PhraseNoteInput]| {
            detect_phrase_language(&[0, 1, 4], 0, notes, preceding)
        };
        assert_eq!(detect(&[input("あ")], &[]), 0);
        assert_eq!(detect(&[input("hello")], &[]), 1);
        assert_eq!(detect(&[input("ni3"), input("hao3")], &[]), 4);
        assert_eq!(detect(&[input("+")], &[input("hello")]), 1);
        assert_eq!(detect(&[input("br")], &[input("こんにちは")]), 0);
    }

    #[test]
    fn track_settings_describe_and_apply_language_and_speaker() {
        let context = EngineSettingsContext {
            languages: vec!["japanese".into(), "english".into(), "chinese".into()],
            styles: Vec::new(),
            voices: vec!["0: Default voice".into(), "1: English voice".into()],
            model_version: None,
            scan_pending: false,
        };
        let mut settings = TrackSettings::default();
        let described = describe_track_settings(&settings, &context);
        assert!(described.iter().any(|setting| setting.id == "v6.language"));
        assert!(described.iter().any(|setting| setting.id == "v6.speaker"));
        assert!(apply_track_setting(
            &mut settings,
            "v6.language",
            EngineSettingValue::Choice {
                selected: Some("english".into()),
                options: Vec::new(),
            }
        ));
        assert!(apply_track_setting(
            &mut settings,
            "v6.speaker",
            EngineSettingValue::Choice {
                selected: Some("1".into()),
                options: Vec::new(),
            }
        ));
        assert_eq!(settings.language.as_deref(), Some("english"));
        assert_eq!(settings.speaker, Some(1));
        assert!(apply_track_setting(
            &mut settings,
            "v6.language",
            EngineSettingValue::Choice {
                selected: None,
                options: Vec::new(),
            }
        ));
        assert_eq!(settings.language, None);
    }

    #[test]
    fn english_phonemization_uses_shared_neural_g2p() {
        let mut score = V6Score {
            tempo_bpm: 120.0,
            language_id: 1,
            notes: vec![V6ScoreNote {
                start_tick: 0,
                duration_tick: 960,
                pitch: 60,
                lyric: "hello".into(),
                ..V6ScoreNote::default()
            }],
            ..V6Score::default()
        };
        phonemizer::phonemize_score(&mut score).unwrap();
        assert_eq!(score.notes[0].phonemes, "h @ l @U");
        let mut unknown = V6Score {
            tempo_bpm: 120.0,
            language_id: 1,
            notes: vec![V6ScoreNote {
                start_tick: 0,
                duration_tick: 960,
                pitch: 60,
                lyric: "florbnicate".into(),
                ..V6ScoreNote::default()
            }],
            ..V6Score::default()
        };
        phonemizer::phonemize_score(&mut unknown).unwrap();
        assert!(!unknown.notes[0].phonemes.trim().is_empty());
    }
    #[test]
    fn continuation_lyrics_keep_english_coda_audible() {
        let mut score = V6Score {
            tempo_bpm: 120.0,
            language_id: 1,
            notes: vec![
                V6ScoreNote {
                    start_tick: 0,
                    duration_tick: 240,
                    pitch: 60,
                    lyric: "killed".into(),
                    ..V6ScoreNote::default()
                },
                V6ScoreNote {
                    start_tick: 240,
                    duration_tick: 240,
                    pitch: 60,
                    lyric: "+".into(),
                    ..V6ScoreNote::default()
                },
                V6ScoreNote {
                    start_tick: 480,
                    duration_tick: 660,
                    pitch: 60,
                    lyric: "+".into(),
                    ..V6ScoreNote::default()
                },
            ],
            ..V6Score::default()
        };
        phonemizer::phonemize_score(&mut score).unwrap();
        assert_eq!(score.notes[0].phonemes, "k I");
        assert_eq!(score.notes[1].phonemes, "-");
        assert_eq!(score.notes[2].phonemes, "- l d");
        let tick = 60.0 / (score.tempo_bpm * 480.0);
        let built = local_voice::build_notes(&score, tick).unwrap();
        assert_eq!(built.notes[1].phonemes, ["k", "ih"]);
        assert_eq!(built.notes[2].phonemes, ["ih"]);
        assert_eq!(built.notes[3].phonemes, ["-", "l", "d"]);
        assert!(built.notes[3].extension_slot);
        assert!(!built.notes[3].flag);
    }

    #[test]
    fn multisyllable_english_words_distribute_over_continuation_notes() {
        let syllables = g2p::syllables("somebody", 1).unwrap().unwrap();
        assert_eq!(syllables.len(), 3);
        let mut score = V6Score {
            tempo_bpm: 120.0,
            language_id: 1,
            notes: vec![
                V6ScoreNote {
                    start_tick: 0,
                    duration_tick: 480,
                    pitch: 72,
                    lyric: "somebody".into(),
                    ..V6ScoreNote::default()
                },
                V6ScoreNote {
                    start_tick: 480,
                    duration_tick: 240,
                    pitch: 69,
                    lyric: "+".into(),
                    ..V6ScoreNote::default()
                },
                V6ScoreNote {
                    start_tick: 720,
                    duration_tick: 240,
                    pitch: 67,
                    lyric: "+".into(),
                    ..V6ScoreNote::default()
                },
            ],
            ..V6Score::default()
        };
        phonemizer::phonemize_score(&mut score).unwrap();
        let assigned = score
            .notes
            .iter()
            .map(|note| note.phonemes.as_str())
            .collect::<Vec<_>>();
        let expected = syllables.iter().map(String::as_str).collect::<Vec<_>>();
        assert_eq!(assigned, expected);
        assert!(assigned.iter().all(|phones| !phones.trim().is_empty()));
    }

    #[test]
    fn punctuation_and_continuation_lyrics_are_normalized() {
        assert_eq!(normalize_phrase_lyric("?"), "a");
        assert_eq!(normalize_phrase_lyric("..."), "a");
        assert_eq!(normalize_phrase_lyric("-"), "+");
        assert_eq!(normalize_phrase_lyric("~"), "+");
        assert_eq!(normalize_phrase_lyric("+~"), "+~");
        assert_eq!(normalize_phrase_lyric("killed"), "killed");
    }
    #[test]
    fn orphan_continuation_notes_render_as_silence() {
        let mut score = V6Score {
            tempo_bpm: 120.0,
            language_id: 1,
            notes: vec![
                V6ScoreNote {
                    start_tick: 0,
                    duration_tick: 240,
                    pitch: 60,
                    lyric: "hello".into(),
                    ..V6ScoreNote::default()
                },
                V6ScoreNote {
                    start_tick: 480,
                    duration_tick: 240,
                    pitch: 64,
                    lyric: "+".into(),
                    ..V6ScoreNote::default()
                },
            ],
            ..V6Score::default()
        };
        phonemizer::phonemize_score(&mut score).unwrap();
        assert_ne!(score.notes[0].phonemes, "sil");
        assert_eq!(score.notes[1].phonemes, "sil");
    }
    #[test]
    fn extension_slots_keep_coda_and_next_onset_audible() {
        let make_note = |start: f64,
                         end: f64,
                         phonemes: &[&str],
                         flag: bool,
                         extension_slot: bool| {
            crate::types::V6Note {
                start,
                end,
                pitch: Some(6000.0),
                phonemes: phonemes.iter().map(|name| (*name).to_owned()).collect(),
                flag,
                extension_slot,
                ..crate::types::V6Note::default()
            }
        };
        let notes = [
            make_note(0.20, 0.50, &["sil"], false, false),
            make_note(0.50, 0.73, &["ih"], false, false),
            make_note(0.73, 0.76, &["-", "n"], false, true),
            make_note(0.76, 1.20, &["s", "ay"], false, false),
        ];
        let outputs = vec![0.0f32; notes.len() * 3];
        let timed = crate::timing::phonemes(&notes, &outputs, &std::collections::HashMap::new());
        for pair in timed.windows(2) {
            assert!(
                pair[0].start <= pair[1].start,
                "timed phonemes must stay ordered: {pair:?}"
            );
        }
        let coda = timed
            .iter()
            .find(|phoneme| phoneme.name == "n")
            .expect("coda consonant");
        let onset = timed
            .iter()
            .find(|phoneme| phoneme.name == "s")
            .expect("next onset consonant");
        assert!(coda.duration() > 0.02, "coda crushed: {}", coda.duration());
        assert!(
            onset.duration() > 0.05,
            "onset consonant was crushed to {}s",
            onset.duration()
        );
        assert!(coda.start < onset.start);
    }

}
