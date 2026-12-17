//! Blocking HTTP client for the PC companion and the shared transfer engine.

use super::catalog::blake3_file;
use super::http;
use super::protocol::{
    PROTOCOL_VERSION, ServerInfo, SourceCatalog, SourceFile, SourceProduct, file_path, icon_path,
    normalize_token, safe_relative_path,
};
use crate::synthesis::install::Kind;
use crate::synthesis::voice::VoiceRevision;
use std::fmt;
use std::fs::{self, OpenOptions};
use std::io::{Read, Write};
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

const REQUEST_TIMEOUT: Duration = Duration::from_secs(15);
const MAX_ICON_BYTES: usize = 64 * 1024 * 1024;

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum TransferError {
    /// The user cancelled the transfer; a partial file may remain for resume.
    Cancelled,
    Failed(String),
}

impl fmt::Display for TransferError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Cancelled => formatter.write_str("Download cancelled."),
            Self::Failed(message) => formatter.write_str(message),
        }
    }
}

impl From<String> for TransferError {
    fn from(message: String) -> Self {
        Self::Failed(message)
    }
}

#[derive(Clone, Debug)]
pub struct SourceClient {
    host: String,
    port: u16,
    token: String,
}

impl SourceClient {
    pub fn new(host: impl Into<String>, port: u16, token: &str) -> Self {
        Self {
            host: host.into(),
            port,
            token: normalize_token(token),
        }
    }

    pub fn host(&self) -> &str {
        &self.host
    }

    pub fn port(&self) -> u16 {
        self.port
    }

    /// Confirms a companion is reachable without needing the pairing code.
    pub fn health(&self) -> Result<ServerInfo, String> {
        http::get_json(&self.host, self.port, "/v1/health", None, Duration::from_secs(4))
    }

    pub fn catalog(&self) -> Result<SourceCatalog, String> {
        let catalog: SourceCatalog = http::get_json(
            &self.host,
            self.port,
            "/v1/catalog",
            Some(&self.token),
            REQUEST_TIMEOUT,
        )?;
        if catalog.protocol != PROTOCOL_VERSION {
            return Err(format!(
                "This companion uses protocol version {}, but this app needs version {}.",
                catalog.protocol, PROTOCOL_VERSION
            ));
        }
        Ok(catalog)
    }

    pub fn icon(&self, kind: Kind, id: &str) -> Result<Vec<u8>, String> {
        let mut response = http::get(
            &self.host,
            self.port,
            &icon_path(kind, id),
            Some(&self.token),
            &[],
            REQUEST_TIMEOUT,
        )?;
        if response.status != 200 {
            return Err(response.error_message());
        }
        response.read_limited(MAX_ICON_BYTES)
    }

    /// Downloads one catalog file to `destination`, resuming a matching
    /// `.part` file with an HTTP range request. The file only appears at
    /// `destination` after its size and BLAKE3 digest have been verified.
    pub fn download_file(
        &self,
        product: &SourceProduct,
        revision: VoiceRevision,
        file: &SourceFile,
        destination: &Path,
        cancel: &AtomicBool,
        progress: &mut dyn FnMut(u64, u64),
    ) -> Result<(), TransferError> {
        if cancel.load(Ordering::Acquire) {
            return Err(TransferError::Cancelled);
        }
        if safe_relative_path(&file.path).is_none() {
            return Err(TransferError::Failed(format!(
                "The companion sent an unsafe file path {:?}.",
                file.path
            )));
        }
        if let Some(parent) = destination.parent() {
            fs::create_dir_all(parent).map_err(|error| {
                TransferError::Failed(format!("Cannot create {}: {error}", parent.display()))
            })?;
        }
        let name = destination
            .file_name()
            .ok_or_else(|| TransferError::Failed("Invalid download destination.".to_owned()))?;
        let part = destination.with_file_name(format!("{}.part", name.to_string_lossy()));

        let mut existing = fs::metadata(&part).map(|metadata| metadata.len()).unwrap_or(0);
        if existing > file.size {
            let _ = fs::remove_file(&part);
            existing = 0;
        }
        if existing == file.size && file.size > 0 {
            if blake3_file(&part).ok().as_deref() == Some(file.blake3.as_str()) {
                if destination.exists() {
                    let _ = fs::remove_file(destination);
                }
                fs::rename(&part, destination).map_err(|error| {
                    TransferError::Failed(format!("Cannot finish {}: {error}", destination.display()))
                })?;
                progress(file.size, file.size);
                return Ok(());
            }
            let _ = fs::remove_file(&part);
            existing = 0;
        }
        progress(existing, file.size);

        let mut headers: Vec<(&str, String)> = Vec::new();
        if existing > 0 {
            headers.push(("Range", format!("bytes={existing}-")));
        }
        let header_refs: Vec<(&str, &str)> = headers
            .iter()
            .map(|(name, value)| (*name, value.as_str()))
            .collect();
        let path = file_path(product.kind, &product.id, revision, &file.path);
        let mut response = http::get(
            &self.host,
            self.port,
            &path,
            Some(&self.token),
            &header_refs,
            REQUEST_TIMEOUT,
        )
        .map_err(TransferError::Failed)?;
        let append = match (response.status, existing > 0) {
            (200, _) => false,
            (206, true) => true,
            _ => {
                let message = response.error_message();
                return Err(TransferError::Failed(format!(
                    "Download failed for {}: {message}",
                    file.path
                )));
            }
        };
        if let Some(length) = response.content_length() {
            let start = if append { existing } else { 0 };
            let expected = file.size.saturating_sub(start);
            if length != expected {
                return Err(TransferError::Failed(format!(
                    "Size mismatch for {} (expected {expected} bytes, server sent {length}).",
                    file.path
                )));
            }
        }
        let mut output = OpenOptions::new()
            .create(true)
            .write(true)
            .append(append)
            .truncate(!append)
            .open(&part)
            .map_err(|error| {
                TransferError::Failed(format!("Cannot write {}: {error}", part.display()))
            })?;
        let mut done = if append { existing } else { 0 };
        progress(done, file.size);
        let mut buffer = [0u8; 64 * 1024];
        loop {
            if cancel.load(Ordering::Acquire) {
                let _ = output.flush();
                return Err(TransferError::Cancelled);
            }
            let read = match response.reader.read(&mut buffer) {
                Ok(read) => read,
                Err(error) => {
                    return Err(TransferError::Failed(format!(
                        "Network error while downloading {}: {error}",
                        file.path
                    )));
                }
            };
            if read == 0 {
                break;
            }
            if done + read as u64 > file.size {
                drop(output);
                let _ = fs::remove_file(&part);
                return Err(TransferError::Failed(format!(
                    "The server sent more data than expected for {}.",
                    file.path
                )));
            }
            output.write_all(&buffer[..read]).map_err(|error| {
                TransferError::Failed(format!("Cannot write {}: {error}", part.display()))
            })?;
            done += read as u64;
            progress(done, file.size);
        }
        let _ = output.flush();
        drop(output);
        if done != file.size {
            return Err(TransferError::Failed(format!(
                "Download of {} stopped early ({done} of {} bytes).",
                file.path, file.size
            )));
        }
        if cancel.load(Ordering::Acquire) {
            return Err(TransferError::Cancelled);
        }
        match blake3_file(&part) {
            Ok(hash) if hash.eq_ignore_ascii_case(&file.blake3) => {}
            Ok(hash) => {
                let _ = fs::remove_file(&part);
                return Err(TransferError::Failed(format!(
                    "Checksum mismatch for {} (expected {}, got {hash}).",
                    file.path, file.blake3
                )));
            }
            Err(error) => return Err(TransferError::Failed(error)),
        }
        if destination.exists() {
            let _ = fs::remove_file(destination);
        }
        fs::rename(&part, destination).map_err(|error| {
            TransferError::Failed(format!("Cannot finish {}: {error}", destination.display()))
        })?;
        Ok(())
    }

    /// Downloads every file of one product revision into `destination`,
    /// reporting overall `(done, total)` bytes.
    pub fn download_revision(
        &self,
        product: &SourceProduct,
        revision: VoiceRevision,
        destination: &Path,
        cancel: &AtomicBool,
        progress: &mut dyn FnMut(u64, u64),
    ) -> Result<(), TransferError> {
        let source = product.revision(revision).ok_or_else(|| {
            TransferError::Failed(format!(
                "{} revision {revision} is not in the catalog.",
                product.name
            ))
        })?;
        let mut completed = 0u64;
        let total = source.bytes.max(1);
        for file in &source.files {
            let segments = safe_relative_path(&file.path).ok_or_else(|| {
                TransferError::Failed(format!("Unsafe file path in catalog: {:?}", file.path))
            })?;
            let mut path = destination.to_path_buf();
            for segment in segments {
                path.push(segment);
            }
            let base = completed;
            let file_size = file.size;
            let mut report = |done: u64, _total: u64| {
                progress(base + done.min(file_size), total);
            };
            self.download_file(product, revision, file, &path, cancel, &mut report)?;
            completed += file.size;
            progress(completed, total);
        }
        Ok(())
    }
}
