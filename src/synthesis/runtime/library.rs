use super::{Runtime, events::WakeOnExit, voice_cache};
use crate::synthesis::{
    advanced_dictionary::{self, ResourceModel, registry as dictionaries},
    settings::{SynthesisSettings, VoiceSelection},
    voice::{VoiceCatalog, VoiceCatalogEntry},
};
use std::{
    path::{Path, PathBuf},
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
        mpsc::{self, Receiver, TryRecvError},
    },
    thread,
    time::Duration,
};

/// Watches configured voice folders that were unavailable at the last scan
/// (for example an unplugged external disk) and signals when one comes back.
/// The check runs on its own thread so a slow or off-line volume never stalls
/// the UI poll.
struct MissingWatch {
    cancel: Arc<AtomicBool>,
    returned: Option<Receiver<()>>,
}

impl MissingWatch {
    fn new() -> Self {
        Self {
            cancel: Arc::new(AtomicBool::new(false)),
            returned: None,
        }
    }

    fn reset(&mut self) {
        self.cancel.store(true, Ordering::Release);
        self.cancel = Arc::new(AtomicBool::new(false));
        self.returned = None;
    }

    fn watch(&mut self, roots: Vec<PathBuf>, ctx: eframe::egui::Context) {
        self.reset();
        if roots.is_empty() {
            return;
        }
        let cancel = Arc::clone(&self.cancel);
        let (tx, rx) = mpsc::sync_channel(1);
        let spawned = thread::Builder::new()
            .name("voice-folder-watch".into())
            .spawn(move || {
                let _wake = WakeOnExit(ctx);
                let back = || {
                    roots
                        .iter()
                        .any(|stored| crate::dialogs::resolve_folder(stored).is_dir())
                };
                // Back off 2, 4, 8 s, then give up. A rescan (user retry or
                // returning to the app) starts a new watch.
                for delay in [2u64, 4, 8] {
                    if cancel.load(Ordering::Acquire) {
                        return;
                    }
                    if back() {
                        let _ = tx.send(());
                        return;
                    }
                    let deadline = std::time::Instant::now() + Duration::from_secs(delay);
                    while std::time::Instant::now() < deadline {
                        if cancel.load(Ordering::Acquire) {
                            return;
                        }
                        thread::sleep(Duration::from_millis(250));
                    }
                }
                if !cancel.load(Ordering::Acquire) && back() {
                    let _ = tx.send(());
                }
            });
        if spawned.is_ok() {
            self.returned = Some(rx);
        }
    }

    /// True once after one of the watched folders has come back.
    fn returned(&mut self) -> bool {
        let Some(rx) = &self.returned else {
            return false;
        };
        match rx.try_recv() {
            Ok(()) => {
                self.returned = None;
                true
            }
            Err(TryRecvError::Empty) => false,
            Err(TryRecvError::Disconnected) => {
                self.returned = None;
                false
            }
        }
    }
}

impl Drop for MissingWatch {
    fn drop(&mut self) {
        self.cancel.store(true, Ordering::Release);
    }
}

pub struct VoiceLibrary {
    pub settings: SynthesisSettings,
    pub dictionary_sources: Result<Vec<PathBuf>, String>,
    pub dictionary_revision: u64,
    dictionary_catalog: Option<std::sync::Arc<dictionaries::Catalog>>,
    dictionary_scan: Option<Receiver<dictionaries::Catalog>>,
    dictionary_scan_error: Option<String>,
    catalog: Option<VoiceCatalog>,
    scan: Option<Receiver<LibraryScan>>,
    catalog_error: Option<String>,
    settings_error: Option<String>,
    invalid_settings: bool,
    /// Watches configured voice folders that are missing so the library
    /// refreshes by itself when the disk comes back.
    missing: MissingWatch,
    /// Folders that were missing at the last scan. Kept so that coming back
    /// to the foreground can refresh even if the watch already gave up and
    /// the folder returned in the meantime.
    last_missing_roots: Vec<PathBuf>,
    /// Bumped whenever the catalog or the relevant settings change so views
    /// can cache derived data (filters, phoneme availability).
    generation: u64,
    repaint: eframe::egui::Context,
}

enum LibraryScan {
    Catalog(LibraryScanData),
    /// The cached catalog still matches the folders on disk.
    Unchanged,
}

struct LibraryScanData {
    catalog: VoiceCatalog,
    error: Option<String>,
    missing_roots: Vec<PathBuf>,
    stored_roots: Vec<PathBuf>,
    resolved_roots: Vec<PathBuf>,
}

fn scan_roots(settings: &SynthesisSettings) -> LibraryScanData {
    // Resolve saved folder bookmarks again: a removable disk may have
    // remounted at a different path since the last scan.
    crate::dialogs::restore_folder_access();
    let mut catalog = VoiceCatalog::default();
    let mut source_order = std::collections::BTreeMap::new();
    let mut entry_roots = std::collections::BTreeMap::new();
    let mut errors = Vec::new();
    let mut missing_roots = Vec::new();
    let mut stored_roots = Vec::new();
    let mut resolved_roots = Vec::new();
    for (index, (label, stored_root)) in settings.scan_roots().into_iter().enumerate() {
        let root = crate::dialogs::resolve_folder(&stored_root);
        stored_roots.push(stored_root.clone());
        resolved_roots.push(root.clone());
        match VoiceCatalog::scan(&root) {
            Ok(found) => {
                for entry in &found.entries {
                    source_order.entry(entry.database_id.clone()).or_insert(index);
                    entry_roots.insert(entry.directory.clone(), index);
                }
                catalog.entries.extend(found.entries);
                catalog.warnings.extend(
                    found
                        .warnings
                        .into_iter()
                        .map(|warning| format!("{label} {}：{warning}", root.display())),
                );
            }
            Err(error) => {
                let message = if !root.exists() {
                    missing_roots.push(stored_root.clone());
                    format!(
                        "Voice folder {} is not available. Reconnect the disk or add the folder again; other voices are still listed.",
                        stored_root.display()
                    )
                } else {
                    format!(
                        "Could not scan {label} voice directory {}: {error}",
                        root.display()
                    )
                };
                errors.push(message);
            }
        }
    }
    deduplicate_entries(&mut catalog.entries, &entry_roots);
    catalog.entries.sort_by(|left, right| {
        left.display_name
            .cmp(&right.display_name)
            .then_with(|| source_order[&left.database_id].cmp(&source_order[&right.database_id]))
            .then_with(|| left.database_id.cmp(&right.database_id))
            .then_with(|| right.revision.cmp(&left.revision))
    });
    LibraryScanData {
        catalog,
        error: (!errors.is_empty()).then(|| errors.join("\n")),
        missing_roots,
        stored_roots,
        resolved_roots,
    }
}

/// Keeps one copy of every voice revision found across scan roots (for example
/// the same bank installed in RynthVX's library and in Synthesizer V Studio's
/// database folder). Copies are ranked by availability, then by configured
/// root order so RynthVX's own library wins ties, then by directory path.
fn deduplicate_entries(
    entries: &mut Vec<VoiceCatalogEntry>,
    entry_roots: &std::collections::BTreeMap<PathBuf, usize>,
) {
    let root_index = |entry: &VoiceCatalogEntry| {
        entry_roots
            .get(&entry.directory)
            .copied()
            .unwrap_or(usize::MAX)
    };
    entries.sort_by(|left, right| {
        left.database_id
            .cmp(&right.database_id)
            .then_with(|| left.revision.cmp(&right.revision))
            .then_with(|| {
                right
                    .availability
                    .preference()
                    .cmp(&left.availability.preference())
            })
            .then_with(|| root_index(left).cmp(&root_index(right)))
            .then_with(|| left.directory.cmp(&right.directory))
    });
    entries.dedup_by(|later, kept| {
        kept.database_id == later.database_id && kept.revision == later.revision
    });
}

impl VoiceLibrary {
    pub(super) fn new(repaint: eframe::egui::Context) -> Self {
        crate::dialogs::restore_folder_access();
        let (settings, settings_error) = match SynthesisSettings::load() {
            Ok(settings) => (settings, None),
            Err(error) => (SynthesisSettings::default(), Some(error)),
        };
        let invalid_settings = settings_error.is_some();
        settings.experiments.publish_ui();
        let stored_roots: Vec<PathBuf> = settings
            .scan_roots()
            .into_iter()
            .map(|(_, root)| root)
            .collect();
        let resolved_roots: Vec<PathBuf> = stored_roots
            .iter()
            .map(|root| crate::dialogs::resolve_folder(root))
            .collect();
        // Show the last scan right away when it matches the configured
        // folders. A background check skips rescanning when the directory
        // timestamps are unchanged and silently refreshes otherwise.
        let cached = if invalid_settings || !settings.has_databases() {
            None
        } else {
            voice_cache::load(&stored_roots, &resolved_roots)
        };
        let (catalog, catalog_error, cached_stamp, cached_missing) = match cached {
            Some(cache) => (
                Some(cache.catalog),
                cache.error,
                cache.stamp,
                cache.missing_roots,
            ),
            None => (None, None, None, Vec::new()),
        };
        let mut library = Self {
            settings,
            dictionary_sources: dictionaries::sources(),
            dictionary_revision: 0,
            dictionary_catalog: None,
            dictionary_scan: None,
            dictionary_scan_error: None,
            catalog,
            scan: None,
            catalog_error,
            settings_error,
            invalid_settings,
            missing: MissingWatch::new(),
            last_missing_roots: cached_missing.clone(),
            generation: 0,
            repaint: repaint.clone(),
        };
        library.scan_dictionaries(repaint.clone());
        if !invalid_settings {
            if library.catalog.is_some() {
                if !cached_missing.is_empty() {
                    library.missing.watch(cached_missing, repaint.clone());
                }
                library.verify_or_rescan(repaint, resolved_roots, cached_stamp);
            } else {
                library.rescan(repaint);
            }
        }
        library
    }

    pub fn r2_vocoder_source(&self) -> Result<Option<crate::synthesis::voice::VocoderSource>, String> {
        use crate::synthesis::voice::{VocoderSource, VoiceFamily};
        if let Some(key) = &self.settings.r2_vocoder_voice {
            if self.settings.r2_vocoder.is_some() { return Err(crate::i18n::t("VOCODER_OVERRIDE_INVALID").into()); }
            let entry = self.entry(key).filter(|entry| (if self.settings.vocoder_r3 { entry.family.is_some_and(|f| f.requires_identity()) } else { entry.family == Some(VoiceFamily::Sv1) }) && entry.availability.is_loadable())
                .ok_or_else(|| crate::i18n::t("VOCODER_OVERRIDE_INVALID").to_owned())?;
            Ok(Some(if self.settings.vocoder_r3 { VocoderSource::R3Voice(entry.directory.clone()) } else { VocoderSource::R2Voice(entry.directory.clone()) }))
        } else {
            Ok(self.settings.r2_vocoder.clone().map(|path| if self.settings.vocoder_r3 { VocoderSource::R3File(path) } else { VocoderSource::R2File(path) }))
        }
    }

    pub fn catalog(&self) -> Option<&VoiceCatalog> {
        self.catalog.as_ref()
    }

    /// True while the first catalog scan is running and no voice list is
    /// available yet. A background verification/refresh of a cached catalog
    /// keeps `is_scanning()` false so the UI stays usable; use
    /// `is_refreshing()` to tell whether a scan thread is active.
    pub fn is_scanning(&self) -> bool {
        self.scan.is_some() && self.catalog.is_none()
    }

    pub fn is_refreshing(&self) -> bool {
        self.scan.is_some()
    }

    pub fn dictionary_models(&self) -> impl Iterator<Item=&ResourceModel> {
        self.dictionary_catalog.iter().flat_map(|c| c.models.values())
    }
    pub fn dictionary_model(&self,id:&str) -> Option<&ResourceModel> {
        self.dictionary_catalog.as_ref()?.get(id)
    }

    pub fn dictionary_errors(&self) -> impl Iterator<Item=&str> {
        self.dictionary_scan_error.as_deref().into_iter().chain(
            self.dictionary_catalog.iter().flat_map(|c| c.errors.iter().map(String::as_str)))
    }

    pub fn scanning_dictionaries(&self) -> bool { self.dictionary_scan.is_some() }

    fn scan_dictionaries(&mut self, ctx:eframe::egui::Context) {
        self.dictionary_scan = None;
        self.dictionary_scan_error = None;
        let Ok(sources) = self.dictionary_sources.clone() else { return };
        let (tx,rx) = mpsc::sync_channel(1);
        match thread::Builder::new().name("dictionary-scan".into()).spawn(move || {
            let _wake = WakeOnExit(ctx);
            let _ = tx.send(dictionaries::scan(&sources));
        }) {
            Ok(_) => self.dictionary_scan = Some(rx),
            Err(error) => self.dictionary_scan_error = Some(error.to_string()),
        }
    }

    fn finish_dictionary_scan(&mut self) -> bool {
        let Some(job) = &self.dictionary_scan else { return false };
        match job.try_recv() {
            Ok(result) => {
                self.dictionary_scan = None;
                let catalog = std::sync::Arc::new(result);
                advanced_dictionary::publish_catalog(catalog.clone());
                self.dictionary_revision = self.dictionary_revision.wrapping_add(1);
                self.dictionary_catalog.replace(catalog).is_some()
            }
            Err(TryRecvError::Empty) => false,
            Err(TryRecvError::Disconnected) => {
                self.dictionary_scan = None;
                self.dictionary_scan_error = Some("Dictionary scan stopped.".into());
                false
            }
        }
    }

    pub fn catalog_error(&self) -> Option<&str> {
        self.catalog_error.as_deref()
    }

    pub fn settings_error(&self) -> Option<&str> {
        self.settings_error.as_deref()
    }

    fn update(&mut self, settings: SynthesisSettings) -> bool {
        if self.invalid_settings {
            return false;
        }
        match settings.save() {
            Ok(()) => {
                self.settings = settings;
                self.settings_error = None;
                self.generation = self.generation.wrapping_add(1);
                true
            }
            Err(error) => {
                self.settings_error = Some(error);
                false
            }
        }
    }

    pub fn entry(&self, selection: &VoiceSelection) -> Option<&VoiceCatalogEntry> {
        self.catalog.as_ref()?.entry(selection)
    }
    pub fn generation(&self) -> u64 {
        self.generation
    }

    /// Rescans from scratch and empties the catalog. Used when settings
    /// changed, so the old list may no longer be valid.
    fn rescan(&mut self, repaint: eframe::egui::Context) {
        self.rescan_with(repaint, false);
    }

    /// Rescans in the background while the current catalog stays visible.
    /// The new result replaces it when the scan finishes.
    pub fn refresh(&mut self, repaint: eframe::egui::Context) {
        self.rescan_with(repaint, true);
    }

    fn rescan_with(&mut self, repaint: eframe::egui::Context, keep_catalog: bool) {
        self.scan = None;
        self.catalog_error = None;
        self.missing.reset();
        if self.invalid_settings || !self.settings.has_databases() {
            self.catalog = None;
            return;
        }
        if !keep_catalog {
            self.catalog = None;
        }
        self.spawn_scan(repaint);
    }

    fn spawn_scan(&mut self, repaint: eframe::egui::Context) {
        let settings = self.settings.clone();
        let (tx, rx) = mpsc::sync_channel(1);
        match thread::Builder::new()
            .name("voice-library-scan".into())
            .spawn(move || {
                let _wake = WakeOnExit(repaint);
                // Fingerprint before scanning so a folder changed during the
                // scan is detected on the next launch instead of being missed.
                let before: Vec<PathBuf> = settings
                    .scan_roots()
                    .into_iter()
                    .map(|(_, root)| crate::dialogs::resolve_folder(&root))
                    .collect();
                let stamp = voice_cache::fingerprint(&before);
                let result = scan_roots(&settings);
                voice_cache::store(
                    &result.catalog,
                    result.error.as_deref(),
                    &result.missing_roots,
                    &result.stored_roots,
                    &result.resolved_roots,
                    stamp,
                );
                let _ = tx.send(LibraryScan::Catalog(result));
            }) {
            Ok(_) => self.scan = Some(rx),
            Err(error) => self.catalog_error = Some(format!("Could not start voice scanning: {error}")),
        }
    }

    /// Checks the cached catalog's directory fingerprint off the UI thread.
    /// When nothing changed the cached catalog is reused without scanning;
    /// otherwise a full scan silently refreshes it.
    fn verify_or_rescan(
        &mut self,
        repaint: eframe::egui::Context,
        resolved_roots: Vec<PathBuf>,
        stamp: Option<Vec<voice_cache::RootStamp>>,
    ) {
        let Some(stamp) = stamp else {
            self.spawn_scan(repaint);
            return;
        };
        let settings = self.settings.clone();
        let (tx, rx) = mpsc::sync_channel(1);
        match thread::Builder::new()
            .name("voice-library-verify".into())
            .spawn(move || {
                let _wake = WakeOnExit(repaint);
                // This fingerprint was taken before the rescan, so it is also
                // the one stored with the refreshed catalog.
                let now = voice_cache::fingerprint(&resolved_roots);
                if now.as_ref() == Some(&stamp) {
                    let _ = tx.send(LibraryScan::Unchanged);
                    return;
                }
                let result = scan_roots(&settings);
                voice_cache::store(
                    &result.catalog,
                    result.error.as_deref(),
                    &result.missing_roots,
                    &result.stored_roots,
                    &result.resolved_roots,
                    now,
                );
                let _ = tx.send(LibraryScan::Catalog(result));
            }) {
            Ok(_) => self.scan = Some(rx),
            Err(error) => self.catalog_error = Some(format!("Could not start voice scanning: {error}")),
        }
    }

    fn poll(&mut self) -> bool {
        let mut changed = false;
        if let Some(scan) = &self.scan {
            match scan.try_recv() {
                Ok(LibraryScan::Catalog(result)) => {
                    self.scan = None;
                    self.catalog = Some(result.catalog);
                    self.catalog_error = result.error;
                    self.last_missing_roots = result.missing_roots.clone();
                    self.missing.watch(result.missing_roots, self.repaint.clone());
                    self.generation = self.generation.wrapping_add(1);
                    changed = true;
                }
                Ok(LibraryScan::Unchanged) => {
                    self.scan = None;
                }
                Err(TryRecvError::Disconnected) => {
                    self.scan = None;
                    self.catalog_error =
                        Some("The voice scanning thread stopped unexpectedly.".into());
                    changed = true;
                }
                Err(TryRecvError::Empty) => {}
            }
        }
        // A folder that was missing (for example an unplugged external disk)
        // came back: scan again so its voices reappear without a manual rescan.
        // Loaded voices stay in memory in the meantime; only the catalog is
        // refreshed.
        if self.scan.is_none() && self.missing.returned() {
            self.rescan(self.repaint.clone());
            return true;
        }
        changed
    }

    /// Starts watching for a missing voice folder to come back. Called when a
    /// voice fails to load because its folder is gone, even before any rescan
    /// noticed the missing folder (for example a disk unplugged mid-session).
    pub fn watch_missing_folders(&mut self, repaint: eframe::egui::Context) {
        if self.scan.is_some() || self.invalid_settings {
            return;
        }
        let missing: Vec<PathBuf> = self
            .settings
            .scan_roots()
            .into_iter()
            .map(|(_, root)| root)
            .filter(|stored| !crate::dialogs::resolve_folder(stored).is_dir())
            .collect();
        if !missing.is_empty() {
            self.missing.watch(missing, repaint);
        }
    }

    /// Called when the app returns to the foreground. The folder watch gives
    /// up after a few retries, so if a voice folder is still absent (or came
    /// back while the app was in the background) refresh the catalog and
    /// start a new watch. Does nothing when every folder is present.
    pub fn resume_after_foreground(&mut self, repaint: eframe::egui::Context) {
        if self.scan.is_some() || self.invalid_settings {
            return;
        }
        let any_missing = self
            .settings
            .scan_roots()
            .into_iter()
            .any(|(_, root)| !crate::dialogs::resolve_folder(&root).is_dir());
        if any_missing || !self.last_missing_roots.is_empty() {
            self.refresh(repaint);
        }
    }
}

impl Runtime {
    pub fn set_instrument_settings(&mut self, instruments:crate::synthesis::instruments::InstrumentSettings) {
        let mut settings=self.library.settings.clone();settings.instruments=instruments;
        if self.library.update(settings){self.instruments.configure(self.library.settings.instruments.clone(),&self.repaint);self.last_revision=None;}
    }
    pub fn rescan_instruments(&mut self){self.instruments.rescan(&self.repaint);self.last_revision=None;}
    pub fn retry_instruments(&mut self){self.instruments.retry_errors();self.last_revision=None;}
    pub fn set_voice_sources(&mut self, paths: Vec<PathBuf>) {
        let default_root = crate::synthesis::install::voices_root().ok();
        let mut normalized: Vec<PathBuf> = Vec::new();
        for path in paths {
            if default_root.as_deref().is_some_and(|root| SynthesisSettings::canonical_same(root, &path)) {
                continue;
            }
            if !normalized.iter().any(|existing| SynthesisSettings::canonical_same(existing, &path)) {
                normalized.push(path);
            }
        }
        let mut settings = self.library.settings.clone();
        settings.databases = None;
        settings.sv1_databases = None;
        settings.r2_ai_flat_databases = None;
        settings.voice_sources = normalized;
        if settings != self.library.settings && self.library.update(settings) {
            self.rescan_voices();
        }
    }
    pub fn set_experiments(&mut self, experiments:crate::synthesis::experiments::ExperimentalSettings) {
        let mut settings=self.library.settings.clone();
        let reload=settings.experiments.phone_conversion!=experiments.phone_conversion
            || settings.experiments.r2_vocoder!=experiments.r2_vocoder;
        settings.experiments=experiments;
        let mut previous = self.library.settings.experiments;
        previous.extended_expression = experiments.extended_expression;
        let display_only = previous == experiments;
        if self.library.update(settings) {
            experiments.publish_ui();
            if display_only {
                return;
            }
            if reload {crate::synthesis::voice::vocoder_override::clear();self.rescan_voices();self.visuals.clear();self.phonemes.clear();return;}
            self.request_serial=self.request_serial.wrapping_add(1);
            self.last_revision=None;
            self.export_owners.clear();
            self.playback.clear();
            for voice in self.voices.values_mut() {
                if let Some(worker)=&voice.worker {worker.send(super::worker::Command::Reset);}
                voice.plan=Default::default();voice.live=None;voice.audio=None;
                voice.owners.clear();voice.failures.clear();voice.stats=Default::default();
                voice.progress=None;voice.revision=self.request_serial;
                if voice.ready {voice.error=None;}
            }
            self.visuals.clear();
            self.phonemes.clear();
        }
    }
    pub fn set_duration_model(&mut self, voice: VoiceSelection, model: Option<crate::synthesis::settings::DurationModel>) {
        let mut settings = self.library.settings.clone();
        settings.duration_models.retain(|(key, _)| key != &voice);
        if let Some(model) = model {
            settings.duration_models.push((voice.clone(), model));
        }
        self.apply_voice_settings(voice, settings);
    }

    pub fn set_voice_duration_key_override(&mut self, voice: VoiceSelection, enabled: bool, value: u64) {
        let mut settings = self.library.settings.clone();
        settings.set_voice_duration_key_override(voice.clone(), enabled, value);
        self.apply_voice_settings(voice, settings);
    }

    fn apply_voice_settings(&mut self, voice: VoiceSelection, settings: SynthesisSettings) {
        if settings == self.library.settings { return; }
        if self.library.update(settings) {

            self.visuals.retain(|owner, _| self.routes.get(owner) != Some(&voice));
            self.phonemes.retain(|owner, _| self.routes.get(owner) != Some(&voice));
            self.reload_voice(&voice);
        }
    }

    pub fn set_duration_key_override(&mut self, enabled: bool, value: u64) {
        let mut settings = self.library.settings.clone();
        settings.duration_key_override_enabled = enabled;
        settings.duration_key_override_value = value;
        if self.library.update(settings) {
            self.clear_voices();
            self.visuals.clear();
            self.phonemes.clear();
        }
    }

    pub fn dictionaries_for(&self,voice:&VoiceSelection) -> Option<PathBuf> {
        self.library.entry(voice).and_then(|entry|self.library.settings.phoneme_directory(entry))
    }
    pub fn set_dictionary_source(&mut self, remove:Option<&Path>, add:Option<&Path>) -> Result<(),String> {
        self.library.dictionary_sources = Ok(dictionaries::edit(remove,add)?);
        self.library.scan_dictionaries(self.repaint.clone());
        Ok(())
    }

    pub fn rescan_dictionaries(&mut self) {
        self.library.dictionary_sources = dictionaries::sources();
        self.library.scan_dictionaries(self.repaint.clone());
    }

    pub fn set_r2_std_pitch_model(&mut self, path: Option<PathBuf>) {
        let mut settings = self.library.settings.clone();
        settings.r2_std_pitch_model = path;
        if self.library.update(settings) {
            self.rescan_voices();
        }
    }

    pub fn set_audio_converter(&mut self, path: Option<PathBuf>) {
        let mut settings = self.library.settings.clone();
        settings.audio_converter = path;
        self.library.update(settings);
    }
    pub fn configure_rendering(
        &mut self,
        threads: usize,
        level: crate::synthesis::disk_cache::RenderCacheLevel,
        max_gb: usize,
        location: Option<PathBuf>,
        prune_now: bool,
    ) {
        crate::synthesis::disk_cache::configure(threads, level, max_gb, location);
        if prune_now {
            let _ = std::thread::Builder::new()
                .name("render-cache-janitor".into())
                .spawn(crate::synthesis::disk_cache::janitor_prune);
        }
    }
    pub fn clear_render_cache(&self) -> Result<(), String> {
        crate::synthesis::disk_cache::clear_all()
    }
    pub fn render_cache_size_bytes(&self) -> u64 {
        crate::synthesis::disk_cache::cache_size_bytes()
    }
    pub fn set_phoneme_sources(&mut self, paths: Vec<PathBuf>) {
        let mut normalized: Vec<PathBuf> = Vec::new();
        for path in paths {
            if !normalized.iter().any(|existing| SynthesisSettings::canonical_same(existing, &path)) {
                normalized.push(path);
            }
        }
        let mut settings = self.library.settings.clone();
        settings.phoneme_sources = normalized;
        if settings != self.library.settings && self.library.update(settings) {
            self.rescan_voices();
        }
    }
    pub fn set_phoneme_data(&mut self,version:crate::synthesis::settings::PhonemeVersion,path:Option<PathBuf>) {
        let mut settings=self.library.settings.clone();settings.phoneme_data.set(version,path);
        if settings!=self.library.settings && self.library.update(settings){self.rescan_voices();}
    }
    pub fn set_vocoder_generation(&mut self, r3: bool) {
        let mut settings = self.library.settings.clone();
        settings.vocoder_r3 = r3;
        settings.r2_vocoder = None;
        settings.r2_vocoder_voice = None;
        self.update_vocoder(settings);
    }
    pub fn set_r2_vocoder(&mut self, path: Option<PathBuf>) {
        let mut settings = self.library.settings.clone();
        settings.r2_vocoder = path;
        settings.r2_vocoder_voice = None;
        self.update_vocoder(settings);
    }
    pub fn set_r2_vocoder_voice(&mut self, voice: Option<VoiceSelection>) {
        let mut settings = self.library.settings.clone();
        settings.r2_vocoder_voice = voice;
        settings.r2_vocoder = None;
        self.update_vocoder(settings);
    }
    fn update_vocoder(&mut self, settings: SynthesisSettings) {
        if self.library.update(settings) {
            crate::synthesis::voice::vocoder_override::clear();
            if self.library.settings.experiments.r2_vocoder {
                self.rescan_voices();self.visuals.clear();self.phonemes.clear();
            }
        }
    }
    pub fn set_phone_conversion(&mut self,path:Option<PathBuf>) {
        let error=path.as_deref().and_then(|path|crate::synthesis::phone_conversion::PhoneConversion::load(path).err()).map(|error|error.to_string());
        let mut settings=self.library.settings.clone();settings.phone_conversion=path;
        if self.library.update(settings) {
            self.rescan_voices();self.visuals.clear();self.phonemes.clear();
            self.library.settings_error=error;
        }
    }
    pub fn rescan_voices(&mut self) {
        self.clear_voices();
        self.library.rescan(self.repaint.clone());
    }
    /// User-initiated refresh: keep the current catalog and loaded voices while
    /// the scan runs; a new catalog replaces them when it arrives.
    pub fn refresh_voices(&mut self) {
        self.library.refresh(self.repaint.clone());
    }
    pub(super) fn poll_library(&mut self) {
        if self.library.finish_dictionary_scan() {
            self.clear_voices();
            self.visuals.clear();
            self.phonemes.clear();
        }
        if self.library.poll() {
            self.last_revision = None;
            // A fresh catalog arrived (for example after a missing external
            // folder came back). Give voices that failed to load another try
            // now that their files may be available.
            let retry: Vec<_> = self
                .voices
                .iter()
                .filter(|(key, slot)| {
                    matches!(slot.state, super::VoiceState::Failed(_))
                        && self
                            .library
                            .entry(key)
                            .is_some_and(|entry| entry.availability.is_loadable())
                })
                .map(|(key, _)| key.clone())
                .collect();
            for key in retry {
                self.reload_voice(&key);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::synthesis::voice::VoiceAvailability;

    fn entry(
        database_id: &str,
        revision: &str,
        directory: &str,
        availability: VoiceAvailability,
    ) -> VoiceCatalogEntry {
        VoiceCatalogEntry {
            configuration: None,
            database_id: database_id.to_owned(),
            revision: revision.parse().unwrap(),
            model_version: Some(2),
            family: None,
            directory: PathBuf::from(directory),
            display_name: "Koharu Rikka AI 2".to_owned(),
            vendor: "AHS".to_owned(),
            localized_names: Default::default(),
            localized_vendors: Default::default(),
            genres: Vec::new(),
            gender: None,
            pitch_range: None,
            languages: Vec::new(),
            icon: None,
            portrait: None,
            availability,
        }
    }

    #[test]
    fn duplicate_voice_revision_across_roots_keeps_earlier_root_copy() {
        let library = "C:\\RynthV\\Library\\Voices\\R3 AI 2\\id\\200.1";
        let studio = "C:\\Dreamtonics\\databases\\id\\200.1";
        let mut entries = vec![
            entry("id", "200.1", studio, VoiceAvailability::Loadable),
            entry("id", "200.1", library, VoiceAvailability::Loadable),
        ];
        let roots = std::collections::BTreeMap::from([
            (PathBuf::from(studio), 1),
            (PathBuf::from(library), 0),
        ]);
        deduplicate_entries(&mut entries, &roots);
        // Library copy comes from the earlier root even though its path sorts later.
        assert_eq!(entries.len(), 1);
        assert_eq!(entries[0].directory, PathBuf::from(library));
    }

    #[test]
    fn duplicate_voice_revision_prefers_a_loadable_copy() {
        let broken = "C:\\RynthV\\Library\\Voices\\id\\200.1";
        let working = "C:\\Dreamtonics\\databases\\id\\200.1";
        let mut entries = vec![
            entry("id", "200.1", broken, VoiceAvailability::Unsupported("missing model".into())),
            entry("id", "200.1", working, VoiceAvailability::Loadable),
        ];
        let roots = std::collections::BTreeMap::from([
            (PathBuf::from(broken), 0),
            (PathBuf::from(working), 1),
        ]);
        deduplicate_entries(&mut entries, &roots);
        assert_eq!(entries.len(), 1);
        assert_eq!(entries[0].directory, PathBuf::from(working));
    }

    #[test]
    fn distinct_voice_revisions_are_kept_when_deduplicating() {
        let mut entries = vec![
            entry("id", "200.1", "C:\\a\\200.1", VoiceAvailability::Loadable),
            entry("id", "200.1", "C:\\b\\200.1", VoiceAvailability::Loadable),
            entry("id", "204.1", "C:\\a\\204.1", VoiceAvailability::Loadable),
        ];
        let roots = std::collections::BTreeMap::from([
            (PathBuf::from("C:\\a\\200.1"), 0),
            (PathBuf::from("C:\\b\\200.1"), 1),
            (PathBuf::from("C:\\a\\204.1"), 0),
        ]);
        deduplicate_entries(&mut entries, &roots);
        let mut kept: Vec<_> = entries.iter().map(|e| e.revision.to_string()).collect();
        kept.sort();
        assert_eq!(kept, ["200.1", "204.1"]);
    }
}
