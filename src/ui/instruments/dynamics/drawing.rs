use crate::{
    app::App,
    model::{Automation, EntityId, GroupRef, Note, ticks},
    ui::{piano::Gesture, settings::EraseBehavior, timeline::beat_at},
};
use eframe::egui::*;
use serde_json::json;

pub struct DynamicsStroke {
    reference: GroupRef,
    track: EntityId,
    button: PointerButton,
    erase: Option<EraseBehavior>,
    last: (i64, f32),
    frame: u64,
}

pub(super) fn curve(note: &Note) -> Option<Automation> {
    let data = note.extra.get("dynamics")?;
    serde_json::from_value::<Automation>(data.clone())
        .ok()
        .filter(|c| c.validate().is_ok())
}

// Instrument X 1.1.0, 0x10a1000. The note level and the relative curve
// share the same vertical scale. The project stores offsets in quarter units.
pub(super) fn paint(
    p: &Painter,
    rect: Rect,
    left: f32,
    right: f32,
    note: &Note,
    base: f32,
    color: Color32,
) {
    let y = |v: f32| rect.bottom() - rect.height() * v.clamp(0.0, 1.0);
    let stroke = Stroke::new(1.0, color);
    let Some(curve) = curve(note).filter(|c| c.points.len() > 1 && right > left) else {
        p.line_segment([pos2(left, y(base)), pos2(right, y(base))], stroke);
        return;
    };
    let start = left.max(rect.left());
    let end = right.min(rect.right());
    let steps = (end - start).ceil().max(1.0) as usize;
    let points = (0..=steps)
        .map(|i| {
            let x = lerp(start..=end, i as f32 / steps as f32);
            let t = (f64::from((x - left) / (right - left)) * note.duration as f64).round() as i64;
            pos2(x, y(base + curve.sample_handled(t, 0.0) * 0.25))
        })
        .collect();
    p.add(Shape::line(points, stroke));
}

pub(super) fn interaction(app: &mut App, ui: &Ui, response: &Response, canvas: Rect, values: Rect) {
    if !ui.is_enabled() || !ui.input(|i| i.focused) || values.height() <= 0.0 {
        return;
    }
    if response.hovered() || response.dragged() {
        super::super::lanes::pencil_cursor(app, ui);
    }
    let Some(reference) = app.editor.active_ref().cloned() else {
        return;
    };
    let sample = |app: &App, pos: Pos2| {
        let time =
            ticks(beat_at(canvas, &app.view.piano, pos.x)).saturating_sub(reference.blick_offset);
        let level = ((values.bottom() - pos.y) / values.height()).clamp(0.0, 1.0);
        (time, level)
    };
    let frame = ui.ctx().cumulative_frame_nr();
    if app.gesture.is_none()
        && !app.editor.is_editing()
        && let Some((button, pos)) = crate::ui::graph_surface::pencil_press(ui, response, canvas)
    {
        app.dynamics_selection = Default::default();
        app.editor.track_focus = false;
        app.editor.begin(crate::i18n::t("Dynamics"));
        let stroke = DynamicsStroke {
            reference: reference.clone(),
            track: app.editor.track,
            button,
            erase: (app.piano_tool.erasing()
                || button == PointerButton::Secondary && super::super::lanes::pencil_selected(app))
            .then_some(app.preferences.editor.parameter_erase),
            last: sample(app, pos),
            frame,
        };
        apply(app, &stroke, stroke.last);
        app.gesture = Some(Gesture::Dynamics(Box::new(stroke)));
    }
    if !matches!(app.gesture, Some(Gesture::Dynamics(_))) {
        return;
    }
    let Some(Gesture::Dynamics(mut stroke)) = app.gesture.take() else {
        unreachable!()
    };
    if stroke.reference != reference || stroke.track != app.editor.track {
        app.editor.cancel();
        return;
    }
    let positions = crate::ui::graph_surface::stroke_positions(ui, stroke.button);
    for pos in positions {
        let next = sample(app, pos);
        if next != stroke.last {
            apply(app, &stroke, next);
            stroke.last = next;
        }
    }
    stroke.frame = frame;
    app.gesture = Some(Gesture::Dynamics(stroke));
}

pub fn end_frame(app: &mut App, ctx: &Context) {
    let Some(Gesture::Dynamics(stroke)) = &app.gesture else {
        return;
    };
    if stroke.frame != ctx.cumulative_frame_nr()
        || !ctx.input(|i| i.focused)
        || app.editor.active_ref() != Some(&stroke.reference)
        || app.editor.track != stroke.track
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

// 0x10a3b55 clips each mouse segment to every intersecting note and
// interpolates both endpoints, including notes crossed between input events.
fn apply(app: &mut App, stroke: &DynamicsStroke, next: (i64, f32)) {
    let (from, to) = if stroke.last.0 <= next.0 {
        (stroke.last, next)
    } else {
        (next, stroke.last)
    };
    let level = |time: i64| {
        if from.0 == to.0 {
            return next.1;
        }
        let fraction = time.abs_diff(from.0) as f64 / to.0.abs_diff(from.0) as f64;
        (f64::from(from.1) + fraction * f64::from(to.1 - from.1)) as f32
    };
    let Some(group) = app.editor.group() else {
        return;
    };
    let changes: Vec<_> = group
        .notes
        .iter()
        .enumerate()
        .filter_map(|(index, note)| {
            let left = from.0.max(note.onset);
            let right = to.0.min(note.onset.saturating_add(note.duration));
            if note.muted() || left > right {
                return None;
            }
            Some((
                index,
                super::value(app, stroke.reference.id, note),
                (left - note.onset, level(left)),
                (right - note.onset, level(right)),
            ))
        })
        .collect();
    let Some(group) = app.editor.group_mut() else {
        return;
    };
    for (index, base, left, right) in changes {
        update_note(&mut group.notes[index], base, left, right, stroke.erase);
    }
}

// 0x10a4290 treats time zero as the base dynamic. Rebase untouched
// points when the onset changes so their audible levels stay fixed.
pub(super) fn update_note(
    note: &mut Note,
    mut base: f32,
    left: (i64, f32),
    right: (i64, f32),
    erase: Option<EraseBehavior>,
) {
    let mut data = curve(note).unwrap_or_else(|| Automation {
        mode: "linear".into(),
        ..Default::default()
    });
    if left.0 == 0 {
        if erase.is_some() {
            note.attributes.remove("dynamic");
        } else {
            for (time, value) in &mut data.points {
                if *time > 0 {
                    *value += f64::from(base - left.1) * 4.0;
                }
            }
            base = left.1;
            note.attributes.insert("dynamic".into(), json!(base));
        }
    }
    if right.0 > 0 {
        data.points.retain(|&(t, _)| t < left.0 || t > right.0);
        if !matches!(erase, Some(EraseBehavior::RemovePoints)) {
            if erase.is_none() {
                note.attributes.insert("dynamic".into(), json!(base));
            }
            if left.0 == 0 || data.points.first().is_none_or(|p| p.0 > 0) {
                data.insert(0, 0.0);
            }
            for (time, value) in [left, right] {
                if time > 0 {
                    let offset = if erase.is_some() {
                        0.0
                    } else {
                        f64::from(value - base) * 4.0
                    };
                    data.insert(time, offset);
                }
            }
        }
    }
    if data.points.len() < 2 {
        note.extra.remove("dynamics");
    } else {
        note.extra.insert("dynamics".into(), json!(data));
    }
}
