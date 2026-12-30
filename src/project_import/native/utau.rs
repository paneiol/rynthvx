use super::*;
use std::fmt::Write;
pub(super) fn read(bytes: &[u8]) -> Result<Score> {
    let text = std::str::from_utf8(bytes)
        .map(std::borrow::Cow::Borrowed)
        .unwrap_or_else(|_| encoding_rs::SHIFT_JIS.decode(bytes).0);
    let mut s = Score::default();
    let mut lane = Lane::default();
    let mut pos = 0i64;
    let mut points = BTreeMap::new();
    let mut bpm = 120.;
    for section in text.split("[#").skip(1) {
        let Some((id, body)) = section.split_once(']') else {
            continue;
        };
        let fields: BTreeMap<_, _> = body
            .lines()
            .filter_map(|l| l.trim().split_once('='))
            .collect();
        if let Some(t) = fields
            .get("Tempo")
            .and_then(|v| v.parse::<f64>().ok())
            .filter(|b| *b > 0.)
        {
            if s.tempos.last().is_some_and(|t| t.tick_position == pos) {
                s.tempos.pop();
            }
            bpm = t;
            s.tempo(pos, t)?
        }
        if id == "SETTING" {
            lane.name = fields.get("ProjectName").unwrap_or(&"").to_string();
            continue;
        }
        if id.parse::<usize>().is_err() && id != "INSERT" {
            continue;
        }
        let length = fields
            .get("Length")
            .context("UST note without duration")?
            .parse::<i64>()?;
        ensure!(
            (1..=i32::MAX as i64).contains(&length),
            "Invalid UST note length"
        );
        let lyric = fields.get("Lyric").copied().unwrap_or("");
        if !lyric.eq_ignore_ascii_case("R") {
            lane.notes.push(note(
                pos,
                length,
                fields
                    .get("NoteNum")
                    .context("UST note without pitch")?
                    .parse()?,
                lyric,
                None,
            )?);
            if let Some(values) = fields.get("PitchBend").or_else(|| fields.get("Pitches")) {
                let step = fields
                    .get("PBType")
                    .and_then(|v| v.parse::<i32>().ok())
                    .unwrap_or(5)
                    .max(1);
                let start = fields
                    .get("PBStart")
                    .and_then(|v| v.parse::<i32>().ok())
                    .unwrap_or(0);
                for (i, v) in values.split(',').enumerate() {
                    if let Ok(cents) = v.parse::<f64>() {
                        points.insert(
                            pos + i64::from(start) + i as i64 * i64::from(step),
                            cents / 100.,
                        );
                    }
                }
            } else if let Some(widths) = fields.get("PBW") {
                let mut ms = fields
                    .get("PBS")
                    .and_then(|v| v.split([';', ',']).next()?.parse::<f64>().ok())
                    .unwrap_or(0.);
                for (width, height) in widths
                    .split(',')
                    .zip(fields.get("PBY").unwrap_or(&"").split(','))
                {
                    ms += width.parse::<f64>().unwrap_or(0.);
                    points.insert(
                        pos.saturating_add((ms * bpm * 0.008).round() as i64),
                        height.parse::<f64>().unwrap_or(0.) / 10.,
                    );
                }
            }
        }
        pos = pos.checked_add(length).context("UST exceeds time range")?;
    }
    ensure!(pos > 0, "Empty UST");
    lane.set_pitch(points, false);
    s.tracks.push(lane);
    Ok(s)
}
pub(super) fn write(s: &Score, l: &Lane) -> Result<Vec<u8>> {
    let clean = |v: &str| v.replace(['\n', '\r'], " ");
    let mut out = format!(
        "[#VERSION]\r\nUST Version1.2\r\n[#SETTING]\r\nTempo={:.2}\r\nTracks=1\r\nProjectName={}\r\nMode2=True\r\n",
        s.tempos.first().map_or(120., |t| t.bpm),
        clean(&l.name)
    );
    let curve = l.curve(false);
    let mut index = 0;
    let mut pos = 0;
    for n in &l.notes {
        ensure!(n.tick_on >= pos, "Negative or overlapping UST notes");
        let breaks = s
            .tempos
            .iter()
            .map(|t| t.tick_position)
            .filter(|&t| t > pos && t < n.tick_on)
            .chain([n.tick_on, n.tick_off])
            .collect::<Vec<_>>();
        for end in breaks {
            if end <= pos {
                continue;
            }
            let rest = pos < n.tick_on;
            write!(
                out,
                "[#{index:04}]\r\nLength={}\r\nLyric={}\r\nNoteNum={}\r\n",
                end - pos,
                if rest { "R".into() } else { clean(&n.lyric) },
                if rest { 60 } else { n.key }
            )?;
            if pos > 0
                && let Some(t) = s.tempos.iter().find(|t| t.tick_position == pos)
            {
                write!(out, "Tempo={:.2}\r\n", t.bpm)?
            }
            out.push_str("PreUtterance=\r\n");
            if !rest && !curve.is_empty() {
                let mut bends = vec![];
                let mut widths = vec![];
                let mut heights = vec![];
                ensure!(end - pos < 10_000_000, "UST note too long");
                let mut prev = pos;
                for tick in (pos..end).step_by(5) {
                    let i = curve.partition_point(|p| p.0 <= tick);
                    let value = if i == 0 { 0. } else { curve[i - 1].1 };
                    let bend = (value * 100.).round() as i64;
                    if bends.last() != Some(&bend) {
                        widths.push(
                            ((s.seconds(tick) - s.seconds(prev)) * 1000.)
                                .round()
                                .max(1.)
                                .to_string(),
                        );
                        heights.push((value * 10.).to_string());
                        prev = tick;
                    }
                    bends.push(bend);
                }
                write!(
                    out,
                    "PBType=5\r\nPitchBend={}\r\nPBStart=0\r\nPBS=0\r\nPBW={}\r\nPBY={}\r\nPBM=\r\n",
                    bends
                        .iter()
                        .map(i64::to_string)
                        .collect::<Vec<_>>()
                        .join(","),
                    widths.join(","),
                    heights.join(",")
                )?;
            }
            index += 1;
            pos = end;
        }
    }
    out.push_str("[#TRACKEND]\r\n");
    let (encoded, _, errors) = encoding_rs::SHIFT_JIS.encode(&out);
    Ok(if errors {
        out.into_bytes()
    } else {
        encoded.into_owned()
    })
}
