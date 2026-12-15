//! Move-to-trash shim.
//!
//! Desktop platforms use the `trash` crate. iOS has no Trash equivalent
//! and the crate has no iOS platform module, so on iOS the confirmed
//! product removal deletes the paths directly.

#[cfg(not(target_os = "ios"))]
pub use ::trash::delete_all;

#[cfg(target_os = "ios")]
pub fn delete_all<I, P>(paths: I) -> std::io::Result<()>
where
    I: IntoIterator<Item = P>,
    P: AsRef<std::path::Path>,
{
    for path in paths {
        let path = path.as_ref();
        let metadata = match std::fs::symlink_metadata(path) {
            Ok(metadata) => metadata,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => continue,
            Err(error) => return Err(error),
        };
        if metadata.is_dir() {
            std::fs::remove_dir_all(path)?;
        } else {
            std::fs::remove_file(path)?;
        }
    }
    Ok(())
}
