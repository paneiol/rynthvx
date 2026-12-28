use super::Imported;
use crate::{model::Project, storage};
use std::{collections::HashSet, path::Path, process::Stdio};

mod score;

pub const EXTENSIONS: &[&str] = &[
    "vsqx", "vpr", "vprx", "vsq", "mid", "midi", "ust", "ustx", "ccs", "xml", "musicxml", "mxl", "svp",
    "s5p", "dv", "tssln", "ufdata", "tlp", "tlpx", "zip",
];

pub const FORMATS: &[(&str, &str, &str)] = &[
    ("VSQX", "vsqx", "vsqx"),
    ("VPR", "vpr", "vpr"),
    ("VSQ", "vsq", "vsq"),
    ("UST (ZIP)", "ust", "zip"),
    ("USTX", "ustx", "ustx"),
    ("CCS", "ccs", "ccs"),
    ("MusicXML (ZIP)", "musicxml", "zip"),
    ("S5P", "s5p", "s5p"),
    ("DV", "dv", "dv"),
    ("MIDI (Standard)", "mid", "mid"),
    ("TSSLN", "tssln", "tssln"),
    ("UFData", "ufdata", "ufdata"),
    ("TuneLab", "tlp", "tlp"),
    ("TuneLab (TLPX)", "tlpx", "tlpx"),
];

fn retain_vocals(project: &mut Project) -> Result<(), String> {
    project.tracks.retain(|track| {
        !track.is_instrumental() && !track.is_instrument() && track.rocoflex.is_none()
    });
    let mut used = HashSet::new();
    for (index, track) in project.tracks.iter_mut().enumerate() {
        track.disp_order = index as i32;
        track.alternate_track_source = None;
        used.extend(
            track
                .groups
                .iter()
                .map(|reference| reference.group_id.clone()),
        );
    }
    project.library.retain(|group| used.contains(&group.uuid));
    if !project.tracks.iter().any(|track| {
        track.visible_references().any(|reference| {
            project.group(&reference.group_id).is_some_and(|group| {
                group
                    .notes
                    .iter()
                    .any(|note| reference.note_range(note).is_some())
            })
        })
    }) {
        return Err("No vocal notes found. For unlabelled MIDI or MusicXML, use Import and choose Voice for the melody.".into());
    }
    Ok(())
}

pub fn import(path: &Path) -> Result<Imported, String> {
    if super::is_midi(path) {
        let bytes = crate::midi::read_bytes(path)?;
        // VOCALOID stores the singing score in sequencer text, not note-on events.
        if !bytes.windows(8).any(|window| window == b"DM:0000:")
            && !bytes.windows(13).any(|window| window == b"VOCALOID MIDI")
        {
            let file = crate::midi::parse_bytes(&bytes)?;
            let mut project = Project {
                time: file.time,
                tracks: Vec::new(),
                ..Project::default()
            };
            for lane in file.tracks {
                if lane.channel == Some(9)
                    || !lane.notes.iter().any(|n| {
                        n.lyrics
                            .as_ref()
                            .is_some_and(|text| !text.trim().is_empty())
                    })
                {
                    continue;
                }
                let mut track = crate::model::Track::new(project.tracks.len());
                track.name = lane.name;
                for source in lane.notes {
                    let mut note =
                        crate::model::Note::new(source.onset, source.duration, source.pitch);
                    if let Some(lyrics) = source.lyrics {
                        note.lyrics = lyrics;
                    }
                    track.main_group.notes.push(note);
                }
                project.tracks.push(track);
            }
            retain_vocals(&mut project)?;
            storage::validate(&project)?;
            return Ok(Imported {
                project,
                assets: Vec::new(),
                source: path.into(),
                svp_source_version: None,
                musicxml: false,
                dropped: Vec::new(),
            });
        }
    }
    let mut imported = super::read_project(path, true)?;
    retain_vocals(&mut imported.project)?;
    imported.musicxml = false;
    Ok(imported)
}

pub fn export(mut project: Project, path: &Path, format: &str) -> Result<(), String> {
    let &(_, _, extension) = FORMATS
        .iter()
        .find(|(_, id, _)| *id == format)
        .ok_or("Unknown vocal export format")?;
    if !path
        .extension()
        .is_some_and(|ext| ext.eq_ignore_ascii_case(extension))
    {
        return Err(format!("Expected a .{extension} file"));
    }
    retain_vocals(&mut project)?;
    if matches!(format, "tlp" | "tlpx") {
        return storage::save(path, &project);
    }
    let name = path
        .file_stem()
        .and_then(|name| name.to_str())
        .unwrap_or("Song");
    let document = score::document(&project, name)?;
    if format == "ufdata" {
        let bytes = serde_json::to_vec(&document).map_err(|error| error.to_string())?;
        return storage::atomic_write(path, &bytes);
    }
    let mut child = super::converter()?
        .arg("export-vocals")
        .arg(format)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|error| {
            format!("Could not start the vocal converter (requires Node.js 20+): {error}")
        })?;
    let input = child.stdin.take().ok_or("Missing converter input")?;
    let sent = serde_json::to_writer(input, &document);
    let output = child
        .wait_with_output()
        .map_err(|error| error.to_string())?;
    if !output.status.success() || output.stdout.is_empty() {
        return Err(format!(
            "Vocal conversion failed: {}",
            String::from_utf8_lossy(&output.stderr)
        ));
    }
    sent.map_err(|error| error.to_string())?;
    storage::atomic_write(path, &output.stdout)
}
