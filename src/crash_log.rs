//! Writes panics to `crash.log` in the RynthVX settings folder. Release builds have no console,
//! so without this a panic closes the app without saying where it happened.

use std::io::Write;

pub fn install() {
    let previous = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        let thread = std::thread::current();
        let entry = format!(
            "[{}] thread '{}' panicked at {}:\n{}\n\n{}\n\n",
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map_or(0, |time| time.as_secs()),
            thread.name().unwrap_or("unnamed"),
            info.location().map_or_else(|| "unknown location".into(), ToString::to_string),
            info.payload_as_str().unwrap_or("non-text panic payload"),
            std::backtrace::Backtrace::force_capture(),
        );
        let mut directories = Vec::new();
        if let Ok(directory) = rynthvx::platform::config_directory() {
            directories.push(directory);
        }
        // On iOS the config folder lives in the hidden Library directory, so
        // also write to Documents where the Files app can reach it.
        #[cfg(target_os = "ios")]
        if let Some(documents) = rynthvx::platform::documents_directory() {
            directories.push(documents);
        }
        for directory in directories {
            if std::fs::create_dir_all(&directory).is_ok()
                && let Ok(mut file) = std::fs::OpenOptions::new().create(true).append(true).open(directory.join("crash.log"))
            {
                let _ = file.write_all(entry.as_bytes());
            }
        }
        previous(info);
    }));
}
