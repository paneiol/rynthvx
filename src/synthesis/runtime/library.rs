use super::{Runtime, events::WakeOnExit};
use crate::synthesis::{
    advanced_dictionary::{self, ResourceModel, registry as dictionaries},
    settings::{SynthesisSettings, VoiceSelection},
    voice::{VoiceCatalog, VoiceCatalogEntry},
};
use std::{
    path::{Path, PathBuf},
    sync::mpsc::{self, Receiver, TryRecvError},
    thread,
};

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
}

struct LibraryScan {
    catalog: VoiceCatalog,
    error: Option<String>,
}

fn scan_roots(settings: &SynthesisSettings) -> LibraryScan {
    let mut catalog = VoiceCatalog::default();
    let mut source_order = std::collections::BTreeMap::new();
    let mut entry_roots = std::collections::BTreeMap::new();
    let mut errors = Vec::new();
    for (index, (label, root)) in settings.scan_roots().into_iter().enumerate() {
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
            Err(error) => errors.push(format!(
                "Could not scan {label} voice directory {}: {error}",
                root.display()
            )),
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
    LibraryScan {
        catalog,
        error: (!errors.is_empty()).then(|| errors.join("\n")),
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
        let (settings, settings_error) = match SynthesisSettings::load() {
            Ok(settings) => (settings, None),
            Err(error) => (SynthesisSettings::default(), Some(error)),
        };
        let invalid_settings = settings_error.is_some();
        settings.experiments.publish_ui();
        let mut library = Self {
            settings,
            dictionary_sources: dictionaries::sources(),
            dictionary_revision: 0,
            dictionary_catalog: None,
            dictionary_scan: None,
            dictionary_scan_error: None,
            catalog: None,
            scan: None,
            catalog_error: None,
            settings_error,
            invalid_settings,
        };
        library.scan_dictionaries(repaint.clone());
        if !invalid_settings {
            library.rescan(repaint);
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

    pub fn is_scanning(&self) -> bool {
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
    fn rescan(&mut self, repaint: eframe::egui::Context) {

        self.scan = None;
        self.catalog = None;
        self.catalog_error = None;
        if self.invalid_settings {
            return;
        }
        if !self.settings.has_databases() {
            return;
        }
        let settings = self.settings.clone();
        let (tx, rx) = mpsc::sync_channel(1);
        match thread::Builder::new()
            .name("voice-library-scan".into())
            .spawn(move || {
                let _wake = WakeOnExit(repaint);
                let sender = tx;
                let result = scan_roots(&settings);
                let _ = sender.send(result);
            }) {
            Ok(_) => self.scan = Some(rx),
            Err(error) => self.catalog_error = Some(format!("Could not start voice scanning: {error}")),
        }
    }

    fn poll(&mut self) -> bool {
        let Some(scan) = &self.scan else {
            return false;
        };
        match scan.try_recv() {
            Ok(result) => {
                self.scan = None;
                self.catalog = Some(result.catalog);
                self.catalog_error = result.error;
                true
            }
            Err(TryRecvError::Disconnected) => {
                self.scan = None;
                self.catalog_error = Some("The voice scanning thread stopped unexpectedly.".into());
                true
            }
            Err(TryRecvError::Empty) => false,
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
    pub fn set_voice_duration_key_override(&mut self, voice: VoiceSelection, enabled: bool, value: u64) {
        let mut settings = self.library.settings.clone();
        settings.set_voice_duration_key_override(voice.clone(), enabled, value);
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
    pub(super) fn poll_library(&mut self) {
        if self.library.finish_dictionary_scan() {
            self.clear_voices();
            self.visuals.clear();
            self.phonemes.clear();
        }
        if self.library.poll() {
            self.last_revision = None;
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
