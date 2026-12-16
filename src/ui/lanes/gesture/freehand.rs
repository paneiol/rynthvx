use crate::model::{Parameter, QUARTER};

// SV2 2.3.1, RVA 0xaa0f10. Freehand reduction uses triangle area and a
// smoothed local scale. The explicit Simplify Parameters command is separate.
pub(super) fn simplify(points: &mut Vec<(i64, f64)>, left: i64, right: i64, parameter: &Parameter) {
    let start = points.partition_point(|p| p.0 < left);
    let end = points.partition_point(|p| p.0 <= right);
    if end - start < 3 {
        return;
    }
    let (low, high) = parameter.range();
    let floor = (high as f32 - low as f32) / 100.0;
    let default = parameter.default_value() as f32;
    let smooth = |value: f32, previous: f32| {
        (0.05 * f64::from((value - default).abs()) + 0.95 * f64::from(previous)) as f32
    };
    let mut scale = Vec::with_capacity(end - start);
    let mut previous = (points[start].1 as f32 - default).abs();
    scale.push(previous);
    for &(_, value) in &points[start + 1..end] {
        previous = smooth(value as f32, previous);
        scale.push(previous);
    }
    for i in (0..scale.len() - 1).rev() {
        scale[i] = smooth(scale[i], scale[i + 1]);
    }

    // Compare each sample with the last retained point and the next raw
    // sample. Keep both endpoints and leave the surrounding anchors alone.
    let mut kept = start;
    for i in start + 1..end - 1 {
        let (a, va) = points[kept];
        let (b, vb) = points[i];
        let (c, vc) = points[i + 1];
        let twice_area = c.abs_diff(a) as f32 * vb as f32
            - b.abs_diff(a) as f32 * vc as f32
            - c.abs_diff(b) as f32 * va as f32;
        let threshold = f64::from(scale[i - start].max(floor)) * 0.002 * QUARTER as f64;
        if f64::from(twice_area.abs()) * 0.5 >= threshold {
            kept += 1;
            points[kept] = points[i];
        }
    }
    points.drain(kept + 1..end - 1);
}

// Instrument X 0x109d500 and SV2 0xb62906 modify the current curve
// one sample at a time. A reversal keeps the preceding sample and replaces
// only points crossed on the way back.
pub(super) fn push(
    app: &mut crate::app::App,
    g: &mut super::CurveGesture,
    (time, input): (i64, f64),
    first: bool,
) {
    use crate::ui::settings::EraseBehavior;
    let spacing = QUARTER / 64;
    let previous = g.last.0;
    let remove = g.erasing && app.preferences.editor.parameter_erase == EraseBehavior::RemovePoints;
    let default = g.parameter.default_value();
    let value = if g.erasing { default } else { input };
    let main = g.reference.id == app.editor.current_track().main_ref.id;
    let in_bounds = |time: i64| {
        let global = time.saturating_add(g.reference.blick_offset);
        main || (g.reference.blick_absolute_begin..=g.reference.visible_end()).contains(&global)
    };
    let Some(group) = app.editor.group_mut() else {
        return;
    };
    let curve = group.automation_mut(&g.parameter);
    if !first {
        if previous == time {
            if !remove {
                curve.insert(time, value);
            }
            return;
        }
        if time.abs_diff(previous) < spacing as u64 {
            return;
        }
    }
    let low = time.saturating_sub(spacing);
    let high = time.saturating_add(spacing);
    let left = f64::from(curve.sample_handled(low, default as f32));
    let right = f64::from(curve.sample_handled(high, default as f32));
    if first {
        if in_bounds(low) {
            curve.insert(low, left);
        }
        if in_bounds(high) {
            curve.insert(high, right);
        }
    } else if previous < time {
        curve.points.retain(|&(t, _)| t <= previous || t > time);
    } else {
        curve.points.retain(|&(t, _)| t < time || t >= previous);
    }
    if previous < time && right != value {
        if in_bounds(high) {
            curve.insert(high, right);
        }
    } else if left != value && in_bounds(low) {
        curve.insert(low, left);
    }
    if !remove {
        curve.insert(time, value);
        g.extent.0 = g.extent.0.min(time);
        g.extent.1 = g.extent.1.max(time);
    }
    g.last = (time, value);
}
