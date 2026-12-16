use super::drawing::{curve, update_note};
use crate::{
    app::App,
    model::{EntityId, Note, ticks},
    ui::timeline::beat_at,
};
use eframe::egui::*;
use std::collections::BTreeSet;

pub(super) type Key = (EntityId, i64);
#[derive(Default)]
pub struct Selection {
    owner: Option<(EntityId, EntityId)>,
    pub points: BTreeSet<Key>,
    bounds: Option<Rect>,
    drag: Option<Drag>,
}

enum Drag {
    Area {
        origin: Pos2,
        points: BTreeSet<Key>,
        notes: BTreeSet<EntityId>,
    },
    Move {
        origin: Pos2,
        points: BTreeSet<Key>,
        originals: Vec<(Note, f32)>,
    },
}

pub fn active(app: &App) -> bool {
    app.editor.current_track().is_instrument()
        && !app.editor.track_focus
        && !app.editor.group_focus
        && app.view.instrument_lanes.active == Some(super::super::lanes::Kind::Dynamics)
        && app.editor.reference.is_some()
        && app.dynamics_selection.owner == app.editor.reference.map(|r| (app.editor.track, r))
}

pub fn clear(app: &mut App) {
    finish(app, true);
    app.dynamics_selection = Selection::default();
    app.editor.selected.clear();
}

pub fn select_all(app: &mut App) {
    if app.dynamics_selection.drag.is_some() {
        return;
    }
    let Some(group) = app.editor.group() else {
        return;
    };
    let mut notes = BTreeSet::new();
    let mut points = BTreeSet::new();
    for n in group.notes.iter().filter(|n| !n.muted()) {
        notes.insert(n.id);
        if let Some(c) = curve(n) {
            points.extend(
                c.points
                    .into_iter()
                    .filter(|p| p.0 > 0)
                    .map(|p| (n.id, p.0)),
            );
        }
    }
    app.editor.selected = notes;
    app.dynamics_selection.points = points;
}

// 0x10a4bf0 resets selected levels to prediction without deleting notes.
pub fn delete(app: &mut App) {
    if app.editor.is_editing() {
        return;
    }
    let notes = app.editor.selected.clone();
    let points = std::mem::take(&mut app.dynamics_selection.points);
    app.editor.begin(crate::i18n::t("Dynamics"));
    if let Some(group) = app.editor.group_mut() {
        for n in &mut group.notes {
            if notes.contains(&n.id) {
                n.attributes.remove("dynamic");
                n.extra.remove("dynamics");
            } else if points.range((n.id, 1)..=(n.id, i64::MAX)).next().is_some()
                && let Some(mut c) = curve(n)
            {
                c.points.retain(|p| !points.contains(&(n.id, p.0)));
                if c.points.len() < 2 {
                    n.extra.remove("dynamics");
                } else {
                    n.extra.insert("dynamics".into(), serde_json::json!(c));
                }
            }
        }
    }
    app.editor.finish();
}

pub(super) fn finish_released(app: &mut App, ctx: &Context) {
    let cancel = !active(app)
        || !ctx.input(|i| i.focused)
        || ctx.input(|i| i.key_pressed(eframe::egui::Key::Escape));
    if cancel || !ctx.input(|i| i.pointer.primary_down()) {
        finish(app, cancel);
    }
    if cancel
        || ctx.input(|i| i.pointer.any_pressed())
            && !app
                .dynamics_selection
                .bounds
                .is_some_and(|r| ctx.pointer_hover_pos().is_some_and(|p| r.contains(p)))
    {
        if app.dynamics_selection.drag.is_none() {
            app.dynamics_selection = Selection::default();
        }
    }
}

fn finish(app: &mut App, cancel: bool) {
    if let Some(Drag::Move { points, .. }) = app.dynamics_selection.drag.take() {
        if cancel {
            app.editor.cancel();
            app.dynamics_selection.points = points;
        } else {
            app.editor.finish();
        }
    }
}

fn choose(app: &mut App, key: Key, add: bool) {
    if !add {
        app.editor.selected.clear();
        app.dynamics_selection.points.clear();
    }
    if key.1 == 0 {
        app.editor.selected.insert(key.0);
    } else {
        app.dynamics_selection.points.insert(key);
    }
}

pub(super) fn insert(app: &mut App, key: Key, level: f32) {
    let Some(reference) = app.editor.reference else {
        return;
    };
    let Some(note) = app
        .editor
        .group()
        .and_then(|g| g.notes.iter().find(|n| n.id == key.0))
    else {
        return;
    };
    if !(0..=note.duration).contains(&key.1) {
        return;
    }
    let base = super::value(app, reference, note);
    app.editor.begin(crate::i18n::t("Dynamics"));
    if let Some(note) = app
        .editor
        .group_mut()
        .and_then(|g| g.notes.iter_mut().find(|n| n.id == key.0))
    {
        update_note(note, base, (key.1, level), (key.1, level), None);
    }
    app.editor.finish();
    choose(app, key, false);
}

pub(super) fn update(
    app: &mut App,
    ui: &Ui,
    response: &Response,
    canvas: Rect,
    targets: &[(Key, Pos2)],
    hit: Option<Key>,
) {
    let Some(reference) = app.editor.active_ref().cloned() else {
        return;
    };
    app.dynamics_selection.bounds = Some(response.rect);
    let pressed = response.clicked()
        || response.double_clicked()
        || response.drag_started_by(PointerButton::Primary);
    if pressed
        && !app.editor.is_editing()
        && app.gesture.is_none()
        && let Some(pos) = response.interact_pointer_pos()
    {
        app.editor.track_focus = false;
        app.editor.group_focus = false;
        app.dynamics_selection.owner = Some((app.editor.track, reference.id));
        let origin = ui.input(|i| i.pointer.press_origin()).unwrap_or(pos);
        let add = ui.input(|i| i.modifiers.shift);
        if response.double_clicked() {
            if let Some((id, 0)) = hit {
                choose(app, (id, 0), false);
                delete(app);
            } else if hit.is_none() {
                let tick = ticks(beat_at(canvas, &app.view.piano, pos.x))
                    .saturating_sub(reference.blick_offset);
                if let Some(n) = app.editor.group().and_then(|g| {
                    g.notes.iter().find(|n| {
                        !n.muted()
                            && n.duration > crate::model::QUARTER / 64
                            && tick > n.onset
                            && tick <= n.onset.saturating_add(n.duration)
                    })
                }) {
                    insert(
                        app,
                        (n.id, (tick - n.onset).max(crate::model::QUARTER / 64)),
                        ((canvas.bottom() - pos.y) / canvas.height()).clamp(0., 1.),
                    );
                }
            }
            return;
        }
        if let Some(key) = hit {
            let selected = if key.1 == 0 {
                app.editor.selected.contains(&key.0)
            } else {
                app.dynamics_selection.points.contains(&key)
            };
            if !selected {
                choose(app, key, add);
            }
            if response.drag_started() {
                let points = app.dynamics_selection.points.clone();
                let originals = app
                    .editor
                    .group()
                    .into_iter()
                    .flat_map(|g| &g.notes)
                    .filter(|n| {
                        app.editor.selected.contains(&n.id)
                            || points.range((n.id, 1)..=(n.id, i64::MAX)).next().is_some()
                    })
                    .map(|n| (n.clone(), super::value(app, reference.id, n)))
                    .collect();
                app.editor.begin(crate::i18n::t("Dynamics"));
                app.dynamics_selection.drag = Some(Drag::Move {
                    origin,
                    points,
                    originals,
                });
            }
        } else {
            if !add {
                app.editor.selected.clear();
                app.dynamics_selection.points.clear();
            }
            if response.drag_started() {
                app.dynamics_selection.drag = Some(Drag::Area {
                    origin,
                    points: app.dynamics_selection.points.clone(),
                    notes: app.editor.selected.clone(),
                });
            }
        }
    }
    if let Some(pos) = response.interact_pointer_pos() {
        match &app.dynamics_selection.drag {
            Some(Drag::Area {
                origin,
                points,
                notes,
            }) => {
                let area = Rect::from_two_pos(*origin, pos).intersect(response.rect);
                ui.painter()
                    .rect_filled(area, 0, Color32::from_white_alpha(25));
                ui.painter().rect_stroke(
                    area,
                    0,
                    Stroke::new(1., Color32::WHITE),
                    StrokeKind::Inside,
                );
                app.editor.selected.clone_from(notes);
                app.dynamics_selection.points.clone_from(points);
                for &(key, at) in targets {
                    if area.contains(at) {
                        if key.1 == 0 {
                            app.editor.selected.insert(key.0);
                        } else {
                            app.dynamics_selection.points.insert(key);
                        }
                    }
                }
            }
            Some(Drag::Move {
                origin,
                points,
                originals,
            }) => {
                let mut delta = pos - *origin;
                let modifiers = ui.input(|i| i.modifiers);
                match (modifiers.shift, modifiers.ctrl) {
                    (true, true) => delta *= 0.25,
                    (true, false) => delta.x = 0.,
                    (false, true) => delta.y = 0.,
                    _ => {}
                }
                let mut min_dx = i64::MIN;
                let mut max_dx = i64::MAX;
                let mut dx = ticks(f64::from(delta.x) / f64::from(app.view.piano.beat_width));
                let mut dy = -delta.y / canvas.height().max(1.);
                // 0x10a3650 computes a single legal translation for the whole selection.
                for (note, base) in originals {
                    if app.editor.selected.contains(&note.id) {
                        dy = dy.clamp(-*base, 1. - *base);
                    }
                    if let Some(data) = curve(note) {
                        for (time, offset) in data.points {
                            if !points.contains(&(note.id, time)) {
                                continue;
                            }
                            min_dx = min_dx.max(crate::model::QUARTER / 64 - time);
                            max_dx = max_dx.min(note.duration.saturating_sub(time));
                            let level = (*base + offset as f32 * 0.25).clamp(0., 1.);
                            dy = dy.clamp(-level, 1. - level);
                        }
                    }
                }
                if min_dx <= max_dx {
                    dx = dx.clamp(min_dx, max_dx);
                }
                let selected = app.editor.selected.clone();
                let mut moved = BTreeSet::new();
                if let Some(group) = app.editor.group_mut() {
                    for (original, base) in originals {
                        let Some(note) = group.notes.iter_mut().find(|n| n.id == original.id)
                        else {
                            continue;
                        };
                        *note = original.clone();
                        if dy == 0.0 && dx == 0 {
                            moved.extend(points.range((note.id, 1)..=(note.id, i64::MAX)).copied());
                            continue;
                        }
                        let level = if selected.contains(&note.id) {
                            (*base + dy).clamp(0., 1.)
                        } else {
                            *base
                        };
                        note.attributes
                            .insert("dynamic".into(), serde_json::json!(level));
                        if let Some(mut data) = curve(note) {
                            let old = data.points.clone();
                            data.points.retain(|p| !points.contains(&(note.id, p.0)));
                            for (time, offset) in old {
                                if !points.contains(&(note.id, time)) {
                                    continue;
                                }
                                let t = time.saturating_add(dx);
                                let value = (*base + offset as f32 * 0.25 + dy).clamp(0., 1.);
                                data.insert(t, f64::from(value - level) * 4.);
                                moved.insert((note.id, t));
                            }
                            note.extra
                                .insert("dynamics".into(), serde_json::json!(data));
                        }
                    }
                }
                app.dynamics_selection.points = moved;
            }
            None => {}
        }
    }
    if !ui.input(|i| i.pointer.primary_down()) && ui.input(|i| i.focused) {
        finish(app, false);
    }
}
