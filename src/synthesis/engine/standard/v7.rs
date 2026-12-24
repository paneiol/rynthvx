//! VOCALOID7 adapter over the OpenV7 C API. The engine is monophonic with a
//! constant tempo, so the host score is rewritten onto a fixed 120 BPM tick
//! grid anchored at the first note, then mapped back to project time.
use std::{collections::BTreeMap,path::PathBuf,sync::{Arc,atomic::AtomicBool}};
use serde::Deserialize;
use crate::synthesis::{
    engine::RenderStage,execution,plan::{GlobalBlick,NoteInput,OwnerInput},rendered::RenderedClip,score,
    voice::{Result,VoiceError,vocaloid7::{Engine,V7Voice}},
};
use super::{NativeAudio,NativePhone,output,stream::{self,NativeEvent,StreamEvent}};

const BPM:f64=120.0;
const TICKS_PER_QUARTER:f64=480.0;
const TICKS_PER_SECOND:f64=BPM/60.0*TICKS_PER_QUARTER;
const PREROLL:f64=0.5;
const RATE:u32=44100;

struct Placed {id:u64,tick:i64,duration:i64,pitch:i32,lyric:String,phonemes:String}

#[derive(Deserialize)]
struct PhonemeRow {#[serde(rename="startTick")] start_tick:i64,phonemes:String}

fn is_muted(note:&NoteInput)->bool {note.attributes.get("muted").and_then(serde_json::Value::as_bool)==Some(true)}

fn span(input:&OwnerInput,note:&NoteInput)->(f64,f64) {
    let start=note.onset.0.saturating_add(input.content_offset.0);
    (input.tempo.seconds_at(GlobalBlick(start)),input.tempo.seconds_at(GlobalBlick(start.saturating_add(note.duration))))
}

/// A bank-bound offline VOCALOID7 renderer.
pub struct Vocaloid7Renderer {descriptor:V7Voice,engine:Engine}

impl Vocaloid7Renderer {
    pub fn open(profile:&std::path::Path)->Result<Self> {Self::from_voice(V7Voice::load(profile)?)}
    pub(crate) fn from_voice(descriptor:V7Voice)->Result<Self> {
        // English lyrics need the user's own G2PAManager_ENG.dll; it is never bundled.
        let native=std::env::var_os("OPENV7_NATIVE").map(PathBuf::from);
        let engine=Engine::open(&descriptor,0,native.as_deref())?;
        Ok(Self {descriptor,engine})
    }
    pub fn render(&mut self,input:&OwnerInput,cancel:&AtomicBool)->Result<Arc<RenderedClip>> {
        self.render_stream(input,cancel,&mut |_|Ok(()))
    }
    pub fn render_stream(&mut self,input:&OwnerInput,cancel:&AtomicBool,emit:&mut dyn FnMut(StreamEvent)->Result<()>)->Result<Arc<RenderedClip>> {
        execution::checkpoint()?;
        let configuration=&self.descriptor.configuration;
        score::validate_voice(input,&configuration.name,&configuration.version,&self.descriptor.database_id)?;
        let mut errors=crate::synthesis::plan::note_issues::for_input(input);
        for note in &input.notes {
            if is_muted(note) {continue;}
            if note.lyrics.trim().is_empty() && note.phonemes.trim().is_empty() {
                errors.insert(note.id,"VOCALOID7 notes need a lyric or phonemes".into());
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
        let active:Vec<&NoteInput>=input.notes.iter().filter(|note|!is_muted(note)).collect();
        let anchor=span(input,active.first().ok_or_else(||VoiceError::new("VOCALOID7 phrase has no active notes"))?).0;
        let mut placed:Vec<Placed>=Vec::new();
        let mut dropped:BTreeMap<u64,String>=BTreeMap::new();
        for note in active {
            let (begin,end)=span(input,note);
            let tick=((begin-anchor)*TICKS_PER_SECOND).round() as i64;
            let stop=((end-anchor)*TICKS_PER_SECOND).round() as i64;
            if let Some(previous)=placed.last_mut() {
                if tick<=previous.tick {
                    dropped.insert(note.id,"VOCALOID7 is monophonic: this note starts with the previous note".into());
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
                .ok_or_else(||VoiceError::new("VOCALOID7 note pitch exceeds the supported MIDI range"))?;
            placed.push(Placed {id:note.id,tick,duration:stop-tick,pitch,lyric:note.lyrics.trim().to_owned(),phonemes:note.phonemes.trim().to_owned()});
        }
        if placed.is_empty() {return Err(VoiceError::new("VOCALOID7 phrase has no renderable notes"));}
        let notes:Vec<_>=placed.iter().map(|note|{
            let mut value=serde_json::json!({"startTick":note.tick,"durationTick":note.duration,"pitch":note.pitch,"lyric":note.lyric});
            if !note.phonemes.is_empty() {value["phonemes"]=serde_json::json!(note.phonemes);}
            value
        }).collect();
        let score=serde_json::json!({"tempoBpm":BPM,"languageId":0,"notes":notes}).to_string();

        observer(NativeEvent::Stage(RenderStage::Vocoder))?;
        execution::checkpoint()?;
        let rendered=self.engine.render(&score)?;
        execution::checkpoint()?;

        let origin=anchor-PREROLL;
        let hop=if rendered.pitch_frame_ms>0.0 {rendered.pitch_frame_ms/1000.0} else {0.005};
        let seconds=|tick:i64|anchor+tick as f64/TICKS_PER_SECOND;
        let rows:Vec<PhonemeRow>=serde_json::from_str(&rendered.phonemes_json).map_err(|e|VoiceError::new(format!("VOCALOID7 phoneme list: {e}")))?;
        let positions:Vec<Vec<i64>>=serde_json::from_str(&rendered.positions_json).map_err(|e|VoiceError::new(format!("VOCALOID7 phoneme positions: {e}")))?;
        let mut phones=Vec::new();
        let mut spans:Vec<(f64,f64)>=Vec::new();
        for (index,note) in placed.iter().enumerate() {
            let note_end=note.tick+note.duration;
            let symbols:Vec<&str>=rows.iter().find(|row|row.start_tick==note.tick).map_or(Vec::new(),|row|row.phonemes.split_whitespace().collect());
            let offsets=positions.get(index).filter(|offsets|offsets.len()==symbols.len());
            let starts:Vec<i64>=(0..symbols.len()).map(|k|offsets.map_or(note.tick+note.duration*k as i64/symbols.len().max(1) as i64,|offsets|note.tick+offsets[k])).collect();
            for (k,symbol) in symbols.iter().enumerate() {
                let end=starts.get(k+1).copied().unwrap_or(note_end).max(starts[k]);
                phones.push(NativePhone {note_id:Some(note.id),token_index:k,symbol:(*symbol).to_owned(),start:seconds(starts[k]),end:seconds(end),strength:1.0});
            }
            let lowest=starts.first().copied().unwrap_or(note.tick).min(note.tick);
            spans.push((seconds(lowest),seconds(note_end)));
        }
        // The engine reports f0 outside notes as pitch tails; show only sung spans.
        let mut points=Vec::new();
        let mut cursor=0;
        // OpenV7 pitch frames are fractional MIDI note numbers; unvoiced frames are -1.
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
