use super::{
    ExplicitScore, FRAME_SECONDS, LyricFrontend, PreparedPhrase, ScoreNote, ScorePhone, options,
};
use crate::{
    model::QUARTER,
    synthesis::{
        plan::{GlobalBlick, OwnerInput, TempoMapping},
        voice::{PreparedTree, Result, VoiceError, VoiceFamily},
    },
};

pub fn prepare_owner(
    input: &OwnerInput,
    lexicon: &LyricFrontend,
    duration_tree: &PreparedTree,
    family: VoiceFamily,
) -> Result<PreparedPhrase> {
    prepare_owner_with_features(input, lexicon, duration_tree, family, None)
}

pub fn prepare_owner_for_voice(
    input: &OwnerInput,
    lexicon: &LyricFrontend,
    voice: &crate::synthesis::voice::PreparedVoice,
) -> Result<PreparedPhrase> {
    prepare_owner_with_features(
        input,
        lexicon,
        voice.phoneme_model()?,
        voice.family,
        Some(&voice.sv1_features),
    )
}

fn prepare_owner_with_features(
    input: &OwnerInput,
    lexicon: &LyricFrontend,
    duration_tree: &PreparedTree,
    family: VoiceFamily,
    sv1_features: Option<&crate::synthesis::voice::Sv1VoiceFeatures>,
) -> Result<PreparedPhrase> {
    let mut errors = crate::synthesis::plan::note_issues::for_input(input);
    let mut clean = crate::synthesis::plan::note_issues::muted(input, &errors);
    super::render_input::for_voice(&mut clean, family);
    if family == VoiceFamily::Sv1 {
        super::sv1::inherit_voice_properties(&mut clean.voice);
        super::sv1::inherit_note_defaults(&mut clean);
    }
    for note in &mut clean.notes {
        if note.attributes.get("muted").and_then(serde_json::Value::as_bool) == Some(true) {
            continue;
        }
        if let Err(error) = options::validate_note(note, family) {
            errors.insert(note.id, error.to_string());
            note.attributes.insert("muted".into(), true.into());
        }
    }
    if family == VoiceFamily::Sv2 {
        // Native R3 import constructs a new performance; R2's generated cache
        // is not a hand-drawn control curve and must not override R3 inference.
        clean.system_pitch_delta = None;
        for note in &mut clean.notes {
            if !options::muted(&note.attributes)? {
                super::imported_expression::prepare(note)?;
            }
        }
    }
    clean.automation.retain(|key,_|!key.starts_with("dds")&&!key.starts_with("vocalModeComponent_")&&!key.starts_with("voiceBlend_")&&!matches!(key.as_str(),"growl_frequency"|"growl_amplitude"));
    let (minimum_style, maximum_style) = input.experiments.settings.style_range();
    for options in [&mut clean.voice.instance_options,&mut clean.voice.track_default_options] {
        if let Some(voice)=options.get_mut("voice").and_then(serde_json::Value::as_object_mut) {
            if !matches!(family, VoiceFamily::Sv1 | VoiceFamily::Sv2)
                && !input.experiments.settings.active(input.experiments.settings.dds_controls) {
                    for spec in crate::synthesis::parameters::VOICE_CONTROLS {if voice.contains_key(spec.key) {voice.insert(spec.key.into(),serde_json::json!(0.0));}}
                }
            if let Some(modes) = voice.get_mut("vocalModeParams").and_then(serde_json::Value::as_object_mut) {
                for mode in modes.values_mut() {
                    if let Some(value) = mode.as_f64() {
                        *mode = serde_json::json!(value.clamp(minimum_style, maximum_style));
                    } else if let Some(components) = mode.as_object_mut() {
                        for component in components.values_mut() {
                            if let Some(value) = component.as_f64() {
                                *component = serde_json::json!(value.clamp(minimum_style, maximum_style));
                            }
                        }
                    }
                }
            }
        }
    }
    let sv1_f0_vibmod = sv1_features.is_none_or(|features| features.f0_vibmod);
    let mut phrase = ExplicitScore::from_validated_notes(&clean, lexicon, duration_tree, family)?
        .prepare_with_controls(
            duration_tree,
            family,
            lexicon.default_language_key(),
            sv1_f0_vibmod,
            input.experiments.settings.style_coefficient_range(),
        )?;
    phrase.note_errors.extend(errors);
    if let Some(features) = sv1_features {
        phrase.sv1_features = features.clone();
    }
    phrase.pitch_controls = super::PreparedPitchControls::new(&clean, family == VoiceFamily::Sv1)?;
    phrase.phoneme_controls = super::phonemes::from_owner(&clean)?;
    if family == VoiceFamily::Sv1 {
        phrase.sv1_controls = Some(super::sv1::Sv1Controls::new(input, &phrase)?);
    }
    if input.experiments.settings.active(input.experiments.settings.component_curves) {
        clean.automation=input.automation.clone();
        clean.automation.retain(|key,_|!key.starts_with("dds")&&!key.starts_with("voiceBlend_")&&!matches!(key.as_str(),"growl_frequency"|"growl_amplitude"));
    }
    if input.experiments.settings.active(input.experiments.settings.growl) {
        super::PreparedAutomation::add_growl(input,&mut clean.automation)?;
    }
    phrase.automation = super::PreparedAutomation::new(&clean);
    phrase.performance_controls = super::PreparedPerformanceControls::new(&clean)?;
    phrase.voice_parameters=crate::synthesis::parameters::VoiceParameters::from_input(&clean.voice)?;
    phrase.experimental_dds_expression=family==VoiceFamily::Sv1
        || (family!=VoiceFamily::Sv2 && input.experiments.settings.active(input.experiments.settings.dds_controls));

    super::vietnamese::quiet_breaths(&mut phrase);
    phrase.unison=crate::synthesis::unison::UnisonSettings::from_input(&clean.voice)?;
    Ok(phrase)
}

impl ExplicitScore {
    pub fn from_owner(
        input: &OwnerInput,
        lexicon: &LyricFrontend,
        duration_tree: &PreparedTree,
        family: VoiceFamily,
    ) -> Result<Self> {
        let local_errors=crate::synthesis::plan::note_issues::for_input(input);
        let mut clean=crate::synthesis::plan::note_issues::muted(input,&local_errors);
        super::render_input::for_voice(&mut clean, family);
        for note in &mut clean.notes {
            if !options::muted(&note.attributes)? {
                options::validate_note(note, family)?;
            }
        }
        Self::from_validated_notes(&clean, lexicon, duration_tree, family)
    }

    fn from_validated_notes(
        input: &OwnerInput,
        lexicon: &LyricFrontend,
        duration_tree: &PreparedTree,
        family: VoiceFamily,
    ) -> Result<Self> {
        options::validate_owner(input, family)?;
        validate_tempo(&input.tempo)?;
        let language = lexicon.language(input)?;
        let transpose=crate::synthesis::parameters::transpose(&input.voice)?;
        let mut sources = Vec::new();
        let mut barriers=Vec::new();
        for note in &input.notes {
            if options::muted(&note.attributes)? {
                if let Some(begin)=note.onset.0.checked_add(input.content_offset.0)
                    && let Some(end)=begin.checked_add(note.duration) && end>begin {
                    barriers.push((seconds_at(&input.tempo,GlobalBlick(begin))?,seconds_at(&input.tempo,GlobalBlick(end))?));
                }
                continue;
            }
            if note.duration <= 0 {
                return Err(VoiceError::new(format!(
                    "Note {} has non-positive duration",
                    note.id
                )));
            }
            let begin = note
                .onset
                .0
                .checked_add(input.content_offset.0)
                .ok_or_else(|| VoiceError::new("Global note onset overflows"))?;
            let end = begin
                .checked_add(note.duration)
                .ok_or_else(|| VoiceError::new("Global note end overflows"))?;
            sources.push((begin, end, note));
        }
        sources.sort_by_key(|(begin, _, note)| (*begin, note.id));
        let barriers=super::gaps::merge_barriers(barriers);
        if sources.windows(2).any(|pair| pair[0].1 > pair[1].0) {
            return Err(VoiceError::new(
                "Overlapping notes within one synthesis owner are not supported",
            ));
        }
        let cumulative_clock = family == VoiceFamily::Sv1;
        let mut timed_notes = Vec::with_capacity(sources.len());
        let mut notes = Vec::with_capacity(sources.len());
        for (begin, end, note) in sources {
            let begin_seconds = seconds_at(&input.tempo, GlobalBlick(begin))?;
            let end_seconds = seconds_at(&input.tempo, GlobalBlick(end))?;
            let (begin_time, end_time) = if cumulative_clock {
                (begin_seconds, end_seconds)
            } else {
                (quantized_seconds(begin_seconds)?, quantized_seconds(end_seconds)?)
            };
            // A note with no model frames must not consume a syllable or shift later notes.
            if !cumulative_clock && begin_time == end_time {
                continue;
            }
            if end_time <= begin_time {
                return Err(VoiceError::new(format!(
                    "Note {} is shorter than one model frame",
                    note.id
                )));
            }
            notes.push(note);
            timed_notes.push((begin_seconds, end_seconds, begin_time, end_time));
        }
        let pronunciations = super::pronunciation::resolve_owner(
            &notes, language, input, lexicon, duration_tree, family)?;
        let (publication_begin, publication_end) = input.publication_bounds();
        let visible_begin_seconds = seconds_at(&input.tempo, publication_begin)?;
        let visible_end_seconds = publication_end
            .map(|end| seconds_at(&input.tempo, end))
            .transpose()?;
        let (start_seconds, initial_time) = match timed_notes.first() {
            Some(&(start, _, time, _)) => (start, time),
            None if cumulative_clock => (visible_begin_seconds, visible_begin_seconds),
            None => (visible_begin_seconds, quantized_seconds(visible_begin_seconds)?),
        };
        let mut score = Self {
            vocal_modes: crate::synthesis::vocal_modes::from_owner(input, family)?,
            start_seconds: initial_time,
            visible_begin_seconds,
            visible_end_seconds,
            notes: Vec::new(),
        };
        let mut previous_time = initial_time;
        let mut previous_end_seconds = start_seconds;
        let mut previous_pitch = 60.0;
        for ((note, timing), pronunciation) in notes.into_iter().zip(timed_notes).zip(pronunciations) {
            let super::pronunciation::ResolvedNote { language: note_language, placeholder_language, syllables, vietnamese, kind, error, xsampa, dictionary_fallback,.. } = pronunciation;
            let (begin_seconds, end_seconds, begin_time, end_time) = timing;
            let duration_seconds = end_time - begin_time;
            let gap_seconds = begin_time - previous_time;
            let pitch = note
                .pitch
                .checked_add(input.pitch_offset)
                .filter(|pitch| (0..=127).contains(pitch))
                .ok_or_else(|| {
                    VoiceError::new(format!("Note {} pitch is outside MIDI range", note.id))
                })? as f32 + transpose + note.extensions.get("detune").and_then(serde_json::Value::as_f64).unwrap_or(0.0) as f32/100.0;
            if !pitch.is_finite() || !(0.0..=127.0).contains(&pitch) {
                return Err(VoiceError::new(format!("Note {} transposed pitch is outside MIDI range",note.id)));
            }
            let performance = crate::model::NotePerformance::from_parts(
                &note.musical_type,
                &note.attributes,
            ).map_err(VoiceError::new)?;
            let blank = note.lyrics.trim().is_empty() && note.phonemes.trim().is_empty();
            let absorbed=family==VoiceFamily::Sv2 && kind!=2 && !blank
                && !matches!(note.lyrics.trim(),"-"|"ー")
                && !super::gaps::blocked(&barriers,previous_end_seconds,begin_seconds)
                && super::gaps::absorb(&mut score.notes,gap_seconds);
            if gap_seconds > 0.0 && !absorbed {

                score.notes.push(ScoreNote {
                    gap_core: None,
                    written_duration_seconds: None,
                    leading_gap_seconds: 0.0,
                    source_note_id: None,
                    dictionary_fallback: false,
                    note_error: None,
                    retake_seeds: Default::default(),

                    performance: crate::model::NotePerformance {
                        mode: if family == VoiceFamily::Sv2 {performance.mode} else {Default::default()},
                        choir_pitch: performance.choir_pitch,
                        ..Default::default()
                    },
                    duration_seconds: gap_seconds,

                    pitch: if family != VoiceFamily::Sv1 {pitch} else {previous_pitch},
                    phones: vec![ScorePhone {
                        dictionary: None,
                        separator:false,
                        vocoder_token:None,
                        xsampa:false,
                        language: language.model_language().id().to_owned(),
                        token: "sil".to_owned(),
                        display_token: None,
                        onset_offset_seconds: None,
                    }],
                    kind: 1,
                    flag: family == VoiceFamily::Sv1,
                    even_syllable_duration: true,
                    tag: None,
                    parts: 1,
                    part_index: 0,
                    tone: None,
                    short_vowel: false,
                    kh_onset: false,
                    stop_release: false,
                    glottal_onset: false,
                    v_onset: false,
                    rounded_medial: false,
                    breathed_p: false,
                });
            }
            let mut syllables = super::model_phones::materialize(syllables, note_language, lexicon, duration_tree, xsampa,
                note.attributes.get("evenSyllableDuration").and_then(serde_json::Value::as_bool) != Some(false))?;
            if placeholder_language.is_some() {
                for phone in syllables.iter_mut().flatten() {
                    phone.language = lexicon.default_language_key().to_owned();
                }
            }
            let parts = u32::try_from(syllables.len())
                .map_err(|_| VoiceError::new("Too many syllables in one note"))?;
            if parts == 0 || (kind != 2 && !blank && syllables.iter().any(Vec::is_empty)) {
                return Err(VoiceError::new(format!("Note {} has no phonemes", note.id)));
            }
            for (part_index, mut tokens) in syllables.into_iter().enumerate() {
                let metadata = vietnamese.get(part_index).copied().flatten();
                if absorbed && part_index==0 {
                    let separator=super::gaps::separator(&tokens[0].language);
                    tokens.insert(0,separator);
                }
                score.notes.push(ScoreNote {
                    gap_core: None,
                    written_duration_seconds: (family == VoiceFamily::Sv2)
                        .then_some(end_seconds - begin_seconds),
                    leading_gap_seconds: if absorbed && part_index==0 {gap_seconds}else{0.0},
                    source_note_id: Some(note.id),
                    dictionary_fallback: dictionary_fallback && error.is_none(),
                    note_error: error.clone(),
                    retake_seeds: Some(super::retakes::note_seeds(note, &input.voice.instance_options, family)?),
                    performance,
                    duration_seconds,
                    pitch,
                    phones: tokens,
                    kind,

                    flag: family == VoiceFamily::Sv1
                        && note
                            .attributes
                            .get("evenSyllableDuration")
                            .and_then(serde_json::Value::as_bool)
                            .unwrap_or(true),
                    even_syllable_duration: note
                        .attributes
                        .get("evenSyllableDuration")
                        .and_then(serde_json::Value::as_bool)
                        .unwrap_or(true),
                    tag: note
                        .extensions
                        .get("accent")
                        .and_then(serde_json::Value::as_str)
                        .filter(|value| !value.is_empty())
                        .map(str::to_owned),
                    parts,
                    part_index: part_index as u32,
                    tone: super::vietnamese::sung_tone(metadata, note_language, kind, input, family),
                    short_vowel: super::vietnamese::short_vowel(note, note_language, kind, metadata),
                    kh_onset: note_language == crate::model::Language::Vietnamese && kind == 0
                        && note.phonemes.trim().is_empty()
                        && metadata.is_some_and(|syllable| syllable.kh_onset),
                    stop_release: note_language == crate::model::Language::Vietnamese && kind == 0
                        && note.phonemes.trim().is_empty()
                        && metadata.is_some_and(|syllable| syllable.stop_release),
                    glottal_onset: note_language == crate::model::Language::Vietnamese && kind == 0
                        && note.phonemes.trim().is_empty()
                        && metadata.is_some_and(|syllable| syllable.glottal_onset),
                    v_onset: note_language == crate::model::Language::Vietnamese && kind == 0
                        && note.phonemes.trim().is_empty()
                        && metadata.is_some_and(|syllable| syllable.v_onset),
                    rounded_medial: note_language == crate::model::Language::Vietnamese && kind == 0
                        && note.phonemes.trim().is_empty()
                        && metadata.is_some_and(|syllable| syllable.rounded_medial),
                    breathed_p: note_language == crate::model::Language::Vietnamese && kind == 0
                        && note.phonemes.trim().is_empty()
                        && metadata.is_some_and(|syllable| syllable.breathed_p),
                });
            }
            previous_time = end_time;
            previous_end_seconds = end_seconds;
            previous_pitch = pitch;
        }

        super::vietnamese::drop_stop_releases(&mut score.notes, duration_tree)?;
        if family == VoiceFamily::Sv2 && score.notes.iter().any(|n| n.leading_gap_seconds > 0.0) {
            super::gaps::mark_cores(&mut score.notes, lexicon);
        }
        lexicon.convert_score(&mut score.notes,duration_tree)?;
        Ok(score)
    }
}

fn quantized_seconds(seconds: f64) -> Result<f64> {
    let frames = seconds / FRAME_SECONDS;
    if !frames.is_finite() || frames.abs() >= u32::MAX as f64 {
        return Err(VoiceError::new(
            "Score time exceeds the supported model frame range",
        ));
    }

    Ok(frames.round() * FRAME_SECONDS)
}

fn validate_tempo(mapping: &TempoMapping) -> Result<()> {
    if !mapping.origin_seconds.is_finite()
        || mapping
            .points
            .first()
            .is_none_or(|point| point.position.0 != 0)
        || mapping
            .points
            .iter()
            .any(|point| !point.bpm.is_finite() || point.bpm <= 0.0)
        || mapping
            .points
            .windows(2)
            .any(|pair| pair[0].position.0 >= pair[1].position.0)
    {
        return Err(VoiceError::new("Invalid project tempo mapping"));
    }
    Ok(())
}

fn seconds_at(mapping: &TempoMapping, position: GlobalBlick) -> Result<f64> {
    let mut seconds = mapping.origin_seconds;
    if position.0 < 0 {
        seconds += position.0 as f64 / QUARTER as f64 * 60.0 / mapping.points[0].bpm;
    } else {
        for (index, point) in mapping.points.iter().enumerate() {
            if position.0 <= point.position.0 {
                break;
            }
            let end = mapping
                .points
                .get(index + 1)
                .map_or(position.0, |next| next.position.0.min(position.0));
            let distance = i128::from(end) - i128::from(point.position.0);
            seconds += distance as f64 / QUARTER as f64 * 60.0 / point.bpm;
        }
    }
    if !seconds.is_finite() {
        return Err(VoiceError::new("Project time mapping is non-finite"));
    }
    Ok(seconds)
}
