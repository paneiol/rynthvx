//! PC companion HTTP server.
//!
//! Serves the catalog of explicitly shared library folders, product icons and
//! revision files to a paired client on the local network. Clients identify
//! products by catalog kind/id/revision; the server resolves all filesystem
//! paths itself and never accepts a path from the network.

use super::catalog::{self, RevisionKey};
use super::http;
use super::protocol::{
    PROTOCOL_VERSION, ServerInfo, SourceCatalog, decode_segment, kind_from_key,
};
use crate::synthesis::voice::VoiceRevision;
use std::collections::BTreeMap;
use std::fs::File;
use std::io::{Read, Seek, SeekFrom, Write};
use std::net::{SocketAddr, TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread::{self, JoinHandle};
use std::time::Duration;

pub struct ServerState {
    info: ServerInfo,
    catalog: SourceCatalog,
    revision_dirs: BTreeMap<RevisionKey, PathBuf>,
    token: String,
}

impl ServerState {
    pub fn new(name: &str, token: &str, roots: &[PathBuf]) -> Self {
        let built = catalog::build_catalog_with_dirs(roots, name);
        let token = super::protocol::normalize_token(token);
        Self {
            info: ServerInfo {
                name: name.to_owned(),
                protocol: PROTOCOL_VERSION,
                version: env!("CARGO_PKG_VERSION").to_owned(),
            },
            catalog: built.catalog,
            revision_dirs: built.revision_dirs,
            token,
        }
    }

    pub fn catalog(&self) -> &SourceCatalog {
        &self.catalog
    }

    pub fn info(&self) -> &ServerInfo {
        &self.info
    }
}

pub struct ServerHandle {
    addr: SocketAddr,
    stop: Arc<AtomicBool>,
    thread: Option<JoinHandle<()>>,
}

impl ServerHandle {
    pub fn local_addr(&self) -> SocketAddr {
        self.addr
    }

    pub fn stop(&mut self) {
        self.stop.store(true, Ordering::Release);
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

impl Drop for ServerHandle {
    fn drop(&mut self) {
        self.stop();
    }
}

pub fn start(bind: &str, state: ServerState) -> Result<ServerHandle, String> {
    let listener = TcpListener::bind(bind).map_err(|error| format!("Cannot listen on {bind}: {error}"))?;
    listener
        .set_nonblocking(true)
        .map_err(|error| format!("Cannot configure listener: {error}"))?;
    let addr = listener.local_addr().map_err(|error| error.to_string())?;
    let stop = Arc::new(AtomicBool::new(false));
    let thread_stop = stop.clone();
    let state = Arc::new(state);
    let thread = thread::spawn(move || {
        while !thread_stop.load(Ordering::Acquire) {
            match listener.accept() {
                Ok((stream, _)) => {
                    let state = state.clone();
                    thread::spawn(move || {
                        if let Err(error) = handle_connection(stream, &state) {
                            eprintln!("[rynthvx-companion] connection failed: {error}");
                        }
                    });
                }
                Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => {
                    thread::sleep(Duration::from_millis(15));
                }
                Err(_) => break,
            }
        }
    });
    Ok(ServerHandle {
        addr,
        stop,
        thread: Some(thread),
    })
}

fn handle_connection(mut stream: TcpStream, state: &ServerState) -> Result<(), String> {
    // The listener is polled non-blockingly, and Windows lets accepted
    // sockets inherit that mode (Unix resets it). Without switching back to
    // blocking, `write_all` fails with `WSAEWOULDBLOCK` as soon as the send
    // buffer fills and large downloads are cut off at a few hundred KiB.
    stream
        .set_nonblocking(false)
        .map_err(|error| format!("Cannot configure connection: {error}"))?;
    let _ = stream.set_read_timeout(Some(Duration::from_secs(15)));
    let _ = stream.set_write_timeout(Some(Duration::from_secs(60)));
    let Some(request) = http::read_request(&mut stream)? else {
        return Ok(());
    };
    if request.method != "GET" {
        http::error_response(&mut stream, 405, "Only GET is supported.");
        return Ok(());
    }
    let raw: Vec<&str> = request.path().split('/').collect();
    if raw.first() != Some(&"") {
        http::error_response(&mut stream, 400, "Malformed path.");
        return Ok(());
    }
    let mut segments = Vec::new();
    for raw_segment in &raw[1..] {
        match decode_segment(raw_segment) {
            Ok(segment) => segments.push(segment),
            Err(error) => {
                http::error_response(&mut stream, 400, &error);
                return Ok(());
            }
        }
    }
    let parts: Vec<&str> = segments.iter().map(String::as_str).collect();
    match parts.as_slice() {
        ["v1", "health"] => {
            http::json_response(&mut stream, 200, &state.info);
            Ok(())
        }
        _ if !authorized(&request, &state.token) => {
            http::error_response(&mut stream, 401, "Pairing code required.");
            Ok(())
        }
        ["v1", "catalog"] => {
            http::json_response(&mut stream, 200, &state.catalog);
            Ok(())
        }
        ["v1", "products", kind, id, "icon"] => {
            let Some(kind) = kind_from_key(kind) else {
                http::error_response(&mut stream, 404, "Unknown product kind.");
                return Ok(());
            };
            let Some(product) = state
                .catalog
                .products
                .iter()
                .find(|product| product.kind == kind && product.id == *id)
            else {
                http::error_response(&mut stream, 404, "Product not found.");
                return Ok(());
            };
            match product.icon.as_deref() {
                Some(bytes) => {
                    let mime = image_mime(bytes);
                    http::write_response(&mut stream, 200, mime, &[], bytes)
                }
                None => {
                    http::error_response(&mut stream, 404, "No artwork for this product.");
                    Ok(())
                }
            }
        }
        ["v1", "products", kind, id, "revisions", revision, "files", rest @ ..]
            if !rest.is_empty() =>
        {
            serve_catalog_file(&mut stream, &request, state, kind, id, revision, rest)
        }
        _ => {
            http::error_response(&mut stream, 404, "Not found.");
            Ok(())
        }
    }
}

fn serve_catalog_file(
    stream: &mut TcpStream,
    request: &http::Request,
    state: &ServerState,
    kind: &str,
    id: &str,
    revision: &str,
    rest: &[&str],
) -> Result<(), String> {
    let Some(kind) = kind_from_key(kind) else {
        http::error_response(stream, 404, "Unknown product kind.");
        return Ok(());
    };
    if rest
        .iter()
        .any(|segment| segment.is_empty() || *segment == "." || *segment == ".." || segment.contains(['\\', '\0']))
    {
        http::error_response(stream, 400, "Invalid file path.");
        return Ok(());
    }
    let relative = rest.join("/");
    let Ok(expected_revision) = revision.parse::<VoiceRevision>() else {
        http::error_response(stream, 404, "Unknown revision.");
        return Ok(());
    };
    let Some(product) = state
        .catalog
        .products
        .iter()
        .find(|product| product.kind == kind && product.id == id)
    else {
        http::error_response(stream, 404, "Product not found.");
        return Ok(());
    };
    let Some(source_revision) = product.revision(expected_revision) else {
        http::error_response(stream, 404, "Revision not found.");
        return Ok(());
    };
    if !source_revision.files.iter().any(|file| file.path == relative) {
        http::error_response(stream, 404, "File not listed in the catalog.");
        return Ok(());
    }
    let Some(directory) = state
        .revision_dirs
        .get(&(kind, id.to_owned(), expected_revision))
    else {
        http::error_response(stream, 404, "Revision folder not available.");
        return Ok(());
    };
    let root = directory.canonicalize().map_err(|error| error.to_string())?;
    let mut candidate = root.clone();
    for segment in rest {
        candidate.push(segment);
    }
    let Ok(full) = candidate.canonicalize() else {
        http::error_response(stream, 404, "File not available.");
        return Ok(());
    };
    if !full.starts_with(&root) || !full.is_file() {
        http::error_response(stream, 404, "File not available.");
        return Ok(());
    }
    serve_file(stream, &full, request.header("range"))
        .map_err(|error| format!("Failed to send {}: {error}", full.display()))
}

fn serve_file(stream: &mut TcpStream, path: &Path, range: Option<&str>) -> Result<(), String> {
    let mut file = File::open(path).map_err(|error| error.to_string())?;
    let size = file.metadata().map_err(|error| error.to_string())?.len();
    let selected = match range {
        Some(value) => match parse_range(value, size) {
            Ok(range) => range,
            Err(()) => {
                let _ = http::write_response(
                    stream,
                    416,
                    "application/json",
                    &[("Content-Range", format!("bytes */{size}"))],
                    b"{\"error\":\"Requested range not satisfiable.\"}",
                );
                return Ok(());
            }
        },
        None => None,
    };
    let (start, end) = selected.unwrap_or((0, size.saturating_sub(1)));
    let length = if size == 0 { 0 } else { end - start + 1 };
    let status = if selected.is_some() { 206 } else { 200 };
    let mut head = format!(
        "HTTP/1.1 {status} {}\r\nContent-Type: application/octet-stream\r\nContent-Length: {length}\r\nAccept-Ranges: bytes\r\nConnection: close\r\n",
        http::reason(status)
    );
    if let Some((start, end)) = selected {
        head.push_str(&format!("Content-Range: bytes {start}-{end}/{size}\r\n"));
    }
    head.push_str("\r\n");
    stream
        .write_all(head.as_bytes())
        .map_err(|error| error.to_string())?;
    if size == 0 {
        return stream.flush().map_err(|error| error.to_string());
    }
    file.seek(SeekFrom::Start(start))
        .map_err(|error| error.to_string())?;
    let mut remaining = length;
    let mut buffer = [0u8; 64 * 1024];
    while remaining > 0 {
        let want = remaining.min(buffer.len() as u64) as usize;
        let read = file
            .read(&mut buffer[..want])
            .map_err(|error| error.to_string())?;
        if read == 0 {
            break;
        }
        stream
            .write_all(&buffer[..read])
            .map_err(|error| error.to_string())?;
        remaining -= read as u64;
    }
    stream.flush().map_err(|error| error.to_string())
}

fn parse_range(value: &str, size: u64) -> Result<Option<(u64, u64)>, ()> {
    let value = value.trim();
    let Some(spec) = value.strip_prefix("bytes=") else {
        return Ok(None);
    };
    let spec = spec.split(',').next().unwrap_or_default().trim();
    let Some((start, end)) = spec.split_once('-') else {
        return Err(());
    };
    if start.is_empty() {
        return Err(());
    }
    let start: u64 = start.parse().map_err(|_| ())?;
    if start >= size {
        return Err(());
    }
    let end = if end.is_empty() {
        size - 1
    } else {
        end.parse::<u64>().map_err(|_| ())?.min(size - 1)
    };
    if end < start {
        return Err(());
    }
    Ok(Some((start, end)))
}

fn image_mime(bytes: &[u8]) -> &'static str {
    if bytes.starts_with(b"\x89PNG\r\n\x1a\n") {
        "image/png"
    } else if bytes.starts_with(&[0xFF, 0xD8, 0xFF]) {
        "image/jpeg"
    } else if bytes.len() >= 12 && &bytes[..4] == b"RIFF" && &bytes[8..12] == b"WEBP" {
        "image/webp"
    } else {
        "application/octet-stream"
    }
}

fn authorized(request: &http::Request, token: &str) -> bool {
    if token.is_empty() {
        return false;
    }
    let Some(supplied) = request
        .header("authorization")
        .and_then(|value| value.strip_prefix("Bearer "))
    else {
        return false;
    };
    constant_time_eq(supplied.as_bytes(), token.as_bytes())
}

fn constant_time_eq(left: &[u8], right: &[u8]) -> bool {
    if left.len() != right.len() {
        return false;
    }
    let mut difference = 0u8;
    for (left, right) in left.iter().zip(right) {
        difference |= left ^ right;
    }
    difference == 0
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn range_parsing_handles_open_and_closed_ranges() {
        assert_eq!(parse_range("bytes=0-", 10), Ok(Some((0, 9))));
        assert_eq!(parse_range("bytes=4-", 10), Ok(Some((4, 9))));
        assert_eq!(parse_range("bytes=2-5", 10), Ok(Some((2, 5))));
        assert_eq!(parse_range("bytes=5-99", 10), Ok(Some((5, 9))));
        assert_eq!(parse_range("bytes=10-", 10), Err(()));
        assert_eq!(parse_range("bytes=5-2", 10), Err(()));
        assert_eq!(parse_range("bytes=-3", 10), Err(()));
        assert_eq!(parse_range("items=0-1", 10), Ok(None));
    }

    #[test]
    fn authorization_compares_the_whole_bearer_token() {
        let request = |value: Option<&str>| http::Request {
            method: "GET".into(),
            target: "/v1/catalog".into(),
            headers: value
                .map(|value| {
                    BTreeMap::from([("authorization".to_owned(), value.to_owned())])
                })
                .unwrap_or_default(),
        };
        assert!(authorized(&request(Some("Bearer ABCD1234")), "ABCD1234"));
        assert!(!authorized(&request(Some("Bearer ABCD1234")), "ABCD1235"));
        assert!(!authorized(&request(Some("Bearer ABCD123")), "ABCD1234"));
        assert!(!authorized(&request(Some("Basic ABCD1234")), "ABCD1234"));
        assert!(!authorized(&request(None), "ABCD1234"));
        assert!(!authorized(&request(Some("Bearer ")), ""));
    }
}
