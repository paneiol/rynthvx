use super::{Gesture, Tool, scene::SceneGroup};
use crate::{app::App, model::EntityId, ui::instruments::lanes};
use eframe::egui::*;

pub struct Stroke {
    reference: EntityId,
    track: EntityId,
    last: Pos2,
    button: PointerButton,
    frame: u64,
}

pub(super) fn interaction(
    app: &mut App,
    ui: &Ui,
    response: &Response,
    canvas: Rect,
    groups: &[SceneGroup],
) {
    if response.hovered() || response.dragged() {
        lanes::pencil_cursor(app, ui);
    }
    let frame = ui.ctx().cumulative_frame_nr();
    let mut press = None;
    if app.gesture.is_none()
        && !app.editor.is_editing()
        && let Some((button, pos)) = crate::ui::graph_surface::pencil_press(ui, response, canvas)
        && let Some(reference) = super::scene::hit_note(app, groups, canvas, pos)
            .map(|(reference, _)| reference.id)
            .or(app.editor.reference)
    {
        press = Some(pos);
        // Vocal tracks can show several groups at once. Start the stroke in
        // the group actually hit, rather than only the previously active one.
        app.editor.select_reference(app.editor.track, reference);
        app.editor.begin(crate::i18n::t("Delete Note"));
        app.gesture = Some(Gesture::NoteErase(Stroke {
            reference,
            track: app.editor.track,
            last: pos,
            button,
            frame,
        }));
    }
    let Some(Gesture::NoteErase(stroke)) = &app.gesture else {
        return;
    };
    let Some(group) = groups.iter().find(|g| g.reference.id == stroke.reference) else {
        return;
    };
    if app.editor.reference != Some(stroke.reference) || app.editor.track != stroke.track {
        return;
    }
    let mut last = stroke.last;
    let mut removed = std::collections::HashSet::new();
    for pos in press
        .into_iter()
        .chain(crate::ui::graph_surface::stroke_positions(
            ui,
            stroke.button,
        ))
    {
        for note in &group.notes {
            let rect = super::canvas::note_rect(
                note,
                group.reference.blick_offset,
                group.reference.pitch_offset,
                canvas,
                app,
            )
            .intersect(canvas);
            if rect.is_positive()
                && (rect.contains(last)
                    || rect.contains(pos)
                    || last != pos
                        && rect.intersects_ray(last, pos - last)
                        && rect.intersects(Rect::from_two_pos(last, pos)))
            {
                removed.insert(note.id);
            }
        }
        last = pos;
    }
    if !removed.is_empty() {
        if let Some(group) = app.editor.group_mut() {
            group.notes.retain(|n| !removed.contains(&n.id));
        }
        app.editor.selected.retain(|id| !removed.contains(id));
    }
    if let Some(Gesture::NoteErase(stroke)) = &mut app.gesture {
        stroke.last = last;
        stroke.frame = frame;
    }
}

pub(super) fn end_frame(app: &mut App, ctx: &Context) {
    let Some(Gesture::NoteErase(stroke)) = &app.gesture else {
        return;
    };
    if stroke.frame != ctx.cumulative_frame_nr()
        || !ctx.input(|i| i.focused)
        || app.editor.reference != Some(stroke.reference)
        || app.editor.track != stroke.track
        || app.piano_tool != Tool::NoteErase
    {
        app.editor.cancel();
    } else if !ctx.input(|i| i.pointer.button_down(stroke.button)) {
        app.editor.finish();
    } else {
        return;
    }
    app.gesture = None;
    ctx.stop_dragging();
}
