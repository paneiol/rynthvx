use std::path::{Path, PathBuf};
mod archive;
mod native;
use crate::model::{AudioClip, InstrumentalTrack, Project, Track};
mod data;
mod vprx;
pub mod musicxml;
pub mod vocals;

pub const EXTENSIONS: &[&str] = &[
    "svp", "ixp", "tlp", "tlpx", "vsqx", "vpr", "vsq", "mid", "midi", "ust", "ustx", "vprx", "ccs",
    "xml", "musicxml", "mxl", "s5p", "dv", "ppsf", "tssln", "ufdata", "zip",
];

pub fn supports(path: &Path) -> bool {
    path.extension().is_some_and(|extension| {
        EXTENSIONS
            .iter()
            .any(|candidate| extension.eq_ignore_ascii_case(candidate))
    })
}

pub fn is_midi(path: &Path) -> bool {
    path.extension().is_some_and(|extension| {
        extension.eq_ignore_ascii_case("mid") || extension.eq_ignore_ascii_case("midi")
    })
}
#[derive(Default)]
pub struct Asset {
    pub track_name: String,
    pub onset_blick: i64,
    pub existing_group: Option<String>,
    entry: String,
    name: String,
    pub region: Option<serde_json::Value>,
    pub muted: bool,
}
pub struct Imported {
    pub project: Project,
    pub assets: Vec<Asset>,
    pub source: PathBuf,
    pub svp_source_version: Option<i32>,
    pub musicxml: bool,
    /// Source features the importer could not carry over.
    pub dropped: Vec<String>,
}

impl Imported {
    pub fn needs_sv1_migration(&self) -> bool {
        self.svp_source_version
            .is_some_and(|version| version <= crate::storage::SV1_VERSION_MAX)
            && !crate::storage::sv1_migration::has_remembered_decision(&self.project)
    }
}

pub fn convert(path: &Path) -> Result<Imported, String> {
    read_project(path, false)
}

fn read_project(path: &Path, vocals_only: bool) -> Result<Imported, String> {
    if !supports(path) {
        return Err("PROJECT_UNSUPPORTED_FORMAT".into());
    }
    if crate::storage::ProjectFormat::from_path(path).is_some() {
        let loaded = crate::storage::load_with_meta(path)?;
        return Ok(Imported {
            musicxml: false,
            svp_source_version: loaded
                .needs_sv1_migration()
                .then_some(loaded.source_version),
            project: loaded.project,
            assets: Vec::new(),
            source: path.into(),
            dropped: Vec::new(),
        });
    }
    if vprx::is_vprx(path) {
        let native = vprx::read(path)?;
        let assets = if vocals_only { Vec::new() } else { native.assets };
        return Ok(Imported {
            project: native.project,
            assets,
            source: path.into(),
            svp_source_version: None,
            musicxml: false,
            dropped: native.dropped,
        });
    }
    archive::read(path, vocals_only)
}
impl Imported {
    pub fn extract(&mut self, destination: &Path) -> Result<PathBuf, String> {
        let folder = tempfile::Builder::new()
            .prefix("RynthVX-import-")
            .tempdir_in(destination)
            .map_err(|e| e.to_string())?;
        let paths = archive::extract(&self.source, &self.assets, folder.path())?;
        let mut project = self.project.clone();
        for (file, path) in self.assets.iter().zip(paths) {
            if let Some(group) = &file.existing_group {
                let clip = project
                    .tracks
                    .iter_mut()
                    .find(|t| &t.main_ref.group_id == group)
                    .and_then(|t| t.instrumental.as_mut())
                    .and_then(|t| t.clip.as_mut())
                    .ok_or("An archived track reference does not exist")?;
                clip.path = path;
                continue;
            }
            let audio = crate::synthesis::instrumental::load(&path)?;
            let duration = audio.audio.duration_seconds();
            let onset_seconds = project.time.seconds_at(file.onset_blick);
            project.tracks.push(Track::new(project.tracks.len()));
            let track = project.tracks.last_mut().unwrap();
            track.name = file.track_name.clone();
            track.instrumental = Some(InstrumentalTrack {
                clip: Some(AudioClip {
                    path,
                    onset_seconds,
                    duration_seconds: duration,
                    trim_begin_seconds: None,
                    trim_end_seconds: None,
                    bpm: 0.0,
                    alternative_bpms: Vec::new(),
                    beat_locations: Vec::new(),
                }),
            });
            track.mixer.insert("mute".into(), file.muted.into());
            if let Some(region) = file.region.clone() {
                track.extra.insert("vprSourceRegion".into(), region);
            }
        }
        self.project = project;
        self.assets.clear();
        Ok(folder.keep())
    }
}
