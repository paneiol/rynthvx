#[cfg(windows)]
pub(super) fn in_use() -> Result<bool, String> {
    use std::{os::windows::process::CommandExt, path::PathBuf, process::Command};
    let tasklist = PathBuf::from(std::env::var_os("SystemRoot").ok_or("Missing SystemRoot")?)
        .join("System32/tasklist.exe");
    for module in ["RynthVX Plugin.vst3", "RynthVX ARA.vst3"] {
        let output = Command::new(&tasklist)
            .creation_flags(0x08000000)
            .args(["/m", module, "/fo", "csv", "/nh"])
            .output()
            .map_err(|e| e.to_string())?;
        if !output.status.success() {
            return Err(String::from_utf8_lossy(&output.stderr).trim().into());
        }
        // Only matching processes produce CSV rows. The no-match message is localized.
        if String::from_utf8_lossy(&output.stdout)
            .lines()
            .any(|line| line.starts_with('"'))
        {
            return Ok(true);
        }
    }
    Ok(false)
}

#[cfg(target_os = "linux")]
pub(super) fn in_use() -> Result<bool, String> {
    for entry in std::fs::read_dir("/proc")
        .map_err(|e| e.to_string())?
        .flatten()
    {
        if entry.file_name().to_string_lossy().parse::<u32>().is_err() {
            continue;
        }
        let Ok(maps) = std::fs::read(entry.path().join("maps")) else {
            continue;
        };
        if String::from_utf8_lossy(&maps)
            .lines()
            .any(|line| line.ends_with("/RynthVX Plugin.so") || line.ends_with("/RynthVX ARA.so"))
        {
            return Ok(true);
        }
    }
    Ok(false)
}

// iOS has no VST3/ARA plugin host, so no plugin process can be using the app.
#[cfg(not(any(windows, target_os = "linux", target_os = "macos")))]
pub(super) fn in_use() -> Result<bool, String> {
    Ok(false)
}

#[cfg(target_os = "macos")]
pub(super) fn in_use() -> Result<bool, String> {
    let output = std::process::Command::new("/usr/sbin/lsof")
        .args(["-nP", "-d", "txt", "-Fn"])
        .output()
        .map_err(|e| e.to_string())?;
    if !output.status.success() && output.stdout.is_empty() {
        return Err(String::from_utf8_lossy(&output.stderr).trim().into());
    }
    Ok(String::from_utf8_lossy(&output.stdout).lines().any(|line| {
        line.ends_with("/Contents/MacOS/RynthVX Plugin")
            || line.ends_with("/Contents/MacOS/RynthVX ARA")
    }))
}
