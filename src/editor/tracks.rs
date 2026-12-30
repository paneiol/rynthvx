use super::Editor;
use crate::model::{EntityId, Group, Track, new_id};
use std::collections::{BTreeMap, BTreeSet};

fn assign_instrument(track: &mut Track, entry: &crate::synthesis::instruments::Entry) {
    let config = track.instrument.as_mut().expect("instrument track");
    config.selection = Some(entry.selection.clone());
    track.main_ref.database = serde_json::json!({
        "id": entry.selection.database_id,
        "version": entry.selection.revision,
        "name": entry.name,
        "vendor": entry.vendor,
        "backendType": "W",
    });
}

impl Editor {
    pub fn add_instrument_track(&mut self){
        self.begin("Add Instrument Track");let mut track=Track::new(self.project.tracks.len());
        track.name=format!("{} {}",crate::i18n::t("Instrument Track"),self.project.tracks.iter().filter(|t|t.is_instrument()).count()+1);
        track.disp_color=crate::model::TrackColor::from_rgb(72,156,229);track.instrument=Some(Default::default());
        self.track=track.id;self.reference=None;self.selected.clear();self.selected_tracks=BTreeSet::from([track.id]);self.track_anchor=track.id;self.track_focus=false;
        self.project.tracks.push(track);self.finish();
    }
    pub fn load_instrument_product(&mut self, entry: &crate::synthesis::instruments::Entry) -> Result<(), String> {
        if self.current_track().is_instrument() {
            self.select_instrument(entry);
            return Ok(());
        }
        self.switch_current_product("", |track| assign_instrument(track, entry))
    }

    pub fn select_instrument(&mut self, entry: &crate::synthesis::instruments::Entry) {
        if !self.current_track().is_instrument() {
            return;
        }
        let targets = self.track_edit_targets(self.track);
        self.begin("Select instrument");
        for track in &mut self.project.tracks {
            if targets.contains(&track.id) && track.is_instrument() {
                assign_instrument(track, entry);
            }
        }
        self.finish();
    }
    pub fn select_track_header(&mut self, id: EntityId, toggle: bool, range: bool) {
        self.group_focus=false;
        let Some(index) = self.project.tracks.iter().position(|t| t.id == id) else {
            return;
        };
        self.finish();
        if range {
            let anchor = self
                .project
                .tracks
                .iter()
                .position(|t| t.id == self.track_anchor)
                .unwrap_or(index);
            if !toggle {
                self.selected_tracks.clear();
            }
            self.selected_tracks.extend(
                self.project.tracks[anchor.min(index)..=anchor.max(index)]
                    .iter()
                    .map(|t| t.id),
            );
        } else if toggle {
            if !self.selected_tracks.remove(&id) {
                self.selected_tracks.insert(id);
            }
        } else if !self.selected_tracks.contains(&id) {
            self.selected_tracks = BTreeSet::from([id]);
        }
        if !range {
            self.track_anchor = id;
        }
        self.track = if self.selected_tracks.contains(&id) || self.selected_tracks.is_empty() {
            id
        } else {
            self.project.tracks[index..].iter().chain(self.project.tracks[..index].iter().rev())
                .find(|track| self.selected_tracks.contains(&track.id)).unwrap().id
        };
        self.reference = None;
        self.selected.clear();
        self.track_focus = true;
    }

    pub fn duplicate_tracks(&mut self, unlinked: bool) {
        let main_refs: Vec<_> = self.project.tracks.iter()
            .filter(|track| self.selected_tracks.contains(&track.id))
            .map(|track| track.main_ref.id)
            .collect();
        if main_refs.is_empty() { return; }
        self.begin(if unlinked {
            "Duplicate Track (Unlinked)"
        } else {
            "Duplicate Track"
        });
        if !unlinked {
            for main_ref in main_refs {
                self.prepare_group_edit(main_ref);
            }
        }
        let selected: Vec<_> = self
            .project
            .tracks
            .iter()
            .filter(|t| self.selected_tracks.contains(&t.id))
            .cloned()
            .collect();
        let mut added = BTreeSet::new();
        let mut copies = BTreeMap::new();
        for mut copy in selected {
            let source_id = copy.id;
            let main_group_id = copy.main_group.uuid.clone();
            copy.id = new_id();
            copy.name = format!("{} - {}", copy.name, crate::i18n::t("Copy"));
            renew_group(&mut copy.main_group);
            copy.main_ref.renew_identity();
            copy.main_ref.group_id = copy.main_group.uuid.clone();
            let mut remap =
                BTreeMap::from([(main_group_id, copy.main_group.uuid.clone())]);
            for reference in &mut copy.groups {
                reference.renew_identity();
                if unlinked {
                    if !remap.contains_key(&reference.group_id)
                        && let Some(original) = self.project.group(&reference.group_id)
                    {
                        let mut group = original.clone();
                        renew_group(&mut group);
                        remap.insert(reference.group_id.clone(), group.uuid.clone());
                        self.project.library.push(group);
                    }
                    if let Some(id) = remap.get(&reference.group_id) {
                        reference.group_id = id.clone();
                    }
                }
            }
            added.insert(copy.id);
            copies.insert(source_id, copy);
        }
        let mut tracks = Vec::with_capacity(self.project.tracks.len() + copies.len());
        for track in std::mem::take(&mut self.project.tracks) {
            let id = track.id;
            tracks.push(track);
            if let Some(copy) = copies.remove(&id) {
                tracks.push(copy);
            }
        }
        self.project.tracks = tracks;
        self.selected_tracks = added;
        self.track = *self.selected_tracks.first().unwrap();
        self.reference = None;
        self.track_anchor = self.track;
        self.selected.clear();
        self.track_focus = true;
        self.update_track_order();
        self.finish();
    }

    pub fn delete_tracks(&mut self) {
        if self.selected_tracks.is_empty() {
            return;
        }
        self.begin("Delete Track");
        let mut removed = Vec::new();
        self.project.tracks.retain(|track| {
            if self.selected_tracks.contains(&track.id) {
                removed.push(track.clone());
                false
            } else {
                true
            }
        });
        let affected: Vec<_> = removed
            .iter()
            .flat_map(|t| t.groups.iter().map(|r| r.group_id.clone()))
            .collect();
        for track in removed {
            if self
                .project
                .tracks
                .iter()
                .flat_map(Track::references)
                .any(|r| r.group_id == track.main_group.uuid)
            {
                self.project.library.push(track.main_group);
            }
        }
        if self.project.tracks.is_empty() {
            let mut track = Track::new(0);
            track.name = format!("{} 1", crate::i18n::t("Unnamed Track"));
            self.project.tracks.push(track);
        }
        self.remove_unreferenced_groups(&affected);
        if !self.project.tracks.iter().any(|t| t.id == self.track) {
            self.track = self.project.tracks[0].id;
            self.reference = None;
        }
        self.selected_tracks = BTreeSet::from([self.track]);
        self.selected.clear();
        self.track_focus = true;
        self.track_anchor = self.track;
        self.update_track_order();
        self.finish();
    }
}

pub(super) fn renew_group(group: &mut Group) {
    group.uuid = uuid::Uuid::new_v4().to_string();
    for note in &mut group.notes {
        note.renew_identity();
    }
}

#[cfg(test)]
mod duplication_tests {
    use super::*;
    use crate::model::{Note, Project, QUARTER};

    #[test]
    fn linked_duplicates_follow_each_source_and_undo_restores_main_groups() {
        let mut project = Project::default();
        project.tracks.extend([Track::new(1), Track::new(2)]);
        for (index, track) in project.tracks.iter_mut().enumerate() {
            track.main_group.notes.push(Note::new(0, QUARTER, 60 + index as i32));
        }
        let ids: Vec<_> = project.tracks.iter().map(|track| track.id).collect();
        let before = project.clone();
        let mut editor = Editor::new(project);
        editor.selected_tracks = BTreeSet::from([ids[0], ids[2]]);
        editor.duplicate_tracks(false);
        let tracks = &editor.project.tracks;
        assert_eq!([tracks[0].id, tracks[2].id, tracks[3].id], [ids[0], ids[1], ids[2]]);
        for (source, copy) in [(0,1), (3,4)] {
            assert_eq!(tracks[source].groups[0].group_id, tracks[copy].groups[0].group_id);
            assert_ne!(tracks[source].groups[0].id, tracks[copy].groups[0].id);
            assert_ne!(tracks[source].groups[0].uuid, tracks[copy].groups[0].uuid);
        }
        let after = editor.project.clone();
        editor.undo();
        assert_eq!(editor.project, before);
        editor.redo();
        assert_eq!(editor.project, after);
    }

    #[test]
    fn unlinked_duplicate_preserves_notes_but_renews_group_and_note_identity() {
        let mut project = Project::default();
        project.tracks[0].main_group.notes.push(Note::new(0, QUARTER, 60));
        let mut editor = Editor::new(project);
        editor.duplicate_tracks(true);
        let tracks = &editor.project.tracks;
        let left = &tracks[0].main_group;
        let right = &tracks[1].main_group;
        assert_ne!(left.uuid, right.uuid);
        assert_ne!(left.notes[0].id, right.notes[0].id);
        assert_eq!(left.notes[0].pitch, right.notes[0].pitch);
        assert!(editor.project.library.is_empty());
    }
}
