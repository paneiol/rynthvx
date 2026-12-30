#[cfg(windows)]
mod windows;
#[cfg(windows)]
use super::payload;

use super::{PhoneConversion, installed};
use crate::synthesis::voice::{Result, VoiceError};
use std::{
    io::{Read, Write},
    path::Path,
    process::{Command, Stdio},
    time::{Duration, Instant},
};

const ARGUMENT: &str = "--extract-installed-phone-conversion";

/// Internal process entry point. Runs before any window, settings or GPU initialization.
pub fn run_extraction_helper() -> bool {
    let mut arguments = std::env::args_os().skip(1);
    if arguments.next().is_none_or(|argument| argument != ARGUMENT) {
        return false;
    }
    let result = arguments
        .next()
        .filter(|_| arguments.next().is_none())
        .ok_or_else(|| VoiceError::new("Expected one installed SV2 module"))
        .and_then(|path| extract(Path::new(&path)))
        .and_then(|bytes| {
            std::io::stdout()
                .lock()
                .write_all(&bytes)
                .map_err(|error| VoiceError::new(error.to_string()))
        });
    std::process::exit(if result.is_ok() { 0 } else { 1 });
}

fn extract(path: &Path) -> Result<Vec<u8>> {
    if let Some(bytes) = installed::from_image(path) {
        return Ok(bytes);
    }
    #[cfg(windows)]
    {
        windows::extract(path).map_err(|error| VoiceError::new(error.to_string()))
    }
    #[cfg(target_os = "linux")]
    {
        request(path)
    }
    #[cfg(not(any(windows, target_os = "linux")))]
    {
        Err(VoiceError::new("Installed conversion data is unavailable"))
    }
}

#[cfg(not(target_os = "linux"))]
fn native_command(path: &Path) -> Result<Command> {
    let executable = if crate::plugin::resource_directory().is_some() {
        #[cfg(windows)]
        {
            let root = std::env::var_os("LOCALAPPDATA")
                .ok_or_else(|| VoiceError::new("LOCALAPPDATA unavailable"))?;
            Path::new(&root).join("Programs/RynthVX/rynthvx.exe")
        }
        #[cfg(unix)]
        return Err(VoiceError::new("Installed conversion data is unavailable"));
    } else {
        std::env::current_exe().map_err(|error| VoiceError::new(error.to_string()))?
    };
    let mut command = Command::new(executable);
    command.arg(ARGUMENT).arg(path);
    Ok(command)
}

pub(super) fn request(path: &Path) -> Result<Vec<u8>> {
    #[cfg(target_os = "linux")]
    let mut command = super::wine::command(path, crate::plugin::resource_directory())
        .map_err(|error| VoiceError::new(error.to_string()))?;
    #[cfg(not(target_os = "linux"))]
    let mut command = native_command(path)?;
    command
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        command.creation_flags(0x08000000);
    }
    let mut child = command.spawn().map_err(|error| {
        VoiceError::new(format!("{}: {error}", command.get_program().to_string_lossy()))
    })?;
    let output = child
        .stdout
        .take()
        .ok_or_else(|| VoiceError::new("Missing conversion helper output"))?;
    let (sender, reader) = std::sync::mpsc::sync_channel(1);
    std::thread::spawn(move || {
        let mut bytes = Vec::new();
        let result = output.take(PhoneConversion::BYTE_LENGTH as u64).read_to_end(&mut bytes);
        let _ = sender.send(result.map(|_| bytes));
    });
    let start = Instant::now();
    let status = loop {
        match child.try_wait() {
            Ok(Some(status)) => break status,
            Ok(None) if start.elapsed() < Duration::from_secs(20) => {
                std::thread::sleep(Duration::from_millis(25))
            }
            _ => {
                let _ = child.kill();
                let _ = child.wait();
                return Err(VoiceError::new(
                    "Installed phone-conversion extraction did not finish",
                ));
            }
        }
    };
    if !status.success() {
        return Err(VoiceError::new(
            "Installed module has no supported phone-conversion data",
        ));
    }
    let bytes = reader
        .recv_timeout(Duration::from_secs(2))
        .map_err(|_| VoiceError::new("Conversion helper output stopped"))?
        .map_err(|error| VoiceError::new(error.to_string()))?;
    PhoneConversion::from_bytes(&bytes)?;
    Ok(bytes)
}
