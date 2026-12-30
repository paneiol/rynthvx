use super::*;
pub(super) struct Event {
    pub tick: i64,
    staff: String,
    voice: String,
    kind: Kind,
}
enum Kind {
    Level(f64),
    Attack,
    Technique(&'static str),
    Wedge(String, String, bool),
}
fn dynamic(s: &str) -> Result<f64> {
    Ok((s.parse::<f64>()? * 0.9 / 127.).clamp(0., 1.))
}
fn level(key: &str) -> Option<f64> {
    Some(
        match key {
            "pppppp" => 8,
            "ppppp" => 12,
            "pppp" => 16,
            "ppp" => 24,
            "pp" => 33,
            "p" | "fp" => 49,
            "mp" => 64,
            "mf" => 80,
            "f" => 96,
            "ff" => 112,
            "fff" => 120,
            "ffff" => 124,
            "fffff" => 126,
            "ffffff" => 127,
            _ => return None,
        } as f64
            / 127.,
    )
}
fn attack(key: &str) -> bool {
    matches!(
        key,
        "sf" | "sfp" | "sfpp" | "sfz" | "sffz" | "sfffz" | "fz" | "rf" | "rfz" | "pf" | "fp"
    )
}
fn technique(s: &str) -> Option<&'static str> {
    Some(
        match s.trim().trim_end_matches('.').to_lowercase().as_str() {
            "pizz" | "pizzicato" => "Pizz.",
            "arco" => "Arco",
            "con sord" | "con sordino" => "Con Sordino",
            "senza sord" | "senza sordino" => "Senza Sordino",
            "col legno" => "C. Legno",
            "sul pont" | "sul ponticello" => "Bridge",
            "sul tasto" => "Fingerb.",
            "ordinario" | "ord" => "Center",
            _ => return None,
        },
    )
}
pub(super) fn marks(n: Node, item: &mut SourceNote) -> Result<Option<f64>> {
    let mut velocity = n.attribute("dynamics").map(dynamic).transpose()?;
    for mark in children(n, "notations")
        .flat_map(|n| n.descendants())
        .filter(|n| n.is_element())
    {
        if mark.attribute("type") == Some("stop") {
            continue;
        }
        let key = mark.tag_name().name();
        if let Some(v) = level(key) {
            velocity = Some(v)
        }
        let a = match key {
            "accent" | "strong-accent" => "Accent",
            "staccato" | "staccatissimo" | "detached-legato" => "Staccato",
            "tenuto" => "Tenuto",
            "breath-mark" => "Breath",
            "falloff" => "Fall",
            "scoop" => "Scoop",
            "doit" => "Doit",
            "harmonic" => "Harmonics",
            "stopped" => "Stopped",
            "snap-pizzicato" | "fingernails" => "Pizz.",
            "tremolo" => "Tremolo",
            "glissando" | "slide" => "Portamento",
            _ if attack(key) => "Accent",
            _ => continue,
        };
        if !item.articulations.iter().any(|v| v == a) {
            item.articulations.push(a.into())
        }
    }
    Ok(velocity)
}
pub(super) fn direction(
    n: Node,
    t: f64,
    scale: f64,
    s: &mut Score,
    events: &mut Vec<Event>,
) -> Result<()> {
    let sound = if n.has_tag_name("sound") {
        Some(n)
    } else {
        children(n, "sound").next()
    };
    let visual = (t + value(n, "offset")? * scale).round() as i64;
    let playback = if let Some(v) = sound
        && has(v, "offset")
    {
        (t + value(v, "offset")? * scale).round() as i64
    } else if children(n, "offset").any(|v| v.attribute("sound") == Some("yes")) {
        visual
    } else {
        t.round() as i64
    };
    let tempo = sound.and_then(|v| v.attribute("tempo"));
    let dynamics = sound.and_then(|v| v.attribute("dynamics"));
    let mut add = |tick, kind| {
        events.push(Event {
            tick,
            kind,
            staff: field(n, "staff").into(),
            voice: field(n, "voice").into(),
        })
    };
    for mark in children(n, "direction-type").flat_map(|v| v.children()) {
        match mark.tag_name().name() {
            "dynamics" => {
                for m in mark.children() {
                    let key = m.tag_name().name();
                    if dynamics.is_none()
                        && let Some(v) = level(key)
                    {
                        add(visual, Kind::Level(v))
                    }
                    if attack(key) {
                        add(visual, Kind::Attack)
                    }
                }
            }
            "wedge" => add(
                visual,
                Kind::Wedge(
                    mark.attribute("number").unwrap_or("1").into(),
                    mark.attribute("type").unwrap_or("").into(),
                    mark.attribute("niente") == Some("yes"),
                ),
            ),
            "words" => {
                if let Some(v) = technique(mark.text().unwrap_or("")) {
                    add(visual, Kind::Technique(v))
                }
            }
            "metronome" if tempo.is_none() => {
                let unit = match field(mark, "beat-unit") {
                    "maxima" => 32.,
                    "long" => 16.,
                    "breve" => 8.,
                    "whole" => 4.,
                    "half" => 2.,
                    "quarter" => 1.,
                    "eighth" => 0.5,
                    "16th" => 0.25,
                    "32nd" => 0.125,
                    "64th" => 0.0625,
                    _ => continue,
                };
                let bpm = value(mark, "per-minute")?
                    * unit
                    * (2. - 0.5f64.powi(children(mark, "beat-unit-dot").count() as i32));
                if bpm > 0. {
                    s.tempo(visual, bpm)?
                }
            }
            _ => {}
        }
    }
    if let Some(v) = dynamics {
        add(playback, Kind::Level(dynamic(v)?))
    }
    if let Some(v) = tempo {
        s.tempo(playback, v.parse()?)?
    }
    Ok(())
}
#[derive(Default)]
pub(super) struct Timeline {
    points: BTreeMap<i64, (f64, bool)>,
    attacks: BTreeSet<i64>,
    techniques: [BTreeMap<i64, &'static str>; 3],
}
impl Timeline {
    pub(super) fn new(events: &[Event], staff: &str, voice: &str) -> Self {
        let mut line = Self::default();
        let mut current = 0.5;
        let mut open = BTreeMap::new();
        let scoped = events.iter().filter(|e| {
            (e.staff.is_empty() || e.staff == staff) && (e.voice.is_empty() || e.voice == voice)
        });
        let levels: BTreeMap<_, _> = scoped
            .clone()
            .filter_map(|e| {
                if let Kind::Level(v) = e.kind {
                    Some((e.tick, v))
                } else {
                    None
                }
            })
            .collect();
        for e in scoped {
            let tick = e.tick;
            match &e.kind {
                Kind::Level(v) => {
                    current = *v;
                    line.points.insert(tick, (current, !open.is_empty()));
                }
                Kind::Attack => {
                    line.attacks.insert(tick);
                }
                Kind::Technique(v) => {
                    let i = match *v {
                        "Pizz." | "Arco" | "C. Legno" => 0,
                        "Con Sordino" | "Senza Sordino" => 1,
                        _ => 2,
                    };
                    line.techniques[i].insert(tick, v);
                }
                Kind::Wedge(id, kind, niente) => {
                    let key = (&e.staff, &e.voice, id);
                    if kind == "crescendo" || kind == "diminuendo" {
                        let up = kind == "crescendo";
                        let val = if up && *niente { 0. } else { current };
                        open.insert(key, (tick, up));
                        line.points.insert(tick, (val, false));
                    } else if kind == "stop"
                        && let Some((begin, up)) = open.remove(&key)
                        && let Some((v, ramp)) = line.points.get_mut(&begin)
                    {
                        *ramp = true;
                        current = if !up && *niente {
                            0.
                        } else {
                            levels
                                .get(&tick)
                                .copied()
                                .unwrap_or((*v + if up { 0.2 } else { -0.2 }).clamp(0., 1.))
                        };
                        line.points.insert(tick, (current, false));
                    }
                }
            }
        }
        line
    }
    fn sample(&self, t: i64) -> f64 {
        let Some((&start, &(v, ramp))) = self.points.range(..=t).next_back() else {
            return 0.5;
        };
        if ramp && let Some((&end, &(next, _))) = self.points.range(t + 1..).next() {
            return v + (next - v) * (t - start) as f64 / (end - start) as f64;
        }
        v
    }
    pub(super) fn apply(&self, item: &mut Marked) {
        let n = &mut item.n;
        let start = n.tick_on;
        let end = n.tick_off;
        let mut add = |v: &str| {
            if !n.articulations.iter().any(|s| s == v) {
                n.articulations.push(v.into())
            }
        };
        if self.attacks.contains(&start) {
            add("Accent")
        }
        for family in &self.techniques {
            if let Some((_, v)) = family.range(..=start).next_back() {
                add(v)
            }
        }
        if self.points.is_empty() && item.velocity.is_empty() {
            return;
        }
        let at = |t| {
            let offset = item
                .velocity
                .iter()
                .rev()
                .find(|v| v.0 <= t)
                .map_or(0., |(x, v)| v - self.sample(*x));
            (self.sample(t) + offset).clamp(0., 1.)
        };
        let base = at(start);
        n.dynamic = Some(base);
        let mut ticks = BTreeSet::from([start, end]);
        for &t in self
            .points
            .range(start + 1..=end)
            .map(|(t, _)| t)
            .chain(item.velocity.iter().map(|(t, _)| t))
        {
            ticks.insert(t);
            if t > start + 1 {
                ticks.insert(t - 1);
            }
        }
        n.dynamics = ticks
            .into_iter()
            .map(|t| (t - start, at(t) - base))
            .collect();
    }
}
