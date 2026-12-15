use std::{
    path::Path,
    process::{Command, Stdio},
};
use tempfile::TempDir;
pub fn start(dir: TempDir, project: Option<&Path>) -> Result<(), String> {
    let exe = std::env::current_exe().map_err(|e| e.to_string())?;
    #[cfg(windows)]
    let mut command = {
        use std::os::windows::process::CommandExt;
        let path =
            std::path::PathBuf::from(std::env::var_os("SystemRoot").ok_or("Missing SystemRoot")?)
                .join("System32/WindowsPowerShell/v1.0/powershell.exe");
        let mut shell = Command::new(path);
        shell.creation_flags(0x08000000).args([
            "-NoProfile",
            "-NonInteractive",
            "-Command",
            include_str!("windows.ps1"),
        ]);
        shell
    };
    #[cfg(unix)]
    let mut command = {
        let mut shell = Command::new("/bin/bash");
        shell.args(["-c", include_str!("unix.sh")]);
        shell
    };
    command
        .env("RVX_PID", std::process::id().to_string())
        .env("RVX_OLD", exe)
        .env("RVX_PROJECT", project.unwrap_or(Path::new("")))
        .env("RVX_DIR", dir.path())
        .env("RVX_SETUP", dir.path().join(super::release::FILE))
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|e| e.to_string())?;
    let _ = dir.keep();
    Ok(())
}
