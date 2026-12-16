use crate::{model::Note, synthesis::{plan::{NoteInput, OwnerInput}, rendered::{PhonemeTrack, RenderedPhone}}};
use std::{borrow::Cow, collections::HashMap};

pub(super) fn phones<'a>(
    notes: &HashMap<u64, &Note>,
    originals: &HashMap<u64, &NoteInput>,
    input: &OwnerInput,
    track: &'a PhonemeTrack,
    r2_std: bool,
) -> Cow<'a, [RenderedPhone]> {
    let changed = originals.iter().any(|(id, old)| notes.get(id).is_some_and(|now|
        now.attributes.get("phonemes") != old.attributes.get("phonemes")));
    if !changed || originals.iter().any(|(id, old)| !notes.get(id).is_some_and(|now|
        now.onset==old.onset.0 && now.duration==old.duration && now.lyrics==old.lyrics && now.phonemes==old.phonemes))
    {
        return Cow::Borrowed(&track.0);
    }
    let mut phones = track.0.to_vec();
    for phone in &mut phones {phone.start_seconds=phone.predicted_start_seconds;phone.end_seconds=phone.predicted_end_seconds;}
    let model_origin=phones.first().map_or(0.0,|p|p.start_seconds);
    let mut offsets = vec![None; phones.len()];
    let strength_offset=input.voice.instance_options.get("voice")
        .and_then(|v|v.get("consonantStrength")).and_then(serde_json::Value::as_f64).unwrap_or(0.0) as f32;
    for index in 0..phones.len() {
        let Some(source)=phones[index].source else {continue;};
        let Some(current)=notes.get(&source.note_id) else {continue;};
        let Some(original)=originals.get(&source.note_id) else {continue;};
        if current.onset!=original.onset.0 || current.duration!=original.duration
            || current.lyrics!=original.lyrics || current.phonemes!=original.phonemes {continue;}
        let now=current.attributes.get("phonemes");
        let row=now.and_then(|v|v.as_array()).and_then(|a|a.get(source.phone_index));
        let read=|key:&str|row.and_then(|v|v.get(key)).and_then(serde_json::Value::as_f64);
        if r2_std {
            phones[index].strength = read("strength").unwrap_or(0.0) as f32;
            if index > 0 && let Some(offset) = read("leftOffset") {
                let onset = input.tempo.seconds_at(crate::synthesis::plan::GlobalBlick(
                    current.onset + input.content_offset.0,
                ));
                let edge = crate::synthesis::r2_std::edited_boundary(
                    phones[index - 1].start_seconds, phones[index].end_seconds, onset + offset,
                );
                phones[index - 1].end_seconds = edge;
                phones[index].start_seconds = edge;
            }
            continue;
        }
        phones[index].strength=read("strength").unwrap_or(if row.is_some(){1.0}else{0.0}) as f32;
        phones[index].boundary_position=read("position").unwrap_or(phones[index].predicted_position).clamp(0.0,1.0);
        if let Some(predicted)=phones[index].predicted_activity {
            let specified=read("activity");
            phones[index].boundary_strength=if specified.is_none() && strength_offset==0.0 {predicted}
                else {f64::from(((specified.unwrap_or(predicted)+f64::from(strength_offset)) as f32).clamp(0.0,1.0))};
        }
        if index > 0 && let Some(offset) = read("leftOffset") {
            let origin = input.tempo.seconds_at(crate::synthesis::plan::GlobalBlick(
                current.onset + input.content_offset.0,
            ));
            offsets[index] = Some(origin + f64::from(offset as f32));
        }
    }
    if !r2_std && offsets.iter().any(Option::is_some) {
        use crate::synthesis::score::{FRAME_SECONDS, phonemes::place_boundaries};
        let mut boundaries = Vec::with_capacity(phones.len() + 1);
        boundaries.push(0);
        boundaries.extend(phones.iter().map(|phone| {
            ((phone.predicted_end_seconds - model_origin) / FRAME_SECONDS).round() as usize
        }));
        if let Ok(true) = place_boundaries(&mut boundaries, model_origin, offsets.into_iter()) {
            for (phone, pair) in phones.iter_mut().zip(boundaries.windows(2)) {
                phone.start_seconds = model_origin + pair[0] as f64 * FRAME_SECONDS;
                phone.end_seconds = model_origin + pair[1] as f64 * FRAME_SECONDS;
            }
        }
    }
    Cow::Owned(phones)
}
