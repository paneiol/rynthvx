use super::*;
use midly::{MetaMessage as M, Smf, TrackEvent, TrackEventKind::Meta};
use std::fmt::Write;
include!("vsqx_defaults.rs");

pub(super) fn xml(bytes: &[u8]) -> Result<Score> {
    let text = xml_text(bytes)?;
    let doc = parse_xml(&text)?;
    let root = doc.root_element();
    let old = root.has_tag_name("vsq3");
    let tag = |a, b| if old { a } else { b };
    let master = root
        .children()
        .find(|n| n.has_tag_name("masterTrack"))
        .context("Missing VSQX master")?;
    let mut score = Score {
        name: field(master, "seqName").into(),
        ..Default::default()
    };
    let resolution = number(master, "resolution")?;
    ensure!(resolution > 0, "Invalid resolution");
    let tick = |n| -> Result<i64> {
        Ok(number(n, tag("posTick", "t"))?
            .checked_mul(480)
            .context("Invalid VSQX time")?
            / resolution)
    };
    let pre = number(master, "preMeasure")?;
    for m in master.children().filter(|n| n.has_tag_name("timeSig")) {
        score.meter(
            (number(m, tag("posMes", "m"))? - pre).max(0),
            number(m, tag("nume", "nu"))?,
            number(m, tag("denomi", "de"))?,
        )?
    }
    let offset = score.bar_length(0) * i64::from(i32::try_from(pre)?);
    for t in master.children().filter(|n| n.has_tag_name("tempo")) {
        score.tempo(
            (tick(t)? - offset).max(0),
            number(t, tag("bpm", "v"))? as f64 / 100.,
        )?
    }
    for track in root.children().filter(|n| n.has_tag_name("vsTrack")) {
        let mut lane = Lane {
            name: field(track, tag("trackName", "name")).into(),
            ..Default::default()
        };
        let mut curve = BTreeMap::new();
        for part in track
            .children()
            .filter(|n| n.has_tag_name(tag("musicalPart", "vsPart")))
        {
            let start = tick(part)? - offset;
            let mut range = 2.;
            for item in part.children().filter(|n| n.is_element()) {
                if item.has_tag_name("note") {
                    let duration = number(item, tag("durTick", "dur"))?
                        .checked_mul(480)
                        .context("Invalid duration")?
                        / resolution;
                    lane.notes.push(note(
                        start
                            .checked_add(tick(item)?)
                            .context("VSQX time overflow")?,
                        duration,
                        number(item, tag("noteNum", "n"))?,
                        field(item, tag("lyric", "y")),
                        Some(field(item, tag("phnms", "p"))),
                    )?);
                } else if item.has_tag_name(tag("mCtrl", "cc"))
                    && let Some(v) = item.children().find(|n| n.has_tag_name(tag("attr", "v")))
                {
                    let value = v.text().unwrap_or("").trim().parse::<f64>()?;
                    match v.attribute("id").unwrap_or("") {
                        "S" | "PBS" => range = value,
                        "P" | "PIT" => {
                            curve.insert(start.saturating_add(tick(item)?), value * range / 8192.);
                        }
                        _ => {}
                    }
                }
            }
        }
        lane.notes.sort_by_key(|n| n.tick_on);
        lane.set_pitch(curve, false);
        score.tracks.push(lane)
    }
    Ok(score)
}
pub(super) fn midi(bytes: &[u8]) -> Result<Score> {
    let mut score = Score::default();
    if !bytes.windows(8).any(|s| s == b"DM:0000:") {
        let file = crate::midi::parse_bytes(bytes).map_err(anyhow::Error::msg)?;
        for t in file.time.tempo {
            score.tempo(t.position / 1470000, t.bpm)?
        }
        for m in file.time.meter {
            score.meter(m.index.into(), m.numerator.into(), m.denominator.into())?
        }
        for t in file.tracks {
            let mut lane = Lane {
                name: t.name,
                ..Default::default()
            };
            for n in t.notes {
                lane.notes.push(note(
                    n.onset / 1470000,
                    (n.duration / 1470000).max(1),
                    n.pitch.into(),
                    n.lyrics.as_deref().unwrap_or("a"),
                    None,
                )?)
            }
            score.tracks.push(lane)
        }
        return Ok(score);
    }
    let smf = Smf::parse(bytes).map_err(|e| anyhow::anyhow!("{e}"))?;
    let midly::Timing::Metrical(ppq) = smf.header.timing else {
        bail!("Unsupported MIDI timing")
    };
    ensure!(ppq.as_int() > 0, "Invalid MIDI resolution");
    let mut prefix = 1i64;
    let mut tempos = vec![];
    let mut meters = vec![];
    for events in &smf.tracks {
        let mut pos = 0i64;
        let mut data = vec![];
        for event in events {
            pos += i64::from(event.delta.as_int());
            let tick = pos * 480 / i64::from(ppq.as_int());
            match event.kind {
                Meta(M::Tempo(t)) => tempos.push((tick, 60000000. / t.as_int() as f64)),
                Meta(M::TimeSignature(a, b, _, _)) => meters.push((
                    tick,
                    i64::from(a),
                    1i64.checked_shl(b.into()).context("Bad meter")?,
                )),
                Meta(M::Text(v)) if v.starts_with(b"DM:") => {
                    if let Some((_, body)) = v[3..].split_first_chunk::<5>() {
                        data.extend_from_slice(body)
                    }
                }
                _ => {}
            }
        }
        if data.is_empty() {
            continue;
        }
        let body = encoding_rs::SHIFT_JIS.decode(&data).0;
        let mut sections = BTreeMap::new();
        let mut id = "";
        for line in body.lines() {
            if let Some(header) = line.strip_prefix('[').and_then(|s| s.strip_suffix(']')) {
                id = header
            } else if let Some((k, v)) = line.split_once('=') {
                sections.insert((id, k), v);
            }
        }
        let get = |group: &str, key: &str| sections.get(&(group, key)).copied().unwrap_or("");
        if let Ok(n) = get("Master", "PreMeasure").parse::<i32>() {
            prefix = n.into()
        }
        let offset = meters.first().map_or(1920, |(_, a, b)| 1920 * a / b) * prefix;
        let mut lane = Lane {
            name: get("Common", "Name").into(),
            ..Default::default()
        };
        let mut ranges = BTreeMap::new();
        let mut points = BTreeMap::new();
        for (&(section, key), &v) in &sections {
            if section == "PitchBendSensBPList" {
                ranges.insert(key.parse::<i64>()?, v.parse::<f64>()?);
            }
            if section != "EventList" || get(v, "Type") != "Anote" {
                continue;
            }
            let lyrics = get(get(v, "LyricHandle"), "L0");
            let mut fields = lyrics.split('"');
            let lyric = fields.nth(1).unwrap_or("a");
            let phone = fields.nth(1);
            lane.notes.push(note(
                i64::from(key.parse::<i32>()?) - offset,
                get(v, "Length").parse()?,
                get(v, "Note#").parse()?,
                lyric,
                phone,
            )?)
        }
        for (&(section, key), &v) in &sections {
            if section == "PitchBendBPList" {
                let t = i64::from(key.parse::<i32>()?);
                points.insert(
                    t - offset,
                    v.parse::<f64>()? * ranges.range(..=t).next_back().map_or(2., |(_, v)| *v)
                        / 8192.,
                );
            }
        }
        lane.set_pitch(points, false);
        score.tracks.push(lane)
    }
    let mut bar = 0;
    let mut last = 0;
    for (t, a, b) in meters {
        bar += (t - last) / score.bar_length(i32::MAX);
        score.meter((bar - prefix).max(0), a, b)?;
        last = t
    }
    let offset = score.bar_length(0) * prefix;
    for (t, bpm) in tempos {
        score.tempo((t - offset).max(0), bpm)?
    }
    ensure!(!score.tracks.is_empty(), "No VSQ tracks");
    Ok(score)
}
pub(super) fn write(s: &Score, format: &str) -> Result<Vec<u8>> {
    if format == "vsq" {
        return vsq(s);
    }
    let mut out = HEADER.to_owned();
    for i in 0..s.tracks.len() {
        out.push_str(&UNIT.replace("<tNo>0", &format!("<tNo>{i}")))
    }
    let offset = s.bar_length(0);
    write!(
        out,
        "{MIX_END}<masterTrack><seqName>{}</seqName><comment/><resolution>480</resolution><preMeasure>1</preMeasure>",
        escape(&s.name)
    )?;
    for m in &s.time_signatures {
        write!(
            out,
            "<timeSig><m>{}</m><nu>{}</nu><de>{}</de></timeSig>",
            m.measure_position.max(0) + i32::from(m.measure_position > 0),
            m.numerator,
            m.denominator
        )?
    }
    for t in &s.tempos {
        write!(
            out,
            "<tempo><t>{}</t><v>{}</v></tempo>",
            if t.tick_position == 0 {
                0
            } else {
                t.tick_position + offset
            },
            (100. * t.bpm).round() as i64
        )?
    }
    out.push_str("</masterTrack>");
    for (i, l) in s.tracks.iter().enumerate() {
        write!(
            out,
            "<vsTrack><tNo>{i}</tNo><name>{}</name><comment/><vsPart><t>{offset}</t><playTime>{}</playTime><name>NewPart</name><comment/>{STYLE}",
            escape(&l.name),
            l.end()
        )?;
        for (tick, value) in l.curve(false) {
            write!(out, "<cc><t>{tick}</t><v id=\"P\">{}</v></cc>", bend(value))?
        }
        for n in &l.notes {
            write!(
                out,
                "<note><t>{}</t><dur>{}</dur><n>{}</n><v>64</v><y>{}</y><p{}>{}</p>{NOTE_STYLE}</note>",
                n.tick_on,
                n.tick_off - n.tick_on,
                n.key,
                escape(&n.lyric),
                if n.phoneme.is_some() {
                    " lock=\"1\""
                } else {
                    ""
                },
                escape(n.phoneme.as_deref().unwrap_or("a"))
            )?;
        }
        out.push_str("</vsPart></vsTrack>")
    }
    out.push_str(END);
    Ok(out.into_bytes())
}
fn bend(v: f64) -> i32 {
    (v * 4096.).round().clamp(-8192., 8191.) as i32
}
fn vsq(s: &Score) -> Result<Vec<u8>> {
    let offset = s.bar_length(0);
    let shift = |t| if t > 0 { t + offset } else { 0 };
    let mut timeline = vec![(0, M::TrackName(b"Master Track"))];
    for t in &s.tempos {
        timeline.push((
            shift(t.tick_position),
            M::Tempo(((60000000. / t.bpm).round() as u32).into()),
        ))
    }
    for m in &s.time_signatures {
        timeline.push((
            shift(s.bar_tick(m.measure_position)),
            M::TimeSignature(
                m.numerator.try_into()?,
                m.denominator.trailing_zeros() as u8,
                24,
                8,
            ),
        ))
    }
    timeline.sort_by_key(|e| e.0);
    let mut smf = Smf::new(midly::Header::new(
        midly::Format::Parallel,
        midly::Timing::Metrical(480.into()),
    ));
    let mut master = vec![];
    let mut prev = 0;
    for (tick, event) in timeline {
        master.push(TrackEvent {
            delta: u32::try_from(tick - prev)?.into(),
            kind: Meta(event),
        });
        prev = tick
    }
    let end = TrackEvent {
        delta: 0.into(),
        kind: Meta(M::EndOfTrack),
    };
    master.push(end);
    smf.tracks.push(master);
    let mut chunks = vec![];
    for l in &s.tracks {
        let clean = |v: &str| v.replace(['\r', '\n', '"'], " ");
        let mut body = format!(
            "[Common]\nVersion=DSB301\nName={}\nColor=181,162,123\nDynamicsMode=1\nPlayMode=1\n[Master]\nPreMeasure=1\n[Mixer]\nMasterFeder=0\nMasterPanpot=0\nMasterMute=0\nOutputMode=0\nTracks={}\n",
            clean(&l.name),
            s.tracks.len()
        );
        for i in 0..s.tracks.len() {
            writeln!(body, "Feder{i}=0\nPanpot{i}=0\nMute{i}=0\nSolo{i}=0")?
        }
        body.push_str("[EventList]\n0=ID#0000\n");
        for (i, n) in l.notes.iter().enumerate() {
            writeln!(body, "{}=ID#{:04}", n.tick_on + offset, i + 1)?
        }
        writeln!(
            body,
            "{}=EOS\n[ID#0000]\nType=Singer\nIconHandle=h#0000\n[h#0000]\nIconID=$07010000\nIDS=Miku\nOriginal=0\nCaption=\nLength=1\nLanguage=0\nProgram=0",
            l.end() + offset
        )?;
        for (index, n) in l.notes.iter().enumerate() {
            let i = index + 1;
            writeln!(
                body,
                "[ID#{i:04}]\nType=Anote\nLength={}\nNote#={}\nDynamics=64\nPMBendDepth=0\nPMBendLength=0\nPMbPortamentoUse=0\nDEMdecGainRate=0\nDEMaccent=0\nLyricHandle=h#{i:04}\n[h#{i:04}]\nL0=\"{}\",\"{}\",0.000000,64,0{}",
                n.tick_off - n.tick_on,
                n.key,
                clean(&n.lyric),
                clean(n.phoneme.as_deref().unwrap_or("a")),
                if n.phoneme.is_some() { ",1" } else { "" }
            )?
        }
        if l.pitch.is_some() {
            body.push_str("[PitchBendBPList]\n");
            for (t, v) in l.curve(false) {
                writeln!(body, "{}={}", t + offset, bend(v))?
            }
        }
        let encoded = encoding_rs::SHIFT_JIS.encode(&body).0;
        let mut parts = vec![];
        for (i, chunk) in encoded.chunks(119).enumerate() {
            let mut part = format!("DM:{i:04}:").into_bytes();
            part.extend_from_slice(chunk);
            parts.push(part)
        }
        chunks.push(parts);
    }
    for (l, parts) in s.tracks.iter().zip(&chunks) {
        let mut events = vec![TrackEvent {
            delta: 0.into(),
            kind: Meta(M::TrackName(l.name.as_bytes())),
        }];
        for part in parts {
            events.push(TrackEvent {
                delta: 0.into(),
                kind: Meta(M::Text(part)),
            })
        }
        events.push(end);
        smf.tracks.push(events)
    }
    let mut bytes = vec![];
    smf.write_std(&mut bytes)?;
    Ok(bytes)
}
