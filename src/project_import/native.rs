//! Pure-Rust readers for .vprx, .ust and .ustx. They emit the same universal
//! document that `data::project` consumes, so no Node.js is needed.
use super::{data, Asset};
use saphyr::{LoadableYamlNode, Yaml};
use serde_json::{json, Value};
use std::{collections::BTreeMap, fs::File, io::Read, path::{Path, PathBuf}};

pub struct Native {
    pub data: Value,
    pub assets: Vec<Asset>,
    pub dropped: Vec<String>,
}

fn ext(path: &Path) -> String {
    path.extension().and_then(|e| e.to_str()).unwrap_or("").to_ascii_lowercase()
}

pub fn is_vprx(path: &Path) -> bool {
    ext(path) == "vprx"
}

/// Returns None when the file is not handled natively (e.g. a zipped UST bundle).
pub fn read(path: &Path) -> Result<Option<Native>, String> {
    let name = path.file_stem().and_then(|n| n.to_str()).unwrap_or("").to_string();
    match ext(path).as_str() {
        "vprx" => vprx(path, &name).map(Some),
        "ust" => {
            let bytes = std::fs::read(path).map_err(|e| e.to_string())?;
            if bytes.starts_with(b"PK") {
                return Ok(None);
            }
            ust(&bytes, &name).map(Some)
        }
        "ustx" => {
            let bytes = std::fs::read(path).map_err(|e| e.to_string())?;
            ustx(&bytes, &name).map(Some)
        }
        _ => Ok(None),
    }
}

fn note_json(key: i64, on: i64, off: i64, lyric: &str, phoneme: Option<&str>) -> Value {
    json!({"key": key, "tickOn": on, "tickOff": off, "lyric": lyric, "phoneme": phoneme})
}

fn dedupe<T: Copy>(mut items: Vec<(i64, T)>) -> Vec<(i64, T)> {
    items.sort_by_key(|i| i.0);
    let mut out: Vec<(i64, T)> = Vec::new();
    for item in items {
        if let Some(last) = out.last_mut().filter(|l| l.0 == item.0) {
            *last = item;
        } else {
            out.push(item);
        }
    }
    out
}

fn document(
    name: &str,
    prefix: i64,
    lanes: Vec<(String, Vec<Value>)>,
    tempos: Vec<(i64, f64)>,
    sigs: Vec<(i64, (u32, u32))>,
) -> Value {
    let mut tempos = dedupe(tempos);
    if let Some(first) = tempos.first().copied().filter(|t| t.0 > 0) {
        tempos.insert(0, (0, first.1));
    }
    let mut sigs = dedupe(sigs);
    if let Some(first) = sigs.first().copied().filter(|s| s.0 > 0) {
        sigs.insert(0, (0, first.1));
    }
    json!({
        "formatVersion": 1,
        "project": {
            "name": name,
            "measurePrefix": prefix,
            "tracks": lanes.into_iter().map(|(n, notes)| json!({"name": n, "notes": notes})).collect::<Vec<_>>(),
            "tempos": tempos.into_iter().map(|(t, b)| json!({"tickPosition": t, "bpm": b})).collect::<Vec<_>>(),
            "timeSignatures": sigs.into_iter().map(|(m, (n, d))| json!({"measurePosition": m, "numerator": n, "denominator": d})).collect::<Vec<_>>(),
        }
    })
}

fn note_dropped(dropped: &mut Vec<String>, skipped: usize) {
    if skipped > 0 {
        dropped.push(format!("{skipped} note(s) that were muted or had an invalid range"));
    }
}

// ---------------------------------------------------------------- VPRX

pub fn vprx(path: &Path, name: &str) -> Result<Native, String> {
    let file = File::open(path).map_err(|e| e.to_string())?;
    let mut zip = zip::ZipArchive::new(file).map_err(|e| format!("Invalid VPRX file: {e}"))?;
    let mut text = String::new();
    zip.by_name("Project/sequence.json")
        .map_err(|_| "The VPRX file has no Project/sequence.json".to_string())?
        .read_to_string(&mut text)
        .map_err(|e| e.to_string())?;
    let seq: Value = serde_json::from_str(text.trim_start_matches('\u{feff}'))
        .map_err(|e| format!("Invalid VPRX sequence: {e}"))?;
    let master = &seq["masterTrack"];
    let mut tempos = Vec::new();
    if master["tempo"]["global"]["isEnabled"] == true {
        if let Some(v) = master["tempo"]["global"]["value"].as_f64().filter(|v| *v > 0.0) {
            tempos.push((0, v / 100.0));
        }
    } else {
        for e in master["tempo"]["events"].as_array().into_iter().flatten() {
            if let (Some(p), Some(v)) = (e["pos"].as_i64(), e["value"].as_f64().filter(|v| *v > 0.0)) {
                tempos.push((p, v / 100.0));
            }
        }
    }
    let mut sigs = Vec::new();
    for e in master["timeSig"]["events"].as_array().into_iter().flatten() {
        if let (Some(b), Some(n), Some(d)) = (e["bar"].as_i64(), e["numer"].as_u64(), e["denom"].as_u64()) {
            if n > 0 && d > 0 {
                sigs.push((b, (n as u32, d as u32)));
            }
        }
    }
    let prefix = master["measureOffset"].as_i64().unwrap_or(0);
    let mut lanes = Vec::new();
    let mut assets = Vec::new();
    let mut dropped = Vec::new();
    let mut skipped = 0usize;
    let (mut curves, mut vibrato) = (false, false);
    for (index, track) in seq["tracks"].as_array().into_iter().flatten().enumerate() {
        let track_name = track["name"].as_str().filter(|n| !n.is_empty()).map(String::from)
            .unwrap_or_else(|| format!("Track {}", index + 1));
        let mut notes = Vec::new();
        for part in track["parts"].as_array().into_iter().flatten() {
            let part_pos = part["pos"].as_i64().unwrap_or(0);
            if let Some(list) = part["notes"].as_array() {
                if part.get("controllers").and_then(|c| c.as_array()).is_some_and(|c| !c.is_empty()) {
                    curves = true;
                }
                for n in list {
                    let (Some(pos), Some(dur), Some(key)) = (n["pos"].as_i64(), n["duration"].as_i64(), n["number"].as_i64()) else {
                        skipped += 1;
                        continue;
                    };
                    if n["isMuted"] == true || dur <= 0 || !(0..=127).contains(&key) {
                        skipped += 1;
                        continue;
                    }
                    if n["vibrato"]["type"].as_i64().unwrap_or(0) != 0 {
                        vibrato = true;
                    }
                    let phoneme = n["phoneme"].as_str().filter(|p| !p.is_empty());
                    let lyric = n["lyric"].as_str().unwrap_or("");
                    notes.push(note_json(key, part_pos + pos, part_pos + pos + dur, lyric, phoneme));
                }
            } else if let Some(wav) = part["wav"]["name"].as_str() {
                assets.push(Asset {
                    track_name: part["name"].as_str().filter(|n| !n.is_empty()).unwrap_or(&track_name).to_string(),
                    onset_blick: data::blick(part_pos)?,
                    existing_group: None,
                    path: None,
                    region: part.get("region").cloned(),
                    muted: track["isMuted"] == true || part["isMuted"] == true,
                    entry: Some(format!("Project/Audio/{wav}")),
                });
            }
        }
        if !notes.is_empty() {
            lanes.push((track_name, notes));
        }
    }
    note_dropped(&mut dropped, skipped);
    if curves {
        dropped.push("Pitch and expression curves".into());
    }
    if vibrato {
        dropped.push("Vibrato settings".into());
    }
    Ok(Native { data: document(name, prefix, lanes, tempos, sigs), assets, dropped })
}

/// Copies the audio referenced by `files` out of the .vprx into a new folder.
pub fn extract_vprx(source: &Path, destination: &Path, mut files: Vec<Asset>) -> Result<(Vec<Asset>, PathBuf), String> {
    let stem = source.file_stem().and_then(|n| n.to_str()).unwrap_or("project");
    let folder = destination.join(format!("{stem}_audio"));
    std::fs::create_dir_all(&folder).map_err(|e| e.to_string())?;
    let mut zip = zip::ZipArchive::new(File::open(source).map_err(|e| e.to_string())?)
        .map_err(|e| format!("Invalid VPRX file: {e}"))?;
    for file in &mut files {
        let entry = file.entry.clone().ok_or("Archived audio lacks an entry name")?;
        let name = Path::new(&entry).file_name().ok_or("Invalid archived audio name")?;
        let mut bytes = Vec::new();
        zip.by_name(&entry)
            .map_err(|_| format!("Archived audio {entry} is missing"))?
            .read_to_end(&mut bytes)
            .map_err(|e| e.to_string())?;
        let path = folder.join(name);
        crate::storage::atomic_write(&path, &bytes)?;
        file.path = Some(path);
    }
    Ok((files, folder))
}

// ----------------------------------------------------------------- UST

fn decode(bytes: &[u8]) -> String {
    let head = String::from_utf8_lossy(&bytes[..bytes.len().min(1024)]);
    let label = head
        .lines()
        .take(10)
        .find_map(|l| l.trim().strip_prefix("Charset=").map(|v| v.trim().to_string()));
    let encoding = label
        .and_then(|l| encoding_rs::Encoding::for_label(l.as_bytes()))
        .or_else(|| std::str::from_utf8(bytes).is_ok().then_some(encoding_rs::UTF_8))
        .unwrap_or(encoding_rs::SHIFT_JIS);
    encoding.decode(bytes).0.into_owned()
}

fn field<'a>(fields: &'a [(String, String)], key: &str) -> Option<&'a str> {
    fields.iter().find(|(k, _)| k.eq_ignore_ascii_case(key)).map(|(_, v)| v.as_str())
}

fn int(text: Option<&str>) -> Option<i64> {
    let text = text?.trim();
    text.parse::<i64>().ok().or_else(|| text.parse::<f64>().ok().map(|f| f as i64))
}

pub fn ust(bytes: &[u8], name: &str) -> Result<Native, String> {
    let text = decode(bytes);
    let mut sections: Vec<(String, Vec<(String, String)>)> = Vec::new();
    for line in text.lines() {
        let line = line.trim();
        if line.starts_with("[#") && line.ends_with(']') {
            sections.push((line[2..line.len() - 1].to_string(), Vec::new()));
        } else if let Some((k, v)) = line.split_once('=') {
            if let Some(section) = sections.last_mut() {
                section.1.push((k.trim().to_string(), v.trim().to_string()));
            }
        }
    }
    if !sections.iter().any(|(n, _)| n.eq_ignore_ascii_case("SETTING")) {
        return Err("This is not a valid UST file".into());
    }
    let setting = sections.iter().find(|(n, _)| n.eq_ignore_ascii_case("SETTING")).map(|s| s.1.as_slice()).unwrap_or(&[]);
    let project_name = field(setting, "ProjectName").filter(|n| !n.is_empty()).unwrap_or(name).to_string();
    let valid = |t: f64| t > 0.0 && t <= 1000.0;
    let mut tempos = Vec::new();
    let initial = field(setting, "Tempo").and_then(|t| t.parse::<f64>().ok()).filter(|t| valid(*t));
    if let Some(t) = initial {
        tempos.push((0, t));
    }
    let (mut last_pos, mut last_end) = (0i64, 0i64);
    let mut notes = Vec::new();
    let (mut pitch, mut other) = (false, false);
    for (section, fields) in &sections {
        if section.is_empty() || !section.chars().all(|c| c.is_ascii_digit()) {
            continue;
        }
        let length = int(field(fields, "Length"));
        let (delta, duration) = (int(field(fields, "Delta")), int(field(fields, "Duration")));
        let (pos, dur, slot) = match (delta, duration, length) {
            (Some(delta), Some(duration), Some(length)) => (last_pos + delta, duration, length),
            _ => (last_end, length.unwrap_or(0), length.unwrap_or(0)),
        };
        last_pos = pos;
        last_end = pos + slot;
        if let Some(t) = field(fields, "Tempo").and_then(|t| t.parse::<f64>().ok()).filter(|t| valid(*t)) {
            if initial.is_none() && tempos.is_empty() {
                tempos.push((0, t));
            }
            tempos.push((pos, t));
        }
        if ["PBS", "PBW", "PBY", "VBR"].iter().any(|k| field(fields, k).is_some_and(|v| !v.is_empty())) {
            pitch = true;
        }
        if ["Envelope", "Flags", "Modulation", "Intensity"].iter().any(|k| field(fields, k).is_some_and(|v| !v.is_empty())) {
            other = true;
        }
        let lyric = field(fields, "Lyric").unwrap_or("").trim();
        if lyric.is_empty() || lyric.eq_ignore_ascii_case("r") {
            continue;
        }
        let lyric = lyric.trim_start_matches('?').trim_start_matches('!');
        let Some(key) = int(field(fields, "NoteNum")).filter(|k| (0..=127).contains(k)) else { continue };
        if dur <= 0 {
            continue;
        }
        notes.push(note_json(key, pos, pos + dur, lyric, None));
    }
    if notes.is_empty() {
        return Err("The UST file contains no notes".into());
    }
    let mut dropped = Vec::new();
    if pitch {
        dropped.push("Pitch bends and vibrato".into());
    }
    if other {
        dropped.push("Envelopes, flags and per-note expression values".into());
    }
    Ok(Native { data: document(&project_name, 0, vec![(project_name.clone(), notes)], tempos, Vec::new()), assets: Vec::new(), dropped })
}

// ---------------------------------------------------------------- USTX

fn get<'a, 'b>(y: &'a Yaml<'b>, key: &str) -> Option<&'a Yaml<'b>> {
    y.as_mapping_get(key)
}

fn seq<'a, 'b>(y: &'a Yaml<'b>, key: &str) -> Vec<&'a Yaml<'b>> {
    let Some(s) = y.as_mapping_get(key) else { return Vec::new() };
    (0..).map_while(|i| s.as_sequence_get(i)).collect()
}

fn yint(y: &Yaml<'_>, key: &str) -> Option<i64> {
    let v = get(y, key)?;
    v.as_integer().or_else(|| v.as_floating_point().map(|f| f as i64))
}

fn ynum(y: &Yaml<'_>, key: &str) -> Option<f64> {
    let v = get(y, key)?;
    v.as_floating_point().or_else(|| v.as_integer().map(|i| i as f64))
}

fn ytext(y: &Yaml<'_>, key: &str) -> Option<String> {
    let v = get(y, key)?;
    v.as_str().map(String::from)
        .or_else(|| v.as_integer().map(|i| i.to_string()))
        .or_else(|| v.as_floating_point().map(|f| f.to_string()))
        .or_else(|| v.as_bool().map(|b| b.to_string()))
}

pub fn ustx(bytes: &[u8], name: &str) -> Result<Native, String> {
    let text = String::from_utf8_lossy(bytes);
    let text = text.trim_start_matches('\u{feff}');
    let docs = Yaml::load_from_str(text).map_err(|e| format!("Invalid USTX file: {e}"))?;
    let root = docs.first().ok_or("The USTX file is empty")?;
    let resolution = yint(root, "resolution").filter(|r| *r > 0).unwrap_or(480);
    let scale = |t: i64| t * 480 / resolution;
    let mut tempos: Vec<(i64, f64)> = seq(root, "tempos")
        .into_iter()
        .filter_map(|t| Some((scale(yint(t, "position")?), ynum(t, "bpm")?)))
        .filter(|t| t.1 > 0.0)
        .collect();
    if tempos.is_empty() {
        if let Some(bpm) = ynum(root, "bpm").filter(|b| *b > 0.0) {
            tempos.push((0, bpm));
        }
    }
    let mut sigs: Vec<(i64, (u32, u32))> = seq(root, "time_signatures")
        .into_iter()
        .filter_map(|s| Some((yint(s, "bar_position")?, (yint(s, "beat_per_bar")? as u32, yint(s, "beat_unit")? as u32))))
        .filter(|s| s.1 .0 > 0 && s.1 .1 > 0)
        .collect();
    if sigs.is_empty() {
        if let (Some(n), Some(d)) = (yint(root, "beat_per_bar"), yint(root, "beat_unit")) {
            if n > 0 && d > 0 {
                sigs.push((0, (n as u32, d as u32)));
            }
        }
    }
    let track_names: Vec<String> = seq(root, "tracks").into_iter().map(|t| ytext(t, "track_name").unwrap_or_default()).collect();
    let mut lanes: BTreeMap<i64, Vec<Value>> = BTreeMap::new();
    let (mut pitch, mut phonemes, mut skipped) = (false, false, 0usize);
    for part in seq(root, "voice_parts") {
        let track_no = yint(part, "track_no").unwrap_or(0);
        let base = scale(yint(part, "position").unwrap_or(0));
        let lane = lanes.entry(track_no).or_default();
        for n in seq(part, "notes") {
            let (Some(pos), Some(dur), Some(tone)) = (yint(n, "position"), yint(n, "duration"), yint(n, "tone")) else {
                skipped += 1;
                continue;
            };
            let (on, off) = (base + scale(pos), base + scale(pos + dur));
            if off <= on || !(0..=127).contains(&tone) {
                skipped += 1;
                continue;
            }
            if get(n, "pitch").is_some_and(|p| !seq(p, "data").is_empty() && seq(p, "data").len() > 2) || get(n, "vibrato").is_some_and(|v| ynum(v, "length").unwrap_or(0.0) > 0.0) {
                pitch = true;
            }
            if !seq(n, "phoneme_expressions").is_empty() || !seq(n, "phoneme_overrides").is_empty() {
                phonemes = true;
            }
            let lyric = ytext(n, "lyric").unwrap_or_default();
            lane.push(note_json(tone, on, off, &lyric, None));
        }
    }
    let lanes: Vec<(String, Vec<Value>)> = lanes
        .into_iter()
        .filter(|(_, notes)| !notes.is_empty())
        .map(|(no, notes)| {
            let name = track_names.get(no as usize).filter(|n| !n.is_empty()).cloned().unwrap_or_else(|| format!("Track {}", no + 1));
            (name, notes)
        })
        .collect();
    if lanes.is_empty() {
        return Err("The USTX file contains no notes".into());
    }
    let mut dropped = Vec::new();
    note_dropped(&mut dropped, skipped);
    if pitch {
        dropped.push("Pitch curves and vibrato".into());
    }
    if phonemes {
        dropped.push("Phoneme overrides and expressions".into());
    }
    if !seq(root, "wave_parts").is_empty() {
        dropped.push("Audio (wave) parts".into());
    }
    Ok(Native { data: document(name, 0, lanes, tempos, sigs), assets: Vec::new(), dropped })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ust_reads_notes_and_tempo() {
        let text = "[#SETTING]\nTempo=120\nCharset=UTF-8\n[#0000]\nLength=480\nLyric=a\nNoteNum=60\n[#0001]\nLength=480\nLyric=R\nNoteNum=60\n[#0002]\nLength=480\nLyric=i\nNoteNum=62\n[#TRACKEND]\n";
        let native = ust(text.as_bytes(), "t").unwrap();
        let notes = native.data["project"]["tracks"][0]["notes"].as_array().unwrap();
        assert_eq!(notes.len(), 2);
        assert_eq!(notes[1]["tickOn"], 960);
        data::project(native.data).unwrap();
    }

    #[test]
    fn ustx_reads_notes_and_tempo() {
        let text = "name: t\nresolution: 480\ntempos:\n- position: 0\n  bpm: 140\ntime_signatures:\n- bar_position: 0\n  beat_per_bar: 4\n  beat_unit: 4\ntracks:\n- track_name: Vox\nvoice_parts:\n- position: 480\n  track_no: 0\n  notes:\n  - position: 0\n    duration: 240\n    tone: 64\n    lyric: la\n";
        let native = ustx(text.as_bytes(), "t").unwrap();
        let notes = native.data["project"]["tracks"][0]["notes"].as_array().unwrap();
        assert_eq!(notes[0]["tickOn"], 480);
        assert_eq!(notes[0]["lyric"], "la");
        data::project(native.data).unwrap();
    }

    #[test]
    fn real_samples_import_when_paths_are_set() {
        for var in ["RYNTHV_IMPORT_VPRX", "RYNTHV_IMPORT_USTX"] {
            let Ok(path) = std::env::var(var) else { continue };
            let path = Path::new(&path);
            let native = read(path).unwrap().unwrap();
            let tracks = native.data["project"]["tracks"].as_array().unwrap().len();
            let notes: usize = native.data["project"]["tracks"].as_array().unwrap().iter().map(|t| t["notes"].as_array().unwrap().len()).sum();
            eprintln!("{var}: {tracks} tracks, {notes} notes, assets {}, dropped {:?}", native.assets.len(), native.dropped);
            assert!(notes > 0);
            data::project(native.data).unwrap();
        }
    }
}
