use super::*;
fn list(value: &Value) -> &[Value] {
    value.as_array().map_or(&[], Vec::as_slice)
}
fn int(value: &Value) -> Result<i64> {
    let n = value.as_i64().context("Expected integer")?;
    ensure!(n.abs_diff(0) < 1 << 50, "Project value out of range");
    Ok(n)
}
fn real(value: &Value) -> Result<f64> {
    value.as_f64().context("Expected number")
}
fn text(value: &Value) -> &str {
    value.as_str().unwrap_or("")
}
fn lane(name: &Value) -> Lane {
    Lane {
        name: text(name).into(),
        ..Default::default()
    }
}
pub(super) fn read(format: &str, bytes: &[u8], assets: Option<&mut Vec<Asset>>) -> Result<Score> {
    let data: Value = if format == "ustx" {
        serde_saphyr::from_slice(bytes)?
    } else {
        let bytes = bytes
            .strip_prefix(b"\xef\xbb\xbf")
            .unwrap_or(bytes)
            .trim_ascii_end();
        serde_json::from_slice(bytes.strip_suffix(&[0]).unwrap_or(bytes))?
    };
    match format {
        "ustx" => ustx(&data),
        "s5p" => s5p(&data),
        "ppsf" => ppsf(&data["ppsf"]["project"]),
        _ => vpr(&data, assets),
    }
}
fn ppsf(p: &Value) -> Result<Score> {
    let mut s = Score {
        name: text(&p["name"]).into(),
        ..Default::default()
    };
    let t = &p["tempo"];
    let m = &p["meter"];
    let seq = |v: &Value| {
        if v["use_sequence"] == true {
            list(&v["sequence"]).to_vec()
        } else {
            vec![]
        }
    };
    let tempos = seq(t);
    let meters = seq(m);
    if !tempos.iter().any(|v| v["tick"] == 0) {
        s.tempo(0, real(&t["const"])? / 10000.)?
    }
    for v in tempos {
        s.tempo(int(&v["tick"])?, real(&v["value"])? / 10000.)?
    }
    if !meters.iter().any(|v| v["measure"] == 0) {
        s.meter(0, int(&m["const"]["nume"])?, int(&m["const"]["denomi"])?)?
    }
    for v in meters {
        s.meter(int(&v["measure"])?, int(&v["nume"])?, int(&v["denomi"])?)?
    }
    for t in list(&p["dvl_track"]) {
        let mut l = lane(&t["name"]);
        for n in list(&t["events"]) {
            if n["enabled"] == false {
                continue;
            }
            l.notes.push(note(
                int(&n["pos"])?,
                int(&n["length"])?,
                int(&n["note_number"])?,
                text(&n["lyric"]),
                n["symbols"].as_str(),
            )?)
        }
        s.tracks.push(l)
    }
    Ok(s)
}
const BLICK: f64 = 1470000.;
fn s5p(p: &Value) -> Result<Score> {
    let mut s = Score::default();
    for v in list(&p["tempo"]) {
        s.tempo(
            (real(&v["position"])? / BLICK).round() as i64,
            real(&v["beatPerMinute"])?,
        )?
    }
    for v in list(&p["meter"]) {
        s.meter(
            int(&v["measure"])?,
            int(&v["beatPerMeasure"])?,
            int(&v["beatGranularity"])?,
        )?
    }
    for t in p["tracks"].as_array().context("Missing S5P tracks")? {
        let mut l = lane(&t["name"]);
        for n in list(&t["notes"]) {
            l.notes.push(note(
                (real(&n["onset"])? / BLICK).round() as i64,
                (real(&n["duration"])? / BLICK).round() as i64,
                int(&n["pitch"])?,
                text(&n["lyric"]),
                n["phoneme"].as_str(),
            )?)
        }
        let params = &t["parameters"];
        let interval = params["interval"].as_f64().unwrap_or(5512500.);
        let mut points = BTreeMap::new();
        for pair in list(&params["pitchDelta"]).chunks_exact(2) {
            points.insert(
                (real(&pair[0])? * interval / BLICK).round() as i64,
                real(&pair[1])? / 100.,
            );
        }
        l.set_pitch(points, false);
        s.tracks.push(l)
    }
    Ok(s)
}
fn ustx(p: &Value) -> Result<Score> {
    let mut s = Score {
        name: text(&p["name"]).into(),
        ..Default::default()
    };
    let resolution = p["resolution"].as_f64().unwrap_or(480.);
    ensure!(resolution >= 1., "Invalid USTX resolution");
    let tick = |t: i64| (t as f64 * 480. / resolution).round() as i64;
    for v in list(&p["tempos"]) {
        s.tempo(tick(int(&v["position"])?), real(&v["bpm"])?)?
    }
    if s.tempos.is_empty() {
        s.tempo(0, p["bpm"].as_f64().unwrap_or(120.))?
    }
    for v in list(&p["time_signatures"]) {
        s.meter(
            int(&v["bar_position"])?,
            int(&v["beat_per_bar"])?,
            int(&v["beat_unit"])?,
        )?
    }
    if s.time_signatures.is_empty() {
        s.meter(
            0,
            p["beat_per_bar"].as_i64().unwrap_or(4),
            p["beat_unit"].as_i64().unwrap_or(4),
        )?
    }
    for t in list(&p["tracks"]) {
        s.tracks.push(lane(&t["track_name"]))
    }
    let mut curves = vec![BTreeMap::new(); s.tracks.len()];
    for part in p["voice_parts"]
        .as_array()
        .context("Missing USTX voice parts")?
    {
        let i = int(&part["track_no"])? as usize;
        let start = int(&part["position"])?;
        let mut l = Lane::default();
        ensure!(i < s.tracks.len(), "Missing USTX track");
        l.name = text(&part["name"]).into();
        for n in list(&part["notes"]) {
            let lyric = text(&n["lyric"]);
            let (lyric, phones) = lyric
                .strip_suffix(']')
                .and_then(|v| v.rsplit_once('['))
                .map_or((lyric, None), |(a, b)| (a.trim_end(), Some(b)));
            l.notes.push(note(
                tick(start + int(&n["position"])?),
                tick(int(&n["duration"])?),
                int(&n["tone"])?,
                lyric,
                phones,
            )?);
        }
        super::openutau::pitch(&s, &l.notes, list(&part["notes"]), &mut curves[i])?;
        if s.tracks[i].name.is_empty() {
            s.tracks[i].name = l.name;
        }
        s.tracks[i].notes.extend(l.notes);
        for c in list(&part["curves"]).iter().filter(|c| c["abbr"] == "pitd") {
            let mut previous: Option<(i64, f64)> = None;
            for (x, y) in list(&c["xs"]).iter().zip(list(&c["ys"])) {
                let time = tick(start + int(x)?);
                let value = real(y)? / 100.;
                if let Some((begin, level)) = previous
                    && value != level
                {
                    ensure!(
                        time >= begin && time - begin <= 10_000_000,
                        "Invalid USTX curve span"
                    );
                    for t in (begin + 5..time).step_by(5) {
                        *curves[i].entry(t).or_default() +=
                            level + (value - level) * (t - begin) as f64 / (time - begin) as f64;
                    }
                }
                *curves[i].entry(time).or_default() += value;
                previous = Some((time, value));
            }
        }
    }
    for (l, c) in s.tracks.iter_mut().zip(curves) {
        let points: Vec<_> = c.into_iter().collect();
        let reduced = points
            .iter()
            .copied()
            .enumerate()
            .filter_map(|(i, point)| {
                (i == 0
                    || i + 1 == points.len()
                    || points[i - 1].1 != point.1
                    || points[i + 1].1 != point.1)
                    .then_some(point)
            })
            .collect();
        l.set_pitch(reduced, false)
    }
    Ok(s)
}
fn vpr(p: &Value, mut assets: Option<&mut Vec<Asset>>) -> Result<Score> {
    let mut s = Score {
        name: text(&p["title"]).into(),
        ..Default::default()
    };
    let master = &p["masterTrack"];
    if master["tempo"]["global"]["isEnabled"] == true {
        s.tempo(0, real(&master["tempo"]["global"]["value"])? / 100.)?
    } else {
        for v in list(&master["tempo"]["events"]) {
            s.tempo(int(&v["pos"])?, real(&v["value"])? / 100.)?
        }
    }
    for v in list(&master["timeSig"]["events"]) {
        s.meter(int(&v["bar"])?, int(&v["numer"])?, int(&v["denom"])?)?
    }
    for t in p["tracks"].as_array().context("Missing VPR tracks")? {
        let mut l = lane(&t["name"]);
        let mut curve = BTreeMap::new();
        for part in list(&t["parts"]) {
            let start = int(&part["pos"])?;
            if t["type"] == 1 {
                if let Some(files) = assets.as_mut()
                    && let Some(file) = part["wav"]["name"].as_str()
                {
                    files.push(Asset {
                        entry: format!("Project/Audio/{file}"),
                        name: part["wav"]["originalName"].as_str().unwrap_or(file).into(),
                        track_name: if l.name.is_empty() {
                            text(&part["name"]).into()
                        } else {
                            l.name.clone()
                        },
                        onset_blick: blick(start).map_err(anyhow::Error::msg)?,
                        region: part.get("region").cloned(),
                        muted: t["isMuted"] == true,
                        ..Default::default()
                    })
                }
                continue;
            }
            for n in list(&part["notes"]) {
                l.notes.push(note(
                    start + int(&n["pos"])?,
                    int(&n["duration"])?,
                    int(&n["number"])?,
                    text(&n["lyric"]),
                    n["phoneme"].as_str(),
                )?)
            }
            let mut ranges = BTreeMap::new();
            let mut bends = vec![];
            for c in list(&part["controllers"]) {
                for e in list(&c["events"]) {
                    let tick = start + int(&e["pos"])?;
                    match text(&c["name"]) {
                        "pitchBendSens" => {
                            ranges.insert(tick, real(&e["value"])?);
                        }
                        "pitchBend" => bends.push((tick, real(&e["value"])?)),
                        _ => {}
                    }
                }
            }
            for (tick, bend) in bends {
                curve.insert(
                    tick,
                    bend * ranges.range(..=tick).next_back().map_or(2., |(_, v)| *v) / 8192.,
                );
            }
        }
        if t["type"] != 1 {
            l.set_pitch(curve, false);
            s.tracks.push(l)
        }
    }
    Ok(s)
}
pub(super) fn write(s: &Score, format: &str) -> Result<Vec<u8>> {
    let mut tracks = vec![];
    let mut parts = vec![];
    let mut root = match format {
        "ustx" => {
            json!({
                "name": s.name,
                "comment": "",
                "output_dir": "Vocal",
                "cache_dir": "UCache",
                "ustx_version": "0.6",
                "resolution": 480,
                "bpm": s.tempos.first().map_or(120.,|t|t.bpm),
                "beat_per_bar": s.time_signatures.first().map_or(4,|m|m.numerator),
                "beat_unit": s.time_signatures.first().map_or(4,|m|m.denominator),
                "wave_parts": []
            })
        }
        "s5p" => {
            json!({
                "version": 7,
                "instrumental": {"filename": "","offset": 0},
                "mixer": {"gainInstrumentalDecibel": 0,"gainVocalMasterDecibel": 0,"instrumentalMuted": false,"vocalMasterMuted": false}
            })
        }
        _ => serde_json::from_str(include_str!("vpr.json"))?,
    };
    let mut tempos = vec![];
    let mut meters = vec![];
    for t in &s.tempos {
        let item = match format {
            "ustx" => json!({"position":t.tick_position,"bpm":t.bpm}),
            "s5p" => {
                json!({"position":blick(t.tick_position).map_err(anyhow::Error::msg)?,"beatPerMinute":t.bpm})
            }
            _ => json!({"pos":t.tick_position,"value":(t.bpm*100.).round() as i64}),
        };
        tempos.push(item);
    }
    for m in &s.time_signatures {
        let item = match format {
            "ustx" => {
                json!({"bar_position":m.measure_position,"beat_per_bar":m.numerator,"beat_unit":m.denominator})
            }
            "s5p" => {
                json!({"measure":m.measure_position,"beatPerMeasure":m.numerator,"beatGranularity":m.denominator})
            }
            _ => json!({"bar":m.measure_position,"numer":m.numerator,"denom":m.denominator}),
        };
        meters.push(item);
    }
    for (i, l) in s.tracks.iter().enumerate() {
        let mut notes = vec![];
        for n in &l.notes {
            let dur = n.tick_off - n.tick_on;
            let lyric = n
                .phoneme
                .as_ref()
                .map_or_else(|| n.lyric.clone(), |p| format!("{} [{p}]", n.lyric));
            let item = match format {
                "ustx" => json!({
                    "position": n.tick_on,
                    "duration": dur,
                    "tone": n.key,
                    "lyric": lyric,
                    "pitch": {"data": [{"x": -1,"y": 0,"shape": "io"},{"x": 1,"y": 0,"shape": "io"}],"snap_first": true},
                    "vibrato": {"length": 0,"period": 175,"depth": 25,"in": 10,"out": 10,"shift": 0,"drift": 0}
                }),
                "s5p" => json!({
                    "duration": blick(dur).map_err(anyhow::Error::msg)?,
                    "onset": blick(n.tick_on).map_err(anyhow::Error::msg)?,
                    "pitch": n.key,
                    "lyric": n.lyric
                }),
                _ => json!({
                    "duration": dur,
                    "exp": {"opening": 127},
                    "isProtected": n.phoneme.is_some(),
                    "lyric": n.lyric,
                    "number": n.key,
                    "phoneme": n.phoneme.as_deref().unwrap_or("a"),
                    "pos": n.tick_on,
                    "velocity": 64,
                    "vibrato": {"type": 0,"duration": 0},
                    "singingSkill": {"duration": 158,"weight": {"pre": 64,"post": 64}}
                }),
            };
            notes.push(item);
        }
        let curve = l.curve(false);
        match format {
            "ustx" => {
                tracks.push(
                    json!({"track_name":l.name,"phonemizer":"OpenUtau.Core.DefaultPhonemizer"}),
                );
                // OpenUtau interpolates between samples. Hold each step to the preceding grid point.
                let mut xs = Vec::new();
                let mut ys = Vec::new();
                for (tick, value) in curve {
                    if let Some(&prev) = xs.last()
                        && tick - prev > 5
                    {
                        xs.push(tick - 5);
                        ys.push(ys[ys.len() - 1]);
                    }
                    xs.push(tick);
                    ys.push((value * 100.).round() as i64);
                }
                parts.push(json!({
                    "name": l.name,
                    "comment": "",
                    "track_no": i,
                    "position": 0,
                    "notes": notes,
                    "curves": [{"abbr": "pitd","xs": xs,"ys": ys}]
                }));
            }
            "s5p" => {
                let pitch: Vec<_> = curve
                    .iter()
                    .flat_map(|(x, y)| {
                        [
                            (*x as f64 * BLICK / 5512500.).round() as i64,
                            (y * 100.).round() as i64,
                        ]
                    })
                    .collect();
                tracks.push(json!({
                    "name": l.name,
                    "color": "15e879",
                    "dbDefaults": {},
                    "dbName": "",
                    "displayOrder": i,
                    "mixer": {"gainDecibel": 0,"pan": 0,"muted": false,"solo": false,"engineOn": true,"display": true},
                    "notes": notes,
                    "parameters": {"interval": 5512500,"pitchDelta": pitch,"breathiness": [0,0],"gender": [0,0],"loudness": [0,0],"tension": [0,0],"vibratoEnv": [0,0],"voicing": [0,0]}
                }))
            }
            _ => {
                let mut track = root["tracks"][0].clone();
                track["name"] = json!(l.name);
                track["busNo"] = json!(i);
                let part = &mut track["parts"][0];
                part["duration"] = json!(l.end());
                part["notes"] = json!(notes);
                let events: Vec<_> = curve
                    .iter()
                    .map(|(x, y)| {
                        json!({
                            "pos": x,
                            "value": (y*4096.).round().clamp(-8192.,8191.) as i64
                        })
                    })
                    .collect();
                part["controllers"] = json!([{"name":"pitchBend","events":events}]);
                tracks.push(track)
            }
        }
    }
    root["tracks"] = json!(tracks);
    match format {
        "ustx" => {
            let defaults: Value = serde_saphyr::from_str(include_str!("ustx.yaml"))?;
            root["expressions"] = defaults["expressions"].clone();
            root["tempos"] = json!(tempos);
            root["time_signatures"] = json!(meters);
            root["voice_parts"] = json!(parts);
            Ok(serde_saphyr::to_string(&root)?.into_bytes())
        }
        "s5p" => {
            root["tempo"] = json!(tempos);
            root["meter"] = json!(meters);
            Ok(serde_json::to_vec(&root)?)
        }
        _ => {
            root["title"] = json!(s.name);
            root["masterTrack"]["tempo"]["events"] = json!(tempos);
            root["masterTrack"]["timeSig"]["events"] = json!(meters);
            archive::pack(vec![(
                "Project/sequence.json".into(),
                serde_json::to_vec(&root)?,
            )])
        }
    }
}
