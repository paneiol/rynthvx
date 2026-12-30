use semver::Version;
use serde::Deserialize;
use sha2::{Digest, Sha256};
use std::{
    fs,
    io::Read,
    path::{Path, PathBuf},
    process::Command,
};
use tempfile::TempDir;

pub const REPO: &str = "https://github.com/ItsPoofy/rynthvx/releases";
const LATEST: &str = "https://api.github.com/repos/ItsPoofy/rynthvx/releases/latest";
#[cfg(windows)]
pub const FILE: &str = "RynthVX-windows-x86_64.exe";
#[cfg(target_os = "linux")]
pub const FILE: &str = "RynthVX-linux-x86_64.run";
#[cfg(all(target_os = "macos", target_arch = "aarch64"))]
pub const FILE: &str = "RynthVX-macos-arm64.pkg";
#[cfg(all(target_os = "macos", target_arch = "x86_64"))]
pub const FILE: &str = "RynthVX-macos-x86_64.pkg";
// iOS builds are sideloaded from CI artifacts, never self-updated; the
// updater is disabled on iOS (see `dialog`/`check` below) but the module
// still has to compile for the target.
#[cfg(target_os = "ios")]
pub const FILE: &str = "";

#[derive(Deserialize)]
struct Release {
    tag_name: String,
    body: Option<String>,
    draft: bool,
    prerelease: bool,
    assets: Vec<Asset>,
}
#[derive(Deserialize)]
struct Asset {
    name: String,
    size: u64,
    digest: Option<String>,
}
pub struct Update {
    pub version: Version,
    pub notes: String,
    size: u64,
    digest: String,
}

fn fetch(url: &str, path: &Path, limit: u64, timeout: u32) -> Result<(), String> {
    #[cfg(windows)]
    let curl = PathBuf::from(std::env::var_os("SystemRoot").ok_or("Missing SystemRoot")?)
        .join("System32/curl.exe");
    #[cfg(unix)]
    let curl = PathBuf::from("/usr/bin/curl");
    let mut command = Command::new(curl);
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        command.creation_flags(0x08000000);
    }
    let output = command
        .args([
            "-q",
            "--silent",
            "--show-error",
            "--fail",
            "--location",
            "--proto",
            "=https",
            "--proto-redir",
            "=https",
            "--max-redirs",
            "5",
            "--connect-timeout",
            "10",
            "--max-time",
            &timeout.to_string(),
            "--max-filesize",
            &limit.to_string(),
            "--user-agent",
            concat!("RynthVX/", env!("CARGO_PKG_VERSION")),
            "--output",
        ])
        .arg(path)
        .arg(url)
        .output()
        .map_err(|e| format!("curl: {e}"))?;
    if !output.status.success() {
        return Err(String::from_utf8_lossy(&output.stderr).trim().to_owned());
    }
    if fs::metadata(path).map_err(|e| e.to_string())?.len() > limit {
        return Err("Download exceeded size limit".into());
    }
    Ok(())
}
pub fn latest() -> Result<Option<Update>, String> {
    if std::env::consts::ARCH != "x86_64" && !cfg!(target_os = "macos") {
        return Err("Unsupported update architecture".into());
    }
    let dir = tempfile::tempdir().map_err(|e| e.to_string())?;
    let path = dir.path().join("latest.json");
    fetch(LATEST, &path, 2_000_000, 30)?;
    let release: Release = serde_json::from_slice(&fs::read(path).map_err(|e| e.to_string())?)
        .map_err(|e| e.to_string())?;
    let version = Version::parse(
        release
            .tag_name
            .strip_prefix('v')
            .ok_or("Invalid release tag")?,
    )
    .map_err(|e| e.to_string())?;
    let current = Version::parse(env!("CARGO_PKG_VERSION")).unwrap();
    if release.draft
        || release.prerelease
        || !version.pre.is_empty()
        || version < current
    {
        return Ok(None);
    }
    let asset = release
        .assets
        .into_iter()
        .find(|a| a.name == FILE)
        .ok_or("No matching installer")?;
    let digest = asset
        .digest
        .and_then(|d| d.strip_prefix("sha256:").map(str::to_owned))
        .filter(|d| d.len() == 64 && d.bytes().all(|b| b.is_ascii_hexdigit()))
        .ok_or("Missing SHA-256 digest")?;
    if !(1..=1_000_000_000).contains(&asset.size) {
        return Err("Invalid installer size".into());
    }
    Ok(Some(Update {
        version,
        notes: release.body.unwrap_or_default(),
        size: asset.size,
        digest,
    }))
}
impl Update {
    pub fn download(self) -> Result<TempDir, String> {
        let dir = tempfile::Builder::new()
            .prefix("rynthvx-update-")
            .tempdir()
            .map_err(|e| e.to_string())?;
        let path = dir.path().join(FILE);
        fetch(
            &format!("{REPO}/download/v{}/{FILE}", self.version),
            &path,
            self.size,
            1800,
        )?;
        let mut file = fs::File::open(path).map_err(|e| e.to_string())?;
        let mut hash = Sha256::new();
        let mut size = 0u64;
        let mut buffer = [0u8; 65536];
        loop {
            let count = file.read(&mut buffer).map_err(|e| e.to_string())?;
            if count == 0 {
                break;
            }
            size += count as u64;
            hash.update(&buffer[..count]);
        }
        let digest: String = hash
            .finalize()
            .iter()
            .map(|byte| format!("{byte:02x}"))
            .collect();
        if size != self.size || digest != self.digest {
            return Err("Installer SHA-256 verification failed".into());
        }
        Ok(dir)
    }
}
