use super::Editor;
use crate::model::{EntityId, Track};
use std::collections::BTreeSet;

impl Editor {
    /// Switching to a voice track gives lyric-less notes `default_lyrics`, since
    /// notes written on an instrument track carry no lyrics a voice could sing.
    pub fn switch_track_type(&mut self, track_id: EntityId, default_lyrics: &str) -> Result<(), String> {
        self.finish();
        let index = self
            .project
            .tracks
            .iter()
            .position(|track| track.id == track_id)
            .ok_or("Track no longer exists")?;
        if self.project.tracks[index].is_instrumental() {
            return Err("Audio tracks cannot be switched to voice or instrument tracks".into());
        }
        let targets = self.track_edit_targets(track_id);
        let to_instrument = !self.project.tracks[index].is_instrument();
        self.switch_tracks(targets, to_instrument, default_lyrics, |_| {})
    }

    pub(super) fn switch_current_product(
        &mut self,
        default_lyrics: &str,
        assign: impl Fn(&mut Track),
    ) -> Result<(), String> {
        self.finish();
        if self.current_track().is_instrumental() {
            return Err("Audio tracks cannot be switched to voice or instrument tracks".into());
        }
        self.switch_tracks(
            BTreeSet::from([self.track]),
            !self.current_track().is_instrument(),
            default_lyrics,
            assign,
        )
    }

    fn switch_tracks(
        &mut self,
        targets: BTreeSet<EntityId>,
        to_instrument: bool,
        default_lyrics: &str,
        assign: impl Fn(&mut Track),
    ) -> Result<(), String> {
        let label = if !to_instrument {
            "Switch to Voice Track"
        } else {
            "Switch to Instrument Track"
        };
        let mut updates = Vec::new();
        let mut groups = Vec::new();
        for (index, track) in self.project.tracks.iter().enumerate() {
            if targets.contains(&track.id)
                && !track.is_instrumental()
                && track.is_instrument() != to_instrument
            {
                let mut next = track.clone();
                next.switch_note_track_type()?;
                assign(&mut next);
                // Preserve intentional blanks when restoring a previous vocal track.
                if !to_instrument && !track.has_alternate_track_source() {
                    groups.extend(track.references().map(|reference| reference.group_id.clone()));
                }
                updates.push((index, next));
            }
        }
        self.begin(label);
        for (index, track) in updates {
            self.project.tracks[index] = track;
        }
        for id in groups {
            if let Some(group) = self.project.group_mut(&id) {
                for note in group.notes.iter_mut().filter(|note| {
                    note.lyrics.trim().is_empty() && note.phonemes.trim().is_empty()
                }) {
                    note.lyrics = default_lyrics.to_owned();
                }
            }
        }
        self.finish();
        Ok(())
    }
}
