//! VOCALOID7 voicebank support: bank detection plus a safe wrapper over the
//! vendored OpenV7 C API (`native/openv7`). Voicebanks are never bundled.
use std::{ffi::{CStr,CString,c_char,c_int,c_void},fs,path::{Path,PathBuf},ptr};
use serde::Deserialize;
use super::{Result,VoiceError,VoiceFamily,VoiceCatalogEntry,VoiceAvailability,VoiceRevision,VoiceArtwork,config::VoiceConfiguration};

#[repr(C)]
struct RawRender {samples:*mut f32,sample_count:usize,pitches:*mut f32,pitch_count:usize,pitch_frame_ms:f64,phonemes_json:*mut c_char,positions_json:*mut c_char}
#[repr(C)]
struct RawVoice {_private:[u8;0]}

unsafe extern "C" {
    fn openv7_free(pointer:*mut c_void);
    fn openv7_manifest_json(directory:*const c_char,error:*mut *mut c_char)->*mut c_char;
    fn openv7_open(directory:*const c_char,voice_type:*const c_char,speaker:c_int,native_language:c_int,error:*mut *mut c_char)->*mut RawVoice;
    fn openv7_close(voice:*mut RawVoice);
    fn openv7_render(voice:*mut RawVoice,score_json:*const c_char,native_directory:*const c_char,result:*mut RawRender,error:*mut *mut c_char)->c_int;
    fn openv7_render_free(result:*mut RawRender);
}

/// Copies and frees a string owned by the C library.
fn take(pointer:*mut c_char)->Option<String> {
    if pointer.is_null() {return None;}
    let text=unsafe{CStr::from_ptr(pointer)}.to_string_lossy().into_owned();
    unsafe{openv7_free(pointer.cast())};
    Some(text)
}
fn c_string(value:&str,label:&str)->Result<CString> {
    CString::new(value).map_err(|_|VoiceError::new(format!("VOCALOID7 {label} contains a NUL byte")))
}
fn c_path(path:&Path,label:&str)->Result<CString> {
    c_string(path.to_str().ok_or_else(||VoiceError::new(format!("VOCALOID7 {label} path is not valid UTF-8")))?,label)
}

#[derive(Deserialize)]
#[serde(rename_all="camelCase")]
struct Manifest {bank_name:String,version:String,voice_types:Vec<String>}

pub(crate) const MANIFEST_EXTENSION:&str="vmanifest";

/// True when the directory directly holds a `.vmanifest` file.
pub(crate) fn is_bank(path:&Path)->bool {
    path.is_dir()&&fs::read_dir(path).is_ok_and(|entries|entries.flatten().any(|entry|
        entry.path().extension().is_some_and(|extension|extension.eq_ignore_ascii_case(MANIFEST_EXTENSION))))
}

fn manifest(path:&Path)->Result<Manifest> {
    let directory=c_path(path,"directory")?;
    let mut error=ptr::null_mut();
    let json=take(unsafe{openv7_manifest_json(directory.as_ptr(),&mut error)});
    match json {
        Some(json)=>serde_json::from_str(&json).map_err(|e|VoiceError::new(format!("VOCALOID7 manifest: {e}"))),
        None=>Err(VoiceError::new(take(error).unwrap_or_else(||"VOCALOID7 manifest could not be read".into()))),
    }
}

#[derive(Clone,Debug)]
pub(crate) struct V7Voice {
    /// Identity path on disk (the real bank directory).
    pub directory:PathBuf,
    /// The real bank directory on disk.
    pub bank:PathBuf,
    pub database_id:String,
    pub voice_type:String,
    pub configuration:VoiceConfiguration,
}

fn describe(bank:&Path,manifest:&Manifest,selected:Option<&str>)->V7Voice {
    let name=if manifest.bank_name.is_empty() {
        bank.file_name().map_or_else(||"VOCALOID7".to_owned(),|name|name.to_string_lossy().into_owned())
    } else {manifest.bank_name.clone()};
    let voice_type=selected
        .or_else(||manifest.voice_types.first().map(String::as_str))
        .unwrap_or_default()
        .to_owned();
    let mut configuration=VoiceConfiguration::vocaloid7(
        name.clone(),
        manifest.version.clone(),
        "VOCALOID7".into(),
        "japanese".into(),
        manifest.voice_types.clone(),
    );
    // The native engine phonemizes JA, EN and ZH notes (per-note language ids); Japanese stays the default.
    // English needs the optional user-supplied G2PAManager_ENG.dll.
    configuration.set_supported_languages(vec!["japanese".into(),"english".into(),"mandarin".into()]);
    V7Voice {
        database_id:format!("v7:{name}"),
        directory:bank.to_owned(),
        bank:bank.to_owned(),
        voice_type,
        configuration,
    }
}

/// Every voice a path names: one entry per bank directory (with all voice types
/// exposed as vocal modes), or a legacy virtual `<bank>/<voice type>` path.
fn voices(path:&Path)->Result<Vec<V7Voice>> {
    if is_bank(path) {
        let bank=path.canonicalize()?;
        let manifest=manifest(&bank)?;
        return Ok(if manifest.voice_types.is_empty() {Vec::new()} else {vec![describe(&bank,&manifest,None)]});
    }
    let (Some(parent),Some(name))=(path.parent(),path.file_name().and_then(|name|name.to_str())) else {return Ok(Vec::new());};
    if path.exists()||!is_bank(parent) {return Ok(Vec::new());}
    let bank=parent.canonicalize()?;
    let manifest=manifest(&bank)?;
    Ok(manifest.voice_types.iter().filter(|voice_type|voice_type.as_str()==name)
        .map(|voice_type|describe(&bank,&manifest,Some(voice_type))).collect())
}

/// The voice a path selects; a multi-type bank directory selects its first voice type.
pub(crate) fn native_voice(path:&Path)->Result<Option<V7Voice>> {
    Ok(voices(path)?.into_iter().next())
}

/// True when `path` names an installed bank, including legacy virtual
/// `<bank>/<voice type>` paths from earlier versions.
pub(crate) fn available(path:&Path)->bool {
    path.is_dir()||matches!(voices(path),Ok(voices) if !voices.is_empty())
}

/// Catalog entries for a path: one per bank, with voice types as vocal modes.
pub(crate) fn native_entries(path:&Path)->Result<Option<(Vec<VoiceCatalogEntry>,Vec<String>)>> {
    let voices=voices(path)?;
    Ok((!voices.is_empty()).then(||(voices.iter().map(V7Voice::catalog_entry).collect(),Vec::new())))
}

fn parse_revision(version:&str)->VoiceRevision {
    version.parse::<VoiceRevision>().ok()
        .or_else(||version.split('.').next().and_then(|major|major.parse::<u32>().ok()).map(VoiceRevision::release))
        .unwrap_or(VoiceRevision::release(0))
}

impl V7Voice {
    pub fn load(path:&Path)->Result<Self> {
        native_voice(path)?.ok_or_else(||VoiceError::new("Select a VOCALOID7 voice bank directory containing a .vmanifest file"))
    }
    pub fn catalog_entry(&self)->VoiceCatalogEntry {
        let revision=parse_revision(&self.configuration.version);
        // V7 banks ship a square face icon and a transparent full-body overlay; show them where other
        // families show profile.png / background.png. Missing or unreadable images simply stay blank.
        let artwork=|name:&str| {
            let path=self.bank.join(name);
            path.is_file().then(||VoiceArtwork::from_file(path).ok()).flatten()
        };
        VoiceCatalogEntry {database_id:self.database_id.clone(),revision,
            model_version:Some(self.configuration.model_version),family:Some(VoiceFamily::Vocaloid7),directory:self.directory.clone(),
            display_name:self.configuration.name.clone(),vendor:self.configuration.vendor.clone(),localized_names:Default::default(),localized_vendors:Default::default(),
            genres:Vec::new(),gender:None,pitch_range:None,languages:self.configuration.supported_languages.clone(),
            icon:artwork("icon.png"),portrait:artwork("overlay.png"),
            availability:VoiceAvailability::Loadable,configuration:Some(self.configuration.clone())}
    }
}

/// One finished OpenV7 render, copied out of C memory.
pub(crate) struct Rendered {
    pub samples:Vec<f32>,
    pub pitches:Vec<f32>,
    pub pitch_frame_ms:f64,
    pub phonemes_json:String,
    pub positions_json:String,
}

/// An opened bank. Rendering is serialized by `&mut self`; the handle moves to the worker thread once.
pub(crate) struct Engine {raw:*mut RawVoice,native_directory:Option<CString>}
unsafe impl Send for Engine {}

impl Engine {
    pub fn open(voice:&V7Voice,native_language:i32,native_directory:Option<&Path>)->Result<Self> {
        let directory=c_path(&voice.bank,"directory")?;
        let voice_type=c_string(&voice.voice_type,"voice type")?;
        let native_directory=native_directory.map(|path|c_path(path,"native directory")).transpose()?;
        let mut error=ptr::null_mut();
        let raw=unsafe{openv7_open(directory.as_ptr(),voice_type.as_ptr(),-1,native_language,&mut error)};
        if raw.is_null() {
            return Err(VoiceError::new(take(error).unwrap_or_else(||"VOCALOID7 voice could not be opened".into())));
        }
        Ok(Self {raw,native_directory})
    }
    pub fn render(&mut self,score_json:&str)->Result<Rendered> {
        let score=c_string(score_json,"score")?;
        let mut raw=RawRender {samples:ptr::null_mut(),sample_count:0,pitches:ptr::null_mut(),pitch_count:0,pitch_frame_ms:0.0,phonemes_json:ptr::null_mut(),positions_json:ptr::null_mut()};
        let mut error=ptr::null_mut();
        let native=self.native_directory.as_ref().map_or(ptr::null(),|path|path.as_ptr());
        let status=unsafe{openv7_render(self.raw,score.as_ptr(),native,&mut raw,&mut error)};
        if status!=1 {
            return Err(VoiceError::new(take(error).unwrap_or_else(||"VOCALOID7 render failed".into())));
        }
        let text=|pointer:*const c_char|if pointer.is_null(){String::new()}else{unsafe{CStr::from_ptr(pointer)}.to_string_lossy().into_owned()};
        let rendered=Rendered {
            samples:if raw.samples.is_null(){Vec::new()}else{unsafe{std::slice::from_raw_parts(raw.samples,raw.sample_count)}.to_vec()},
            pitches:if raw.pitches.is_null(){Vec::new()}else{unsafe{std::slice::from_raw_parts(raw.pitches,raw.pitch_count)}.to_vec()},
            pitch_frame_ms:raw.pitch_frame_ms,
            phonemes_json:text(raw.phonemes_json),
            positions_json:text(raw.positions_json),
        };
        unsafe{openv7_render_free(&mut raw)};
        Ok(rendered)
    }
}
impl Drop for Engine {
    fn drop(&mut self) {unsafe{openv7_close(self.raw)}}
}

#[cfg(test)]
mod tests {
    use super::*;

    fn bank() -> PathBuf {
        let unique = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos();
        let bank = std::env::temp_dir().join(format!("rynthvx-v7-test-{}-{unique}", std::process::id()));
        fs::create_dir_all(&bank).unwrap();
        fs::write(bank.join("TESTBANK.vmanifest"), concat!(
            "Format=vocaloid/7/voice-bank-manifest.v1\nBankName=\"TestBank\"\nVersion=\"7.0.0\"\n",
            "[[VoiceType]]\nVoiceTypeName=\"Native\"\nNModelName=\"a\"\nPModelName=\"a\"\nTModelName=\"a\"\n",
            "NIdx=0\nPIdx=0\nParamDyn=1.0\nParamExp=1\nParamAir=1\nParamChar=1\nVibratoGain=1.0\n[[/VoiceType]]\n",
            "[[VoiceType]]\nVoiceTypeName=\"Power\"\nNModelName=\"a\"\nPModelName=\"a\"\nTModelName=\"a\"\n",
            "NIdx=1\nPIdx=1\nParamDyn=1.0\nParamExp=1\nParamAir=1\nParamChar=1\nVibratoGain=1.0\n[[/VoiceType]]\n",
        )).unwrap();
        bank
    }

    #[test]
    fn multi_voice_type_bank_exposes_voice_types_as_vocal_modes() {
        let bank = bank();
        let canonical = bank.canonicalize().unwrap();
        let voices = voices(&bank).unwrap();
        assert_eq!(voices.len(), 1);
        assert_eq!(voices[0].database_id, "v7:TestBank");
        assert_eq!(voices[0].directory, canonical);
        assert_eq!(voices[0].bank, canonical);
        assert_eq!(voices[0].voice_type, "Native");
        assert_eq!(voices[0].configuration.vocal_mode_names(), ["Native", "Power"]);
        assert!(voices[0].configuration.has_declared_vocal_modes());
        assert_eq!(voices[0].catalog_entry().revision, VoiceRevision::release(7));
        assert!(available(&bank));
        assert!(available(&bank.join("Power")));
        assert!(!available(&bank.join("Missing")));
        assert_eq!(native_voice(&bank.join("Power")).unwrap().unwrap().voice_type, "Power");
        let entry = voices[0].catalog_entry();
        assert!(entry.icon.is_none() && entry.portrait.is_none());
        let _ = fs::remove_dir_all(&bank);
    }

    #[test]
    fn bank_artwork_is_exposed_as_icon_and_portrait() {
        fn png_header(width:u32,height:u32)->Vec<u8> {
            let mut bytes=vec![0x89,b'P',b'N',b'G',0x0d,0x0a,0x1a,0x0a];
            bytes.extend_from_slice(&13u32.to_be_bytes());
            bytes.extend_from_slice(b"IHDR");
            bytes.extend_from_slice(&width.to_be_bytes());
            bytes.extend_from_slice(&height.to_be_bytes());
            bytes.extend_from_slice(&[8,6,0,0,0,0,0,0,0]);
            bytes
        }
        let bank=bank();
        fs::write(bank.join("icon.png"),png_header(60,60)).unwrap();
        fs::write(bank.join("overlay.png"),png_header(256,512)).unwrap();
        fs::write(bank.join("bad.png"),b"not a png").unwrap();
        let entry=native_voice(&bank).unwrap().unwrap().catalog_entry();
        let icon=entry.icon.expect("icon.png becomes the catalog icon");
        let portrait=entry.portrait.expect("overlay.png becomes the catalog portrait");
        assert!(matches!(icon,VoiceArtwork::File { ref path,.. } if path==&bank.canonicalize().unwrap().join("icon.png")));
        assert!(matches!(portrait,VoiceArtwork::File { ref path,.. } if path==&bank.canonicalize().unwrap().join("overlay.png")));
        fs::remove_file(bank.join("icon.png")).unwrap();
        fs::remove_file(bank.join("overlay.png")).unwrap();
        fs::rename(bank.join("bad.png"),bank.join("icon.png")).unwrap();
        let entry=native_voice(&bank).unwrap().unwrap().catalog_entry();
        assert!(entry.icon.is_none() && entry.portrait.is_none());
        let _ = fs::remove_dir_all(&bank);
    }
}
