use crate::{
    app::App,
    model::beats,
    ui::{theme::*, timeline},
};
use eframe::egui::*;
mod edit;
pub use edit::{Selection, active, clear, delete, select_all};
mod drawing;
pub use drawing::{DynamicsStroke, end_frame};
fn value(app: &App, reference: crate::model::EntityId, note: &crate::model::Note) -> f32 {
    super::smart::dynamic(app, reference, note)
}
pub(crate) fn finish_released(app: &mut App, ctx: &Context) {
    edit::finish_released(app, ctx);
}
pub fn show(app: &mut App, ui: &mut Ui) {
    let r = ui.max_rect();
    let (canvas, response) = crate::ui::graph_surface::canvas(
        ui,
        r,
        None,
        "dynamics-canvas",
        if app.view_pan.tool { Sense::hover() } else { Sense::click_and_drag() },
    );
    timeline::scroll(
        ui,
        &response,
        canvas,
        &mut app.view.piano,
        10.0..=500.0,
        &app.preferences.editor,
    );
    let pan = app.view_pan.drag(
        ui,
        crate::ui::view_pan::Target::InstrumentDynamics,
        canvas,
        app.gesture.is_none() && app.group_gesture.is_none(),
    );
    app.view.piano.start = (app.view.piano.start
        - f64::from(pan.x) / f64::from(app.view.piano.beat_width))
    .max(app.view.piano.min_start);
    // Instrument X 0x10a6a50 selects the closest printed marking
    // to each evenly spaced target, depending on the lane height.
    let values = canvas.shrink2(vec2(0.0, 5.0));
    let markings = [
        ("ppp", 0.075_f32),
        ("pp", 0.2),
        ("p", 0.3),
        ("mp", 0.4),
        ("mf", 0.5),
        ("f", 0.625),
        ("ff", 0.775),
        ("fff", 0.925),
    ];
    let count = (((canvas.height() - 20.) / 80.).round().max(1.) as usize * 2 + 1).min(8);
    let mut printed = [false; 8];
    for i in 0..count {
        let target = 0.075 + 0.85 * i as f32 / (count - 1) as f32;
        let index = (0..8)
            .min_by(|&a, &b| {
                (markings[a].1 - target)
                    .abs()
                    .total_cmp(&(markings[b].1 - target).abs())
            })
            .unwrap();
        if printed[index] {
            continue;
        }
        printed[index] = true;
        let (label, level) = markings[index];
        let y = values.bottom() - values.height() * level;
        ui.painter().text(
            pos2(r.left() + 8., y),
            Align2::LEFT_CENTER,
            label,
            FontId::proportional(16.),
            MUTED(),
        );
        ui.painter()
            .hline(canvas.x_range(), y, Stroke::new(0.5, GRID()));
    }
    timeline::grid(
        ui,
        canvas,
        &app.view.piano,
        &app.editor.project.time,
        app.view.step(),
    );
    let p = ui
        .painter()
        .with_clip_rect(canvas.intersect(ui.clip_rect()));

    let drawing = super::lanes::drawing(app, ui);
    if response.hovered() || response.dragged() {
        crate::ui::status_bar::target(ui, crate::ui::status_bar::Target::Dynamics { drawing });
    }
    if drawing {
        drawing::interaction(app, ui, &response, canvas, values);
    }
    let colors = crate::ui::track_color::TrackColors::new(app.editor.current_track());
    let pointer = ui.input(|i| i.pointer.press_origin().or(i.pointer.hover_pos()));
    let mut targets = Vec::new();
    let hover = ui.ctx().pointer_hover_pos();
    let mut coordinate = None;
    let mut hit = None;
    let mut nearest = 7.0;
    let selected = edit::active(app);
    for reference in app.editor.current_track().visible_references() {
        let Some(group) = app.editor.project.group(&reference.group_id) else {
            continue;
        };
        let active = app.editor.reference == Some(reference.id);
        let color = if active {
            colors.accent
        } else {
            colors.inactive
        };
        for note in group.notes.iter().filter(|n| !n.muted()) {
            let onset = note.onset.saturating_add(reference.blick_offset);
            let x =
                |tick| timeline::x_at(canvas, &app.view.piano, beats(onset.saturating_add(tick)));
            let (left, right) = (x(0), x(note.duration));
            if right < canvas.left() || left > canvas.right() {
                continue;
            }
            let base = value(app, reference.id, note);
            drawing::paint(&p, values, left, right, note, base, color);
            if drawing && app.preferences.editor.hide_points_freehand {
                continue;
            }
            let curve = drawing::curve(note);
            let points = curve
                .iter()
                .flat_map(|c| &c.points)
                .filter(|p| p.0 > 0)
                .map(|&(time, offset)| (time, (base + offset as f32 * 0.25).clamp(0., 1.)));
            for (tick, level) in std::iter::once((0, base)).chain(points) {
                let key = (note.id, tick);
                let at = pos2(x(tick), values.bottom() - values.height() * level);
                let chosen = active
                    && if tick == 0 {
                        app.editor.selected.contains(&note.id)
                    } else {
                        selected && app.dynamics_selection.points.contains(&key)
                    };
                p.circle_filled(
                    at,
                    if chosen { 4. } else { 3. },
                    if chosen { Color32::WHITE } else { color },
                );
                if !active || drawing {
                    continue;
                }
                targets.push((key, at));
                if let Some(pos) = pointer.filter(|pos| canvas.contains(*pos)) {
                    let distance = at.distance(pos);
                    if distance < nearest {
                        nearest = distance;
                        hit = Some(key);
                    }
                }
                if hover.is_some_and(|pos| canvas.contains(pos) && at.distance(pos) < 7.) {
                    coordinate = Some((
                        key,
                        at,
                        [beats(onset.saturating_add(tick)), f64::from(level)],
                    ));
                }
            }
        }
    }
    if !drawing {
        edit::update(app, ui, &response, values, &targets, hit);
        if app.preferences.graph_coordinate_entry && !app.editor.is_editing() {
            let scope =
                response
                    .id
                    .with((app.editor.track, app.editor.reference, app.editor.revision));
            crate::ui::graph_points::edit(
                ui,
                scope,
                coordinate,
                [crate::i18n::t("Beat"), "Y"],
                false,
                |&key, old, next| {
                    if !(0.0..=1.0).contains(&next[1]) {
                        return false;
                    }
                    if old != next {
                        edit::insert(app, key, next[1] as f32);
                    }
                    true
                },
            );
        }
    }
    timeline::playhead_line(ui, canvas, &app.view.piano, app.editor.transport.position);
}
