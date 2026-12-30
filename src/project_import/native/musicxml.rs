use super::*;
use roxmltree::Node;
use std::{collections::BTreeSet, fmt::Write};
mod expression;
use expression::{Event, Timeline};
struct Part<'a> {
    name: String,
    measures: Vec<(Option<Node<'a, 'a>>, bool)>,
    divisions: f64,
    length: f64,
    transpose: BTreeMap<String, f64>,
    notes: Vec<Marked>,
    events: Vec<Event>,
}
struct Marked {
    n: SourceNote,
    staff: String,
    voice: String,
    tie_start: bool,
    tie_stop: bool,
    slurs: Vec<(String, bool)>,
    velocity: Vec<(i64, f64)>,
}
fn has(n: Node, key: &str) -> bool {
    n.children().any(|c| c.has_tag_name(key))
}
fn value(n: Node, key: &str) -> Result<f64> {
    let v = field(n, key);
    if v.is_empty() {
        return Ok(0.);
    }
    let x = v.parse::<f64>()?;
    ensure!(x.abs() < 1e10, "Invalid MusicXML number");
    Ok(x)
}
fn children<'a>(n: Node<'a, 'a>, key: &'static str) -> impl Iterator<Item = Node<'a, 'a>> {
    n.children().filter(move |c| c.has_tag_name(key))
}
pub(super) fn read(bytes: &[u8]) -> Result<Score> {
    let source = xml_text(bytes)?;
    let doc = parse_xml(&source)?;
    let root = doc.root_element();
    let mut s = Score::default();
    if let Some(work) = children(root, "work").next() {
        s.name = field(work, "work-title").into()
    }
    if s.name.is_empty() {
        s.name = field(root, "movement-title").into()
    }
    let names: Vec<_> = root
        .descendants()
        .filter(|n| n.has_tag_name("score-part"))
        .map(|n| (n.attribute("id"), field(n, "part-name")))
        .collect();
    let mut parts = vec![];
    let empty = |name: &str| Part {
        name: name.into(),
        measures: vec![],
        length: 1920.,
        divisions: 1.,
        transpose: BTreeMap::new(),
        notes: vec![],
        events: vec![],
    };
    if root.has_tag_name("score-partwise") {
        for p in children(root, "part") {
            let id = p.attribute("id");
            let mut part = empty(
                names
                    .iter()
                    .find(|n| n.0 == id)
                    .map_or(id.unwrap_or(""), |n| n.1),
            );
            part.measures = children(p, "measure")
                .map(|m| (Some(m), m.attribute("implicit") == Some("yes")))
                .collect();
            parts.push(part)
        }
    } else if root.has_tag_name("score-timewise") {
        for (id, name) in names {
            let mut part = empty(name);
            part.measures = children(root, "measure")
                .map(|m| {
                    (
                        children(m, "part").find(|p| p.attribute("id") == id),
                        m.attribute("implicit") == Some("yes"),
                    )
                })
                .collect();
            parts.push(part)
        }
    }
    let count = parts
        .iter()
        .map(|p| p.measures.len())
        .max()
        .context("MusicXML score has no parts")?;
    let mut start = 0.;
    for i in 0..count {
        let mut length = 0f64;
        for part in &mut parts {
            if let Some(&(content, implicit)) = part.measures.get(i) {
                length = length.max(part.measure(content, implicit, start, i, &mut s)?)
            }
        }
        start += length;
        ensure!(start < 1e12, "Score too long")
    }
    for part in parts {
        part.finish(&mut s)
    }
    s.tempos.sort_by_key(|v| v.tick_position);
    s.tempos.dedup_by_key(|v| v.tick_position);
    s.time_signatures.dedup_by_key(|v| v.measure_position);
    if s.tempos.first().is_none_or(|t| t.tick_position > 0) {
        s.tempo(0, 120.)?
    }
    if s.time_signatures
        .first()
        .is_none_or(|m| m.measure_position > 0)
    {
        s.meter(0, 4, 4)?
    }
    Ok(s)
}
impl Part<'_> {
    fn measure(
        &mut self,
        content: Option<Node>,
        implicit: bool,
        start: f64,
        index: usize,
        s: &mut Score,
    ) -> Result<f64> {
        let mut cursor = 0.;
        let mut end = 0f64;
        let mut chord = None;
        for n in content
            .into_iter()
            .flat_map(|m| m.children())
            .filter(|n| n.is_element())
        {
            let scale = 480. / self.divisions;
            match n.tag_name().name() {
                "attributes" => {
                    if has(n, "divisions") {
                        self.divisions = value(n, "divisions")?;
                        ensure!(self.divisions >= 0.0001, "Invalid divisions")
                    }
                    for time in children(n, "time").filter(|n| !has(*n, "senza-misura")) {
                        let mut beats = vec![];
                        for b in children(time, "beats") {
                            beats.push(
                                b.text()
                                    .unwrap_or("")
                                    .split('+')
                                    .map(|x| x.trim().parse::<u32>())
                                    .collect::<Result<Vec<_>, _>>()?
                                    .into_iter()
                                    .map(i64::from)
                                    .sum::<i64>(),
                            )
                        }
                        let units = children(time, "beat-type")
                            .map(|v| v.text().unwrap_or("").trim().parse::<u16>())
                            .collect::<Result<Vec<_>, _>>()?;
                        ensure!(
                            beats.len() == units.len() && !units.contains(&0),
                            "Invalid MusicXML meter"
                        );
                        let den = i64::from(*units.iter().max().context("Missing meter")?);
                        let num = beats
                            .into_iter()
                            .zip(units)
                            .map(|(b, u)| b * den / i64::from(u))
                            .sum();
                        s.meter(index as i64, num, den)?;
                        self.length = 1920. * num as f64 / den as f64;
                    }
                    for t in children(n, "transpose") {
                        let key = t.attribute("number").unwrap_or("");
                        if key.is_empty() {
                            self.transpose.clear()
                        }
                        self.transpose.insert(
                            key.into(),
                            value(t, "chromatic")? + 12. * value(t, "octave-change")?,
                        );
                    }
                }
                "forward" | "backup" => {
                    let d = value(n, "duration")? * scale;
                    ensure!(d >= 0., "Negative cursor duration");
                    cursor += if n.has_tag_name("backup") { -d } else { d };
                    ensure!(cursor >= -0.000001, "Backup precedes measure");
                    end = end.max(cursor);
                    chord = None;
                }
                "direction" | "sound" => {
                    expression::direction(n, start + cursor, scale, s, &mut self.events)?
                }
                "note" if !has(n, "grace") => {
                    let d = value(n, "duration")? * scale;
                    ensure!(d >= 0., "Negative note duration");
                    let onset = if has(n, "chord") {
                        chord.context("Chord without preceding note")?
                    } else {
                        chord = Some(cursor);
                        cursor += d;
                        cursor - d
                    };
                    end = end.max(onset + d);
                    if let Some(pitch) = children(n, "pitch").next()
                        && d > 0.
                        && !has(n, "cue")
                    {
                        let staff = field(n, "staff").to_string();
                        let voice = field(n, "voice").to_string();
                        let step = match field(pitch, "step") {
                            "C" => 0,
                            "D" => 2,
                            "E" => 4,
                            "F" => 5,
                            "G" => 7,
                            "A" => 9,
                            "B" => 11,
                            _ => bail!("Invalid MusicXML step"),
                        };
                        let key = (value(pitch, "octave")? + 1.) * 12.
                            + step as f64
                            + value(pitch, "alter")?
                            + self
                                .transpose
                                .get(&staff)
                                .or_else(|| self.transpose.get(""))
                                .copied()
                                .unwrap_or(0.);
                        let lyric: String = children(n, "lyric")
                            .find(|l| has(*l, "text"))
                            .into_iter()
                            .flat_map(|n| n.children())
                            .filter(|n| n.has_tag_name("text") || n.has_tag_name("elision"))
                            .filter_map(|n| n.text())
                            .collect();
                        let tick = (start + onset).round() as i64;
                        let mut item = note(
                            tick,
                            (start + onset + d).round() as i64 - tick,
                            key.round() as i64,
                            &lyric,
                            None,
                        )?;
                        item.detune = (key - key.round()) * 100.;
                        let tie = |kind: &str| {
                            n.descendants().any(|n| {
                                (n.has_tag_name("tie") || n.has_tag_name("tied"))
                                    && n.attribute("type") == Some(kind)
                            })
                        };
                        let slurs = n
                            .descendants()
                            .filter(|n| n.has_tag_name("slur"))
                            .map(|n| {
                                (
                                    n.attribute("number").unwrap_or("1").into(),
                                    n.attribute("type") == Some("start"),
                                )
                            })
                            .collect();
                        let velocity = expression::marks(n, &mut item)?
                            .map(|v| (tick, v))
                            .into_iter()
                            .collect();
                        self.notes.push(Marked {
                            n: item,
                            staff,
                            voice,
                            tie_start: tie("start"),
                            tie_stop: tie("stop"),
                            slurs,
                            velocity,
                        });
                    }
                }
                _ => {}
            }
        }
        Ok(if implicit { end } else { end.max(self.length) })
    }
    fn finish(mut self, s: &mut Score) {
        self.notes.sort_by_key(|n| n.n.tick_on);
        self.events.sort_by_key(|e| e.tick);
        let instrument = self.notes.iter().all(|n| n.n.lyric.is_empty());
        let mut slurs = BTreeMap::new();
        let mut ties = BTreeMap::new();
        let mut connected: Vec<Marked> = vec![];
        for mut item in self.notes {
            let scope = (item.staff.clone(), item.voice.clone());
            let active = slurs.entry(scope.clone()).or_insert_with(BTreeSet::new);
            for (id, start) in &item.slurs {
                if *start {
                    active.insert(id.clone());
                } else {
                    active.remove(id);
                }
            }
            if !active.is_empty() {
                item.n.articulations.push("Slur".into())
            }
            let key = (scope, item.n.key, item.n.detune.to_bits());
            let previous: Option<usize> = ties.remove(&key);
            if item.tie_stop
                && let Some(i) = previous
                && connected[i].n.tick_off == item.n.tick_on
            {
                let prev = &mut connected[i];
                prev.n.tick_off = item.n.tick_off;
                prev.velocity.extend(item.velocity);
                prev.n.articulations.retain(|a| a != "Slur");
                for a in item.n.articulations {
                    if !prev.n.articulations.contains(&a) {
                        prev.n.articulations.push(a)
                    }
                }
                if item.tie_start {
                    ties.insert(key, i);
                }
                continue;
            }
            if item.tie_start {
                ties.insert(key, connected.len());
            }
            connected.push(item)
        }
        let mut lanes: Vec<(String, Lane)> = vec![];
        let mut timelines = BTreeMap::new();
        for mut item in connected {
            let timeline = timelines
                .entry((item.staff.clone(), item.voice.clone()))
                .or_insert_with(|| Timeline::new(&self.events, &item.staff, &item.voice));
            timeline.apply(&mut item);
            if !instrument && item.n.lyric.is_empty() {
                item.n.lyric = "+".into()
            }
            let index = lanes
                .iter()
                .position(|(k, _)| k == &item.staff)
                .unwrap_or_else(|| {
                    lanes.push((
                        item.staff,
                        Lane {
                            instrument,
                            ..Default::default()
                        },
                    ));
                    lanes.len() - 1
                });
            lanes[index].1.notes.push(item.n);
        }
        let multiple = lanes.len() > 1;
        for (staff, mut lane) in lanes {
            lane.name = if multiple {
                format!("{} ({})", self.name, staff)
            } else {
                self.name.clone()
            };
            s.tracks.push(lane)
        }
    }
}
pub(super) fn write(s: &Score, lane: &Lane) -> Result<Vec<u8>> {
    let mut out = format!(
        r#"<?xml version="1.0" encoding="UTF-8"?><score-partwise version="3.1"><work><work-title>{}</work-title></work><part-list><score-part id="P1"><part-name>{}</part-name></score-part></part-list><part id="P1">"#,
        escape(&s.name),
        escape(&lane.name)
    );
    let mut start = 0;
    let mut index = 0;
    let end = s.tracks.iter().map(Lane::end).max().unwrap_or(0).max(1);
    for bar in 0..100000 {
        let limit = start + s.bar_length(bar);
        write!(out, "<measure number=\"{}\">", bar + 1)?;
        if bar == 0 || s.time_signatures.iter().any(|m| m.measure_position == bar) {
            let m = s
                .time_signatures
                .iter()
                .rev()
                .find(|m| m.measure_position <= bar);
            write!(
                out,
                "<attributes><divisions>480</divisions><time><beats>{}</beats><beat-type>{}</beat-type></time></attributes>",
                m.map_or(4, |m| m.numerator),
                m.map_or(4, |m| m.denominator)
            )?
        }
        for tempo in s
            .tempos
            .iter()
            .filter(|t| (start..limit).contains(&t.tick_position))
        {
            write!(
                out,
                "<direction><direction-type><metronome><beat-unit>quarter</beat-unit><per-minute>{}</per-minute></metronome></direction-type><offset sound=\"yes\">{}</offset><sound tempo=\"{}\"/></direction>",
                tempo.bpm,
                tempo.tick_position - start,
                tempo.bpm
            )?
        }
        let mut cursor = start;
        while cursor < limit {
            if let Some(n) = lane.notes.get(index)
                && n.tick_on <= cursor
            {
                let stop = limit.min(n.tick_off);
                ensure!(stop > cursor, "Invalid MusicXML timing");
                let (step, alter) = [
                    ("C", 0),
                    ("C", 1),
                    ("D", 0),
                    ("D", 1),
                    ("E", 0),
                    ("F", 0),
                    ("F", 1),
                    ("G", 0),
                    ("G", 1),
                    ("A", 0),
                    ("A", 1),
                    ("B", 0),
                ][n.key.rem_euclid(12) as usize];
                write!(
                    out,
                    "<note><pitch><step>{step}</step><alter>{alter}</alter><octave>{}</octave></pitch><duration>{}</duration>",
                    n.key / 12 - 1,
                    stop - cursor
                )?;
                if cursor > n.tick_on {
                    out.push_str("<tie type=\"stop\"/>")
                }
                if stop < n.tick_off {
                    out.push_str("<tie type=\"start\"/>")
                } else {
                    index += 1
                }
                if cursor == n.tick_on {
                    write!(out, "<lyric><text>{}</text></lyric>", escape(&n.lyric))?
                }
                out.push_str("</note>");
                cursor = stop
            } else {
                let stop = lane
                    .notes
                    .get(index)
                    .map_or(limit, |n| n.tick_on.min(limit));
                write!(
                    out,
                    "<note><rest/><duration>{}</duration></note>",
                    stop - cursor
                )?;
                cursor = stop
            }
        }
        out.push_str("</measure>");
        start = limit;
        if start >= end {
            break;
        }
    }
    ensure!(start >= end, "Too many MusicXML measures");
    out.push_str("</part></score-partwise>");
    Ok(out.into_bytes())
}
