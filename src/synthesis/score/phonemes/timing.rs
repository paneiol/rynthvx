use crate::synthesis::{
    score::{FRAME_SECONDS, PreparedPhrase},
    stages::duration::DurationResult,
    voice::{Result, VoiceError},
};

pub fn apply(phrase: &PreparedPhrase, duration: &mut DurationResult) -> Result<()> {
    duration.natural_frames = duration
        .durations
        .iter()
        .map(|phone| phone.frames)
        .collect();
    if !phrase
        .phoneme_controls
        .values()
        .any(|control| control.onset_seconds.is_some())
    {
        return Ok(());
    }
    let mut boundaries = Vec::with_capacity(duration.durations.len() + 1);
    boundaries.push(0_usize);
    for phone in &duration.durations {
        let end = boundaries
            .last()
            .copied()
            .unwrap_or(0)
            .checked_add(phone.frames)
            .filter(|value| *value <= i32::MAX as usize)
            .ok_or_else(|| VoiceError::new("Phoneme timing exceeds the model clock"))?;
        boundaries.push(end);
    }
    let offsets = duration.durations.iter().map(|phone| {
        phrase.phone_sources[phone.record_index][phone.phone_index]
            .and_then(|source| phrase.phoneme_controls.get(&source))
            .and_then(|control| control.onset_seconds)
    });
    if !place_boundaries(&mut boundaries, phrase.start_seconds, offsets)? {
        return Ok(());
    }
    for (phone, pair) in duration.durations.iter_mut().zip(boundaries.windows(2)) {
        phone.frames = pair[1] - pair[0];
        phone.duration_seconds = phone.frames as f64 * FRAME_SECONDS;
    }
    Ok(())
}

/// Use the same fixed phrase clock for live previews and synthesis. An edit
/// can outlive its original context after splitting a group or changing tempo.
pub(crate) fn place_boundaries(
    boundaries: &mut [usize],
    origin: f64,
    offsets: impl Iterator<Item = Option<f64>>,
) -> Result<bool> {
    let total = *boundaries.last().unwrap_or(&0);
    let mut anchors = vec![(0_usize, 0_usize)];
    for (index, specified) in offsets.enumerate() {
        let Some(seconds) = specified else { continue };
        let position = (seconds - origin) / FRAME_SECONDS;
        if !position.is_finite() {
            return Err(VoiceError::new("Invalid phoneme boundary time"));
        }
        // Compare on the frame grid, allowing sub-frame roundoff at either
        // edge. Ignore only the stale override, retaining its natural timing
        // and the saved edit for contexts where it fits again.
        let frame = (position + f64::from_bits(0x3fdf_ffff_ffff_ffff)).floor();
        if frame < 0.0 || frame > total as f64 {
            continue;
        }
        let frame = frame as usize;
        let &(previous_index, previous_frame) = anchors.last().expect("initial anchor");
        if frame < previous_frame || (index == previous_index && frame != previous_frame) {
            return Err(VoiceError::new(
                "Manual phoneme boundaries are out of order",
            ));
        }
        if index != previous_index {
            anchors.push((index, frame));
        }
    }
    if anchors.len() == 1 {
        return Ok(false);
    }
    anchors.push((boundaries.len() - 1, total));
    for pair in anchors.windows(2) {
        let (start_index, start_frame) = pair[0];
        let (end_index, end_frame) = pair[1];
        // Natural boundaries are already ordered. Clipping free boundaries to
        // their fixed neighbors is the smallest change that preserves order.
        // A forced early onset can shorten earlier phones, including to zero;
        // it must not silently move the requested onset or lengthen the phrase.
        boundaries[start_index] = start_frame;
        for boundary in &mut boundaries[start_index + 1..end_index] {
            *boundary = (*boundary).clamp(start_frame, end_frame);
        }
        boundaries[end_index] = end_frame;
    }
    Ok(true)
}
