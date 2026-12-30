use crate::synthesis::{
    score::{PreparedPhrase, FRAME_SECONDS},
    stages::f0::frontend::FrontendNote,
    voice::{Result, VoiceError},
};

/// One ensemble timeline entry. The part records of a multi-syllable note
/// share one word duration and a `part_index` split, so they disperse as one
/// unit instead of one unit per syllable.
pub(super) struct Unit {
    pub start: usize,
    pub count: usize,
}

pub(super) fn units(notes: &[FrontendNote]) -> Vec<Unit> {
    let mut units = Vec::with_capacity(notes.len());
    let mut index = 0;
    while index < notes.len() {
        let first = &notes[index];
        let count = first.parts as usize;
        if first.parts > 1
            && first.part_index == 0
            && count <= notes.len() - index
            && notes[index..index + count]
                .iter()
                .enumerate()
                .all(|(i, note)| note.parts == first.parts && note.part_index as usize == i)
        {
            units.push(Unit { start: index, count });
            index += count;
        } else {
            units.push(Unit { start: index, count: 1 });
            index += 1;
        }
    }
    units
}

pub(super) fn dispersed_boundaries(
    notes: &[FrontendNote],
    units: &[Unit],
    variations: &[[f64; 2]],
) -> Result<Vec<f64>> {
    if notes.is_empty() || units.is_empty() || units.len() != variations.len() {
        return Err(VoiceError::new("Unison dispersion and note timelines differ"));
    }
    let duration = |index: usize| -> Result<f64> {
        let unit = units
            .get(index)
            .ok_or_else(|| VoiceError::new("Unison dispersion unit is out of range"))?;
        notes
            .get(unit.start)
            .map(|note| note.duration_seconds)
            .ok_or_else(|| VoiceError::new("Unison dispersion note is out of range"))
    };
    let mut central = Vec::with_capacity(units.len() + 1);
    central.push(0.0);
    for index in 0..units.len() {
        central.push(central.last().unwrap() + duration(index)?);
    }
    for index in 1..units.len() {
        let shift = variations[index][0];
        let bounded = if shift < 0.0 {
            shift.max(-(central[index] - central[index - 1]) * 0.5)
        } else {
            shift.min((central[index + 1] - central[index]) * 0.5)
        };
        central[index] += bounded;
    }
    for index in 0..units.len() {
        central[index] = (central[index] / FRAME_SECONDS).round() * FRAME_SECONDS;
        if index > 0 {
            central[index] = central[index].max(central[index - 1]);
        }
    }
    let mut boundaries = Vec::with_capacity(central.len());
    boundaries.push(0.0);
    for pair in central.windows(2) {
        let duration = ((pair[1] - pair[0]) / FRAME_SECONDS).round() * FRAME_SECONDS;
        boundaries.push(boundaries.last().unwrap() + duration);
    }
    Ok(boundaries)
}

pub(super) fn apply(
    phrase: &mut PreparedPhrase,
    units: &[Unit],
    boundaries: &[f64],
    variations: &[[f64; 2]],
) -> Result<()> {
    let count = phrase.notes.len();
    if boundaries.len() != units.len() + 1
        || variations.len() != units.len()
        || phrase.unison_notes.len() != count
        || phrase.provider_source.len() != count
        || phrase.records.len() != count
        || units.iter().any(|unit| {
            unit.count == 0
                || unit
                    .start
                    .checked_add(unit.count)
                    .is_none_or(|end| end > count)
        })
    {
        return Err(VoiceError::new("Unison member timelines differ"));
    }

    for (unit_index, unit) in units.iter().enumerate() {
        let duration = boundaries[unit_index + 1] - boundaries[unit_index];
        for index in unit.start..unit.start + unit.count {
            let source = &mut phrase.unison_notes[index];
            let pitch = (f64::from(source.pitch) + variations[unit_index][1]) as f32;
            let pitch_delta = pitch - source.pitch;
            source.duration_seconds = duration;
            source.pitch = pitch;

            let note = &mut phrase.notes[index];
            note.duration_seconds = duration;
            note.pitch = (f64::from(note.pitch) + f64::from(pitch_delta)) as f32;

            let record = &mut phrase.records[index];
            record.note.duration_seconds = duration;
            record.note.pitch = note.pitch;

            let provider = &mut phrase.provider_source[index];
            provider.duration_seconds = duration;
            provider.pitch = (f64::from(provider.pitch) + f64::from(pitch_delta)) as f32;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::NotePerformance;
    use crate::synthesis::score::ScoreNote;
    use crate::synthesis::stages::duration::{DurationNote, DurationRecord, ExplicitPhone};
    use crate::synthesis::stages::f0::frontend::frame_count;

    fn note(parts: u32, part_index: u32, duration_seconds: f64, phones: &[&str]) -> FrontendNote {
        FrontendNote {
            leading_gap_seconds: 0.0,
            gap_prefix: Vec::new(),
            gap_suffix: 0,
            phones: phones.iter().map(|s| (*s).to_owned()).collect(),
            pitch: 60.0,
            pitch_offset: 0.0,
            duration_seconds,
            frame_seconds: FRAME_SECONDS,
            kind: 0,
            flag: false,
            even_syllable_duration: true,
            sv2_parts: true,
            tag: None,
            parts,
            part_index,
            appended_durations: Vec::new(),
            performance: NotePerformance::default(),
        }
    }

    fn score_note(duration_seconds: f64) -> ScoreNote {
        serde_json::from_value(serde_json::json!({
            "duration_seconds": duration_seconds,
            "pitch": 60.0,
            "phones": [{"language": "japanese", "token": "a"}]
        }))
        .unwrap()
    }

    fn record(note: &FrontendNote) -> DurationRecord {
        DurationRecord {
            phones: vec![ExplicitPhone {
                separator: false,
                xsampa: false,
                language: "japanese".into(),
                token: "a".into(),
                onset_offset_seconds: None,
            }],
            note: DurationNote {
                sample_rate: 48_000,
                hop_samples: 240.0,
                duration_seconds: note.duration_seconds,
                pitch: note.pitch,
            },
            linked_durations_seconds: Vec::new(),
            parts: note.parts,
            part_index: note.part_index,
            pitch_offset: 0.0,
        }
    }

    fn phrase(notes: &[FrontendNote]) -> PreparedPhrase {
        PreparedPhrase {
            sv1_controls: None,
            sv1_features: Default::default(),
            provider_source: notes.iter().map(|n| score_note(n.duration_seconds)).collect(),
            experimental_dds_expression: false,
            experimental_style_range: None,
            unison_notes: notes.to_vec(),
            unison: Default::default(),
            note_errors: Default::default(),
            phone_labels: Default::default(),
            vocoder_phone_labels: Default::default(),
            automation: None,
            voice_parameters: Default::default(),
            vocal_modes: None,
            mode_coefficients: None,
            pitch_controls: None,
            performance_controls: None,
            records: notes.iter().map(record).collect(),
            notes: notes.to_vec(),
            f0_short_rests: Vec::new(),
            f0_post_rest_splits: Vec::new(),
            source_note_ids: notes.iter().map(|_| None).collect(),
            phone_sources: Vec::new(),
            dictionary_fallbacks: Default::default(),
            dictionary_marks: Default::default(),
            dictionary_timing_changes: Default::default(),
            dictionary_pitch_changes: Default::default(),
            phoneme_controls: Default::default(),
            retake_seeds: vec![None; notes.len()],
            choir_timbre_seeds: None,
            start_seconds: 0.0,
            visible_begin_seconds: 0.0,
            visible_end_seconds: None,
        }
    }

    #[test]
    fn units_group_syllable_parts_into_one_word() {
        let notes = [
            note(1, 0, 0.02, &["sil"]),
            note(2, 0, 0.06, &["k", "a"]),
            note(2, 1, 0.06, &["t"]),
            note(1, 0, 0.02, &["a"]),
        ];
        let grouped = units(&notes);
        assert_eq!(
            grouped.iter().map(|u| (u.start, u.count)).collect::<Vec<_>>(),
            [(0, 1), (1, 2), (3, 1)]
        );

        // An incomplete or mismatched part run stays a singleton.
        let broken = [note(2, 0, 0.06, &["k", "a"]), note(1, 0, 0.02, &["a"])];
        assert_eq!(
            units(&broken).iter().map(|u| (u.start, u.count)).collect::<Vec<_>>(),
            [(0, 1), (1, 1)]
        );
    }

    #[test]
    fn dispersed_word_shares_one_duration_across_its_syllables() {
        let notes = [
            note(1, 0, 0.02, &["sil"]),
            note(2, 0, 0.06, &["k", "a"]),
            note(2, 1, 0.06, &["t"]),
            note(1, 0, 0.02, &["a"]),
        ];
        let variations = [[0.0, 0.0], [0.01, 0.5], [0.0, 0.0]];
        let units = units(&notes);
        let boundaries = dispersed_boundaries(&notes, &units, &variations).unwrap();
        for (boundary, expected) in boundaries.iter().zip([0.0, 0.03, 0.08, 0.10]) {
            assert!((boundary - expected).abs() < 1e-9, "{boundaries:?}");
        }

        let mut phrase = phrase(&notes);
        apply(&mut phrase, &units, &boundaries, &variations).unwrap();
        let word: Vec<_> = phrase.notes[1..3].iter().map(|n| n.duration_seconds).collect();
        assert!((word[0] - 0.05).abs() < 1e-9 && (word[1] - 0.05).abs() < 1e-9);
        assert_eq!(phrase.notes[1].parts, 2);
        assert_eq!(phrase.notes[2].parts, 2);
        assert_eq!((phrase.notes[1].part_index, phrase.notes[2].part_index), (0, 1));
        assert_eq!(phrase.notes[1].pitch, phrase.notes[2].pitch);
        assert!((phrase.notes[1].pitch - 60.5).abs() < 1e-4);
        let frames = frame_count(&phrase.notes[1]).unwrap() + frame_count(&phrase.notes[2]).unwrap();
        assert_eq!(frames, 10);
        assert_eq!(phrase.unison_notes[2].duration_seconds, phrase.notes[2].duration_seconds);
        assert_eq!(phrase.records[1].note.duration_seconds, phrase.notes[1].duration_seconds);
    }

    #[test]
    fn singleton_timeline_keeps_the_previous_dispersion() {
        let notes = [note(1, 0, 0.04, &["a"]), note(1, 0, 0.06, &["i"])];
        let variations = [[0.0, 0.0], [0.01, 0.0]];
        let units = units(&notes);
        let boundaries = dispersed_boundaries(&notes, &units, &variations).unwrap();
        for (boundary, expected) in boundaries.iter().zip([0.0, 0.05, 0.10]) {
            assert!((boundary - expected).abs() < 1e-9, "{boundaries:?}");
        }
        let mut phrase = phrase(&notes);
        apply(&mut phrase, &units, &boundaries, &variations).unwrap();
        assert!((phrase.notes[0].duration_seconds - 0.05).abs() < 1e-9);
        assert!((phrase.notes[1].duration_seconds - 0.05).abs() < 1e-9);
    }
}