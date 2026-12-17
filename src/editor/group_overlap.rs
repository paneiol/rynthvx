use crate::model::{EntityId, GroupRef, Track};

pub(crate) fn resolve(track: &mut Track, moved: EntityId, minimum: i64, members: &[(usize, GroupRef)]) {
    let Some(reference) = track.groups.iter().find(|reference| reference.id == moved) else {
        return;
    };
    let begin = reference.blick_absolute_begin;
    let end = reference.visible_end();
    track.groups.retain_mut(|neighbor| {
        if members.iter().any(|(_, member)| member.id == neighbor.id)
            || neighbor.visible_end() <= begin
            || neighbor.blick_absolute_begin >= end
        {
            return true;
        }
        if neighbor.blick_absolute_begin < begin {
            neighbor.blick_absolute_end = begin;
        } else {
            neighbor.blick_absolute_begin = end;
        }
        neighbor
            .visible_end()
            .saturating_sub(neighbor.blick_absolute_begin)
            >= minimum
    });
}
