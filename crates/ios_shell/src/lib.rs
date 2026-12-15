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

/// Entry point called by the tiny Objective-C launcher in `ios/RynthVX/main.m`.
/// winit owns `UIApplicationMain`; this function must run on the main thread.
#[unsafe(no_mangle)]
pub extern "C" fn rynthvx_ios_main() -> i32 {
    install_logger();
    eprintln!("[rynthvx-ios] starting app_entry::run");
    match rynthvx::app_entry::run() {
        Ok(()) => {
            eprintln!("[rynthvx-ios] app_entry::run returned Ok");
            0
        }
        Err(error) => {
            eprintln!("RynthVX iOS app failed: {error}");
            1
        }
    }
}
