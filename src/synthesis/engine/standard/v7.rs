//! VOCALOID7 adapter over the OpenV7 C API. The engine is monophonic with a
//! constant tempo, so the host score is rewritten onto a fixed 120 BPM tick
//! grid anchored at the first note, then mapped back to project time.
use std::{collections::BTreeMap,path::PathBuf,sync::{Arc,atomic::AtomicBool}};
use serde::Deserialize;
use crate::synthesis::{
    engine::RenderStage,execution,plan::{GlobalBlick,NoteInput,OwnerInput},rendered::RenderedClip,score,vocal_modes,
    voice::{Result,VoiceError,VoiceFamily,vocaloid7::{Engine,V7Voice}},
};
use super::{NativeAudio,NativePhone,output,stream::{self,NativeEvent,StreamEvent}};

const BPM:f64=120.0;
const TICKS_PER_QUARTER:f64=480.0;
const TICKS_PER_SECOND:f64=BPM/60.0*TICKS_PER_QUARTER;
const PREROLL:f64=0.5;
const RATE:u32=44100;
/// Language the bank was recorded in (OpenV7 rows: 0 JA, 1 EN, 4 ZH). This is not the lyric
/// language, which is passed per note via `languageId`. The manifest's `Languages` field is only a
/// bitmask of supported lyric languages, so it cannot tell us this. All installed V7 banks are
/// Japanese-recorded; an English or Chinese bank would need this to become per-bank.
const BANK_NATIVE_LANGUAGE:i32=0;

struct Placed {id:u64,tick:i64,duration:i64,pitch:i32,lyric:String,phonemes:String,language_id:i32}

/// OpenV7's Japanese table only knows X-SAMPA-style tokens; anything else silently becomes silence.
/// Map common ARPAbet/romaji-style tokens to their X-SAMPA equivalents and keep valid tokens untouched.
fn normalize_phonemes(phonemes:&str)->String {
    phonemes.split_whitespace().map(|token|match token {
        "hh"=>"h",
        "r"|"l"|"R"=>"4",
        "ry"=>"4'",
        "u"=>"M",
        "y"=>"j",
        "sh"=>"S",
        "ch"=>"tS",
        "f"=>"p\\",
        "hy"=>"C",
        "ny"=>"J",
        "N"=>"N\\",
        "pau"|"sil"=>"Sil",
        other=>other,
    }).collect::<Vec<_>>().join(" ")
}

/// Japanese "ou" is a long "o", not "o" plus a separate unrounded "u" coda. OpenV7 splits the
/// romaji "…ou" into `o` + `M`, and the coda ends up longer than the vowel, so let `o` carry the note.
fn long_o_lyric(lyric:&str,phonemes:&str)->String {
    let lower=lyric.to_ascii_lowercase();
    if phonemes.is_empty() && lower.len()>=2 && lower.ends_with("ou") && lower.is_ascii() {
        lyric[..lyric.len()-1].to_owned()
    } else {lyric.to_owned()}
}

/// Map `l` before vowels/y to `r` in Japanese ASCII romaji so defaults like `"la"` phonemize.
fn normalize_ja_lyric(lyric:&str,phonemes:&str)->String {
    if !phonemes.is_empty() || !lyric.is_ascii() {return lyric.to_owned();}
    // A lone consonant ("t", "k", ...) has no Japanese reading; render it as a
    // rest instead of producing a note without phones.
    if lyric.len()==1 && lyric.as_bytes()[0].is_ascii_alphabetic() && !matches!(lyric.to_ascii_lowercase().as_str(),"a"|"e"|"i"|"o"|"u"|"m"|"n"|"r") {return "R".to_owned();}
    let bytes=lyric.as_bytes();
    let mut out=String::with_capacity(lyric.len());
    for (i,&b) in bytes.iter().enumerate() {
        let lower=b.to_ascii_lowercase();
        let next=bytes.get(i+1).map(|c|c.to_ascii_lowercase());
        if lower==b'l' && matches!(next,Some(b'a'|b'i'|b'u'|b'e'|b'o'|b'y')) {
            out.push(if b.is_ascii_uppercase(){'R'}else{'r'});
        } else {
            out.push(b as char);
        }
    }
    out
}

fn language_id(name:&str)->Option<i32> {
    match name.trim().to_ascii_lowercase().as_str() {
        "japanese"|"ja"|"jp"=>Some(0),
        "english"|"en"=>Some(1),
        "mandarin"|"chinese"|"zh"=>Some(4),
        _=>None,
    }
}

fn selected_language(input:&OwnerInput)->Result<i32> {
    let database=crate::model::effective_singer_database(&input.voice.track_default_database,&input.voice.database);
    let raw=database.get("languageOverride").and_then(serde_json::Value::as_str).filter(|s|!s.is_empty())
        .or_else(||database.get("language").and_then(serde_json::Value::as_str).filter(|s|!s.is_empty()));
    match raw {
        Some(name)=>language_id(name).ok_or_else(||VoiceError::new(format!("VOCALOID7 does not support language {name:?} (use Japanese, English, or Mandarin)"))),
        None=>Ok(0),
    }
}

fn resolve_native_dir()->Option<PathBuf> {
    if let Some(dir)=std::env::var_os("OPENV7_NATIVE") {return Some(PathBuf::from(dir));}
    #[cfg(windows)]
    {
        let default=PathBuf::from(r"C:\Program Files\VOCALOID7\Editor");
        if default.is_dir() {return Some(default);}
    }
    None
}

/// Validates voice binding while still accepting legacy `v7:<Bank>:<VoiceType>` IDs saved by
/// older builds, returning any legacy voice type suffix as a fallback mode.
fn validate_v7_voice(input:&OwnerInput,name:&str,version:&str,database_id:&str)->Result<Option<String>> {
    let selected=crate::model::effective_singer_database(&input.voice.track_default_database,&input.voice.database);
    let legacy_id=selected.get("id").and_then(serde_json::Value::as_str);
    let legacy_name=selected.get("name").and_then(serde_json::Value::as_str);
    let prefix=format!("{database_id}:");
    if let Some(id)=legacy_id && let Some(vt)=id.strip_prefix(&prefix) {
        let name_prefix=format!("{name} (");
        let name_ok=legacy_name.is_none_or(|n|n.is_empty()||n==name||n.starts_with(&name_prefix));
        if name_ok {return Ok(Some(vt.to_owned()));}
    }
    score::validate_voice(input,name,version,database_id)?;
    Ok(None)
}

fn pick_voice_type(modes:Option<&crate::model::PublicModeMap>,available:&[String],legacy:Option<&str>,default_type:&str)->String {
    // Only trust `vocalModeParams` as a voice-type choice when every mode it names belongs to this bank.
    // Projects imported from VOCALOID6/7 carry the previous singer's mode set (Ballade, Belt, Low, Solid, Rock...),
    // and when one name happens to coincide with a bank voice type that coincidence is not a selection.
    if let Some(modes)=modes && !modes.is_empty() && modes.keys().all(|name|available.iter().any(|entry|entry==name)) {
        let mut best:Option<(&str,f64)>=None;
        for name in available {
            let Some(control)=modes.get(name) else {continue;};
            let value=control.timbre.or(control.pitch).or(control.pronunciation).unwrap_or(0.0);
            if value>0.0 && best.is_none_or(|(_,current)|value>current) {
                best=Some((name.as_str(),value));
            }
        }
        if let Some((name,_))=best {return name.to_owned();}
    }
    if let Some(vt)=legacy && (available.is_empty()||available.iter().any(|name|name==vt)) {
        return vt.to_owned();
    }
    default_type.to_owned()
}

#[derive(Deserialize)]
struct PhonemeRow {#[serde(rename="startTick")] start_tick:i64,phonemes:String}

fn is_muted(note:&NoteInput)->bool {note.attributes.get("muted").and_then(serde_json::Value::as_bool)==Some(true)}

fn span(input:&OwnerInput,note:&NoteInput)->(f64,f64) {
    let start=note.onset.0.saturating_add(input.content_offset.0);
    (input.tempo.seconds_at(GlobalBlick(start)),input.tempo.seconds_at(GlobalBlick(start.saturating_add(note.duration))))
}

/// A bank-bound offline VOCALOID7 renderer.
pub struct Vocaloid7Renderer {descriptor:V7Voice,engine:Engine,voice_type:String,native:Option<PathBuf>}

impl Vocaloid7Renderer {
    pub fn open(profile:&std::path::Path)->Result<Self> {Self::from_voice(V7Voice::load(profile)?)}
    pub(crate) fn from_voice(descriptor:V7Voice)->Result<Self> {
        // English lyrics need the user's own G2PAManager_ENG.dll; it is never bundled.
        let native=resolve_native_dir();
        let engine=Engine::open(&descriptor,BANK_NATIVE_LANGUAGE,native.as_deref())?;
        let voice_type=descriptor.voice_type.clone();
        Ok(Self {descriptor,engine,voice_type,native})
    }
    pub fn render(&mut self,input:&OwnerInput,cancel:&AtomicBool)->Result<Arc<RenderedClip>> {
        self.render_stream(input,cancel,&mut |_|Ok(()))
    }
    pub fn render_stream(&mut self,input:&OwnerInput,cancel:&AtomicBool,emit:&mut dyn FnMut(StreamEvent)->Result<()>)->Result<Arc<RenderedClip>> {
        execution::checkpoint()?;
        let legacy=validate_v7_voice(input,&self.descriptor.configuration.name,&self.descriptor.configuration.version,&self.descriptor.database_id)?;
        let modes=vocal_modes::from_owner(input,VoiceFamily::Vocaloid7).ok().flatten();
        let wanted=pick_voice_type(modes.as_ref(),&self.descriptor.configuration.vocal_mode_names(),legacy.as_deref(),&self.descriptor.voice_type);
        if wanted!=self.voice_type {
            let mut selected=self.descriptor.clone();
            selected.voice_type=wanted.clone();
            self.engine=Engine::open(&selected,BANK_NATIVE_LANGUAGE,self.native.as_deref())?;
            self.voice_type=wanted;
        }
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
        let language=selected_language(input)?;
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
            let (lyric,phonemes)=if language==0 {
                (normalize_ja_lyric(&long_o_lyric(note.lyrics.trim(),note.phonemes.trim()),note.phonemes.trim()),normalize_phonemes(note.phonemes.trim()))
            } else {(note.lyrics.trim().to_owned(),note.phonemes.trim().to_owned())};
            placed.push(Placed {id:note.id,tick,duration:stop-tick,pitch,lyric,phonemes,language_id:language});
        }
        if placed.is_empty() {return Err(VoiceError::new("VOCALOID7 phrase has no renderable notes"));}
        let notes:Vec<_>=placed.iter().map(|note|{
            let mut value=serde_json::json!({"startTick":note.tick,"durationTick":note.duration,"pitch":note.pitch,"lyric":note.lyric});
            if !note.phonemes.is_empty() {value["phonemes"]=serde_json::json!(note.phonemes);}
            value
        }).collect();
        let score=serde_json::json!({"tempoBpm":BPM,"languageId":placed[0].language_id,"notes":notes}).to_string();

        observer(NativeEvent::Stage(RenderStage::Vocoder))?;
        execution::checkpoint()?;
        let rendered=self.engine.render(&score)?;
        execution::checkpoint()?;

        let origin=anchor-PREROLL;
        let hop=if rendered.pitch_frame_ms>0.0 {rendered.pitch_frame_ms/1000.0} else {0.005};
        let seconds=|tick:i64|anchor+tick as f64/TICKS_PER_SECOND;
        let rows:Vec<PhonemeRow>=serde_json::from_str(&rendered.phonemes_json).map_err(|e|VoiceError::new(format!("VOCALOID7 phoneme list: {e}")))?;
        let positions:Vec<Vec<i64>>=serde_json::from_str(&rendered.positions_json).map_err(|e|VoiceError::new(format!("VOCALOID7 phoneme positions: {e}")))?;
        if rows.len()!=positions.len() {
            return Err(VoiceError::new(format!("VOCALOID7 phoneme positions: {} notes but {} position rows",rows.len(),positions.len())));
        }
        // The engine drops rest and breath notes while phonemizing, so its rows are in engine-note order,
        // not in `placed` order. Pair each row with its own position row, then look both up by note tick.
        let timed:BTreeMap<i64,(&str,&[i64])>=rows.iter().zip(&positions).map(|(row,offsets)|(row.start_tick,(row.phonemes.as_str(),offsets.as_slice()))).collect();
        let mut phones=Vec::new();
        let mut spans:Vec<(f64,f64)>=Vec::new();
        let mut covered=vec![false;placed.len()];
        for (index,note) in placed.iter().enumerate() {
            let note_end=note.tick+note.duration;
            let (symbols,offsets)=timed.get(&note.tick).map_or((Vec::new(),None),|&(phonemes,offsets)|(phonemes.split_whitespace().collect::<Vec<_>>(),Some(offsets)));
            // Each displayed token gets one start tick, followed by the note's final end tick.
            let offsets=offsets.filter(|offsets|offsets.len()==symbols.len()+1);
            let starts:Vec<i64>=(0..symbols.len()).map(|k|offsets.map_or(note.tick+note.duration*k as i64/symbols.len().max(1) as i64,|offsets|note.tick+offsets[k])).collect();
            // A syllable continues through the `-` notes that follow it, so show one held phone instead of both.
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{PublicModeControl,PublicModeMap};
    fn modes(entries:&[(&str,f64)])->PublicModeMap {
        entries.iter().map(|&(name,value)|(name.to_owned(),PublicModeControl {pitch:Some(value),timbre:Some(value),pronunciation:Some(value)})).collect()
    }
    fn bank()->Vec<String> {["Normal","Power","Soft"].map(str::to_owned).to_vec()}
    #[test]
    fn foreign_svp_modes_do_not_select_a_coincidentally_named_voice_type() {
        let svp=modes(&[("Ballade",150.0),("Belt",50.0),("Low",45.0),("Power",65.0),("Solid",35.0)]);
        assert_eq!(pick_voice_type(Some(&svp),&bank(),None,"Normal"),"Normal");
        assert_eq!(pick_voice_type(Some(&svp),&bank(),Some("Soft"),"Normal"),"Soft");
    }
    #[test]
    fn bank_modes_select_the_strongest_voice_type() {
        let chosen=modes(&[("Power",65.0),("Soft",40.0)]);
        assert_eq!(pick_voice_type(Some(&chosen),&bank(),None,"Normal"),"Power");
        let chosen=modes(&[("Soft",65.0),("Power",40.0)]);
        assert_eq!(pick_voice_type(Some(&chosen),&bank(),Some("Power"),"Normal"),"Soft");
        let flat=modes(&[("Power",0.0)]);
        assert_eq!(pick_voice_type(Some(&flat),&bank(),None,"Normal"),"Normal");
        assert_eq!(pick_voice_type(None,&bank(),Some("Power"),"Normal"),"Power");
    }
}
