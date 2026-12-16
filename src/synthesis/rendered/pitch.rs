use crate::synthesis::{
    score::PreparedPhrase,
    stages::f0::{PitchResult, frontend::frame_count},
    voice::{Result, VoiceError},
};
use std::{ops::Range, sync::Arc};

#[derive(Clone, Debug)]
pub struct PitchTrack {
    pub start_seconds: f64,
    pub frame_seconds: f64,
    pub values: Arc<[f32]>,

    pub segments: Vec<Range<usize>>,
    pub rap_controls: Arc<[RenderedRapControl]>,

    pub unison_range: Option<[Arc<[f32]>; 2]>,
}

#[derive(Clone, Debug)]
pub struct RenderedRapControl {
    pub note_id: u64,
    pub tone: f32,
    pub intonation: f32,
}

impl PitchTrack {
    pub fn from_phrase(phrase: &PreparedPhrase, prediction: PitchResult) -> Result<Self> {
        let frames = phrase
            .notes
            .iter()
            .map(frame_count)
            .collect::<Result<Vec<_>>>()?;
        Self::from_phrase_with_context(
            phrase,
            prediction,
            &frames,
            crate::synthesis::stages::f0::postprocess::NOTE_CONTEXT_FRAMES,
        )
    }

    pub(crate) fn from_phrase_with_frames(
        phrase: &PreparedPhrase,
        prediction: PitchResult,
        frames: &[usize],
    ) -> Result<Self> {
        Self::from_phrase_with_context(phrase, prediction, frames, 0)
    }

    fn from_phrase_with_context(
        phrase: &PreparedPhrase,
        prediction: PitchResult,
        frames: &[usize],
        context_frames: usize,
    ) -> Result<Self> {
        if frames.len() != phrase.notes.len() {
            return Err(VoiceError::new(
                "Rendered pitch note clock differs from its phrase",
            ));
        }
        if !phrase.start_seconds.is_finite()
            || !prediction.frame_seconds.is_finite()
            || prediction.frame_seconds <= 0.0
            || prediction.pitch.iter().any(|pitch| !pitch.is_finite())
        {
            return Err(VoiceError::new(
                "Rendered pitch has invalid values or timing",
            ));
        }
        let mut display_weights = vec![0.0_f32; prediction.pitch.len()];
        let mut curve_weights = vec![0.0_f32; prediction.pitch.len()];
        let mut rap_controls = Vec::new();
        let mut cursor = 0_usize;
        for (index, (note, &count)) in phrase.notes.iter().zip(frames).enumerate() {
            let end = cursor
                .checked_add(count)
                .ok_or_else(|| VoiceError::new("Rendered pitch frame count overflow"))?;
            if count > 0 && let Some(note_id) = phrase.source_note_ids[index] {
                let tone = prediction.predicted_controls.offset.get(cursor);
                let intonation = prediction.predicted_controls.slope.get(cursor);
                if let (Some(&tone), Some(&intonation)) = (tone, intonation)
                    && tone.is_finite() && intonation.is_finite()
                    && !rap_controls.iter().any(|v: &RenderedRapControl| v.note_id == note_id)
                {
                    rap_controls.push(RenderedRapControl {note_id, tone, intonation});
                }
            }

            let silent = note.kind == 1
                || (!note.phones.is_empty()
                    && note.phones.iter().all(|phone| matches!(phone.as_str(), "sil" | "pau" | "br")));
            // R3 may hold the preceding model note across a rest. The SDK's
            // pitch mask instead covers the written note once, across all
            // syllables, on the first through last sampled frames.
            let written = phrase.provider_source.get(index)
                .and_then(|source| source.written_duration_seconds);
            let body = match written {
                Some(_) if note.part_index != 0 => None,
                Some(seconds) => {
                    let parts = note.parts as usize;
                    let cached_frames = frames.get(index..index + parts)
                        .ok_or_else(|| VoiceError::new("Incomplete pitch syllable group"))?
                        .iter()
                        .sum::<usize>();
                    let length = ((seconds / prediction.frame_seconds).ceil() as usize)
                        .min(cached_frames);
                    let first = cursor.saturating_add(1);
                    Some(first..first.saturating_add(length))
                }
                None => Some(cursor..end),
            };
            if !silent && let Some(body) = body && !body.is_empty() {
                let begin = body.start.saturating_sub(context_frames);
                let stop = body.end.saturating_add(context_frames).min(prediction.pitch.len());
                for (frame, weight) in display_weights.iter_mut().enumerate().take(stop).skip(begin) {
                    let distance = if frame < body.start {
                        body.start - frame
                    } else if frame >= body.end {
                        frame - body.end + 1
                    } else {
                        0
                    };
                    // Computed-pitch view uses exponential note-context
                    // weights and publishes only frames with total weight >= .01.
                    *weight += (-0.5 * distance as f32).exp();
                    if written.is_some() {
                        // SV2 2.3.1, 0x970822. The curve has full weight
                        // at both the onset and the release sample.
                        let distance = cursor.saturating_sub(frame)
                            .max(frame.saturating_sub(body.end - 1));
                        let contribution = (-0.5 * distance as f32).exp();
                        if contribution >= 1.0e-6 {
                            curve_weights[frame] += contribution;
                        }
                    }
                }
            }
            cursor = end;
        }
        if cursor != prediction.pitch.len() {
            return Err(VoiceError::new(
                "Rendered pitch does not cover the prepared note timeline",
            ));
        }
        let mut values = prediction.pitch;
        let mut segments: Vec<Range<usize>> = Vec::new();
        for (frame, weight) in display_weights.into_iter().enumerate() {
            if weight < 0.01 {
                values[frame] = f32::NAN;
                continue;
            }
            let total = curve_weights[frame];
            if total > 0.0 {
                // 0x970b51..0x970b7c normalizes the accumulated note
                // curves before adding the pitch deviation in semitones.
                let deviation = phrase.automation.as_ref()
                    .filter(|curves| curves.has("pitchDelta"))
                    .map_or(0.0, |curves| {
                        let seconds = phrase.start_seconds + frame as f64 * prediction.frame_seconds;
                        curves.value("pitchDelta", seconds, 0.0) / 100.0
                    });
                let accumulated = (values[frame] - deviation) * total;
                values[frame] = accumulated * (1.0 / (total + 1.0e-5)) + deviation;
            }
            if let Some(previous) = segments.last_mut()
                && previous.end == frame
            {
                previous.end += 1;
            } else {
                segments.push(frame..frame + 1);
            }
        }
        Ok(Self {
            start_seconds: phrase.start_seconds,
            frame_seconds: prediction.frame_seconds,
            values: values.into(),
            segments,
            rap_controls: rap_controls.into(),
            unison_range: None,
        })
    }

    pub fn memory_bytes(&self) -> usize {
        std::mem::size_of_val(self.values.as_ref()).saturating_add(
            self.segments
                .capacity()
                .saturating_mul(std::mem::size_of::<Range<usize>>()),
        ).saturating_add(std::mem::size_of_val(self.rap_controls.as_ref()))
        .saturating_add(self.unison_range.as_ref().map_or(0,|range|
            range.iter().map(|values|std::mem::size_of_val(values.as_ref())).sum()))
    }
}
