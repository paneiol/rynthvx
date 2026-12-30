use crate::{app::App, model::beats, ui::{group_geometry::visible_note_rect, state::ViewState}};
use eframe::egui::{Id, Rect, Ui};

/// Keep the selected group discoverable when a short piano panel opens or resizes.
pub(super) fn reveal_after_layout_change(app: &mut App, ui: &Ui, canvas: Rect) {
    let key = (app.editor.track, app.editor.reference, canvas.height());
    let id = Id::new("piano-note-reveal-layout");
    let previous = ui.ctx().data_mut(|data| {
        let previous = data.get_temp::<(u64, Option<u64>, f32)>(id);
        data.insert_temp(id, key);
        previous
    });
    if previous == Some(key) || app.gesture.is_some() || app.group_gesture.is_some()
        || app.view_pan.is_active()
    {
        return;
    }
    let Some(reference) = app.editor.active_ref() else { return; };
    let visible_notes: Vec<_> = app.editor.notes().iter().filter_map(|note| {
        let (begin, end) = reference.note_range(note)?;
        let left = crate::model::beats(begin);
        let right = crate::model::beats(end);
        let view_end = app.view.piano.start + f64::from(canvas.width() / app.view.piano.beat_width);
        (right > app.view.piano.start && left < view_end).then_some(note)
    }).collect();
    if visible_notes.iter().any(|note| visible_note_rect(note, reference, canvas,
        &app.view.piano, app.view.top_pitch, app.view.row_height).is_some())
    {
        return;
    }
    if let Some(note) = visible_notes.first() {
        let rows = canvas.height() / app.view.row_height;
        let padding = ((rows - 1.0) * 0.5).clamp(0.0, 9.0);
        app.view.top_pitch = (note.pitch as f32 + reference.pitch_offset as f32 + padding).clamp(12.0, 127.0);
    }
}

/// Reveal a newly focused lyric (or phoneme) editor before laying out its text box.
/// The same path handles advancing by Tab/Space as well as Shift+Tab.
pub(super) fn reveal_lyric_focus(app: &mut App, canvas: Rect) {
    let Some(edit) = app.lyric.as_ref().filter(|edit| edit.focus) else { return; };
    let Some(reference) = app.editor.active_ref() else { return; };
    let Some(note) = app.editor.notes().iter().find(|note| note.id == edit.id) else { return; };
    let Some((start, end)) = reference.note_range(note) else { return; };
    reveal_lyric_bounds(
        &mut app.view,
        canvas,
        beats(start),
        beats(end),
        (note.pitch + reference.pitch_offset) as f32,
        edit.phonemes,
    );
}

fn reveal_lyric_bounds(
    view: &mut ViewState,
    canvas: Rect,
    start: f64,
    end: f64,
    pitch: f32,
    phonemes: bool,
) {
    let width = f64::from(canvas.width() / view.piano.beat_width);
    let rows = canvas.height() / view.row_height;
    if width <= 0.0 || rows <= 0.0 {
        return;
    }
    // Leave enough room to type before reaching the right scrollbar. Long
    // notes cannot fit completely, so keep their leading text edge visible.
    let padding = (16.0 / f64::from(view.piano.beat_width)).min(width * 0.25);
    let right = end.min(start + width - 2.0 * padding) + padding;
    if start < view.piano.start {
        view.piano.start = (start - padding).max(view.piano.min_start);
    } else if right > view.piano.start + width {
        view.piano.start = (right - width).max(view.piano.min_start);
    }

    // The official editor also reveals the pitch around the destination.
    // Phoneme text sits one row above its note.
    let upper = pitch + if phonemes { 1.0 } else { 0.0 };
    let padding = ((rows - 1.0) * 0.5).clamp(0.0, 1.0);
    if upper > view.top_pitch {
        view.top_pitch = upper + padding;
    } else if pitch - 1.0 < view.top_pitch - rows {
        view.top_pitch = pitch - 1.0 + rows - padding;
    }
    super::zoom::clamp_view(view, canvas.height());
}

#[cfg(test)]
mod tests {
    use super::*;
    use eframe::egui::{pos2, vec2};

    #[test]
    fn lyric_focus_reveals_next_and_previous_without_recentring_visible_notes() {
        let mut view = ViewState::default();
        view.piano.start = 4.0;
        view.piano.min_start = -2.0;
        view.piano.beat_width = 100.0;
        view.top_pitch = 72.0;
        view.row_height = 20.0;
        let canvas = Rect::from_min_size(pos2(0.0, 0.0), vec2(400.0, 200.0));
        reveal_lyric_bounds(&mut view, canvas, 5.0, 6.0, 68.0, false);
        assert_eq!(view.piano.start, 4.0);
        assert_eq!(view.top_pitch, 72.0);

        reveal_lyric_bounds(&mut view, canvas, 8.0, 9.0, 75.0, false);
        assert!(view.piano.start < 8.0);
        assert!(view.piano.start + 4.0 > 9.0);
        assert!(view.top_pitch >= 75.0);

        reveal_lyric_bounds(&mut view, canvas, -2.0, -1.0, 60.0, true);
        assert_eq!(view.piano.start, -2.0);
        assert!(view.top_pitch >= 61.0);
        assert!(view.top_pitch - 10.0 <= 59.0);

        reveal_lyric_bounds(&mut view, canvas, 10.0, 30.0, 60.0, false);
        assert!(view.piano.start < 10.0);
        assert!(view.piano.start + 4.0 > 10.0);
    }
}
