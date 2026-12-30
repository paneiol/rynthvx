use std::{fs, io::Read, path::PathBuf};

fn shared_path() -> Option<PathBuf> {
    #[cfg(windows)]
    let root = std::env::var_os("APPDATA").map(PathBuf::from);
    #[cfg(any(target_os = "macos", target_os = "ios"))]
    let root =
        std::env::var_os("HOME").map(|p| PathBuf::from(p).join("Library/Application Support"));
    #[cfg(target_os = "linux")]
    let root = std::env::var_os("XDG_CONFIG_HOME")
        .map(PathBuf::from)
        .filter(|p| p.is_absolute())
        .or_else(|| std::env::var_os("HOME").map(|p| PathBuf::from(p).join(".config")));
    #[cfg(not(any(windows, target_os = "macos", target_os = "ios", target_os = "linux")))]
    let root: Option<PathBuf> = None;
    root.filter(|p| p.is_absolute())
        .map(|p| p.join("Dreamtonics/shared/clipboard"))
}

fn fallback_path() -> Option<PathBuf> {
    crate::platform::settings_directory().ok()
        .filter(|dir| dir.is_absolute())
        .map(|dir| dir.join("clipboard"))
}

pub(super) fn read(private: bool) -> Result<Vec<u8>, String> {
    let path = if private { fallback_path() } else { shared_path() }
        .ok_or("Clipboard directory is unavailable.")?;
    let file = fs::File::open(path).map_err(|_| "Clipboard data is unavailable.")?;
    let mut bytes = Vec::new();
    file.take(super::MAX_BYTES + 1).read_to_end(&mut bytes)
        .map_err(|_| "Clipboard data is unavailable.")?;
    if bytes.len() as u64 > super::MAX_BYTES {
        return Err("Clipboard data is too large.".into());
    }
    Ok(bytes)
}

/// Returns true only when the local, non-interoperable clipboard file was used.
pub(super) fn write(bytes: &[u8]) -> Result<bool, String> {
    write_paths(shared_path(), fallback_path(), bytes)
}

fn write_paths(shared: Option<PathBuf>, fallback: Option<PathBuf>, bytes: &[u8]) -> Result<bool, String> {
    let mut error = "Clipboard directory is unavailable.".to_owned();
    for (private, path) in [(false, shared), (true, fallback)] {
        let Some(path) = path else { continue };
        let Some(parent) = path.parent() else { continue };
        let result = fs::create_dir_all(parent).map_err(|e| e.to_string())
            .and_then(|()| crate::storage::atomic_write(&path, bytes));
        match result {
            Ok(()) => return Ok(private),
            Err(cause) => error = cause,
        }
    }
    Err(error)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn fallback_is_used_only_when_shared_write_fails() {
        let root = std::env::temp_dir().join(format!("rvx-clip-{}", uuid::Uuid::new_v4()));
        let shared = root.join("shared");
        let fallback = root.join("fallback");
        let first = write_paths(Some(shared.clone()), Some(fallback.clone()), b"first").unwrap();
        assert!(!first);
        assert!(!fallback.exists());
        let second = write_paths(Some(shared.join("not-a-directory")), Some(fallback.clone()), b"second").unwrap();
        assert!(second);
        assert_eq!(fs::read(&shared).unwrap(), b"first");
        assert_eq!(fs::read(&fallback).unwrap(), b"second");
        fs::remove_file(shared).unwrap();
        fs::remove_file(fallback).unwrap();
        fs::remove_dir(root).unwrap();
    }
}
