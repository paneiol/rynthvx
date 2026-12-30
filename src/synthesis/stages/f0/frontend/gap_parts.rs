use super::{FrontendNote, frame_count};
use crate::synthesis::voice::{Result, VoiceError};

pub(crate) struct Part {
    pub source: usize,
    pub note: FrontendNote,
    pub frames: usize,
}

fn phones(note: &FrontendNote) -> Result<Vec<String>> {
    let end = note
        .phones
        .len()
        .checked_sub(note.gap_suffix)
        .ok_or_else(|| VoiceError::new("Cached gap suffix exceeds source phones"))?;
    Ok(note.phones[..end].to_vec())
}

pub(crate) fn prepare(notes: &[FrontendNote]) -> Result<Option<Vec<Part>>> {
    prepare_parts(notes, false)
}

pub(crate) fn prepare_pitch(notes: &[FrontendNote]) -> Result<Option<Vec<Part>>> {
    prepare_parts(notes, true)
}

pub(in crate::synthesis::stages::f0) fn round_pitch_part(note: &mut FrontendNote) {
    let boundary = |i: u32| {
        let fraction = f64::from(i) / f64::from(note.parts);
        (fraction * note.duration_seconds / note.frame_seconds).round()
    };
    let length = boundary(note.part_index + 1) - boundary(note.part_index);
    note.duration_seconds = length * note.frame_seconds;
    note.parts = 1;
    note.part_index = 0;
}

fn prepare_parts(notes: &[FrontendNote], pitch: bool) -> Result<Option<Vec<Part>>> {
    if !notes.iter().any(|n| n.leading_gap_seconds > 0.0) {
        return Ok(None);
    }
    let mut result = Vec::new();
    let mut index = 0;
    while index < notes.len() {
        let note = &notes[index];
        if note.leading_gap_seconds <= 0.0 {
            let mut cached = note.clone();
            cached.phones = phones(note)?;
            result.push(Part {
                source: index,
                note: cached,
                frames: frame_count(note)?,
            });
            index += 1;
            continue;
        }
        if !note.leading_gap_seconds.is_finite() || note.part_index != 0 || note.parts == 0 {
            return Err(VoiceError::new("Invalid cached syllable gap clock"));
        }
        let end = index
            .checked_add(note.parts as usize)
            .filter(|&end| end <= notes.len())
            .ok_or_else(|| VoiceError::new("Cached syllable word extent exceeds notes"))?;
        if notes[index..end]
            .iter()
            .enumerate()
            .any(|(i, n)| n.parts != note.parts || n.part_index != i as u32)
        {
            return Err(VoiceError::new("Cached syllable word partition changed"));
        }
        let old = notes[index..end]
            .iter()
            .map(frame_count)
            .collect::<Result<Vec<_>>>()?
            .iter()
            .sum::<usize>();
        // A dispersed unison timeline gives each syllable its own duration, so
        // the rebuilt word cannot reuse the first note's duration. Rebuild the
        // word from the summed base clock instead; associated durations stay
        // on their own syllables and are added once.
        let base_frames = notes[index..end].iter().try_fold(0usize, |sum, n| {
            let mut base = n.clone();
            base.appended_durations.clear();
            Ok::<usize, VoiceError>(sum + frame_count(&base)?)
        })?;
        let first_base_frames = {
            let mut whole = note.clone();
            whole.parts = 1;
            whole.part_index = 0;
            whole.appended_durations.clear();
            frame_count(&whole)?
        };
        let count = note
            .parts
            .checked_add(1)
            .ok_or_else(|| VoiceError::new("Cached syllable count overflow"))?;
        let before = result.len();
        for part_index in 0..count {
            let mut part = note.clone();
            if base_frames != first_base_frames {
                part.duration_seconds = base_frames as f64 * note.frame_seconds;
            }
            part.parts = count;
            part.part_index = part_index;
            let source = index + part_index.saturating_sub(1) as usize;
            part.phones = if part_index == 0 {
                note.gap_prefix.clone()
            } else {
                phones(&notes[source])?
            };
            if part.phones.is_empty() {
                return Err(VoiceError::new("Cached gap syllable has no source phones"));
            }
            part.appended_durations = if part_index == 0 {
                Vec::new()
            } else {
                notes[source].appended_durations.clone()
            };
            if pitch {
                round_pitch_part(&mut part);
            }
            result.push(Part {
                source,
                frames: frame_count(&part)?,
                note: part,
            });
        }
        if result[before..].iter().map(|p| p.frames).sum::<usize>() != old {
            return Err(VoiceError::new(
                "Cached syllable partition changed the model clock",
            ));
        }
        index = end;
    }
    Ok(Some(result))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::NotePerformance;

    fn frontend_note(
        phones: &[&str],
        leading_gap_seconds: f64,
        gap_prefix: &[&str],
        gap_suffix: usize,
    ) -> FrontendNote {
        FrontendNote {
            leading_gap_seconds,
            gap_prefix: gap_prefix.iter().map(|s| (*s).to_owned()).collect(),
            gap_suffix,
            phones: phones.iter().map(|s| (*s).to_owned()).collect(),
            pitch: 60.0,
            pitch_offset: 0.0,
            duration_seconds: 0.1,
            frame_seconds: 0.005,
            kind: 0,
            flag: false,
            even_syllable_duration: true,
            sv2_parts: true,
            tag: None,
            parts: 1,
            part_index: 0,
            appended_durations: Vec::new(),
            performance: NotePerformance::default(),
        }
    }

    #[test]
    fn pitch_word_uses_last_encoding_but_keeps_both_syllable_clocks() {
        use crate::synthesis::stages::f0::partition::apply_pitch_word_clock;

        let mut first = frontend_note(&["o"], 0.0, &[], 0);
        first.duration_seconds = 669.0 * 0.005 - 602.0 * 0.005;
        first.parts = 2;
        let mut last = first.clone();
        last.part_index = 1;
        last.phones = vec!["u".into()];
        let mut notes = [first, last, frontend_note(&["a"], 0.0, &[], 0)];
        let mut frames = [34, 33, 20];
        apply_pitch_word_clock(&mut notes, &mut frames).unwrap();
        assert_eq!(frames, [0, 67, 20]);
        assert_eq!(notes.each_ref().map(|n| frame_count(n).unwrap()), [33, 34, 20]);
    }

    #[test]
    fn pitch_word_keeps_an_odd_shared_duration_across_dispersed_syllables() {
        use crate::synthesis::stages::f0::partition::apply_pitch_word_clock;

        // After unison dispersion both syllables share the word duration.
        let mut first = frontend_note(&["o"], 0.0, &[], 0);
        first.duration_seconds = 5.0 * 0.005;
        first.parts = 2;
        let mut last = first.clone();
        last.part_index = 1;
        last.phones = vec!["u".into()];
        let mut notes = [first, last];
        let mut frames = [3, 2];
        apply_pitch_word_clock(&mut notes, &mut frames).unwrap();
        assert_eq!(frames, [0, 5]);
        assert_eq!(notes.iter().map(|n| frame_count(n).unwrap()).sum::<usize>(), 5);
    }

    #[test]
    fn pitch_owns_a_bare_separator_on_the_next_note_only() {
        use crate::synthesis::stages::f0::{TimedPhone, partition::partition_coda};

        let sil = "converted:3:silsil";
        let notes = [
            frontend_note(&["a", sil], 0.0, &[], 1),
            frontend_note(&["i", sil, "k"], 0.075, &[sil], 2),
            frontend_note(&["u"], 0.075, &[sil, "k"], 0),
        ];
        let phones: Vec<_> = notes.iter().enumerate().flat_map(|(note_index, note)| {
            note.phones.iter().map(move |token| TimedPhone {
                note_index,
                token: token.clone(),
                language: "japanese".into(),
                xsampa: false,
                frames: 10,
            })
        }).collect();
        let result = partition_coda(&notes, &phones, &[false; 6]).unwrap();
        let owners: Vec<_> = result.phones.iter().map(|p| p.note_index).collect();
        assert_eq!(owners, [0, 1, 1, 1, 1, 2]);
        assert_eq!(phones[1].note_index, 0);
    }

    #[test]
    fn gap_word_keeps_clock_with_appended_durations() {
        let mut first = frontend_note(&["a"], 0.1, &["sil"], 0);
        first.parts = 2;
        first.appended_durations = vec![0.02];
        let mut second = frontend_note(&["i"], 0.0, &[], 0);
        second.parts = 2;
        second.part_index = 1;
        second.appended_durations = vec![0.03];
        let notes = [first, second];
        let old: usize = notes.iter().map(|n| frame_count(n).unwrap()).sum();
        for parts in [prepare(&notes), prepare_pitch(&notes)] {
            let parts = parts.unwrap().unwrap();
            assert_eq!(parts.len(), 3);
            assert_eq!(parts.iter().map(|p| p.frames).sum::<usize>(), old);
        }
    }

    #[test]
    fn gap_word_keeps_clock_with_dispersed_syllable_durations() {
        let mut first = frontend_note(&["a"], 0.015, &["sil"], 0);
        first.parts = 2;
        first.duration_seconds = 0.075;
        let mut second = frontend_note(&["i"], 0.0, &[], 0);
        second.parts = 2;
        second.part_index = 1;
        second.duration_seconds = 0.165;
        let notes = [first, second];
        let old: usize = notes.iter().map(|n| frame_count(n).unwrap()).sum();
        assert_eq!(old, 24);
        for parts in [prepare(&notes), prepare_pitch(&notes)] {
            let parts = parts.unwrap().unwrap();
            assert_eq!(parts.len(), 3);
            assert_eq!(parts.iter().map(|p| p.frames).sum::<usize>(), old);
        }
    }

    #[test]
    fn pitch_reseeds_at_the_cached_gap_boundary() {
        let mut note = frontend_note(&["o"], 0.18, &["sil"], 0);
        note.duration_seconds = 669.0 * 0.005 - 602.0 * 0.005;
        let parts = prepare_pitch(&[note]).unwrap().unwrap();
        // Native noise restarts at frame 539 in the note starting at 506.
        assert_eq!((parts[0].frames, parts[1].frames), (33, 34));
    }

    #[test]
    fn prepare_handles_non_vowel_gap_note_with_separator_prefix() {
        // Simulates あ -> (gap) -> っ -> (gap) -> た after onset redistribution:
        // Previous note holds [a, sil], gap note holds [cl, sil, t] with gap_prefix=["sil"], gap_suffix=2.
        let notes = [
            frontend_note(&["a", "sil"], 0.0, &[], 1),
            frontend_note(&["cl", "sil", "t"], 0.016, &["sil"], 2),
            frontend_note(&["a"], 0.016, &["sil", "t"], 0),
        ];
        let parts = prepare(&notes).unwrap().expect("gap parts should be prepared");
        assert_eq!(parts[0].note.phones, vec!["a"]);
        assert_eq!(parts[1].note.phones, vec!["sil"]);
        assert_eq!(parts[2].note.phones, vec!["cl"]);
        assert_eq!(parts[3].note.phones, vec!["sil", "t"]);
        assert_eq!(parts[4].note.phones, vec!["a"]);
    }
}
