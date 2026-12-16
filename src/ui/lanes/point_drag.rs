use crate::{app::App, model::Automation, ui::piano::Gesture};
use eframe::egui::Modifiers;
use std::collections::{BTreeMap, BTreeSet};

pub(super) struct PointDrag {
    original: Automation,
    points: Vec<(i64, f64)>,
    origin: (i64, f64),
}
pub(super) fn begin(app: &mut App, lane: u64, time: i64, modifiers: Modifiers) {
    if app.gesture.is_some() || app.editor.is_editing() {
        return;
    }
    if !app.parameter_lane.selected.contains(&time) {
        super::selection::select(app, Some(time), modifiers.command || modifiers.shift);
    }
    let Some(owner) = &app.parameter_lane.owner else {
        return;
    };
    let Some(original) = app.editor.automation(&owner.target).cloned() else {
        return;
    };
    let Some(origin) = original.points.iter().find(|p| p.0 == time).copied() else {
        return;
    };
    let points = original
        .points
        .iter()
        .filter(|p| app.parameter_lane.selected.contains(&p.0))
        .copied()
        .collect();
    app.editor.begin(crate::i18n::t("Move Parameter Control Points"));
    app.parameter_lane.drag = Some(PointDrag {
        original,
        points,
        origin,
    });
    app.gesture = Some(Gesture::Parameter { lane });
}
pub(super) fn update(app: &mut App, lane: u64, point: (i64, f64), modifiers: Modifiers) {
    if !matches!(app.gesture,Some(Gesture::Parameter {lane:active,..}) if active==lane) {
        return;
    }
    let (Some(drag), Some(owner), Some((begin, end))) = (
        &app.parameter_lane.drag,
        &app.parameter_lane.owner,
        super::selection::editable_bounds(app),
    ) else {
        return;
    };
    let (Some(first), Some(last)) = (drag.points.first(), drag.points.last()) else {
        return;
    };
    let mut horizontal = i128::from(point.0) - i128::from(drag.origin.0);
    let mut vertical = point.1 - drag.origin.1;
    match (modifiers.shift, modifiers.command) {
        (true, true) => {
            horizontal /= 4;
            vertical *= 0.25;
        }
        (true, false) => horizontal = 0,
        (false, true) => vertical = 0.0,
        _ => {}
    }
    let delta = horizontal.clamp(
        i128::from(begin) - i128::from(first.0),
        i128::from(end) - i128::from(last.0),
    );
    let (low, high) = super::accepted_parameter_range(app,&owner.target);
    let bounded=super::standard_expression_limit(app,&owner.target).is_some();
    let minimum = drag
        .points
        .iter()
        .map(|p| p.1)
        .fold(f64::INFINITY, f64::min);
    let maximum = drag
        .points
        .iter()
        .map(|p| p.1)
        .fold(f64::NEG_INFINITY, f64::max);
    if low - minimum > high - maximum {
        return;
    }
    let value = vertical.clamp(low - minimum, high - maximum);
    let selected: BTreeSet<_> = drag.points.iter().map(|p| p.0).collect();
    let moved: Vec<_> = drag
        .points
        .iter()
        .map(|p| {
            (
                (i128::from(p.0) + delta) as i64,
                if bounded{f64::from((p.1+value)as f32).clamp(low,high)}else{f64::from((p.1+value)as f32)},
            )
        })
        .collect();
    let moved_times: BTreeSet<_> = moved.iter().map(|p| p.0).collect();
    if drag
        .original
        .points
        .iter()
        .any(|p| !selected.contains(&p.0) && moved_times.contains(&p.0))
    {
        return;
    }
    let mut points: BTreeMap<_, _> = drag
        .original
        .points
        .iter()
        .filter(|p| !selected.contains(&p.0))
        .copied()
        .collect();
    points.extend(moved);
    match app
        .editor
        .replace_automation_points(&owner.target, points.into_iter().collect())
    {
        Ok(_) => app.parameter_lane.selected = moved_times,
        Err(error) => {
            app.error = Some(error);
            super::selection::finish_drag(app, false);
        }
    }
}
