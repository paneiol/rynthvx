use super::*;
use std::fmt::Write;
mod tree;
pub(super) fn read(format: &str, bytes: &[u8]) -> Result<Score> {
    if format == "tssln" {
        return tree::read(bytes);
    }
    let source = xml_text(bytes)?;
    let doc = parse_xml(&source)?;
    let mut s = Score::default();
    let groups: BTreeMap<_, _> = doc
        .descendants()
        .filter(|n| n.has_tag_name("Group"))
        .filter_map(|n| Some((n.attribute("Id")?, n.attribute("Name")?)))
        .collect();
    for unit in doc
        .descendants()
        .filter(|n| n.has_tag_name("Unit") && n.attribute("Category") == Some("SingerSong"))
    {
        let mut lane = Lane {
            name: groups
                .get(unit.attribute("Group").unwrap_or(""))
                .copied()
                .unwrap_or("Singer")
                .to_string(),
            ..Default::default()
        };
        let attr = |n: roxmltree::Node, key: &str| -> Result<i64> {
            Ok(i64::from(
                n.attribute(key)
                    .context("Missing CeVIO attribute")?
                    .parse::<i32>()?,
            ))
        };
        if s.tracks.is_empty() {
            let mut bar = 0;
            let mut prev = 0;
            for m in unit.descendants().filter(|n| n.has_tag_name("Time")) {
                let tick = attr(m, "Clock")? / 2;
                bar += (tick - prev) / s.bar_length(i32::MAX);
                s.meter((bar - 1).max(0), attr(m, "Beats")?, attr(m, "BeatType")?)?;
                prev = tick;
            }
            for t in unit.descendants().filter(|n| n.has_tag_name("Sound")) {
                s.tempo(
                    (attr(t, "Clock")? / 2 - s.bar_length(0)).max(0),
                    t.attribute("Tempo").context("Missing tempo")?.parse()?,
                )?
            }
        }
        let offset = s.bar_length(0);
        let start = unit
            .attribute("StartTime")
            .unwrap_or("0")
            .split(':')
            .try_fold(0., |v, x| x.parse::<f64>().map(|n| v * 60. + n))?;
        let shift = s.tick_at_round(start);
        for n in unit.descendants().filter(|n| n.has_tag_name("Note")) {
            let phone = n.attribute("Phonetic").unwrap_or("").replace(',', " ");
            lane.notes.push(note(
                attr(n, "Clock")? / 2 - offset + shift,
                attr(n, "Duration")? / 2,
                12 * (attr(n, "PitchOctave")? + 1) + attr(n, "PitchStep")?,
                n.attribute("Lyric").unwrap_or("a"),
                Some(&phone),
            )?)
        }
        if let Some(p) = unit.descendants().find(|n| n.has_tag_name("LogF0")) {
            let mut frame = 0i64;
            let mut pitch = Pitch {
                is_absolute: true,
                ..Default::default()
            };
            for d in p.children().filter(|n| n.is_element()) {
                if d.has_attribute("Index") {
                    frame = attr(d, "Index")?
                }
                let tick = |f: i64| {
                    s.tick_at_round(
                        f as f64 * 0.005
                            - (offset as f64 / 8. / s.tempos.first().map_or(120., |t| t.bpm)),
                    ) + shift
                };
                let onset = tick(frame);
                if d.has_tag_name("Data") {
                    let log = d.text().context("Missing LogF0")?.trim().parse::<f64>()?;
                    pitch.ticks.push(onset);
                    pitch
                        .values
                        .push(Some(69. + 12. * (log - 440f64.ln()) / 2f64.ln()));
                }
                frame += if d.has_attribute("Repeat") {
                    attr(d, "Repeat")?
                } else {
                    1
                };
                pitch.ticks.push(tick(frame));
                pitch.values.push(None);
            }
            lane.pitch = Some(pitch)
        }
        s.tracks.push(lane)
    }
    ensure!(!s.tracks.is_empty(), "No CeVIO singing units");
    Ok(s)
}
pub(super) fn write(s: &Score, format: &str) -> Result<Vec<u8>> {
    if format == "tssln" {
        return tree::write(s);
    }
    let mut out = include_str!("ccs-header.xml").to_string();
    let mut groups = String::new();
    let offset = s.bar_length(0);
    let clock = |t| if t == 0 { 0 } else { (t + offset) * 2 };
    for lane in &s.tracks {
        let id = uuid::Uuid::new_v4();
        let seconds = (s.seconds(lane.end())
            + (offset as f64 / 8. / s.tempos.first().map_or(120., |t| t.bpm)))
        .ceil() as u64;
        write!(
            groups,
            r##"<Group Version="1.0" Id="{id}" Category="SingerSong" Name="{}" Color="#FFAF1F14" Volume="0" Pan="0" IsSolo="false" IsMuted="false" CastId="XSV-JPM-P" Language="Japanese"/>"##,
            escape(&lane.name)
        )?;
        write!(
            out,
            r#"<Unit Version="1.0" Id="" Category="SingerSong" Group="{id}" StartTime="00:00:00" Duration="{:02}:{:02}:{:02}" CastId="XSV-JPM-P" Language="Japanese"><Song Version="1.02"><Tempo>"#,
            seconds / 3600,
            seconds / 60 % 60,
            seconds % 60
        )?;
        for t in &s.tempos {
            write!(
                out,
                r#"<Sound Clock="{}" Tempo="{:.2}"/>"#,
                clock(t.tick_position),
                t.bpm
            )?
        }
        out.push_str("</Tempo><Beat>");
        for m in &s.time_signatures {
            write!(
                out,
                r#"<Time Clock="{}" Beats="{}" BeatType="{}"/>"#,
                clock(s.bar_tick(m.measure_position)),
                m.numerator,
                m.denominator
            )?
        }
        out.push_str(r#"</Beat><Score><Key Clock="0" Fifths="0" Mode="0"/>"#);
        for n in &lane.notes {
            write!(
                out,
                r#"<Note Clock="{}" PitchStep="{}" PitchOctave="{}" Duration="{}" Lyric="{}""#,
                (n.tick_on + offset) * 2,
                n.key % 12,
                n.key / 12 - 1,
                (n.tick_off - n.tick_on) * 2,
                escape(&n.lyric)
            )?;
            if let Some(p) = &n.phoneme {
                write!(out, r#" Phonetic="{}""#, escape(&p.replace(' ', ",")))?
            }
            out.push_str("/>")
        }
        out.push_str("</Score>");
        let points = lane.curve(true);
        if !points.is_empty() {
            let frame = |t| {
                ((s.seconds(t) + (offset as f64 / 8. / s.tempos.first().map_or(120., |t| t.bpm)))
                    * 200.)
                    .round() as i64
            };
            write!(
                out,
                r#"<Parameter><LogF0 Length="{}">"#,
                frame(lane.end()) + 500
            )?;
            for (i, &(t, v)) in points.iter().enumerate() {
                let end = points.get(i + 1).map_or(lane.end(), |p| p.0);
                if frame(end) > frame(t) {
                    write!(
                        out,
                        r#"<Data Index="{}" Repeat="{}">{}</Data>"#,
                        frame(t),
                        frame(end) - frame(t),
                        440f64.ln() + (v - 69.) * 2f64.ln() / 12.
                    )?
                }
            }
            out.push_str("</LogF0></Parameter>")
        }
        out.push_str("</Song></Unit>")
    }
    write!(
        out,
        r#"</Units><Groups>{groups}</Groups><SoundSetting Rhythm="4/4" Tempo="120"/></Scene></Sequence></Scenario>"#
    )?;
    Ok(out.into_bytes())
}
