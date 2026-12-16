#![cfg(target_os = "ios")]

use std::sync::OnceLock;

/// Minimal stderr logger so eframe/wgpu startup errors (which eframe only
/// reports through the `log` facade before exiting) are visible in the
/// simulator console instead of vanishing.
struct StderrLogger;

impl log::Log for StderrLogger {
    fn enabled(&self, metadata: &log::Metadata) -> bool {
        metadata.level() <= log::Level::Info
    }

    fn log(&self, record: &log::Record) {
        if self.enabled(record.metadata()) {
            eprintln!("[{} {}] {}", record.level(), record.target(), record.args());
        }
    }

    fn flush(&self) {}
}

fn install_logger() {
    static LOGGER: OnceLock<StderrLogger> = OnceLock::new();
    let logger = LOGGER.get_or_init(|| StderrLogger);
    let _ = log::set_logger(logger);
    log::set_max_level(log::LevelFilter::Info);
}

/// Headless audio/MIDI probe used by the simulator smoke (set
/// `RYNTHVX_IOS_AUDIO_PROBE=1`, e.g. via `SIMCTL_CHILD_` when launching with
/// `simctl`). The Objective-C launcher has already configured and activated
/// the `AVAudioSession`; this proves the CoreAudio output stream opens and
/// pulls frames, and that a CoreMIDI client can be created.
fn audio_probe() -> bool {
    use rynthvx::synthesis::{
        audio::output::{self, OutputSettings},
        runtime::Runtime,
    };

    eprintln!("[rynthvx-ios-probe] hosts={:?}", output::hosts());
    match output::output_devices("") {
        Ok(devices) => eprintln!(
            "[rynthvx-ios-probe] output_devices=OK {:?}",
            devices
                .iter()
                .map(|device| format!("{} => {}", device.id, device.name))
                .collect::<Vec<_>>()
        ),
        Err(error) => eprintln!("[rynthvx-ios-probe] output_devices=ERR {error}"),
    }
    match output::capabilities(&OutputSettings::default()) {
        Ok(capabilities) => eprintln!(
            "[rynthvx-ios-probe] capabilities=OK default_rate={} rates={:?} buffer={:?}",
            capabilities.default_rate, capabilities.rates, capabilities.buffer
        ),
        Err(error) => eprintln!("[rynthvx-ios-probe] capabilities=ERR {error}"),
    }
    let midi = Runtime::midi_inputs();
    match &midi {
        Ok(ports) => eprintln!("[rynthvx-ios-probe] midi_inputs=OK {ports:?}"),
        Err(error) => eprintln!("[rynthvx-ios-probe] midi_inputs=ERR {error}"),
    }
    let audio = output::probe_output(0.5);
    match &audio {
        Ok(summary) => eprintln!("[rynthvx-ios-probe] audio_output=OK {summary}"),
        Err(error) => eprintln!("[rynthvx-ios-probe] audio_output=ERR {error}"),
    }
    let passed = audio.is_ok() && midi.is_ok();
    eprintln!(
        "[rynthvx-ios-probe] result={}",
        if passed { "PASS" } else { "FAIL" }
    );
    passed
}

/// Entry point called by the tiny Objective-C launcher in `ios/RynthVX/main.m`.
/// winit owns `UIApplicationMain`; this function must run on the main thread.
#[unsafe(no_mangle)]
pub extern "C" fn rynthvx_ios_main() -> i32 {
    install_logger();
    rynthvx::platform::ios_trace("rynthvx_ios_main entered");
    if std::env::var_os("RYNTHVX_IOS_AUDIO_PROBE").is_some() {
        eprintln!("[rynthvx-ios] audio/MIDI probe mode");
        rynthvx::platform::ios_trace("audio/MIDI probe mode");
        return if audio_probe() { 0 } else { 2 };
    }
    eprintln!("[rynthvx-ios] starting app_entry::run");
    match rynthvx::app_entry::run() {
        Ok(()) => {
            eprintln!("[rynthvx-ios] app_entry::run returned Ok");
            rynthvx::platform::ios_trace("rynthvx_ios_main returning Ok");
            0
        }
        Err(error) => {
            eprintln!("RynthVX iOS app failed: {error}");
            rynthvx::platform::ios_trace(&format!("rynthvx_ios_main returning Err: {error}"));
            1
        }
    }
}
