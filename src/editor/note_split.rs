use super::Editor;
use crate::model::{EntityId, GroupRef, Note};
use std::collections::BTreeSet;

impl Editor {
    fn split_position(&self, at: i64) -> Option<(&GroupRef, i64)> {
        let reference = self.active_ref()?;
        if at <= reference.blick_absolute_begin || at >= reference.visible_end() {
            return None;
        }
        Some((reference, at.checked_sub(reference.blick_offset)?))
    }

    fn split_target(&self, note: &Note, local: i64, clicked: Option<EntityId>) -> bool {
        clicked.map_or_else(|| self.selected.contains(&note.id), |id| note.id == id)
            && local
                .checked_sub(note.onset)
                .is_some_and(|left| left > 0 && left < note.duration)
    }

    pub fn can_split_notes_at(&self, at: i64, clicked: Option<EntityId>) -> bool {
        let Some((reference, local)) = self.split_position(at) else {
            return false;
        };
        self.project
            .group(&reference.group_id)
            .is_some_and(|group| {
                group
                    .notes
                    .iter()
                    .any(|note| self.split_target(note, local, clicked))
            })
    }

    pub fn split_notes_at(&mut self, at: i64, clicked: Option<EntityId>) {
        let Some((reference, local)) = self.split_position(at) else {
            return;
        };
        let group_id = reference.group_id.clone();
        let Some(group) = self.project.group(&group_id) else {
            return;
        };
        let ids: BTreeSet<_> = group
            .notes
            .iter()
            .filter(|note| self.split_target(note, local, clicked))
            .map(|note| note.id)
            .collect();
        if ids.is_empty() {
            return;
        }
        self.begin("Split Note");
        let group = self
            .project
            .group_mut(&group_id)
            .expect("active note group");
        let mut continuations = Vec::with_capacity(ids.len());
        for note in &mut group.notes {
            if ids.contains(&note.id) {
                let left_duration = local - note.onset;
                let mut right = Note::new(local, note.duration - left_duration, note.pitch);
                right.lyrics = "-".into();
                right.musical_type.clone_from(&note.musical_type);
                note.duration = left_duration;
                continuations.push(right);
            }
        }
        self.selected = continuations.iter().map(|note| note.id).collect();
        group.notes.extend(continuations);
        group.notes.sort_by_key(|note| note.onset);
        self.finish();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{Project, QUARTER};
    use serde_json::json;

    #[test]
    fn split_creates_a_fresh_continuation_and_keeps_original_edits() {
        let mut project = Project::default();
        let track = &mut project.tracks[0];
        track.main_ref.blick_offset = QUARTER;
        let mut note = Note::new(0, 2 * QUARTER, 64);
        note.lyrics = "word".into();
        note.phonemes = "w er d".into();
        note.musical_type = "rap".into();
        note.extra.insert("detune".into(), json!(12));
        note.attributes.insert("strength".into(), json!([1.3]));
        track.main_group.notes.push(note.clone());
        let group = &mut track.main_group;
        group.pitch_controls.push(crate::model::PitchControl::Curve(
            crate::model::PitchCurve {
                pos: 0,
                pitch: 64.0,
                id: uuid::Uuid::new_v4().to_string(),
                points: vec![(0, -0.25), (2 * QUARTER, 0.75)],
                extra: Default::default(),
            },
        ));
        for parameter in [
            crate::model::Parameter::Pitch,
            crate::model::Parameter::VocalMode("Soft".into()),
        ] {
            let curve = group.automation_mut(&parameter);
            curve.insert(0, 0.1);
            curve.insert(2 * QUARTER, 0.8);
        }
        let mut editor = Editor::new(project);
        editor.selected.insert(note.id);
        let before = editor.project.clone();
        assert!(!editor.can_split_notes_at(QUARTER, Some(note.id)));
        assert!(!editor.can_split_notes_at(3 * QUARTER, Some(note.id)));
        editor.split_notes_at(2 * QUARTER, Some(note.id));
        let notes = &editor.project.tracks[0].main_group.notes;
        let mut left = note.clone();
        left.duration = QUARTER;
        assert_eq!(notes[0], left);
        let right = &notes[1];
        assert_eq!(
            (right.onset, right.duration, right.pitch),
            (QUARTER, QUARTER, 64)
        );
        assert_eq!(
            (right.lyrics.as_str(), right.musical_type.as_str()),
            ("-", "rap")
        );
        assert_eq!(right.extra["detune"], 0);
        assert!(right.phonemes.is_empty() && !right.attributes.contains_key("strength"));
        assert_ne!((right.id, &right.uuid), (left.id, &left.uuid));
        assert_eq!(editor.selected, BTreeSet::from([right.id]));
        let original_group = &before.tracks[0].main_group;
        let split_group = &editor.project.tracks[0].main_group;
        assert_eq!(split_group.pitch_controls, original_group.pitch_controls);
        assert_eq!(split_group.parameters, original_group.parameters);
        assert_eq!(split_group.vocal_modes, original_group.vocal_modes);
        let after = editor.project.clone();
        editor.undo();
        assert_eq!(editor.project, before);
        editor.redo();
        assert_eq!(editor.project, after);
    }

    #[test]
    fn context_split_only_changes_clicked_note_inside_visible_clip() {
        let mut project = Project::default();
        let track = &mut project.tracks[0];
        track.main_ref.blick_absolute_begin = QUARTER;
        track.main_ref.blick_absolute_end = 3 * QUARTER;
        let first = Note::new(0, 4 * QUARTER, 60);
        let second = Note::new(0, 4 * QUARTER, 67);
        track.main_group.notes = vec![first.clone(), second.clone()];
        let mut editor = Editor::new(project);
        editor.selected = BTreeSet::from([first.id, second.id]);
        assert!(!editor.can_split_notes_at(QUARTER, Some(first.id)));
        assert!(!editor.can_split_notes_at(3 * QUARTER, Some(first.id)));
        editor.split_notes_at(2 * QUARTER, Some(first.id));
        let notes = &editor.project.tracks[0].main_group.notes;
        assert_eq!(notes.len(), 3);
        assert!(notes.iter().any(|note| note == &second));
    }
}
