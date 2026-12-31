mod seating;
mod augmentation;
mod seeds;
mod timeline;
pub(crate) mod spatial;
pub(crate) use augmentation::prepare_members;

#[cfg(feature = "acoustic-diagnostic")]
pub fn diagnostic_members(voice: &super::voice::PreparedVoice, phrase: &super::score::PreparedPhrase, seating: &SeatingPlan) -> super::voice::Result<Vec<super::score::PreparedPhrase>> {
    prepare_members(voice, phrase, seating)
}

use crate::model::RetakeSeeds;
use super::{plan::VoiceInput, score::PreparedPhrase, voice::{Result, Speaker, VoiceError}};
use serde_json::Value;

#[derive(Clone, Debug, PartialEq)]
pub struct UnisonSettings {
    pub count: usize,
    pub part: String,
    pub seed: u32,
    pub full_size: usize,
    pub center: i32,
    pub spacing: f32,
}

impl Default for UnisonSettings {
    fn default() -> Self {
        Self {count:1,part:String::new(),seed:0,full_size:0,center:0,spacing:0.7}
    }
}

#[derive(Clone, Debug)]
pub struct SeatingPlan {
    pub part: String,

    pub rows: Vec<Vec<usize>>,
    pub speakers: Vec<Option<usize>>,
    pub first: usize,
    pub count: usize,
}

impl UnisonSettings {
    pub fn requires_members(&self) -> bool {
        self.count > 1 || self.full_size > 1
    }

    pub fn from_input(input: &VoiceInput) -> Result<Self> {

        Self::from_voice(input.instance_options.get("voice"))
    }

    pub fn from_voice(value: Option<&Value>) -> Result<Self> {
        let mut settings=Self::default();
        let Some(value)=value else{return Ok(settings)};
        let object=value.as_object().ok_or_else(||VoiceError::new("voice must be an object"))?;
        for (key,value) in object {
            match key.as_str() {

                "choirNumStems" => settings.count=integer(value,key)?.clamp(1,16) as usize,
                "choirPartName" => settings.part=value.as_str().ok_or_else(||invalid(key))?.into(),
                "choirSeatingSeed" => settings.seed=integer(value,key)? as u32,
                "choirSeatingFullSize" => settings.full_size=usize::try_from(integer(value,key)?).map_err(|_|invalid(key))?,
                "choirSeatingCenterIndex" => settings.center=i32::try_from(integer(value,key)?).map_err(|_|invalid(key))?,
                "choirSeatingSeparation" => settings.spacing=value.as_f64().filter(|n|n.is_finite())
                    .map(|n|n as f32).filter(|n|n.is_finite()).ok_or_else(||invalid(key))?,
                _=>(),
            }
        }
        if settings.full_size>4096 {return Err(VoiceError::new("Unison seating count exceeds the supported range"))}
        Ok(settings)
    }

    pub fn seating(&self, speakers: &[Speaker]) -> Result<SeatingPlan> {
        seating::prepare(self,speakers)
    }

    /// Offsets of the active singers' seats in the choir seating layout, in
    /// seating-diagram units: `x` is the column offset from the row centre in
    /// steps of `spacing * 16 / 0.7` px, `y` is the row index from the bottom
    /// row (rows are 18 px apart). Mirrors the layout in `seating::prepare`,
    /// including cropped sections (`full_size`/`center`) that keep their seats
    /// inside the full choir rows. The room view draws one dot per offset, so
    /// the dots never pile up on one another.
    pub fn seat_offsets(&self) -> Vec<(f32, f32)> {
        let count = self.count.max(1);
        let cropped = self.full_size >= self.count && self.full_size > 0 && self.center >= 0;
        let size = if cropped { self.full_size } else { count };
        let rows = seating::rows(size);
        let first = if cropped {
            (i64::from(self.center) - (self.count as i64 + 1) / 2)
                .clamp(0, (size - self.count) as i64) as usize
        } else {
            0
        };
        let end = first + count;
        let row_count = rows.len();
        let mut offsets = Vec::with_capacity(count);
        for (row, columns) in rows.iter().enumerate() {
            for (column, &index) in columns.iter().enumerate() {
                if (first..end).contains(&index) {
                    let x = column as f32 - (columns.len() as f32 - 1.0) * 0.5;
                    let y = row as f32 - (row_count as f32 - 1.0) * 0.5;
                    offsets.push((x, y));
                }
            }
        }
        offsets
    }

    pub fn member_phrase(&self, phrase: &PreparedPhrase, index: usize) -> Result<PreparedPhrase> {
        self.member_phrase_at(phrase, index, index)
    }

    /// Clones `phrase` for local stem `index`, offsetting retake seeds by the
    /// global ensemble seat `global_member` so split unison tracks diverge.
    pub fn member_phrase_at(
        &self,
        phrase: &PreparedPhrase,
        index: usize,
        global_member: usize,
    ) -> Result<PreparedPhrase> {
        if index>=self.count {return Err(VoiceError::new("Unison member index is out of range"))}
        let mut member=phrase.clone();
        let offset=(global_member as u32).wrapping_mul(7919);
        if offset!=0 {
            for (source,seeds) in member.source_note_ids.iter().zip(&mut member.retake_seeds) {
                if source.is_some() {
                    let old=seeds.unwrap_or_default();
                    *seeds=Some(RetakeSeeds {duration:old.duration.wrapping_add(offset),
                        pitch:old.pitch.wrapping_add(offset),timbre:old.timbre.wrapping_add(offset)});
                }
            }
        }
        Ok(member)
    }
}

fn integer(value: &Value,key: &str)->Result<i64> {value.as_i64().ok_or_else(||invalid(key))}
fn invalid(key:&str)->VoiceError {VoiceError::new(format!("Invalid unison parameter {key}"))}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn seat_offsets_match_the_choir_layout() {
        let layout = |count, full_size, center| {
            UnisonSettings { count, full_size, center, ..UnisonSettings::default() }.seat_offsets()
        };
        let single_row = |n: usize| -> Vec<(f32, f32)> {
            (0..n).map(|i| (i as f32 - (n as f32 - 1.0) * 0.5, 0.0)).collect()
        };
        assert_eq!(layout(1, 0, 0), vec![(0.0, 0.0)]);
        assert_eq!(layout(4, 0, 0), single_row(4));
        assert_eq!(layout(8, 0, 0), single_row(8));
        // 9 singers wrap into the two choir rows [4, 5].
        let nine = layout(9, 0, 0);
        assert_eq!(nine.len(), 9);
        // Row 0 (4 seats) is the bottom row, row 1 (5 seats) the top row.
        assert_eq!(nine.iter().filter(|(_, y)| *y < 0.0).count(), 4);
        assert_eq!(nine.iter().filter(|(_, y)| *y > 0.0).count(), 5);
        assert_eq!(nine.iter().filter(|(_, y)| *y == 0.0).count(), 0);
        assert_eq!(layout(16, 0, 0).len(), 16);
        // A cropped section of a 16-singer choir keeps its seats inside the
        // three choir rows instead of collapsing into one row.
        let section = layout(4, 16, 8);
        assert_eq!(section.len(), 4);
        assert!(section.iter().any(|(_, y)| *y < 0.0));
        assert!(section.iter().any(|(_, y)| *y == 0.0));
        assert!(section.iter().any(|(_, y)| *y > 0.0));
    }

    #[test]
    fn cropped_split_unison_preserves_seating_offset_and_seed() {
        let speakers: Vec<_> = (0..4)
            .map(|id| Speaker {
                id,
                name: format!("singer-{id}"),
                part: "S".into(),
                gain_db: 0.0,
            })
            .collect();
        let a = UnisonSettings::from_voice(Some(&serde_json::json!({
            "choirNumStems": 1,
            "choirSeatingFullSize": 4,
            "choirSeatingCenterIndex": 2,
            "choirSeatingSeed": 42
        })))
        .unwrap();
        let b = UnisonSettings::from_voice(Some(&serde_json::json!({
            "choirNumStems": 1,
            "choirSeatingFullSize": 4,
            "choirSeatingCenterIndex": 3,
            "choirSeatingSeed": 42
        })))
        .unwrap();
        let plan_a = a.seating(&speakers).unwrap();
        let plan_b = b.seating(&speakers).unwrap();
        assert_ne!(plan_a.first, plan_b.first);
        assert_eq!(plan_a.speakers.len(), 4);
        assert_eq!(plan_a.count, 1);

        // Verify global seat offset multiplies retake seeds uniquely per split track.
        let mut phrase = PreparedPhrase {
            sv1_controls: None,
            sv1_features: Default::default(),
            provider_source: Vec::new(),
            experimental_dds_expression: false,
            experimental_style_range: None,
            unison_notes: Vec::new(),
            unison: a.clone(),
            note_errors: Default::default(),
            phone_labels: Default::default(),
            vocoder_phone_labels: Default::default(),
            automation: None,
            voice_parameters: Default::default(),
            vocal_modes: None,
            mode_coefficients: None,
            pitch_controls: None,
            performance_controls: None,
            records: Vec::new(),
            notes: Vec::new(),
            f0_short_rests: Vec::new(),
            f0_post_rest_splits: Vec::new(),
            source_note_ids: vec![Some(1)],
            phone_sources: Vec::new(),
            dictionary_fallbacks: Default::default(),
            dictionary_marks: Default::default(),
            dictionary_timing_changes: Default::default(),
            dictionary_pitch_changes: Default::default(),
            phoneme_controls: Default::default(),
            retake_seeds: vec![Some(RetakeSeeds { duration: 10, pitch: 20, timbre: 30 })],
            choir_timbre_seeds: None,
            start_seconds: 0.0,
            visible_begin_seconds: 0.0,
            visible_end_seconds: None,
        };
        phrase.unison = b.clone();
        let first_seat = a.member_phrase_at(&phrase, 0, plan_a.first).unwrap();
        let second_seat = b.member_phrase_at(&phrase, 0, plan_b.first).unwrap();
        assert_ne!(first_seat.retake_seeds, second_seat.retake_seeds);
    }
}
