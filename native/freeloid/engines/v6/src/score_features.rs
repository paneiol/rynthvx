//! Score feature extraction: phoneme classes, frame records and frame rows.

use std::collections::{HashMap, HashSet};
use std::sync::LazyLock;

use crate::error::Result;
use crate::json::Json;
use crate::model_file::{ModelFile, PhonemeTable};
use crate::tables::{CLASS_LISTS, REPLACEMENTS, STATIC_NAMES};
use crate::types::V6Phoneme;

/// Frame period in seconds (160 samples at 32 kHz).
pub const PERIOD: f32 = 160.0 / 32000.0;
/// Width of one phoneme context record.
pub const RECORD_WIDTH: usize = 11;

const PHONEME_KEY: &str = "edc2ce94290a3b18bc7f745276643253";
const FRONTEND_KEY: &str = "a4ba655a061e6151f80574e6088492a0";
const MIN_DURATION: &str = "f962293ecd429e2bdcc6b736d5fbe03f";
const MAX_DURATION: &str = "52deffcc05ab8eef20105c2860706a51";
const NEXT_KEY: &str = "3abe629e45940435ab13470c11104d50";
const PREV_KEY: &str = "36cdeb254eea602bbf99240c5287b151";
const CLASSES_KEY: &str = "d809560074085c5b6f43bf86bd3bebd4";

static NUCLEI: LazyLock<HashSet<&'static str>> = LazyLock::new(|| {
    [
        "ih", "eh", "ae", "aa", "ah", "uh", "ax", "iy", "uw", "ao", "er", "ey", "ay", "oy", "ow",
        "aw", "a", "i", "u", "e", "o", "wo", "N", "i_n", "uei", "iE_n", "yE_r", "@N", "u@N", "@U",
        "ia", "i`", "@`", "i\\", "i@U", "aI", "uaI", "y_n", "7", "iN", "iE_r", "ua_n", "iUN", "AN",
        "ei", "AU", "uAN", "a_n", "iAN", "y{_n", "u@_n", "@_n", "uo", "UN", "iAU", "ua", "ia+1",
        "iE_r+1", "yE_r+1", "ua+1", "uo+1", "iAU+1", "i@U+1", "uaI+1", "uei+1", "iAN+1", "iUN+1",
        "iE_n+1", "y{_n+1", "u@N+1", "u@_n+1", "ua_n+1", "uAN+1", "y|CH", "a|CH", "i|CH", "u|CH",
        "o|CH", "SIL", "Sil", "BR", "Br",
    ]
    .into_iter()
    .collect()
});

static STATIC_NAME_SET: LazyLock<HashSet<&'static str>> =
    LazyLock::new(|| STATIC_NAMES.iter().copied().collect());

static REPLACEMENT_MAP: LazyLock<HashMap<&'static str, &'static str>> =
    LazyLock::new(|| REPLACEMENTS.iter().copied().collect());

pub fn nuclei() -> &'static HashSet<&'static str> {
    &NUCLEI
}

pub fn phoneme_class(name: &str) -> i32 {
    for (index, list) in CLASS_LISTS.iter().enumerate() {
        if list.contains(&name) {
            return index as i32;
        }
    }
    13
}

/// Reads the phoneme id table from a model root.
pub fn table(model: &Json) -> Result<PhonemeTable> {
    ModelFile::phoneme_table(model.get_property(PHONEME_KEY)?)
}

/// Resolves a phoneme name to its model id (0 if unknown).
pub fn phoneme_id(table: &PhonemeTable, name: &str) -> i32 {
    let resolved: String = if STATIC_NAME_SET.contains(name) {
        if table.contains_key(name) {
            name.to_owned()
        } else {
            REPLACEMENT_MAP
                .get(name)
                .map(|value| (*value).to_owned())
                .unwrap_or_else(|| name.to_owned())
        }
    } else {
        name.chars().filter(|c| c.is_ascii_alphabetic()).collect()
    };
    if resolved == "SIL" || resolved == "Sil" {
        return 0;
    }
    if resolved == "BR" || resolved == "Br" {
        return 1;
    }
    table.get(&resolved).copied().unwrap_or(0)
}

/// Merges "-" dash phonemes into the preceding phoneme's duration.
pub fn merge_dashes(phonemes: &[V6Phoneme]) -> Vec<V6Phoneme> {
    let mut result: Vec<V6Phoneme> = Vec::new();
    for p in phonemes {
        if p.name == "-" && !result.is_empty() {
            result.last_mut().unwrap().end = p.end;
        } else {
            result.push(p.clone());
        }
    }
    result
}

/// Replaces breath phonemes with silence, merging adjacent silences.
pub fn breath_to_silence(phonemes: &[V6Phoneme]) -> Vec<V6Phoneme> {
    let mut result: Vec<V6Phoneme> = Vec::new();
    for p in phonemes {
        if p.name != "br" {
            result.push(p.clone());
        } else if let Some(last) = result.last_mut() {
            if last.name == "sil" {
                last.end = p.end;
            } else {
                result.push(p.clone());
                result.last_mut().unwrap().name = "sil".to_owned();
            }
        } else {
            result.push(p.clone());
            result.last_mut().unwrap().name = "sil".to_owned();
        }
    }
    result
}

fn duration_feature(duration: f64, lo: f32, hi: f32) -> f32 {
    let a = lo.ln();
    let b = hi.ln();
    let x = (duration as f32).max(lo).ln();
    ((x - a + (x - a)) / (b - a) - 1.0f32).clamp(-1.0, 1.0)
}

fn phoneme_rows(model: &Json, phonemes: &[V6Phoneme], width: &mut usize) -> Result<Vec<f32>> {
    let cfg = model.get_property(FRONTEND_KEY)?;
    let tbl = table(model)?;
    let lo = cfg.get_property(MIN_DURATION)?.get_single()?;
    let hi = cfg.get_property(MAX_DURATION)?.get_single()?;
    let prev = cfg.get_property(PREV_KEY)?.get_int32()? as usize;
    let next = cfg.get_property(NEXT_KEY)?.get_int32()? as usize;
    let classes = cfg.get_property(CLASSES_KEY)?.get_int32()? as usize;
    let bas = classes + 4;
    let block = tbl.len() + bas;
    let n = phonemes.len();
    let contexts = 1 + prev + next;
    *width = block * contexts;
    let mut rows = vec![0.0f32; n * *width];
    let mut ctx = vec![0i32; contexts];
    for i in 0..n {
        ctx[0] = i as i32;
        for k in 0..prev {
            ctx[1 + k] = i as i32 - prev as i32 + k as i32;
        }
        for k in 0..next {
            ctx[1 + prev + k] = i as i32 + 1 + k as i32;
        }
        for c in 0..contexts {
            let clamped = ctx[c].clamp(0, n as i32 - 1) as usize;
            let p = &phonemes[clamped];
            let o = i * *width + c * block;
            rows[o] = duration_feature(p.duration(), lo, hi);
            let flag_index = if p.name.starts_with('!') { 1 } else { 2 };
            rows[o + flag_index] = 1.0;
            // The timing model uses `cls = -1` for boundary silences; the
            // reference unsigned arithmetic wraps that to the slot before the
            // class block. Use wrapping arithmetic so debug builds match.
            let class_index = (o + bas - classes).wrapping_add(p.cls as usize);
            rows[class_index] = 1.0;
            rows[o + bas + phoneme_id(&tbl, &p.name) as usize] = 1.0;
        }
    }
    Ok(rows)
}

/// Builds frame records: one 11-float record per phoneme, plus 3 contexts per
/// frame. Returns a flat vector of `frames * 3 * RECORD_WIDTH` floats.
pub fn frame_records(table: &PhonemeTable, phonemes: &[V6Phoneme], notes: bool) -> Vec<f32> {
    let n = phonemes.len();
    let mut recs = vec![[0.0f32; RECORD_WIDTH]; n];
    let mut cat = 0i32;
    let mut pid = phoneme_id(table, &phonemes[0].name);
    for i in 0..n {
        let p = &phonemes[i];
        let dash = p.name == "-";
        if !dash {
            pid = phoneme_id(table, &p.name);
        }
        let b48 = notes && p.note_start;
        let b49 = notes && p.nucleus;
        if b49 {
            cat = 1;
        } else if b48 {
            cat = 0;
        } else if cat == 1 || cat == 2 {
            cat = 2;
        }
        let k = (p.start / PERIOD as f64) as i32;
        let offset = (p.start - (k as f32 * PERIOD) as f64) as f32;
        recs[i] = [
            pid as f32,
            if b48 { 1.0 } else { 0.0 },
            if b49 { 1.0 } else { 0.0 },
            if NUCLEI.contains(p.name.as_str()) {
                1.0
            } else {
                0.0
            },
            if dash { 1.0 } else { 0.0 },
            p.duration() as f32,
            offset,
            if notes { p.pitch } else { 0.0 },
            cat as f32,
            0.0,
            0.0,
        ];
    }
    let frames = (phonemes.last().unwrap().end / PERIOD as f64).ceil() as i32;
    let mut none = [0.0f32; RECORD_WIDTH];
    none[5] = 1.0;
    let mut output = vec![0.0f32; frames as usize * 3 * RECORD_WIDTH];
    let put = |output: &mut [f32], f: i32, ctx: i32, values: &[f32; RECORD_WIDTH]| {
        let base = ((f as usize * 3 + ctx as usize) * RECORD_WIDTH) as usize;
        output[base..base + RECORD_WIDTH].copy_from_slice(values);
    };
    let field_index = |f: i32, ctx: i32, index: usize| -> usize {
        (f as usize * 3 + ctx as usize) * RECORD_WIDTH + index
    };
    let mut first = 0i32;
    for i in 0..n {
        let last = ((phonemes[i].end / PERIOD as f64).ceil() as i32).min(frames);
        for k in 0..last - first {
            let f = first + k;
            put(&mut output, f, 0, &recs[i]);
            output[field_index(f, 0, 6)] = k as f32 * PERIOD + recs[i][6];
            put(
                &mut output,
                f,
                1,
                if i < n - 1 { &recs[i + 1] } else { &none },
            );
            output[field_index(f, 1, 6)] = 0.0;
            put(&mut output, f, 2, if i > 0 { &recs[i - 1] } else { &none });
            output[field_index(f, 2, 6)] = 0.0;
        }
        first = first.max(last);
    }
    for k in 0..frames - first {
        let f = first + k;
        put(&mut output, f, 0, &recs[n - 1]);
        output[field_index(f, 0, 6)] = k as f32 * PERIOD + recs[n - 1][6];
        put(&mut output, f, 1, &none);
    }
    for i in 0..n {
        if recs[i][8] != 1.0 {
            continue;
        }
        let mut total = phonemes[i].duration() as f32;
        let mut j = i + 1;
        while j < n && recs[j][8] >= 2.0 {
            total += phonemes[j].duration() as f32;
            j += 1;
        }
        let start = phonemes[i].start as f32;
        if total < 1e-5 {
            continue;
        }
        let a = (start / PERIOD).clamp(0.0, frames as f32) as i32;
        let b = ((total + start) / PERIOD + 1.0).clamp(0.0, frames as f32) as i32;
        for f in a..b {
            output[field_index(f, 0, 10)] = f as f32 * PERIOD - start;
            output[field_index(f, 0, 9)] = total;
        }
    }
    output
}

/// Builds per-frame feature rows (width = model row width + 4).
pub fn frame_rows(
    model: &Json,
    phonemes: &[V6Phoneme],
    frames: &mut i32,
    width: &mut usize,
) -> Result<Vec<f32>> {
    let mut row_width = 0usize;
    let rows = phoneme_rows(model, phonemes, &mut row_width)?;
    *frames = (phonemes.last().unwrap().end / PERIOD as f64) as i32;
    *width = row_width + 4;
    let frame_count = *frames as usize;
    let mut output = vec![0.0f32; frame_count * *width];
    let mut phoneme_of = vec![phonemes.len() as i32 - 1; frame_count];
    let mut pos = vec![0.0f32; frame_count];
    let mut dur = vec![1.0f32; frame_count];
    let mut first = 0i32;
    for (i, p) in phonemes.iter().enumerate() {
        let last = ((p.end / PERIOD as f64).ceil() as i32).min(*frames);
        for k in 0..last - first {
            let f = first + k;
            phoneme_of[f as usize] = i as i32;
            pos[f as usize] =
                ((k as f32 * PERIOD) as f64 + (first as f64 * PERIOD as f64 - p.start)) as f32;
            dur[f as usize] = p.duration() as f32;
        }
        first = first.max(last);
    }
    for f in 0..frame_count {
        let row = phoneme_of[f] as usize;
        let dst = f * *width;
        output[dst..dst + row_width].copy_from_slice(&rows[row * row_width..(row + 1) * row_width]);
        let mut p = pos[f];
        let mut d = dur[f];
        // Long voiced phonemes are squeezed to 0.4 s of model time: onset and
        // release keep their pace, the middle is held.
        if (f as i32) < first && phoneme_class(&phonemes[row].name) >= 2 {
            if d > 0.4 && p > 0.09230769 {
                p = if p < d - 0.27692306 {
                    0.030769259 / (d - 0.27692306 - 0.09230769) * (p - 0.09230769) + 0.09230769
                } else {
                    0.4 - (d - p)
                };
            }
            d = d.min(0.4);
        }
        let ratio = p / d;
        output[dst + row_width] = ratio;
        output[dst + row_width + 1] = 1.0 - ratio;
        output[dst + row_width + 2] = 1.0 - (pos[f] * 10.0).tanh();
        output[dst + row_width + 3] = ((pos[f] - dur[f]) * 10.0).tanh() + 1.0;
    }
    Ok(output)
}
