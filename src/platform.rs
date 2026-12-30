use std::path::{Path, PathBuf};

mod system;
pub mod file_association;
#[cfg(target_os = "macos")]
pub mod macos;
#[cfg(windows)]
mod windows;

pub use system::{cpu_name, os_name};

pub fn context_directory() -> Result<PathBuf, String> {
    #[cfg(windows)]
    {
        windows::roaming_directory().map(|root| root.join("RynthV"))
    }
    #[cfg(not(windows))]
    {
        config_directory()
    }
}

/// The current user's roaming application data folder (`%APPDATA%`).
#[cfg(windows)]
pub fn roaming_directory() -> Option<PathBuf> {
    windows::roaming_directory().ok()
}

/// The current user's Documents folder, following any redirection.
#[cfg(windows)]
pub fn documents_directory() -> Option<PathBuf> {
    windows::documents_directory()
}

/// The app's `Documents` folder inside the iOS sandbox. `UIFileSharingEnabled`
/// in Info.plist exposes it in the Files app as "On My iPad > RynthVX".
#[cfg(target_os = "ios")]
pub fn documents_directory() -> Option<PathBuf> {
    std::env::var_os("HOME")
        .map(PathBuf::from)
        .filter(|path| path.is_absolute())
        .map(|home| home.join("Documents"))
}

/// Appends a timestamped startup breadcrumb to `Documents/ios-startup.log` on
/// iOS (visible in the Files app as "On My iPad > RynthVX > ios-startup.log").
/// The file is truncated on the first trace of each process. No-op elsewhere.
pub fn ios_trace(message: &str) {
    #[cfg(target_os = "ios")]
    {
        use std::io::Write;
        use std::sync::atomic::{AtomicBool, Ordering};
        static FIRST: AtomicBool = AtomicBool::new(true);
        let Some(documents) = documents_directory() else {
            return;
        };
        let _ = std::fs::create_dir_all(&documents);
        let mut options = std::fs::OpenOptions::new();
        if FIRST.swap(false, Ordering::AcqRel) {
            options.create(true).truncate(true).write(true);
        } else {
            options.create(true).append(true);
        }
        if let Ok(mut file) = options.open(documents.join("ios-startup.log")) {
            let millis = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map_or(0, |elapsed| elapsed.as_millis());
            let _ = writeln!(file, "[{millis}] {message}");
        }
    }
    #[cfg(not(target_os = "ios"))]
    {
        let _ = message;
    }
}

/// Logs the memory the process may still allocate before iOS kills it
/// (`os_proc_available_memory`), tagged with `stage`, to `ios-startup.log`.
/// No-op elsewhere.
pub fn ios_memory_trace(stage: &str) {
    #[cfg(target_os = "ios")]
    {
        unsafe extern "C" {
            fn os_proc_available_memory() -> usize;
        }
        let available = unsafe { os_proc_available_memory() };
        ios_trace(&format!(
            "memory [{stage}]: available {} MiB",
            available >> 20
        ));
    }
    #[cfg(not(target_os = "ios"))]
    {
        let _ = stage;
    }
}

pub fn open_in_file_manager(path: &Path) -> Result<(), String> {
    #[cfg(target_os = "ios")]
    {
        let _ = path;
        return Err("On iOS, open the Files app and browse On My iPad > RynthVX.".into());
    }
    #[cfg(not(target_os = "ios"))]
    {
        let command = if cfg!(windows) {
            "explorer.exe"
        } else if cfg!(target_os = "macos") {
            "open"
        } else {
            "xdg-open"
        };
        std::process::Command::new(command)
            .arg(path)
            .spawn()
            .map(|_| ())
            .map_err(|error| error.to_string())
    }
}

pub fn config_directory() -> Result<PathBuf, String> {
    config_root().map(|root| root.join("RynthV"))
}

/// Fork-specific settings; installed libraries and caches keep their existing data paths.
pub fn settings_directory() -> Result<PathBuf, String> {
    config_root().map(|root| root.join("RynthVX"))
}

#[cfg(windows)]
fn config_root() -> Result<PathBuf, String> {
    std::env::var_os("LOCALAPPDATA")
        .filter(|value| !value.is_empty())
        .map(PathBuf::from)
        .ok_or_else(|| "LOCALAPPDATA is not set; cannot locate the user configuration directory.".into())
}

#[cfg(target_os = "linux")]
fn config_root() -> Result<PathBuf, String> {

    if let Some(root) = std::env::var_os("XDG_CONFIG_HOME")
        .map(PathBuf::from)
        .filter(|path| path.is_absolute())
    {
        return Ok(root);
    }
    std::env::var_os("HOME")
        .map(PathBuf::from)
        .filter(|path| path.is_absolute())
        .map(|home| home.join(".config"))
        .ok_or_else(|| "XDG_CONFIG_HOME and HOME are not absolute paths; cannot locate the user configuration directory.".into())
}

#[cfg(target_os = "macos")]
fn config_root() -> Result<PathBuf, String> {
    // macOS convention: ~/Library/Application Support. $HOME is always absolute.
    std::env::var_os("HOME")
        .map(PathBuf::from)
        .filter(|path| path.is_absolute())
        .map(|home| home.join("Library").join("Application Support"))
        .ok_or_else(|| "HOME is not an absolute path; cannot locate the user configuration directory.".into())
}

#[cfg(target_os = "ios")]
fn config_root() -> Result<PathBuf, String> {
    // Inside the iOS app sandbox $HOME is the app container; Application
    // Support is the conventional hidden configuration location there.
    std::env::var_os("HOME")
        .map(PathBuf::from)
        .filter(|path| path.is_absolute())
        .map(|home| home.join("Library").join("Application Support"))
        .ok_or_else(|| "HOME is not an absolute path; cannot locate the application container.".into())
}

#[cfg(not(any(windows, target_os = "linux", target_os = "macos", target_os = "ios")))]
fn config_root() -> Result<PathBuf, String> {
    Err("User configuration directories are unsupported on this platform.".into())
}

pub(crate) fn resource_directories() -> Vec<PathBuf> {
    let mut roots: Vec<_> = settings_directory().into_iter().collect();
    #[cfg(windows)]
    for variable in ["APPDATA", "PROGRAMDATA"] {
        if let Some(path) = std::env::var_os(variable).filter(|value| !value.is_empty()) {
            roots.push(PathBuf::from(path).join("RynthVX"));
        }
    }
    roots
}
