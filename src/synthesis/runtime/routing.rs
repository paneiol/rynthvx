use super::{Runtime, voices::VoiceSlot, worker};
use crate::{
    model::{GroupRef, Project, Track},
    synthesis::{
        plan::{OwnerId, RenderPlan},
        settings::VoiceSelection,
    },
};
use std::collections::{BTreeMap, BTreeSet};

impl Runtime {
    pub fn voice_not_installed(&self,track:&Track,reference:&GroupRef)->bool {
        !track.is_instrumental() && !track.is_instrument() && self.library.catalog().and_then(|catalog|
            catalog.is_bank_installed(&track.main_ref.database,&reference.database))==Some(false)
    }
    pub fn resolve_voice(
        &self,
        track: &Track,
        reference: &GroupRef,
    ) -> Result<Option<VoiceSelection>, String> {
        if track.is_instrumental() || track.is_instrument() {
            return Ok(None);
        }
        match self.library.catalog() {
            Some(catalog) => catalog.resolve(&track.main_ref.database, &reference.database),
            None => {
                let db =
                    crate::model::singer_database(&track.main_ref.database, &reference.database);
                let assigned = ["id", "name"].iter().any(|key| {
                    db.get(key)
                        .and_then(serde_json::Value::as_str)
                        .is_some_and(|s| !s.is_empty())
                });
                if assigned && !self.library.is_scanning() {
                    Err(self
                        .library
                        .settings_error()
                        .or_else(|| self.library.catalog_error())
                        .unwrap_or("Configure the databases directory to load track singers")
                        .to_owned())
                } else {
                    Ok(None)
                }
            }
        }
    }

    fn reconcile_voices(&mut self, project: &Project) {
        self.routes.clear();
        self.binding_errors.clear();
        self.pending_voices.clear();
        let mut required = BTreeSet::new();
        for track in &project.tracks {
            if track.is_instrumental() || track.is_instrument() {
                continue;
            }
            for reference in track.references() {
                let features=self.library.settings.experiments;
                if features.enabled
                    && let Ok(controls)=crate::synthesis::experiments::ExperimentControls::effective(&reference.extra,features)
                        && let Some(group)=project.group(&reference.group_id) {
                            if features.voice_blending {required.extend(controls.voices.into_iter().filter(|v|v.active(&group.parameters,group.notes.iter().map(|n|&n.extra)).unwrap_or(false)).map(|v|v.voice));}
                            if features.dds_controls {required.extend(controls.dds.vocoder);}
                        }
                match self.resolve_voice(track, reference) {
                    Ok(Some(key)) => {
                        required.insert(key.clone());
                        self.routes.insert(OwnerId::new(reference.id), key);
                    }
                    Ok(None) => {
                        let database = crate::model::singer_database(
                            &track.main_ref.database,
                            &reference.database,
                        );
                        if ["id", "name"].iter().any(|key| {
                            database
                                .get(key)
                                .and_then(serde_json::Value::as_str)
                                .is_some_and(|s| !s.is_empty())
                        }) {
                            self.pending_voices.insert(OwnerId::new(reference.id));
                        }
                    }
                    Err(error) => {
                        self.binding_errors
                            .insert(OwnerId::new(reference.id), format!("{}：{error}", track.name));
                    }
                }
            }
        }

        self.voices.retain(|key, _| required.contains(key));
        for key in required {
            if self.voices.contains_key(&key) {
                continue;
            }
            let worker = (|| {
                let entry = self.library.entry(&key).ok_or("The voice is not in the current directory")?;
                let directory = crate::dialogs::resolve_folder(&entry.directory);
                let vocaloid7 = entry.family.is_some_and(crate::synthesis::voice::VoiceFamily::is_vocaloid7);
                let vocaloid6 = entry.family.is_some_and(crate::synthesis::voice::VoiceFamily::is_vocaloid6);
                // A multi-voice-type VOCALOID7 entry points at a virtual
                // `<bank>/<voice type>` path; only its bank exists on disk.
                // VOCALOID6 packages are plain folders; check they still hold
                // a renderable package.
                // Flat voices are addressed by a file (a `.nofs` profile or a
                // `manifest.json`), not by a folder, so accept an existing file.
                let flat_file = entry.database_id.starts_with("flat:") && directory.is_file();
                if !directory.is_dir() && !flat_file
                    && !(vocaloid7 && crate::synthesis::voice::vocaloid7::available(&directory))
                    && !(vocaloid6 && crate::synthesis::voice::vocaloid6::available(&directory))
                {
                    return Err(format!(
                        "The voice folder for {} is not available. Reconnect the disk, then rescan voices or wait a moment for automatic refresh.",
                        entry.localized_display_name()
                    ));
                }
                let r2_vocoder_source = if self.library.settings.experiments.r2_vocoder
                    && entry.family.is_some_and(|family| family.requires_identity()) {
                    Some(self.library.r2_vocoder_source()?.ok_or_else(|| crate::i18n::t("VOCODER_OVERRIDE_REQUIRED").to_owned())?)
                } else { None };
                // VOCALOID7 banks and VOCALOID6 packages phonemize with their
                // own G2P, so they need no RynthVX phoneme table directory.
                let dictionaries = if vocaloid7 || vocaloid6 {
                    std::path::PathBuf::new()
                } else {
                    self.library.settings.phoneme_directory(entry)
                        .filter(|p| p.is_dir())
                        .ok_or(crate::i18n::t("PHONEME_DATA_REQUIRED"))?
                };
                worker::Worker::spawn(
                    directory,
                    dictionaries,
                    self.library.settings.converter_for(entry)?.map(ToOwned::to_owned),
                    self.library.settings.duration_key_override_for(&key),
                    self.library.settings.duration_model_for(&key).cloned(),
                    self.library.settings.experiments.r2_vocoder,
                    r2_vocoder_source,
                    self.repaint.clone(),
                    self.render_wake.clone(),
                )
            })();
            if worker.is_err() {
                // The folder may have disappeared mid-session (external disk
                // unplugged). Watch for it to come back so the voice retries.
                self.library.watch_missing_folders(self.repaint.clone());
            }
            let slot = VoiceSlot::new(worker);
            if let Some(worker) = &slot.worker {
                worker.send(worker::Command::Demand {
                    seconds: self.desired_seconds,
                    playing: self.desired_playing,
                    seek: true,
                });
            }
            self.voices.insert(key, slot);
        }
    }

    pub fn set_auto_pronunciation_adjustments(&mut self, enabled: bool) {
        if self.planner.auto_pronunciation_adjustments != enabled {
            self.planner.auto_pronunciation_adjustments = enabled;
            self.last_revision = None;
        }
    }

    pub fn sync_project(&mut self, project: &Project, revision: u64) {
        self.sync_project_inner(project, revision, false);
    }

    pub(super) fn sync_project_inner(&mut self, project: &Project, revision: u64, pitch_preview: bool) {
        self.instrumentals.reconcile(project, &self.repaint);
        let unchanged = self.last_revision == Some(revision)
            && self.last_audio_generation == self.instrumentals.generation
            && self.last_time.as_ref() == Some(&project.time);
        if unchanged && !self.instruments_changed && !self.instruments.needs_sync() {
            return;
        }

        // Keep invalid tracks out of every playback path, including effects
        // and subsequent instrument updates. The editable project stays intact.
        let mut filtered = None;
        if !unchanged || self.project_error.is_some() {
            let mut invalid = BTreeSet::new();
            let mut errors = Vec::new();
            self.solo_tracks.clear();
            for track in &project.tracks {
                match super::mixer::track_solo(track) {
                    Ok(true) => { self.solo_tracks.insert(track.id); }
                    Ok(false) => {}
                    Err(error) => {
                        invalid.insert(track.id);
                        errors.push(format!("Track {}: {error}", track.name));
                    }
                }
            }
            if !invalid.is_empty() {
                let mut playable = project.clone();
                playable.tracks.retain(|track| !invalid.contains(&track.id));
                filtered = Some(playable);
            }
            if !unchanged {
                self.project_error = (!errors.is_empty()).then(|| errors.join("\n"));
            }
        }
        let project = filtered.as_ref().unwrap_or(project);
        if unchanged {
            self.instruments_changed = false;
            if self.instruments.needs_sync() {
                self.instruments.sync(project,self.library.settings.instruments.clone(),self.library.settings.experiments.zero_gru_weights,pitch_preview,&self.repaint);
            }
            self.prepare_recordings(project);
            self.refresh_playback();
            return;
        }
        self.instruments_changed=false;
        self.instruments.sync(project,self.library.settings.instruments.clone(),self.library.settings.experiments.zero_gru_weights,pitch_preview,&self.repaint);
        self.reconcile_voices(project);
        let identities: BTreeMap<_, _> = self
            .routes
            .iter()
            .filter_map(|(&owner, key)| {
                self.inventory(key)
                    .map(|voice| (owner, voice.source_identity.clone()))
            })
            .collect();
        self.metronome.update(project);
        self.planner.experiments.settings=self.library.settings.experiments;
        self.planner.experiments.sources=self.voices.keys().filter_map(|key| {
            let inventory=self.inventory(key)?;
            let config=inventory.configuration.as_ref()?;
            Some(crate::synthesis::experiments::BlendSource {
                voice:key.clone(),source_identity:inventory.source_identity.clone(),name:config.name.clone(),
                cache_identity: inventory.cache_identity.clone(),
                default_language:config.default_language.clone(),supported_languages:config.supported_languages.clone(),
                prepared:inventory.preparation()?.clone(),identity_override:self.library.settings.duration_key_override_for(key),
            })
        }).collect();
        self.planner.rocoflex_available = self.morphs.provider_available();
        self.planner
            .update(project, revision, |owner| identities.get(&owner).cloned());
        self.sync_visuals();
        self.last_revision = Some(revision);
        self.last_time = Some(project.time.clone());
        self.last_audio_generation = self.instrumentals.generation;
        self.request_serial = self.request_serial.wrapping_add(1);
        if let Err(error) = crate::synthesis::mixing_options::validate_project_mixer(
            project.extra.get("projectMixer"),
        ) {
            self.project_error = Some(error);
            self.morphs.reset();
            self.effects=Default::default();
            self.recordings = super::mixer::RecordingMix::default();
            self.piano = None;
            for voice in self.voices.values_mut() {
                if let Some(worker) = &voice.worker {
                    worker.send(worker::Command::Reset);
                }
                voice.live = None;
                voice.audio = None;
                voice.owners.clear();
                voice.plan = RenderPlan::default();
                voice.revision = self.request_serial;
            }
            self.playback.clear();
            self.aggregate_voices();
            return;
        }
        self.dispatch_voices(pitch_preview);
        self.aggregate_voices();
        self.sync_effects();
        self.prepare_recordings(project);
        self.sync_morph_tracks(project);
        self.refresh_playback();
    }

    fn dispatch_voices(&mut self, pitch_preview: bool) {
        let plan = self.planner.plan();
        for (key, voice) in &mut self.voices {
            let pitch_preview = pitch_preview && self.library.entry(key)
                .is_some_and(|entry| entry.family == Some(crate::synthesis::voice::VoiceFamily::Sv2));
            let requests: BTreeMap<_, _> = plan
                .requests
                .iter()
                .filter(|(id, _)| self.routes.get(&id.reference()) == Some(key))
                .map(|(&id, r)| (id, r.clone()))
                .collect();
            let output_controls = plan
                .output_controls
                .iter()
                .filter(|(id, _)| requests.contains_key(id))
                .map(|(&id, c)| (id, c.clone()))
                .collect();
            let requests_unchanged = voice.plan.requests.len() == requests.len()
                && requests.iter().all(|(id, r)| {
                    voice
                        .plan
                        .requests
                        .get(id)
                        .is_some_and(|old| old.epoch == r.epoch)
                });
            let unchanged = requests_unchanged
                && voice.pitch_preview == pitch_preview
                && voice.solo == self.solo_tracks
                && voice.plan.output_controls == output_controls;
            if unchanged {
                continue;
            }
            let subset = RenderPlan {
                changes: plan
                    .changes
                    .iter()
                    .filter(|c| {
                        requests.contains_key(&c.owner)
                            || voice.plan.requests.contains_key(&c.owner)
                    })
                    .cloned()
                    .collect(),
                obsolete_clear: plan
                    .obsolete_clear
                    .iter()
                    .filter(|(id, _)| voice.plan.requests.contains_key(id))
                    .map(|(&id, &c)| (id, c))
                    .collect(),
                requests,
                output_controls,
            };
            voice.revision = self.request_serial;
            voice.pitch_preview = pitch_preview;
            voice.solo = self.solo_tracks.clone();
            // Output changes still need a worker acknowledgement for export, but
            // the existing render and its progress remain valid until it arrives.
            if !requests_unchanged {
                voice.live = None;
                voice.audio = None;
                voice.owners.clear();
                voice.failures.clear();
                voice.stats = Default::default();
                voice.progress = None;
            }
            if voice.ready {
                voice.error = None;
            }

            if let Some(worker) = &voice.worker
                && !matches!(voice.state, super::VoiceState::Loading)
            {
                voice.waiting = worker.send(worker::Command::Plan {
                    plan: subset.clone(),
                    revision: voice.revision,
                    solo_tracks: self.solo_tracks.clone(),
                    pitch_preview,
                });
            }
            voice.plan = subset;
        }
    }
}
