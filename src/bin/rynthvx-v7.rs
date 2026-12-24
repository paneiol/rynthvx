use std::{path::PathBuf,sync::atomic::AtomicBool};
use rynthvx::{model::{Project,Note,QUARTER},storage,synthesis::{voice::{VoiceInventory,VoiceCatalog},plan::Planner,engine::standard::Vocaloid7Renderer,audio::save_wav}};

fn main()->std::process::ExitCode {
    match run(){Ok(())=>std::process::ExitCode::SUCCESS,Err(error)=>{eprintln!("{error}");std::process::ExitCode::FAILURE}}
}
fn run()->Result<(),String> {
    let args=std::env::args().collect::<Vec<_>>();
    if args.get(1).is_some_and(|arg|arg=="--list") {
        let root=args.get(2).ok_or("--list requires a voicebank directory")?;
        let catalog=VoiceCatalog::scan(std::path::Path::new(root)).map_err(|error|error.to_string())?;
        println!("{}",serde_json::to_string_pretty(&catalog).map_err(|error|error.to_string())?);
        return Ok(());
    }
    if args.len()<3 {
        println!("rynthvx-v7 <voicebank-directory> <output.wav>\nrynthvx-v7 --list <voicebank-directory>\nRenders a short Japanese demo phrase with a VOCALOID7 bank. English needs OPENV7_NATIVE.");
        return Ok(());
    }
    let bank=PathBuf::from(&args[1]);let output=PathBuf::from(&args[2]);
    let inventory=VoiceInventory::load(&bank).map_err(|error|error.to_string())?;
    let config=inventory.configuration.as_ref().ok_or("VOCALOID7 voice metadata missing")?;
    if !config.family.is_vocaloid7(){return Err("This command requires a VOCALOID7 voice bank".into());}
    let mut project=Project::default();project.time.tempo[0].bpm=120.0;
    let track=&mut project.tracks[0];
    track.main_ref.database=serde_json::json!({"id":inventory.database_id,"name":config.name,"version":config.version,"backendType":""});
    for (i,(lyric,pitch)) in [("あ",60),("い",64),("う",67),("え",62),("お",65)].into_iter().enumerate() {
        let mut note=Note::new((i as i64+1)*QUARTER,QUARTER,pitch);note.lyrics=lyric.into();track.main_group.notes.push(note);
    }
    let _=storage::save;
    let mut planner=Planner::default();
    let plan=planner.update(&project,0,|_|Some(inventory.identity().to_owned()));
    let mut renderer=Vocaloid7Renderer::open(&bank).map_err(|error|error.to_string())?;
    let mut requests=plan.requests.values().collect::<Vec<_>>();
    requests.sort_by_key(|r|r.coverage.sample_start.0);
    let request=requests.first().ok_or("No singing part to render")?;
    let started=std::time::Instant::now();
    let clip=renderer.render(&request.input,&AtomicBool::new(false)).map_err(|error|error.to_string())?;
    save_wav(&output,&clip.audio).map_err(|error|error.to_string())?;
    println!("{}",serde_json::json!({"wav":output,"rate":clip.audio.sample_rate(),"samples":clip.audio.frames(),
        "start_seconds":clip.audio.start_seconds(),"phones":clip.visuals.phonemes.0.len(),
        "pitch_segments":clip.visuals.pitch.segments.len(),"elapsed":started.elapsed().as_secs_f64()}));
    Ok(())
}
