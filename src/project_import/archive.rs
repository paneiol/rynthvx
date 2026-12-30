use super::{Asset, Imported, data, native};
use anyhow::{Context, Result, ensure};
use std::{
    fs::File,
    io::{Cursor, Read, Write},
    path::{Path, PathBuf},
};
use zip::{ZipArchive, ZipWriter, write::SimpleFileOptions};

const MIB: u64 = 1024 * 1024;
fn open(path: &Path) -> Result<ZipArchive<File>> {
    let file = File::open(path)?;
    ensure!(
        file.metadata()?.len() <= 512 * MIB,
        "Project archive exceeds 512 MiB"
    );
    let mut zip = ZipArchive::new(file)?;
    ensure!(zip.len() <= 10000, "Too many archived files");
    let mut remaining = 1024 * MIB;
    for i in 0..zip.len() {
        let item = zip.by_index_raw(i)?;
        let name = item.name().replace('\\', "/");
        ensure!(
            item.enclosed_name().is_some()
                && !name.starts_with('/')
                && !name.contains(':')
                && !name.split('/').any(|p| p == ".."),
            "Unsafe archive entry"
        );
        remaining = remaining
            .checked_sub(item.size())
            .context("Archive exceeds 1 GiB")?;
    }
    Ok(zip)
}
fn bytes(reader: impl Read, limit: u64) -> Result<Vec<u8>> {
    let mut data = Vec::new();
    reader.take(limit + 1).read_to_end(&mut data)?;
    ensure!(data.len() as u64 <= limit, "Project exceeds size limit");
    Ok(data)
}
pub(super) fn pack(files: Vec<(String, Vec<u8>)>) -> Result<Vec<u8>> {
    let mut zip = ZipWriter::new(Cursor::new(Vec::new()));
    for (name, content) in files {
        zip.start_file(name, SimpleFileOptions::default())?;
        zip.write_all(&content)?;
    }
    Ok(zip.finish()?.into_inner())
}
pub(super) fn extract(
    source: &Path,
    assets: &[Asset],
    folder: &Path,
) -> Result<Vec<PathBuf>, String> {
    (|| -> Result<_> {
        let mut zip = open(source)?;
        let mut remaining = 1024 * MIB;
        let mut paths = Vec::new();
        for (index, asset) in assets.iter().enumerate() {
            let file = zip.by_name(&asset.entry)?;
            let name = safe_name(&asset.name);
            let path = folder.join(format!("{}-{name}", index + 1));
            let mut target = File::create_new(&path)?;
            let size = std::io::copy(&mut file.take(remaining + 1), &mut target)?;
            remaining = remaining.checked_sub(size).context("Audio exceeds 1 GiB")?;
            paths.push(path);
        }
        Ok(paths)
    })()
    .map_err(|e| e.to_string())
}
pub(super) fn safe_name(name: &str) -> String {
    name.replace(['<', '>', ':', '"', '/', '\\', '|', '?', '*'], "_")
        .replace(char::is_control, "_")
}
fn ext(name: &str) -> String {
    Path::new(name)
        .extension()
        .unwrap_or_default()
        .to_string_lossy()
        .to_ascii_lowercase()
}
pub(super) fn read(path: &Path, vocals: bool) -> Result<Imported, String> {
    load(path, vocals).map_err(|e| format!("Project conversion failed: {e:#}"))
}
fn load(path: &Path, vocals: bool) -> Result<Imported> {
    let mut file = File::open(path)?;
    let mut magic = [0; 2];
    file.read_exact(&mut magic)?;
    let stem = path.file_stem().unwrap_or_default().to_string_lossy();
    let mut assets = vec![];
    let mut musicxml = false;
    let mut version = None;
    let mut score = None;
    let mut names = vec![];
    let mut archive = None;
    let mut entries = vec![];
    if magic == *b"PK" {
        let mut zip = open(path)?;
        names = zip
            .file_names()
            .filter(|s| !s.ends_with('/'))
            .map(str::to_owned)
            .collect();
        let find = |target: &str| {
            names
                .iter()
                .find(|n| n.replace('\\', "/").eq_ignore_ascii_case(target))
                .cloned()
        };
        if let Some(name) = find("project/sequence.json") {
            entries.push((name, "vpr".to_string()));
        } else if let Some(name) = find("ppsf.json") {
            entries.push((name, "ppsf".into()));
        } else if let Some(name) = find("META-INF/container.xml") {
            let content = bytes(zip.by_name(&name)?, MIB)?;
            let xml = roxmltree::Document::parse(std::str::from_utf8(&content)?)?;
            let root = xml
                .descendants()
                .filter(|n| n.has_tag_name("rootfile"))
                .max_by_key(|n| {
                    n.attribute("media-type") == Some("application/vnd.recordare.musicxml+xml")
                })
                .and_then(|n| n.attribute("full-path"))
                .context("Missing MusicXML rootfile")?;
            entries.push((root.into(), "musicxml".into()));
        } else {
            for name in &names {
                let format = ext(name);
                if super::EXTENSIONS.contains(&format.as_str())
                    && !matches!(format.as_str(), "zip" | "mxl" | "tlp" | "tlpx" | "ixp")
                {
                    entries.push((name.clone(), format))
                }
            }
            ensure!(
                !entries.is_empty()
                    && (entries.len() == 1
                        || entries.iter().all(|(_, f)| f == "ust")
                        || entries
                            .iter()
                            .all(|(_, f)| matches!(f.as_str(), "xml" | "musicxml"))),
                "Expected one singing project or a set of UST or MusicXML parts"
            );
            entries.sort_by_cached_key(|(name, _)| {
                name.split('_')
                    .map(|s| {
                        s.parse::<usize>()
                            .map_or_else(|_| s.to_lowercase(), |n| format!("{n:020}"))
                    })
                    .collect::<Vec<_>>()
            });
        }
        archive = Some(zip);
    } else {
        let name = path
            .file_name()
            .unwrap_or_default()
            .to_string_lossy()
            .into_owned();
        entries.push((name.clone(), ext(&name)));
    }
    let mut remaining = if archive.is_some() {
        64 * MIB
    } else {
        512 * MIB
    };
    let mut project = None;
    for (index, (name, format)) in entries.iter().enumerate() {
        let content = if let Some(zip) = archive.as_mut() {
            bytes(zip.by_name(name)?, remaining)?
        } else {
            bytes(File::open(path)?, remaining)?
        };
        remaining -= content.len() as u64;
        if format == "svp" {
            let mut value: serde_json::Value = serde_json::from_str(
                std::str::from_utf8(&content)?
                    .trim_start_matches('\u{feff}')
                    .trim_end_matches(['\0', ' ', '\r', '\n', '\t']),
            )?;
            if let Some(tracks) = value["tracks"].as_array_mut() {
                if vocals {
                    tracks.retain(|t| t["mainRef"]["isInstrumental"] != true);
                }
                for t in tracks {
                    let r = &t["mainRef"];
                    if r["isInstrumental"] != true {
                        continue;
                    }
                    let Some(filename) = r["audio"]["filename"].as_str().filter(|s| !s.is_empty())
                    else {
                        continue;
                    };
                    let mut parts: Vec<_> = name.split('/').collect();
                    parts.pop();
                    let filename = filename.replace('\\', "/");
                    for part in filename.split('/') {
                        match part {
                            "." | "" => {}
                            ".." => {
                                parts.pop().context("Audio outside archive")?;
                            }
                            _ => parts.push(part),
                        }
                    }
                    assets.push(Asset {
                        entry: parts.join("/"),
                        name: parts.last().context("Missing audio filename")?.to_string(),
                        existing_group: Some(
                            r["groupID"].as_str().context("Missing audio group")?.into(),
                        ),
                        ..Default::default()
                    });
                }
            }
            let loaded =
                crate::storage::load_svp_bytes_with_meta(&serde_json::to_vec(&value)?, path)
                    .map_err(anyhow::Error::msg)?;
            version = loaded
                .needs_sv1_migration()
                .then_some(loaded.source_version);
            project = Some(loaded.project);
            continue;
        }
        musicxml = matches!(format.as_str(), "xml" | "musicxml");
        let mut part = native::read(
            format,
            &content,
            &stem,
            if vocals { None } else { Some(&mut assets) },
        )?;
        if entries.len() > 1 {
            let prefix = format!("{stem}_{}_", index + 1);
            for lane in &mut part.tracks {
                if lane.name == "MusicXML Part" {
                    lane.name = Path::new(name)
                        .file_stem()
                        .unwrap_or_default()
                        .to_string_lossy()
                        .into_owned()
                }
                if let Some(label) = lane.name.strip_prefix(&prefix) {
                    lane.name = label.into();
                }
            }
        }
        if let Some(first) = &mut score {
            let first: &mut data::Score = first;
            ensure!(
                !musicxml
                    || (first.tempos == part.tempos
                        && first.time_signatures == part.time_signatures),
                "MusicXML parts have different tempo or meter maps"
            );
            first.tracks.extend(part.tracks)
        } else {
            score = Some(part)
        }
    }
    for asset in &mut assets {
        asset.entry = names
            .iter()
            .find(|n| n.replace('\\', "/").eq_ignore_ascii_case(&asset.entry))
            .with_context(|| format!("Missing audio {}", asset.entry))?
            .clone();
    }
    let project = match project {
        Some(p) => p,
        None => data::project(data::Document {
            format_version: 1,
            project: score.context("Missing score")?,
        })
        .map_err(anyhow::Error::msg)?,
    };
    Ok(Imported {
        project,
        assets,
        source: path.into(),
        svp_source_version: version,
        musicxml,
        dropped: Vec::new(),
    })
}
