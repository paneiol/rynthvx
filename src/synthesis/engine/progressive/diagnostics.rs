use super::{Cursor, PreparedRender, SingleRender};
use serde_json::{Value, json};

impl PreparedRender {
    pub fn diagnostics(&self, cursor: Option<&Cursor<'_, '_>>, seconds: f64) -> Value {
        match self {
            Self::Single(render) => {
                let cursor = match cursor {
                    Some(Cursor::Single(cursor)) => Some(cursor.as_ref()),
                    _ => None,
                };
                json!({"kind": "single", "member": render.diagnostics(cursor, seconds)})
            }
            Self::Ensemble(render) => {
                let cursors = match cursor {
                    Some(Cursor::Ensemble(cursor)) => Some(cursor.members.as_slice()),
                    _ => None,
                };
                let members: Vec<_> = render
                    .members
                    .iter()
                    .enumerate()
                    .map(|(index, member)| {
                        let cursor = cursors
                            .and_then(|cursors| cursors.get(index))
                            .and_then(Option::as_ref);
                        json!({
                            "index": index, "speaker": member.speaker, "gain": member.gain,
                            "render": member.render.diagnostics(cursor, seconds),
                        })
                    })
                    .collect();
                json!({"kind": "unison", "mix": render.pcm.diagnostics(seconds), "members": members})
            }
        }
    }
}

impl SingleRender {
    fn diagnostics(&self, cursor: Option<&super::SingleCursor<'_, '_>>, seconds: f64) -> Value {
        json!({
            "pcm": self.pcm.diagnostics(seconds),
            "note_count": self.acoustic.prepared.phrase.notes.len(),
            "pitch_frames": self.acoustic.pitch.pitch.len(),
            // No phoneme symbols, note sequence or model weights go into logs.
            "duration": duration_statistics(&self.acoustic.duration.prediction.scalars),
            "stage_timings_ms": self.acoustic.timings,
            "cursor": cursor.map(|cursor| cursor.diagnostics()),
        })
    }
}


fn duration_statistics(scalars: &[f32]) -> Value {
    let mut minimum: Option<f32> = None;
    let mut maximum: Option<f32> = None;
    let mut zero = 0;
    let mut near_zero = 0;
    let mut nonfinite = 0;
    for &scalar in scalars {
        if !scalar.is_finite() {
            nonfinite += 1;
            continue;
        }
        minimum = Some(minimum.map_or(scalar, |value| value.min(scalar)));
        maximum = Some(maximum.map_or(scalar, |value| value.max(scalar)));
        zero += usize::from(scalar == 0.0);
        near_zero += usize::from(scalar.abs() < 0.03);
    }
    json!({
        "scalar_count": scalars.len(),
        "scalar_min": minimum,
        "scalar_max": maximum,
        "scalar_zero_count": zero,
        "scalar_near_zero_count": near_zero,
        "scalar_nonfinite_count": nonfinite,
    })
}

#[cfg(test)]
mod tests {
    use super::duration_statistics;

    #[test]
    fn duration_diagnostics_distinguish_flat_varied_and_empty_predictions() {
        let flat = duration_statistics(&[0.0, 0.005, -0.01]);
        assert_eq!(flat["scalar_near_zero_count"], 3);
        assert_eq!(flat["scalar_zero_count"], 1);
        let varied = duration_statistics(&[-0.4, 0.0, 0.25, f32::NAN]);
        assert_eq!(varied["scalar_near_zero_count"], 1);
        assert_eq!(varied["scalar_nonfinite_count"], 1);
        assert!(varied["scalar_min"].as_f64().unwrap() < -0.39);
        assert_eq!(varied["scalar_max"], 0.25);
        let empty = duration_statistics(&[]);
        assert_eq!(empty["scalar_count"], 0);
        assert!(empty["scalar_min"].is_null());
    }
}
