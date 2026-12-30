pub mod cleanup;
pub mod export;
pub mod recording;
mod instruments;
mod time;
mod track;

use crate::model::TimeAxis;
use midly::{Format, Timing};
use std::{fs::File, io::Read, path::Path};

const MAX_BYTES: u64 = 64 * 1024 * 1024;
const MAX_TRACKS: usize = 256;
const MAX_ENTRIES: usize = 4096;
const MAX_EVENTS: usize = 2_000_000;
const MAX_NOTES: usize = 200_000;
const MAX_TEXT: usize = 4096;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MidiTrackKind {
    Voice,
    Instrument,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum OverlapHandling {
    Manual,
    Automatic,
    SplitVoices,
}

#[derive(Clone, Debug)]
pub struct MidiFile {
    pub tracks: Vec<MidiTrack>,
    pub time: TimeAxis,
    pub warnings: Vec<String>,
}

#[derive(Clone, Debug)]
pub struct MidiTrack {
    pub name: String,

    pub source_index: usize,

    pub channel: Option<u8>,
    pub instrument: String,
    pub notes: Vec<MidiNote>,
}

#[derive(Clone, Debug)]
pub struct MidiNote {
    pub onset: i64,
    pub duration: i64,
    pub pitch: i32,
    pub lyrics: Option<String>,
}

pub fn load(path: &Path) -> Result<MidiFile, String> {
    parse_bytes(&read_bytes(path)?)
}

pub(crate) fn read_bytes(path: &Path) -> Result<Vec<u8>, String> {
    let file = File::open(path).map_err(|e| format!("Could not open MIDI file: {e}"))?;
    if file
        .metadata()
        .map_err(|e| format!("Could not read MIDI file: {e}"))?
        .len()
        > MAX_BYTES
    {
        return Err("MIDI files cannot exceed 64 MiB".into());
    }
    let mut bytes = Vec::new();
    file.take(MAX_BYTES + 1)
        .read_to_end(&mut bytes)
        .map_err(|e| format!("Could not read MIDI file: {e}"))?;
    if bytes.len() as u64 > MAX_BYTES {
        return Err("MIDI files cannot exceed 64 MiB".into());
    }
    Ok(bytes)
}

pub(crate) fn parse_bytes(bytes: &[u8]) -> Result<MidiFile, String> {
    let (header, source_tracks) =
        midly::parse(bytes).map_err(|e| format!("Invalid or incomplete MIDI file: {e}"))?;
    if header.format == Format::Sequential {
        return Err("Format 2 MIDI is unsupported; convert it to Format 0 or Format 1 first".into());
    }
    let ppqn = match header.timing {
        Timing::Metrical(ppqn) if ppqn.as_int() > 0 => ppqn.as_int(),
        Timing::Metrical(_) => return Err("MIDI ticks per quarter note cannot be zero".into()),
        Timing::Timecode(_, _) => return Err("SMPTE-timecode MIDI timing is unsupported".into()),
    };
    let declared_tracks = source_tracks.size_hint().0;
    if declared_tracks > MAX_TRACKS {
        return Err(format!("MIDI supports at most {MAX_TRACKS} source tracks"));
    }
    let mut budget = Budget::default();
    let mut time = time::TimeEvents::default();
    let mut warnings = Vec::new();
    let mut tracks = Vec::new();
    let mut count = 0;
    for (index, source) in source_tracks.enumerate() {
        count += 1;
        if count > MAX_TRACKS {
            return Err(format!("MIDI supports at most {MAX_TRACKS} source tracks"));
        }
        let events = source.map_err(|e| format!("Invalid MIDI track {}: {e}", index + 1))?;
        let parsed = track::parse(index, events, ppqn, &mut budget, &mut time, &mut warnings)?;
        if tracks.len() + parsed.len() > MAX_ENTRIES {
            return Err(format!(
                "Splitting MIDI channels exceeds {MAX_ENTRIES} tracks"
            ));
        }
        tracks.extend(parsed);
    }
    if count != declared_tracks
        || count == 0
        || (header.format == Format::SingleTrack && count != 1)
    {
        return Err("Actual MIDI track count does not match the header".into());
    }
    Ok(MidiFile {
        tracks,
        time: time.finish(ppqn, &mut warnings)?,
        warnings,
    })
}

#[derive(Default)]
struct Budget {
    events: usize,
    notes: usize,
}

impl Budget {
    fn event(&mut self) -> Result<(), String> {
        self.events += 1;
        if self.events > MAX_EVENTS {
            return Err(format!("MIDI exceeds {MAX_EVENTS} events and cannot be imported"));
        }
        Ok(())
    }

    fn note(&mut self) -> Result<(), String> {
        self.notes += 1;
        if self.notes > MAX_NOTES {
            return Err(format!("MIDI exceeds {MAX_NOTES} notes and cannot be imported"));
        }
        Ok(())
    }
}

#[cfg(test)]
mod short_meter_tests {
    use super::*;

    // One track with a meter and a single quarter note at 480 PPQN.
    fn with_meter(payload: &[u8]) -> Vec<u8> {
        let mut events = vec![0, 0xff, 0x58, payload.len() as u8];
        events.extend_from_slice(payload);
        events.extend_from_slice(&[0, 0x90, 60, 64, 0x83, 0x60, 0x80, 60, 0, 0, 0xff, 0x2f, 0]);
        let mut file = b"MThd\0\0\0\x06\0\0\0\x01\x01\xe0MTrk".to_vec();
        file.extend_from_slice(&(events.len() as u32).to_be_bytes());
        file.extend(events);
        file
    }

    #[test]
    fn short_meter_has_same_notes_tempo_and_bar_length_as_full_meter() {
        let full = parse_bytes(&with_meter(&[6, 3, 24, 8])).unwrap();
        for payload in [&[6, 3][..], &[6, 3, 24]] {
            let short = parse_bytes(&with_meter(payload)).unwrap();
            assert_eq!(short.time.meter, full.time.meter);
            assert_eq!(short.time.tempo, full.time.tempo);
            assert_eq!((short.time.meter[0].numerator, short.time.meter[0].denominator), (6, 8));
            assert_eq!(short.tracks.len(), 1);
            let notes = &short.tracks[0].notes;
            assert_eq!(notes.len(), 1);
            assert_eq!((notes[0].onset, notes[0].duration, notes[0].pitch), (0, crate::model::QUARTER, 60));
        }
    }

    #[test]
    fn a_missing_denominator_is_not_guessed() {
        assert!(parse_bytes(&with_meter(&[6])).is_err());
    }
}
