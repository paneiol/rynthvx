use super::*;
use std::f64::consts::PI;
fn shape(x: f64, mode: &str) -> f64 {
    match mode {
        "io" => (1. - (PI * x).cos()) * 0.5,
        "i" => 1. - (PI * x * 0.5).cos(),
        "o" => (PI * x * 0.5).sin(),
        _ => x,
    }
}
pub(super) fn pitch(
    score: &Score,
    notes: &[SourceNote],
    raw: &[Value],
    curve: &mut BTreeMap<i64, f64>,
) -> Result<()> {
    let mut last = -5;
    for (i, (n, source)) in notes.iter().zip(raw).enumerate() {
        let start = score.seconds(n.tick_on);
        let mut knots = Vec::new();
        for p in source["pitch"]["data"].as_array().into_iter().flatten() {
            let ms = p["x"].as_f64().context("Missing USTX pitch time")?;
            let value = p["y"].as_f64().context("Missing USTX pitch value")? / 10.;
            let tick = score.tick_at(start + ms / 1000.).max(last + 5);
            knots.push((tick, value, p["shape"].as_str().unwrap_or("io")));
            last = tick;
        }
        let mut samples = BTreeMap::new();
        for &(tick, v, _) in &knots {
            samples.insert(tick, v);
        }
        for pair in knots.windows(2) {
            let (a, v, mode) = pair[0];
            let (b, w, _) = pair[1];
            if v == w {
                continue;
            }
            ensure!(b - a <= 10_000_000, "USTX pitch segment too long");
            for t in (a + 5..b).step_by(5) {
                samples.insert(
                    t,
                    v + (w - v) * shape((t - a) as f64 / (b - a) as f64, mode),
                );
            }
        }
        for t in [n.tick_on, n.tick_off] {
            let level = match (samples.range(..=t).next_back(), samples.range(t..).next()) {
                (Some((&a, &v)), Some((&b, &w))) if a < b => {
                    v + (w - v) * (t - a) as f64 / (b - a) as f64
                }
                (Some((_, &v)), _) => v,
                (_, Some((_, &v))) => v,
                _ => 0.,
            };
            samples.insert(t, level);
        }
        let vibrato = &source["vibrato"];
        let param = |key: &str| vibrato[key].as_f64().unwrap_or(0.) / 100.;
        let duration = (score.seconds(n.tick_off) - start) * 1000.;
        let begin = duration * (1. - param("length"));
        let period = param("period") * 100.;
        if period > 0. && begin < duration && param("depth") > 0. {
            ensure!(
                n.tick_off - n.tick_on <= 10_000_000,
                "USTX vibrato too long"
            );
            let mut level = 0.;
            for t in (n.tick_on..n.tick_off).step_by(5) {
                if let Some(&v) = samples.get(&t) {
                    level = v
                }
                let ms = (score.seconds(t) - start) * 1000.;
                if ms < begin {
                    continue;
                }
                let fade = |v: f64, amount: f64| {
                    if amount > 0. {
                        (v / (duration * amount)).clamp(0., 1.)
                    } else {
                        1.
                    }
                };
                let depth = param("depth")
                    * fade(ms - begin, param("in"))
                    * fade(duration - ms, param("out"));
                let phase = 2. * PI * ((ms - begin) / period - param("shift"));
                samples.insert(t, level + depth * (phase.sin() + param("drift")));
            }
        }
        // A note boundary and an interpolated point can fall in the same
        // five-tick cell. A user knot wins, otherwise average the samples
        // before combining adjacent notes and the part's pitch curve.
        let mut cells = BTreeMap::new();
        for (t, value) in samples {
            let cell = cells.entry(t / 5 * 5).or_insert((0., 0_u32, None));
            cell.0 += value;
            cell.1 += 1;
            if knots.binary_search_by_key(&t, |k| k.0).is_ok() {
                cell.2 = Some(value);
            }
        }
        let prev = i.checked_sub(1).and_then(|index| notes.get(index));
        for (t, (sum, count, knot)) in cells {
            let mut value = knot.unwrap_or(sum / f64::from(count));
            if t < n.tick_on
                && let Some(prev) = prev
                && prev.tick_off == n.tick_on
            {
                value += f64::from(n.key - prev.key)
            }
            if t >= 0 {
                *curve.entry(t).or_default() += value
            }
        }
    }
    Ok(())
}
