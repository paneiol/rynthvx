//! VOCALOID6 adapter over the vendored Freeloid OpenV6 renderer. The engine is
//! monophonic with a constant tempo, so the host score is rewritten onto a fixed
//! 120 BPM tick grid anchored at the first note, then mapped back to project time.
use std::{collections::BTreeMap,sync::{Arc,atomic::AtomicBool}};
use freeloid_engine_v6::{ScoreNote,V6Engine};
use crate::synthesis::{
    engine::RenderStage,execution,plan::{GlobalBlick,NoteInput,OwnerInput},rendered::RenderedClip,score,
    voice::{Result,VoiceError,vocaloid6::V6Voice},
};
use super::{NativeAudio,NativePhone,output,stream::{self,NativeEvent,StreamEvent}};

const BPM:f64=120.0;
const TICKS_PER_QUARTER:f64=480.0;
const TICKS_PER_SECOND:f64=BPM/60.0*TICKS_PER_QUARTER;
const PREROLL:f64=0.5;
const RATE:u32=44100;

struct Placed {id:u64,tick:i64,duration:i64,pitch:i32,lyric:String,phonemes:String}

fn language_id(name:&str)->Option<i32> {
    match name.trim().to_ascii_lowercase().as_str() {
        "japanese"|"ja"|"jp"=>Some(0),
        "english"|"en"=>Some(1),
        "mandarin"|"chinese"|"zh"=>Some(4),
        _=>None,
    }
}

/// The track's language override when set, otherwise the language the package
/// was recorded in (`v6.yaml`). The package's `Languages` bitmask decides
/// which of Japanese, English and Mandarin it can sing.
fn selected_language(input:&OwnerInput,default:i32,supported:&[i32])->Result<i32> {
    let database=crate::model::effective_singer_database(&input.voice.track_default_database,&input.voice.database);
    let raw=database.get("languageOverride").and_then(serde_json::Value::as_str).filter(|s|!s.is_empty())
        .or_else(||database.get("language").and_then(serde_json::Value::as_str).filter(|s|!s.is_empty()));
    match raw {
        Some(name)=>{
            let id=language_id(name).ok_or_else(||VoiceError::new(format!("VOCALOID6 does not support language {name:?} (use Japanese, English, or Mandarin)")))?;
            if !supported.contains(&id) {
                return Err(VoiceError::new(format!("This VOCALOID6 voice package does not support language {name:?}")));
            }
            Ok(id)
        }
        None=>{
            if !supported.contains(&default) {
                return Err(VoiceError::new(format!("This VOCALOID6 voice package does not support its default language (id {default})")));
            }
            Ok(default)
        }
    }
}

/// The VOCALOID6 phonemizer expects `+` continuations; project scores use
/// `-`, `\u{30fc}`, `!con` and the dash variants for held notes. Rest lyrics
/// (`R`, `br`, ...) pass through so the engine drops them.
fn normalize_lyric(lyric:&str)->String {
    let lyric=lyric.trim();
    if lyric.starts_with('+') {return lyric.to_owned();}
    if matches!(lyric,"-"|"!con"|"\u{2013}"|"\u{2014}"|"\u{ff0d}"|"\u{30fc}"|"~"|"\u{ff5e}") {return "+".to_owned();}
    if lyric.is_empty() || !lyric.chars().any(char::is_alphanumeric) {return "a".to_owned();}
    lyric.to_owned()
}

/// Japanese has no `l`: V6's Japanese table only knows the `r` row, so an
/// ASCII `la`/`li`/`lu`/`le`/`lo`/`ly*` lyric is read as `ra`/`ri`/... (case kept),
/// matching what the VOCALOID7 path already does.
fn normalize_ja_lyric(lyric:String)->String {
    if !lyric.is_ascii() {return lyric;}
    // A lone consonant ("t", "k", ...) has no Japanese reading; render it as a
    // rest instead of failing the whole phrase.
    if lyric.len()==1 && lyric.as_bytes()[0].is_ascii_alphabetic() && !matches!(lyric.to_ascii_lowercase().as_str(),"a"|"e"|"i"|"o"|"u"|"m"|"n"|"r") {return "R".to_owned();}
    let mut chars=lyric.chars();
    let (Some(first),Some(second))=(chars.next(),chars.next()) else {return lyric;};
    if matches!(first,'l'|'L') && matches!(second.to_ascii_lowercase(),'a'|'i'|'u'|'e'|'o'|'y') {
        let r=if first=='L' {'R'} else {'r'};
        return format!("{r}{}",&lyric[1..]);
    }
    lyric
}

fn is_muted(note:&NoteInput)->bool {note.attributes.get("muted").and_then(serde_json::Value::as_bool)==Some(true)}

fn span(input:&OwnerInput,note:&NoteInput)->(f64,f64) {
    let start=note.onset.0.saturating_add(input.content_offset.0);
    (input.tempo.seconds_at(GlobalBlick(start)),input.tempo.seconds_at(GlobalBlick(start.saturating_add(note.duration))))
}

/// A package-bound offline VOCALOID6 renderer.
pub struct Vocaloid6Renderer {descriptor:V6Voice,engine:V6Engine}

impl Vocaloid6Renderer {
    pub fn open(profile:&std::path::Path)->Result<Self> {Self::from_voice(V6Voice::load(profile)?)}
    pub(crate) fn from_voice(descriptor:V6Voice)->Result<Self> {
        let engine=V6Engine::load(&descriptor.directory).map_err(|error|VoiceError::new(format!("VOCALOID6: {error}")))?;
        Ok(Self {descriptor,engine})
    }
    pub fn render(&mut self,input:&OwnerInput,cancel:&AtomicBool)->Result<Arc<RenderedClip>> {
        self.render_stream(input,cancel,&mut |_|Ok(()))
    }
    pub fn render_stream(&mut self,input:&OwnerInput,cancel:&AtomicBool,emit:&mut dyn FnMut(StreamEvent)->Result<()>)->Result<Arc<RenderedClip>> {
        execution::checkpoint()?;
        score::validate_voice(input,&self.descriptor.configuration.name,&self.descriptor.configuration.version,&self.descriptor.database_id)?;
        let mut errors=crate::synthesis::plan::note_issues::for_input(input);
        for note in &input.notes {
            if is_muted(note) {continue;}
            if note.lyrics.trim().is_empty() && note.phonemes.trim().is_empty() {
                errors.insert(note.id,"VOCALOID6 notes need a lyric or phonemes".into());
                continue;
            }
            let (begin,end)=span(input,note);
            if end-begin<0.005 {errors.insert(note.id,"Invalid note duration".into());}
        }
        let mut clean=crate::synthesis::plan::note_issues::muted(input,&errors);
        clean.notes.sort_by_key(|note|(note.onset.0,note.id));
        let mut sink=stream::Sink::new(input,errors.clone(),emit);
        let mut observer=|event:NativeEvent<'_>|sink.update(event);
        let mut audio=if clean.notes.iter().all(is_muted) {
            let coverage=input.coverage().ok_or_else(||VoiceError::new("No notes to synthesize"))?;
            let origin=input.tempo.seconds_at(coverage.start).max(0.0);
            let end=input.tempo.seconds_at(coverage.end);
            let count=((end-origin)*f64::from(input.sample_rate)).ceil().max(1.0) as usize;
            if count>32*1024*1024 {return Err(VoiceError::new("Audio range is too long"));}
            NativeAudio {samples:vec![0.0;count],rate:input.sample_rate,origin,pitch_origin:origin,pitch_hop:0.005,pitch:Vec::new(),phones:Vec::new(),note_errors:Default::default()}
        } else {self.render_native(&clean,&mut observer)?};
        audio.note_errors.extend(errors);
        execution::checkpoint()?;
        let streamed=sink.finish()?;
        output::clip(audio,input,cancel,streamed)
    }

    fn render_native(&mut self,input:&OwnerInput,observer:&mut stream::NativeObserver<'_>)->Result<NativeAudio> {
        let supported=self.engine.language_ids();
        let language=selected_language(input,self.descriptor.language_id,&supported)?;
        let active:Vec<&NoteInput>=input.notes.iter().filter(|note|!is_muted(note)).collect();
        let anchor=span(input,active.first().ok_or_else(||VoiceError::new("VOCALOID6 phrase has no active notes"))?).0;
        let mut placed:Vec<Placed>=Vec::new();
        let mut dropped:BTreeMap<u64,String>=BTreeMap::new();
        for note in active {
            let (begin,end)=span(input,note);
            let tick=((begin-anchor)*TICKS_PER_SECOND).round() as i64;
            let stop=((end-anchor)*TICKS_PER_SECOND).round() as i64;
            if let Some(previous)=placed.last_mut() {
                if tick<=previous.tick {
                    dropped.insert(note.id,"VOCALOID6 is monophonic: this note starts with the previous note".into());
                    continue;
                }
                // Clip the previous note to this onset instead of overlapping it.
                previous.duration=previous.duration.min(tick-previous.tick);
            }
            if stop<=tick {
                dropped.insert(note.id,"Invalid note duration".into());
                continue;
            }
            let pitch=note.pitch.checked_add(input.pitch_offset).filter(|pitch|(0..=127).contains(pitch))
                .ok_or_else(||VoiceError::new("VOCALOID6 note pitch exceeds the supported MIDI range"))?;
            let phonemes=note.phonemes.trim();
            let lyric=if phonemes.is_empty() {
                let lyric=normalize_lyric(&note.lyrics);
                if language==0 {normalize_ja_lyric(lyric)} else {lyric}
            } else {note.lyrics.trim().to_owned()};
            placed.push(Placed {id:note.id,tick,duration:stop-tick,pitch,lyric,phonemes:phonemes.to_owned()});
        }
        if placed.is_empty() {return Err(VoiceError::new("VOCALOID6 phrase has no renderable notes"));}
        let notes:Vec<ScoreNote>=placed.iter().map(|note|ScoreNote {
            start_tick:note.tick,duration_tick:note.duration,pitch:note.pitch,
            lyric:note.lyric.clone(),phonemes:note.phonemes.clone(),language_id:language,
        }).collect();

        observer(NativeEvent::Stage(RenderStage::Vocoder))?;
        execution::checkpoint()?;
        let rendered=self.engine.render_score(BPM,language,&notes).map_err(|error|VoiceError::new(format!("VOCALOID6: {error}")))?;
        execution::checkpoint()?;

        let origin=anchor-PREROLL;
        let hop=if rendered.pitch_frame_ms>0.0 {rendered.pitch_frame_ms/1000.0} else {0.005};
        let seconds=|tick:i64|anchor+tick as f64/TICKS_PER_SECOND;
        // Notes that survived phonemization (rest and breath notes are dropped
        // by the engine), each paired with its own phoneme position row.
        let timed:BTreeMap<i64,(&str,&[i32])>=rendered.notes.iter().zip(&rendered.positions)
            .map(|(row,offsets)|(row.start_tick,(row.phonemes.as_str(),offsets.as_slice()))).collect();
        let mut phones=Vec::new();
        let mut spans:Vec<(f64,f64)>=Vec::new();
        let mut covered=vec![false;placed.len()];
        for (index,note) in placed.iter().enumerate() {
            let note_end=note.tick+note.duration;
            let (symbols,offsets)=timed.get(&note.tick).map_or((Vec::new(),None),|&(phonemes,offsets)|(phonemes.split_whitespace().collect::<Vec<_>>(),Some(offsets)));
            // Each displayed token gets one start tick, followed by the note's final end tick.
            let offsets=offsets.filter(|offsets|offsets.len()==symbols.len()+1);
            let starts:Vec<i64>=(0..symbols.len()).map(|k|offsets.map_or(note.tick+note.duration*k as i64/symbols.len().max(1) as i64,|offsets|note.tick+i64::from(offsets[k]))).collect();
            // A syllable continues through the continuation notes that follow it,
            // so show one held phone instead of both.
            let mut tail_end=note_end;
            for (next_index,next) in placed.iter().enumerate().skip(index+1) {
                let extension=timed.get(&next.tick).is_some_and(|(phonemes,_)|phonemes.split_whitespace().eq(["-"]));
                if !extension || next.tick>tail_end {break;}
                covered[next_index]=true;
                tail_end=next.tick+next.duration;
            }
            for (k,symbol) in symbols.iter().enumerate() {
                let end=starts.get(k+1).copied().unwrap_or(tail_end).max(starts[k]);
                if !covered[index] {
                    phones.push(NativePhone {note_id:Some(note.id),token_index:k,symbol:(*symbol).to_owned(),start:seconds(starts[k]),end:seconds(end),strength:1.0});
                }
            }
            let lowest=starts.first().copied().unwrap_or(note.tick).min(note.tick);
            spans.push((seconds(lowest),seconds(note_end)));
        }
        // Show only pitch inside sung spans; the engine reports f0 tails outside notes.
        let mut points=Vec::new();
        let mut cursor=0;
        // OpenV6 pitch frames are fractional MIDI note numbers; unvoiced frames are -1.
        for (frame,&midi) in rendered.pitches.iter().enumerate() {
            let time=origin+frame as f64*hop;
            while cursor<spans.len() && spans[cursor].1<time {cursor+=1;}
            let Some(&(low,high))=spans.get(cursor) else {break;};
            if midi.is_finite() && midi>=0.0 && time>=low && time<=high {
                points.push((time,f64::from(midi)));
            }
        }
        observer(NativeEvent::Prepared {origin,rate:RATE,hop,phones:phones.clone(),errors:dropped.clone()})?;
        observer(NativeEvent::Pitch(&points))?;
        observer(NativeEvent::Pcm {origin,samples:&rendered.samples})?;
        Ok(NativeAudio {samples:rendered.samples,rate:RATE,origin,pitch_origin:origin,pitch_hop:hop,pitch:points,phones,note_errors:dropped})
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn language_names_map_to_vocaloid6_ids() {
        assert_eq!(language_id("Japanese"),Some(0));
        assert_eq!(language_id("en"),Some(1));
        assert_eq!(language_id("Mandarin"),Some(4));
        assert_eq!(language_id("chinese"),Some(4));
        assert_eq!(language_id("korean"),None);
    }
    #[test]
    fn continuation_lyrics_become_engine_plus_notes() {
        assert_eq!(normalize_lyric("-"),"+");
        assert_eq!(normalize_lyric("!con"),"+");
        assert_eq!(normalize_lyric("\u{30fc}"),"+");
        assert_eq!(normalize_lyric("\u{ff5e}"),"+");
        assert_eq!(normalize_lyric("+~"),"+~");
        assert_eq!(normalize_lyric("\u{3042}"),"\u{3042}");
        assert_eq!(normalize_lyric("br"),"br");
        assert_eq!(normalize_lyric("R"),"R");
        assert_eq!(normalize_lyric("..."),"a");
        assert_eq!(normalize_lyric("?"),"a");
        assert_eq!(normalize_ja_lyric("la".into()),"ra");
        assert_eq!(normalize_ja_lyric("La".into()),"Ra");
        assert_eq!(normalize_ja_lyric("lya".into()),"rya");
        assert_eq!(normalize_ja_lyric("ltu".into()),"ltu");
        assert_eq!(normalize_ja_lyric("t".into()),"R");
        assert_eq!(normalize_ja_lyric("T".into()),"R");
        assert_eq!(normalize_ja_lyric("m".into()),"m");
        assert_eq!(normalize_ja_lyric("a".into()),"a");
        assert_eq!(normalize_ja_lyric("R".into()),"R");
        assert_eq!(normalize_ja_lyric("\u{3042}".into()),"\u{3042}");
    }
}
