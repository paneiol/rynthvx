use super::{LIVE_BLOCK_FRAMES, LIVE_CHANNELS, LiveMixer, intersection};
use std::ops::Range;

impl LiveMixer {
    pub(super) fn publish_track_blocks(
        &self,
        track: u64,
        dirty: Range<usize>,
    ) -> Result<(), String> {
        let Some(source) = self
            .sources
            .as_ref()
            .and_then(|sources| sources.get(&track))
        else {
            return Ok(());
        };
        if dirty.is_empty() {
            return Ok(());
        }
        let owners = self
            .owners_by_track
            .get(&track)
            .ok_or("Missing track mixing index")?;
        let stereo = owners.iter().any(|id| self.owners[id].ready.has_stereo());
        let dirty = if source.set_stereo(stereo) {
            0..source.total_frames()
        } else {
            dirty
        };
        let first = dirty.start / LIVE_BLOCK_FRAMES;
        let last = dirty
            .end
            .min(source.total_frames())
            .div_ceil(LIVE_BLOCK_FRAMES);
        // Include contributions outside the dirty interval in both boundary blocks.
        let affected = first * LIVE_BLOCK_FRAMES
            ..last
                .saturating_mul(LIVE_BLOCK_FRAMES)
                .min(source.total_frames());
        let candidates: Vec<_> = owners
            .iter()
            .map(|id| &self.owners[id])
            .filter(|owner| !intersection(&owner.coverage, &affected).is_empty())
            .collect();
        let mut relevant = Vec::with_capacity(candidates.len());
        for index in first..last {
            let start = index * LIVE_BLOCK_FRAMES;
            let frames = source
                .block_frames(index)
                .ok_or("Mix block is outside the project range")?;
            let range = start..start + frames;
            relevant.clear();
            relevant.extend(
                candidates
                    .iter()
                    .copied()
                    .filter(|owner| !intersection(&owner.coverage, &range).is_empty()),
            );
            if relevant.iter().any(|owner| {
                owner
                    .ready
                    .first_missing(intersection(&owner.coverage, &range))
                    .is_some()
            }) {
                continue;
            }
            if relevant
                .iter()
                .all(|owner| !owner.ready.has_audio(range.clone()))
            {
                source.silence(index).map_err(|error| error.to_string())?;
                continue;
            }
            let mut samples = vec![0.0; frames * LIVE_CHANNELS];
            for owner in &relevant {
                owner.ready.mix_into(&range, &mut samples, stereo);
            }
            source
                .publish(index, samples.into())
                .map_err(|error| error.to_string())?;
        }
        Ok(())
    }
}
