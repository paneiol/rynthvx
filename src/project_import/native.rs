//! Native project codecs share a 480-tick-per-quarter score.
//! Format defaults (including the DV oscillator table and VoiSona editor state)
//! come from the previous UtaFormatix exporter. See assets/project-import-LICENSE
//! and assets/project-import-NOTICE.md for attribution.
use super::{Asset, archive, data::*};
use anyhow::{Context, Result, bail, ensure};
use serde_json::{Value, json};
use std::collections::BTreeMap;
mod cevio;
mod dv;
mod musicxml;
mod openutau;
mod structured;
mod utau;
mod vocaloid;

pub(super) fn read(
    format: &str,
    bytes: &[u8],
    name: &str,
    assets: Option<&mut Vec<Asset>>,
) -> Result<Score> {
    let mut score = match format {
        "ufdata" => {
            let doc: Document = serde_json::from_slice(bytes)?;
            ensure!(doc.format_version == 1, "Unsupported UFData version");
            doc.project
        }
        "vpr" | "ppsf" | "s5p" | "ustx" => structured::read(format, bytes, assets)?,
        "ust" => utau::read(bytes)?,
        "vsqx" => vocaloid::xml(bytes)?,
        "mid" | "midi" | "vsq" => vocaloid::midi(bytes)?,
        "xml" | "musicxml" => musicxml::read(bytes)?,
        "ccs" | "tssln" => cevio::read(format, bytes)?,
        "dv" => dv::read(bytes)?,
        _ => bail!("Unsupported project type {format}"),
    };
    if score.name.is_empty() {
        score.name = name.into()
    }
    score.tempos.sort_by_key(|s| s.tick_position);
    score.time_signatures.sort_by_key(|s| s.measure_position);
    // Foreign projects can omit the initial event or have multiple changes during pre-roll.
    score.tempos.reverse();
    score.tempos.dedup_by_key(|t| t.tick_position);
    score.tempos.reverse();
    score.time_signatures.reverse();
    score.time_signatures.dedup_by_key(|m| m.measure_position);
    score.time_signatures.reverse();
    if score.tempos.first().is_some_and(|t| t.tick_position > 0) {
        score.tempos.insert(
            0,
            Speed {
                tick_position: 0,
                bpm: 120.,
            },
        );
    }
    if score
        .time_signatures
        .first()
        .is_some_and(|m| m.measure_position > 0)
    {
        score.time_signatures.insert(
            0,
            Signature {
                measure_position: 0,
                numerator: 4,
                denominator: 4,
            },
        );
    }
    for lane in &mut score.tracks {
        lane.notes.sort_by_key(|n| n.tick_on)
    }
    Ok(score)
}
pub(super) fn write(score: &Score, format: &str) -> Result<Vec<u8>, String> {
    let result = match format {
        "ust" | "musicxml" => parts(score, format),
        "s5p" | "vpr" | "ustx" => structured::write(score, format),
        "vsq" | "vsqx" => vocaloid::write(score, format),
        "ccs" | "tssln" => cevio::write(score, format),
        "dv" => dv::write(score),
        _ => Err(anyhow::anyhow!("Unsupported export format {format}")),
    };
    result.map_err(|e| format!("Vocal conversion failed: {e:#}"))
}
fn parts(score: &Score, format: &str) -> Result<Vec<u8>> {
    let mut files = Vec::new();
    for (i, lane) in score.tracks.iter().enumerate() {
        let name = archive::safe_name(&format!(
            "{}_{}_{}.{}",
            score.name,
            i + 1,
            lane.name,
            format
        ));
        let bytes = if format == "ust" {
            utau::write(score, lane)?
        } else {
            musicxml::write(score, lane)?
        };
        files.push((name, bytes));
    }
    archive::pack(files)
}
fn note(
    start: i64,
    length: i64,
    key: i64,
    lyric: &str,
    phoneme: Option<&str>,
) -> Result<SourceNote> {
    ensure!(
        (0..=127).contains(&key) && length > 0,
        "Invalid note key or duration"
    );
    Ok(SourceNote {
        tick_on: start,
        tick_off: start.checked_add(length).context("Note end overflow")?,
        key: key as i32,
        lyric: lyric.into(),
        phoneme: phoneme.filter(|s| !s.is_empty()).map(str::to_owned),
        ..Default::default()
    })
}
impl Lane {
    fn set_pitch(&mut self, points: BTreeMap<i64, f64>, is_absolute: bool) {
        if !points.is_empty() {
            let (ticks, values) = points.into_iter().map(|(t, v)| (t, Some(v))).unzip();
            self.pitch = Some(Pitch {
                ticks,
                values,
                is_absolute,
            })
        }
    }
    fn curve(&self, absolute: bool) -> Vec<(i64, f64)> {
        let Some(p) = &self.pitch else { return vec![] };
        p.ticks
            .iter()
            .copied()
            .zip(&p.values)
            .filter_map(|(t, &v)| {
                let mut value = v?;
                if p.is_absolute != absolute {
                    let index = self.notes.partition_point(|n| n.tick_on <= t);
                    let n = self.notes.get(index.checked_sub(1)?)?;
                    value += if absolute {
                        n.key as f64
                    } else {
                        -(n.key as f64)
                    };
                }
                Some((t, value))
            })
            .collect()
    }
    fn end(&self) -> i64 {
        self.notes.iter().map(|n| n.tick_off).max().unwrap_or(0)
    }
}
impl Score {
    fn tempo(&mut self, tick: i64, bpm: f64) -> Result<()> {
        ensure!(bpm.is_finite() && bpm > 0., "Invalid tempo");
        self.tempos.push(Speed {
            tick_position: tick,
            bpm,
        });
        Ok(())
    }
    fn meter(&mut self, bar: i64, num: i64, den: i64) -> Result<()> {
        ensure!(
            (1..=1024).contains(&num) && (1..=1024).contains(&den),
            "Invalid meter"
        );
        self.time_signatures.push(Signature {
            measure_position: bar.try_into()?,
            numerator: num as u32,
            denominator: den as u32,
        });
        Ok(())
    }
    fn bar_length(&self, bar: i32) -> i64 {
        self.time_signatures
            .iter()
            .rev()
            .find(|s| s.measure_position <= bar)
            .map_or(1920, |s| {
                1920 * i64::from(s.numerator) / i64::from(s.denominator.max(1))
            })
            .max(1)
    }
    fn bar_tick(&self, bar: i32) -> i64 {
        let mut start = 0;
        let mut tick = 0;
        for s in &self.time_signatures {
            if s.measure_position >= bar {
                break;
            }
            tick += i64::from(s.measure_position - start) * self.bar_length(start);
            start = s.measure_position;
        }
        tick + i64::from(bar - start) * self.bar_length(start)
    }
    fn seconds(&self, tick: i64) -> f64 {
        let mut start = 0;
        let mut bpm = 120.;
        let mut time = 0.;
        for s in &self.tempos {
            if s.tick_position > tick {
                break;
            }
            time += (s.tick_position - start) as f64 / 8. / bpm;
            start = s.tick_position;
            bpm = s.bpm;
        }
        time + (tick - start) as f64 / 8. / bpm
    }
}
fn escape(s: &str) -> String {
    s.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
        .replace('\'', "&apos;")
}
fn xml_text(bytes: &[u8]) -> Result<String> {
    let (enc, skip) = encoding_rs::Encoding::for_bom(bytes).unwrap_or_else(|| {
        let header = String::from_utf8_lossy(&bytes[..bytes.len().min(256)]);
        let enc = header
            .split("?>")
            .next()
            .and_then(|s| s.split_once("encoding"))
            .and_then(|(_, v)| v.split(['"', '\'']).nth(1))
            .and_then(|s| encoding_rs::Encoding::for_label(s.as_bytes()))
            .unwrap_or(encoding_rs::UTF_8);
        (enc, 0)
    });
    Ok(enc
        .decode_without_bom_handling_and_without_replacement(&bytes[skip..])
        .context("Invalid XML encoding")?
        .into_owned())
}
fn parse_xml(text: &str) -> Result<roxmltree::Document<'_>> {
    Ok(roxmltree::Document::parse_with_options(
        text,
        roxmltree::ParsingOptions {
            allow_dtd: true,
            nodes_limit: 2_000_000,
            ..Default::default()
        },
    )?)
}
fn field<'a>(node: roxmltree::Node<'a, '_>, key: &str) -> &'a str {
    node.children()
        .find(|c| c.has_tag_name(key))
        .and_then(|c| c.text())
        .unwrap_or("")
        .trim()
}
fn number(node: roxmltree::Node<'_, '_>, key: &str) -> Result<i64> {
    Ok(field(node, key).parse()?)
}
impl Score {
    fn tick_at(&self, seconds: f64) -> i64 {
        self.exact_tick(seconds).trunc() as i64
    }
    fn tick_at_round(&self, seconds: f64) -> i64 {
        self.exact_tick(seconds).round() as i64
    }
    fn exact_tick(&self, seconds: f64) -> f64 {
        let mut remaining = seconds;
        let mut pos = 0;
        let mut bpm = 120.;
        for t in &self.tempos {
            let elapsed = (t.tick_position - pos) as f64 / (8. * bpm);
            if elapsed > remaining {
                break;
            }
            remaining -= elapsed;
            pos = t.tick_position;
            bpm = t.bpm;
        }
        pos as f64 + (remaining * 8. * bpm).clamp(-1e12, 1e12)
    }
}
