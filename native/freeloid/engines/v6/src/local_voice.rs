//! Score parsing/validation, note building, local voice rendering and VM
//! phoneme position extraction.

use std::path::Path;

use crate::error::{fail, Result};
use crate::json::{self, Json, Kind};
use crate::model_file::ModelFile;
use crate::phoneme_conversion;
use crate::speakers::V6Registration;
use crate::synthesizer::V6Synthesizer;
use crate::timing;
use crate::types::{AiNoteExpression, V6Controls, V6Note, V6Phoneme, V6PitchEdit, AI_PARAM_NAMES};
use crate::util::{round_away_f64, round_even_f64};
use crate::vsm_pitch;
use crate::vtmg_model::VtmgModel;

pub(crate) const PREROLL_SECONDS: f64 = 0.5;
const TAIL_TICKS: i64 = 1440;
const BAR_TICKS: i64 = 1920;

#[derive(Clone, Debug)]
pub struct V6ScoreVibrato {
    pub depth: i32,
    pub rate: i32,
    pub duration_tick: Option<i64>,
    pub ai: bool,
}

impl Default for V6ScoreVibrato {
    fn default() -> Self {
        Self {
            depth: 0,
            rate: 50,
            duration_tick: None,
            ai: true,
        }
    }
}

#[derive(Clone, Debug)]
pub struct V6ScoreNote {
    pub start_tick: i64,
    pub duration_tick: i64,
    pub pitch: i32,
    pub lyric: String,
    pub phonemes: String,
    pub language_id: Option<i32>,
    pub phoneme_ticks: Option<Vec<Option<i32>>>,
    pub phonetic_hint: Option<String>,
    pub ai_params: AiNoteExpression,
    pub vibrato: Option<V6ScoreVibrato>,
}

impl Default for V6ScoreNote {
    fn default() -> Self {
        Self {
            start_tick: 0,
            duration_tick: 0,
            pitch: 0,
            lyric: String::new(),
            phonemes: String::new(),
            language_id: None,
            phoneme_ticks: None,
            phonetic_hint: None,
            ai_params: AiNoteExpression::default(),
            vibrato: None,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct V6ControllerEvent {
    pub tick: i64,
    pub value: i32,
}

#[derive(Clone, Debug, Default)]
pub struct V6Controller {
    pub name: String,
    pub events: Vec<V6ControllerEvent>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct V6Breath {
    pub start_tick: i64,
    pub duration_tick: i64,
}

#[derive(Clone, Debug, Default)]
pub struct V6Score {
    pub tempo_bpm: f64,
    pub language_id: i32,
    pub notes: Vec<V6ScoreNote>,
    pub pitch: Option<Vec<f32>>,
    pub pitch_ticks: Option<Vec<i64>>,
    pub controllers: Option<Vec<V6Controller>>,
    pub breaths: Option<Vec<V6Breath>>,
}

#[derive(Clone, Debug, Default)]
pub struct V6Pitch {
    pub frame_ms: f64,
    pub pitches: Vec<f32>,
}

#[derive(Clone, Debug)]
pub struct ScoreNotes {
    pub notes: Vec<V6Note>,
    pub index: Vec<i32>,
    pub sources: Vec<Vec<usize>>,
}

#[derive(Clone, Debug, Default)]
pub struct LocalRenderResult {
    pub samples: Vec<f32>,
    pub pitch: V6Pitch,
}

fn lower(s: &str) -> String {
    s.chars().map(|c| c.to_ascii_lowercase()).collect()
}

/// Case-insensitive last-match property lookup skipping JSON null values.
fn find_property<'a>(object: &'a Json, name: &str) -> Result<Option<&'a Json>> {
    if !object.is_object() {
        return fail("Score: expected a JSON object.");
    }
    let wanted = lower(name);
    let mut out: Option<&Json> = None;
    for (key, value) in object.object_members()? {
        if lower(key) == wanted {
            out = Some(value);
        }
    }
    match out {
        Some(value) if value.kind() != Kind::Null => Ok(Some(value)),
        _ => Ok(None),
    }
}

fn required<'a>(object: &'a Json, name: &str) -> Result<&'a Json> {
    match find_property(object, name)? {
        Some(value) => Ok(value),
        None => fail(format!("Score: missing property '{name}'.")),
    }
}

fn array_of<'a>(value: &'a Json, name: &str) -> Result<&'a [Json]> {
    if !value.is_array() {
        return fail(format!("Score: '{name}' must be an array."));
    }
    value.array_items()
}

fn parse_note(value: &Json) -> Result<V6ScoreNote> {
    let mut note = V6ScoreNote::default();
    note.start_tick = required(value, "startTick")?.get_int64()?;
    note.duration_tick = required(value, "durationTick")?.get_int64()?;
    note.pitch = required(value, "pitch")?.get_int32()?;
    if let Some(v) = find_property(value, "lyric")? {
        note.lyric = v.get_string()?.to_owned();
    }
    if let Some(v) = find_property(value, "phonemes")? {
        note.phonemes = v.get_string()?.to_owned();
    }
    if let Some(v) = find_property(value, "languageId")? {
        note.language_id = Some(v.get_int32()?);
    }
    if let Some(v) = find_property(value, "phonemeTicks")? {
        let mut ticks = Vec::new();
        for item in array_of(v, "phonemeTicks")? {
            ticks.push(match item.kind() {
                Kind::Null => None,
                _ => Some(item.get_int32()?),
            });
        }
        note.phoneme_ticks = Some(ticks);
    }
    if let Some(v) = find_property(value, "phoneticHint")? {
        note.phonetic_hint = Some(v.get_string()?.to_owned());
    }
    if let Some(v) = find_property(value, "aiParams")? {
        for (name, param) in AI_PARAM_NAMES {
            if let Some(parameter) = find_property(v, name)? {
                *note.ai_params.get_mut(param) = parameter.get_single()?;
            }
        }
    }
    if let Some(v) = find_property(value, "vibrato")? {
        let mut vibrato = V6ScoreVibrato::default();
        if let Some(field) = find_property(v, "depth")? {
            vibrato.depth = field.get_int32()?;
        }
        if let Some(field) = find_property(v, "rate")? {
            vibrato.rate = field.get_int32()?;
        }
        if let Some(field) = find_property(v, "duration")? {
            vibrato.duration_tick = Some(field.get_int64()?);
        }
        if let Some(field) = find_property(v, "ai")? {
            vibrato.ai = field.get_boolean()?;
        }
        note.vibrato = Some(vibrato);
    }
    Ok(note)
}

pub fn parse_score(root: &Json) -> Result<V6Score> {
    let mut score = V6Score::default();
    score.tempo_bpm = required(root, "tempoBpm")?.get_double()?;
    score.language_id = required(root, "languageId")?.get_int32()?;
    for note in array_of(required(root, "notes")?, "notes")? {
        score.notes.push(parse_note(note)?);
    }
    if let Some(v) = find_property(root, "pitch")? {
        let mut values = Vec::new();
        for item in array_of(v, "pitch")? {
            values.push(item.get_single()?);
        }
        score.pitch = Some(values);
    }
    if let Some(v) = find_property(root, "pitchTicks")? {
        let mut values = Vec::new();
        for item in array_of(v, "pitchTicks")? {
            values.push(item.get_int64()?);
        }
        score.pitch_ticks = Some(values);
    }
    if let Some(v) = find_property(root, "controllers")? {
        let mut controllers = Vec::new();
        for item in array_of(v, "controllers")? {
            let mut controller = V6Controller::default();
            controller.name = required(item, "name")?.get_string()?.to_owned();
            for event in array_of(required(item, "events")?, "events")? {
                controller.events.push(V6ControllerEvent {
                    tick: required(event, "tick")?.get_int64()?,
                    value: required(event, "value")?.get_int32()?,
                });
            }
            controllers.push(controller);
        }
        score.controllers = Some(controllers);
    }
    if let Some(v) = find_property(root, "breaths")? {
        let mut breaths = Vec::new();
        for item in array_of(v, "breaths")? {
            breaths.push(V6Breath {
                start_tick: required(item, "startTick")?.get_int64()?,
                duration_tick: required(item, "durationTick")?.get_int64()?,
            });
        }
        score.breaths = Some(breaths);
    }
    Ok(score)
}

pub fn parse_score_text(text: &str) -> Result<V6Score> {
    let root = json::parse(text)?;
    parse_score(&root)
}

pub fn validate_score(score: &V6Score, phonemized: bool) -> Result<()> {
    let max_tick = i32::MAX as i64 - TAIL_TICKS;
    let exceeds = |start: i64, duration: i64| start > max_tick || duration > max_tick - start;
    if score.language_id != 0 && score.language_id != 1 && score.language_id != 4 {
        return fail("Invalid score: languageId must be 0 (JP), 1 (EN) or 4 (ZH).");
    }
    if !(score.tempo_bpm > 0.0) || !score.tempo_bpm.is_finite() {
        return fail("Invalid score: tempoBpm must be positive.");
    }
    if score.notes.is_empty() {
        return fail("Invalid score: no notes to render.");
    }
    for (i, note) in score.notes.iter().enumerate() {
        let where_ = format!("note {} ('{}') ", i + 1, note.lyric);
        if note.start_tick < 0 {
            return fail(format!("Invalid score: {where_}starts before tick 0."));
        }
        if note.duration_tick <= 0 {
            return fail(format!("Invalid score: {where_}has no duration."));
        }
        if exceeds(note.start_tick, note.duration_tick) {
            return fail(format!(
                "Invalid score: {where_}exceeds the native tick range."
            ));
        }
        if note.pitch < 0 || note.pitch > 127 {
            return fail(format!("Invalid score: {where_}pitch must be 0-127."));
        }
        if let Some(lang) = note.language_id {
            if lang != 0 && lang != 1 && lang != 4 {
                return fail(format!(
                    "Invalid score: {where_}languageId must be 0, 1 or 4."
                ));
            }
        }
        for (name, param) in AI_PARAM_NAMES {
            let value = note.ai_params.get(param);
            if !(value >= 0.0 && value <= 1.0) {
                return fail(format!(
                    "Invalid score: {where_}aiParams.{name} must be within 0..1."
                ));
            }
        }
        if let Some(vibrato) = &note.vibrato {
            if vibrato.depth < 0 || vibrato.depth > 127 {
                return fail(format!(
                    "Invalid score: {where_}vibrato.depth must be 0-127."
                ));
            }
            if vibrato.rate < 0 || vibrato.rate > 127 {
                return fail(format!(
                    "Invalid score: {where_}vibrato.rate must be 0-127."
                ));
            }
            if let Some(duration) = vibrato.duration_tick {
                if duration < 0 || duration > note.duration_tick {
                    return fail(format!(
                        "Invalid score: {where_}vibrato.duration must be within the note."
                    ));
                }
            }
        }
        if phonemized && note.phonemes.chars().all(|c| c == ' ') {
            return fail(format!(
                "Invalid score: {where_}has no phonemes and no usable lyric."
            ));
        }
        if i > 0 {
            let prev = &score.notes[i - 1];
            if note.start_tick < prev.start_tick + prev.duration_tick {
                return fail(format!(
                    "Invalid score: {where_}overlaps the previous note; scores must be monophonic."
                ));
            }
        }
    }
    if let Some(pitch) = &score.pitch {
        if pitch.is_empty() {
            return fail("Invalid score: pitch is empty.");
        }
        for &v in pitch {
            if !v.is_finite() {
                return fail("Invalid score: pitch contains a non-finite value.");
            }
        }
        match &score.pitch_ticks {
            Some(ticks) if ticks.len() == pitch.len() => {
                if ticks[0] < 0 || !ticks.windows(2).all(|w| w[0] <= w[1]) {
                    return fail(
                        "Invalid score: pitchTicks must be non-negative and non-decreasing.",
                    );
                }
                if *ticks.last().unwrap() > max_tick {
                    return fail("Invalid score: pitchTicks exceed the native tick range.");
                }
            }
            _ => return fail("Invalid score: pitch needs pitchTicks of the same length."),
        }
    }
    if let Some(controllers) = &score.controllers {
        for controller in controllers {
            if controller.name.is_empty() || controller.events.is_empty() {
                return fail("Invalid score: a controller needs a name and events.");
            }
            for (i, event) in controller.events.iter().enumerate() {
                if event.tick < 0 || (i > 0 && event.tick <= controller.events[i - 1].tick) {
                    return fail(format!(
                        "Invalid score: controller {} events must use strictly increasing non-negative ticks.",
                        controller.name
                    ));
                }
            }
            if controller.events.last().unwrap().tick > max_tick {
                return fail(format!(
                    "Invalid score: controller {} events exceed the native tick range.",
                    controller.name
                ));
            }
        }
    }
    if let Some(breaths) = &score.breaths {
        for breath in breaths {
            if breath.start_tick < -max_tick || exceeds(breath.start_tick, breath.duration_tick) {
                return fail("Invalid score: a breath exceeds the native tick range.");
            }
        }
    }
    Ok(())
}

fn s5_language(vsm_language: i32) -> Result<i32> {
    match vsm_language {
        0 => Ok(0),
        1 => Ok(1),
        4 => Ok(2),
        _ => fail("vsm_language"),
    }
}

pub fn build_notes(score: &V6Score, tick: f64) -> Result<ScoreNotes> {
    let time = |t: i64| PREROLL_SECONDS + t as f64 * tick;
    let rest = |from: i64, to: i64| -> Result<V6Note> {
        let mut note = V6Note::default();
        note.start = if from < 0 { 0.0 } else { time(from) };
        note.end = time(to);
        note.phonemes = vec!["sil".to_owned()];
        note.position = (if from < 0 { to } else { from } % BAR_TICKS) as f32 / BAR_TICKS as f32;
        note.language = s5_language(score.language_id)?;
        Ok(note)
    };
    let mut result = ScoreNotes {
        notes: Vec::new(),
        index: vec![0i32; score.notes.len()],
        sources: vec![Vec::new(); score.notes.len()],
    };
    let mut end = -(round_even_f64(PREROLL_SECONDS / tick) as i64);
    for (i, note) in score.notes.iter().enumerate() {
        if note.start_tick > end {
            result.notes.push(rest(end, note.start_tick)?);
        }
        let language = note.language_id.unwrap_or(score.language_id);
        let phonemes = phoneme_conversion::to_model(&note.phonemes, language)?;
        let ticks: Option<Vec<Option<i32>>> = match &note.phoneme_ticks {
            Some(source_ticks) => {
                let mut values = Vec::with_capacity(phonemes.len());
                for (k, phoneme) in phonemes.iter().enumerate() {
                    let repeat = k > 0 && phonemes[k - 1].source == phoneme.source;
                    if repeat {
                        values.push(None);
                    } else {
                        values.push(*source_ticks.get(phoneme.source).ok_or_else(|| {
                            crate::error::Error::new("phonemeTicks index out of range")
                        })?);
                    }
                }
                Some(values)
            }
            None => None,
        };
        let mut names: Vec<String> = phonemes.iter().map(|p| p.name.clone()).collect();
        let extension = names.first().is_some_and(|name| name == "-");
        if extension && names.len() == 1 {
            let mut sustained = "sil".to_owned();
            for previous in result.notes.iter().rev() {
                if !previous.rest() {
                    sustained = previous.phonemes.last().unwrap().clone();
                    break;
                }
            }
            names[0] = sustained;
        }
        let pure_extension = extension && names.len() == 1;
        result.index[i] = result.notes.len() as i32;
        for phoneme in &phonemes {
            result.sources[i].push(phoneme.source);
        }
        let mut sung = V6Note::default();
        sung.start = time(note.start_tick);
        sung.end = time(note.start_tick + note.duration_tick);
        let cents = (note.pitch - 69) as f32 * 100.0f32;
        let clamped = cents.clamp(-4500.0f32, 2400.0f32);
        sung.pitch = Some(clamped);
        sung.pitch_offset = clamped - cents;
        sung.expression = note.ai_params;
        if let Some(vibrato) = &note.vibrato {
            sung.vibrato_depth = vibrato.depth;
            sung.vibrato_rate = vibrato.rate;
            sung.ai_vibrato = vibrato.ai;
            let duration = vibrato.duration_tick.unwrap_or(note.duration_tick * 2 / 3);
            sung.vibrato_start = time(note.start_tick + note.duration_tick - duration);
        }
        sung.phonemes = names;
        sung.position = (note.start_tick % BAR_TICKS) as f32 / BAR_TICKS as f32;
        sung.flag = pure_extension;
        sung.extension_slot = extension;
        sung.language = s5_language(language)?;
        sung.phoneme_ticks = ticks;
        result.notes.push(sung);
        end = note.start_tick + note.duration_tick;
    }
    result.notes.push(rest(end, end + TAIL_TICKS)?);
    Ok(result)
}

fn controller_curve(
    score: &V6Score,
    name: &str,
    frames: i32,
    time: &impl Fn(i64) -> f64,
) -> Option<Vec<i32>> {
    let controllers = score.controllers.as_ref()?;
    for controller in controllers {
        if controller.name != name {
            continue;
        }
        let mut result = vec![0i32; frames.max(0) as usize];
        let count = controller.events.len() as i64;
        let mut e: i64 = -1;
        for f in 0..frames {
            while e + 1 < count
                && time(controller.events[(e + 1) as usize].tick) <= f as f64 / 200.0
            {
                e += 1;
            }
            result[f as usize] = controller.events[if e < 0 { 0 } else { e as usize }].value;
        }
        return Some(result);
    }
    None
}

fn existing_or(preferred: impl AsRef<Path>, fallback: impl AsRef<Path>) -> std::path::PathBuf {
    let preferred = preferred.as_ref();
    if preferred.exists() {
        preferred.to_path_buf()
    } else {
        fallback.as_ref().to_path_buf()
    }
}

pub struct V6LocalVoice {
    synthesizer: V6Synthesizer,
    condition: i32,
}

impl V6LocalVoice {
    pub fn new(
        models: &str,
        registration: &V6Registration,
        language: i32,
        np_idx: Option<i32>,
    ) -> Result<Self> {
        let directory = Path::new(models);
        let timing_path = existing_or(
            directory.join(format!("{}.vtmg", registration.timbre_model)),
            directory.join("VOCALOID6.vtmg"),
        );
        let pitch_path = existing_or(
            directory.join(format!("{}.vpit", registration.pitch_model)),
            directory.join("VOCALOID6.vpit"),
        );
        let condition = match registration.timing_condition {
            Some(value) => value,
            None => timing::CONDITIONS[s5_language(language)? as usize][0],
        };
        let timbre =
            ModelFile::load(&directory.join(format!("{}.vtb2", registration.timbre_model)))?;
        let pitch = ModelFile::load(&pitch_path)?;
        let timing_model = VtmgModel::load(&timing_path)?;
        let available = timing_model.conditions();
        let condition = if condition >= 0 && condition < available {
            condition
        } else {
            timing::CONDITIONS[s5_language(language)? as usize]
                .iter()
                .copied()
                .find(|candidate| *candidate >= 0 && *candidate < available)
                .unwrap_or(0)
        };
        let synthesizer = V6Synthesizer::new(
            timbre,
            pitch,
            timing_model,
            np_idx.unwrap_or(registration.np_idx),
            registration.param_exp,
            registration.param_dyn,
        );
        Ok(Self {
            synthesizer,
            condition,
        })
    }

    pub fn render(&self, score: &V6Score) -> Result<LocalRenderResult> {
        validate_score(score, true)?;
        let tick = 60.0 / (score.tempo_bpm * 480.0);
        let time = |t: i64| PREROLL_SECONDS + t as f64 * tick;
        let notes = build_notes(score, tick)?.notes;
        let timed = self.synthesizer.time(&notes, self.condition, tick)?;
        let frames = round_away_f64(notes.last().unwrap().end * 200.0) as i32;
        let pitch_edit = score.pitch.as_ref().map(|pitch| V6PitchEdit {
            ticks: score.pitch_ticks.clone().unwrap_or_default(),
            midi_cents: pitch.clone(),
            tick_seconds: tick,
            origin_seconds: PREROLL_SECONDS,
        });
        let controls = V6Controls {
            expression: controller_curve(score, "Expression", frames, &time),
            dynamics: controller_curve(score, "Dynamics", frames, &time),
            air: controller_curve(score, "S5Air", frames, &time),
            character: controller_curve(score, "S5Character", frames, &time),
        };
        let mut breaths = Vec::new();
        if let Some(list) = &score.breaths {
            for breath in list {
                if breath.duration_tick > 0 {
                    breaths.push(crate::types::TimeSpan {
                        start: time(breath.start_tick),
                        end: time(breath.start_tick + breath.duration_tick),
                    });
                }
            }
        }
        let result =
            self.synthesizer
                .render(&notes, &timed, &controls, pitch_edit.as_ref(), &breaths, 5)?;
        let pitches = result
            .f0
            .iter()
            .map(|&c| {
                if c == vsm_pitch::GAP {
                    -1.0f32
                } else {
                    (c + 6900.0f32) / 100.0f32
                }
            })
            .collect();
        Ok(LocalRenderResult {
            samples: result.samples,
            pitch: V6Pitch {
                frame_ms: 5.0,
                pitches,
            },
        })
    }

    pub fn phoneme_positions(&self, score: &V6Score) -> Result<Vec<Vec<i32>>> {
        validate_score(score, true)?;
        const VSM_RATE: f64 = 44100.0 / 256.0;
        let tick = 60.0 / (score.tempo_bpm * 480.0);
        let built = build_notes(score, tick)?;
        let timed = self.synthesizer.time(&built.notes, self.condition, tick)?;
        let mut positions: Vec<Vec<i32>> = Vec::new();
        for i in 0..score.notes.len() {
            let own: Vec<&V6Phoneme> = timed.iter().filter(|p| p.note == built.index[i]).collect();
            let start = built.notes[built.index[i] as usize].start;
            let to_tick = |t: f64| -> i32 {
                round_away_f64((round_away_f64(t * VSM_RATE) / VSM_RATE - start) / tick) as i32
            };
            let mut entered: Vec<&V6Phoneme> = Vec::new();
            for (k, phoneme) in own.iter().enumerate() {
                if !(k > 0 && phoneme.name == "br" && own[k - 1].name == "sil") {
                    entered.push(phoneme);
                }
            }
            let sources = &built.sources[i];
            let mut row: Vec<i32> = Vec::new();
            for k in 0..entered.len() {
                if k == 0 || sources[k] != sources[k - 1] {
                    row.push(to_tick(entered[k].start));
                }
            }
            row.push(to_tick(own.last().unwrap().end));
            positions.push(row);
        }
        Ok(positions)
    }
}
