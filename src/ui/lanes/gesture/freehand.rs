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
