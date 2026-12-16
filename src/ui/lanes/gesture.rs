use super::geometry;
use crate::{
    app::App,
    model::{Automation, EntityId, GroupRef, Parameter, QUARTER, ticks},
    ui::{
        piano::Gesture,
        state::{CurveTool, Lane},
        timeline::beat_at,
    },
};
use eframe::egui::*;
use std::collections::BTreeMap;

mod freehand;

pub struct CurveGesture {
    pub lane: u64,
    reference: GroupRef,
    track: EntityId,
    parameter: Parameter,
    tool: CurveTool,
    button: PointerButton,
    erasing: bool,
    original: Automation,
    points: BTreeMap<i64, f64>,
    first: (i64, f64),
    last: (i64, f64),
    extent: (i64, i64),
    guard: i64,
    frame: u64,
}
pub(super) fn interaction(
    app: &mut App,
    ui: &Ui,
    response: &Response,
    canvas: Rect,
    lane: &Lane,
    clip: Rect,
) {
    if super::parameter_unavailable(app, &lane.foreground).is_some()
        || lane.tool == CurveTool::Point
    {
        return;
    }
    let instrument = app.editor.current_track().is_instrument();
    let press = if lane.tool == CurveTool::Pencil {
        crate::ui::graph_surface::pencil_press(ui, response, clip)
    } else {
        [PointerButton::Primary, PointerButton::Secondary]
            .into_iter()
            .find(|&button| response.drag_started_by(button))
            .zip(
                ui.input(|i| i.pointer.press_origin())
                    .filter(|p| clip.contains(*p)),
            )
    };
    if let Some((button, p)) = press
        && app.gesture.is_none()
        && !app.editor.is_editing()
        && let Some(reference) = app.editor.active_ref().cloned()
    {
        let first = sample(app, canvas, lane, &reference, p);
        let original = app
            .editor
            .group()
            .unwrap()
            .automation(&lane.foreground)
            .cloned()
            .unwrap_or_default();
        app.editor.begin(crate::i18n::t("Draw Parameter Curve"));
        app.gesture = Some(Gesture::Curve(Box::new(CurveGesture {
            lane: lane.id,
            reference,
            track: app.editor.track,
            parameter: lane.foreground.clone(),
            tool: lane.tool,
            button,
            erasing: (instrument && app.piano_tool.erasing())
                || button == PointerButton::Secondary
                    && (!instrument || crate::ui::instruments::lanes::pencil_selected(app)),
            original,
            points: BTreeMap::from([first]),
            first,
            last: first,
            extent: (first.0, first.0),
            guard: if app.preferences.snap_graph_points {
                ticks(app.view.step())
            } else if lane.tool == CurveTool::Line {
                QUARTER / 40
            } else {
                QUARTER / 64
            },
            frame: ui.ctx().cumulative_frame_nr(),
        })));
    }
    let active = matches!(&app.gesture,Some(Gesture::Curve(g)) if g.lane==lane.id);
    if !active {
        return;
    }
    let Some(Gesture::Curve(mut g)) = app.gesture.take() else {
        unreachable!()
    };
    if g.parameter != lane.foreground
        || g.track != app.editor.track
        || app.editor.active_ref() != Some(&g.reference)
    {
        app.editor.cancel();
        return;
    }
    if g.tool == CurveTool::Pencil {
        let positions = crate::ui::graph_surface::stroke_positions(ui, g.button);
        if press.is_some() {
            let first = g.first;
            freehand::push(app, &mut g, first, true);
        }
        for pos in positions {
            let point = sample(app, canvas, lane, &g.reference, pos);
            freehand::push(app, &mut g, point, false);
        }
    } else if let Some(pos) = response.interact_pointer_pos() {
        let point = sample(app, canvas, lane, &g.reference, pos);
        g.points.clear();
        g.points.insert(g.first.0, g.first.1);
        g.points.insert(point.0, point.1);
        apply(app, &g);
    }
    g.frame = ui.ctx().cumulative_frame_nr();
    app.gesture = Some(Gesture::Curve(g));
    if matches!(&app.gesture, Some(Gesture::Curve(g)) if response.drag_stopped_by(g.button)) {
        complete(app);
        app.gesture = None;
    }
}
fn sample(app: &App, canvas: Rect, lane: &Lane, reference: &GroupRef, p: Pos2) -> (i64, f64) {
    let time = crate::ui::graph_points::time(app, beat_at(canvas, &app.view.piano, p.x))
        .max(0)
        .saturating_sub(reference.blick_offset);
    let time = if lane.tool == CurveTool::Pencil
        && reference.id != app.editor.current_track().main_ref.id
    {
        let begin = reference
            .blick_absolute_begin
            .saturating_sub(reference.blick_offset);
        time.clamp(
            begin,
            reference
                .visible_end()
                .saturating_sub(reference.blick_offset)
                .max(begin),
        )
    } else {
        time
    };
    let (lo, hi) = geometry::lane_range(app, lane);
    let (allowed_lo, allowed_hi) = super::accepted_parameter_range(app, &lane.foreground);
    let value = (lo + f64::from((canvas.bottom() - p.y) / canvas.height()) * (hi - lo))
        .clamp(allowed_lo, allowed_hi);
    (
        time,
        f64::from(super::editing::snap_zero(app, value, lo, hi, canvas.height()) as f32),
    )
}
fn apply(app: &mut App, g: &CurveGesture) {
    let bounded = super::standard_expression_limit(app, &g.parameter).is_some();
    let (allowed_low, allowed_high) = super::accepted_parameter_range(app, &g.parameter);
    let guard_value = |time| {
        let value = f64::from(g.original.sample(time, g.parameter.default_value() as f32));
        if bounded {
            value.clamp(allowed_low, allowed_high)
        } else {
            value
        }
    };
    let left = *g.points.first_key_value().unwrap().0;
    let right = *g.points.last_key_value().unwrap().0;
    let begin = 0_i64.saturating_sub(g.reference.blick_offset);
    let end = i64::MAX.saturating_sub(g.reference.blick_offset);
    let low = left.saturating_sub(g.guard).max(begin);
    let high = right.saturating_add(g.guard).min(end);
    let mut curve = g.original.clone();
    if g.erasing
        && app.preferences.editor.parameter_erase
            == crate::ui::settings::EraseBehavior::RemovePoints
    {
        curve
            .points
            .retain(|point| point.0 < left || point.0 > right);
        *app.editor.group_mut().unwrap().automation_mut(&g.parameter) = curve;
        return;
    }
    let snap = app.preferences.snap_graph_points;
    let before = curve.points.partition_point(|p| p.0 < left);
    let after = curve.points.partition_point(|p| p.0 <= right);
    let add_left = !snap || before == 0 || curve.points[before - 1].0 < low;
    let add_right = !snap || curve.points.get(after).is_none_or(|p| p.0 > high);
    if snap {
        curve.points.drain(before..after);
    } else {
        curve.points.retain(|p| p.0 < low || p.0 > high);
    }
    if low < left && add_left {
        curve.insert(low, guard_value(low));
    }
    if high > right && add_right {
        curve.insert(high, guard_value(high));
    }
    for (&time, &value) in &g.points {
        let value = if g.erasing {
            g.parameter.default_value().clamp(allowed_low, allowed_high)
        } else {
            value
        };
        curve.insert(
            time,
            if bounded {
                value.clamp(allowed_low, allowed_high)
            } else {
                value
            },
        );
    }
    *app.editor.group_mut().unwrap().automation_mut(&g.parameter) = curve;
}
pub fn end_frame(app: &mut App, ctx: &Context) {
    let Some(Gesture::Curve(g)) = &app.gesture else {
        return;
    };
    let cancel = g.frame != ctx.cumulative_frame_nr()
        || super::parameter_unavailable(app, &g.parameter).is_some()
        || g.track != app.editor.track
        || app.editor.active_ref() != Some(&g.reference)
        || ctx.input(|i| !i.focused);
    if cancel || ctx.input(|i| !i.pointer.button_down(g.button)) {
        if cancel {
            app.editor.cancel();
        } else {
            complete(app);
        }
        app.gesture = None;
        ctx.stop_dragging();
    }
}

fn complete(app: &mut App) {
    if app.preferences.editor.simplify_freehand_curves
        && let Some(Gesture::Curve(gesture)) = &app.gesture
        && gesture.tool == CurveTool::Pencil
        && (!gesture.erasing
            || app.preferences.editor.parameter_erase
                != crate::ui::settings::EraseBehavior::RemovePoints)
    {
        let parameter = gesture.parameter.clone();
        let left = gesture.extent.0;
        let right = gesture.extent.1;
        if let Some(group) = app.editor.group_mut() {
            let curve = group.automation_mut(&parameter);
            freehand::simplify(&mut curve.points, left, right, &parameter);
        }
    }
    app.editor.finish();
}
