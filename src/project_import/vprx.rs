//! Pure-Rust reader for .vprx. It emits the same universal document that
//! `data::project` consumes, so no Node.js is needed. Audio referenced by the
//! project is extracted later by `archive::extract`, which opens the zip entry
//! named by `Asset::entry`.
use super::{data, Asset};
use crate::model::Project;
use serde_json::{json, Value};
use std::{fs::File, io::Read, path::Path};

pub struct Native {
    pub project: Project,
    pub assets: Vec<Asset>,
    pub dropped: Vec<String>,
}

fn ext(path: &Path) -> String {
    path.extension()
        .and_then(|e| e.to_str())
        .unwrap_or("")
        .to_ascii_lowercase()
}

pub fn is_vprx(path: &Path) -> bool {
    ext(path) == "vprx"
}

pub fn read(path: &Path) -> Result<Native, String> {
    let name = path
        .file_stem()
        .and_then(|n| n.to_str())
        .unwrap_or("")
        .to_string();
    vprx(path, &name)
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
        dropped.push(format!(
            "{skipped} note(s) that were muted or had an invalid range"
        ));
    }
}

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
        if let Some(v) = master["tempo"]["global"]["value"]
            .as_f64()
            .filter(|v| *v > 0.0)
        {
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
        let track_name = track["name"]
            .as_str()
            .filter(|n| !n.is_empty())
            .map(String::from)
            .unwrap_or_else(|| format!("Track {}", index + 1));
        let mut notes = Vec::new();
        for part in track["parts"].as_array().into_iter().flatten() {
            let part_pos = part["pos"].as_i64().unwrap_or(0);
            if let Some(list) = part["notes"].as_array() {
                if part
                    .get("controllers")
                    .and_then(|c| c.as_array())
                    .is_some_and(|c| !c.is_empty())
                {
                    curves = true;
                }
                for n in list {
                    let (Some(pos), Some(dur), Some(key)) = (
                        n["pos"].as_i64(),
                        n["duration"].as_i64(),
                        n["number"].as_i64(),
                    ) else {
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
                let file_name = wav.replace('\\', "/").rsplit('/').next().unwrap_or(wav).to_string();
                assets.push(Asset {
                    track_name: part["name"]
                        .as_str()
                        .filter(|n| !n.is_empty())
                        .unwrap_or(&track_name)
                        .to_string(),
                    onset_blick: data::blick(part_pos)?,
                    existing_group: None,
                    entry: format!("Project/Audio/{wav}"),
                    name: file_name,
                    region: part.get("region").cloned(),
                    muted: track["isMuted"] == true || part["isMuted"] == true,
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
    let value = document(name, prefix, lanes, tempos, sigs);
    let document: data::Document =
        serde_json::from_value(value).map_err(|e| format!("Invalid VPRX project: {e}"))?;
    let project = data::project(document)?;
    Ok(Native {
        project,
        assets,
        dropped,
    })
}
