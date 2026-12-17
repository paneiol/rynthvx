//! Tiny blocking HTTP/1.1 helpers for the local companion protocol.
//!
//! The protocol only needs `GET`, fixed-length bodies and optional byte ranges,
//! so this stays on `std::net` and works on iOS without a TLS dependency.

use serde::Serialize;
use std::collections::BTreeMap;
use std::io::{BufRead, BufReader, Read, Write};
use std::net::{TcpStream, ToSocketAddrs};
use std::time::Duration;

const MAX_HEADER_BYTES: usize = 32 * 1024;

pub struct Request {
    pub method: String,
    pub target: String,
    pub headers: BTreeMap<String, String>,
}

impl Request {
    pub fn header(&self, name: &str) -> Option<&str> {
        self.headers
            .get(&name.to_ascii_lowercase())
            .map(String::as_str)
    }

    pub fn path(&self) -> &str {
        self.target.split('?').next().unwrap_or(&self.target)
    }
}

pub fn read_request(stream: &mut TcpStream) -> Result<Option<Request>, String> {
    let clone = stream.try_clone().map_err(|error| error.to_string())?;
    let mut reader = BufReader::new(clone);
    let mut line = String::new();
    let read = reader
        .read_line(&mut line)
        .map_err(|error| error.to_string())?;
    if read == 0 {
        return Ok(None);
    }
    if line.len() > MAX_HEADER_BYTES {
        return Err("Request line too long".to_owned());
    }
    let mut parts = line.split_whitespace();
    let method = parts.next().unwrap_or_default().to_owned();
    let target = parts.next().unwrap_or_default().to_owned();
    if method.is_empty() || target.is_empty() || !target.starts_with('/') {
        return Err("Malformed request line".to_owned());
    }
    let mut headers = BTreeMap::new();
    let mut total = line.len();
    loop {
        line.clear();
        let read = reader
            .read_line(&mut line)
            .map_err(|error| error.to_string())?;
        if read == 0 {
            break;
        }
        total += read;
        if total > MAX_HEADER_BYTES {
            return Err("Request headers too large".to_owned());
        }
        let trimmed = line.trim_end_matches(['\r', '\n']);
        if trimmed.is_empty() {
            break;
        }
        if let Some((name, value)) = trimmed.split_once(':') {
            headers.insert(name.trim().to_ascii_lowercase(), value.trim().to_owned());
        }
    }
    Ok(Some(Request {
        method,
        target,
        headers,
    }))
}

pub fn reason(status: u16) -> &'static str {
    match status {
        200 => "OK",
        206 => "Partial Content",
        400 => "Bad Request",
        401 => "Unauthorized",
        403 => "Forbidden",
        404 => "Not Found",
        405 => "Method Not Allowed",
        416 => "Range Not Satisfiable",
        500 => "Internal Server Error",
        _ => "Status",
    }
}

pub fn write_response(
    stream: &mut TcpStream,
    status: u16,
    content_type: &str,
    extra: &[(&str, String)],
    body: &[u8],
) -> Result<(), String> {
    let mut head = format!(
        "HTTP/1.1 {} {}\r\nContent-Type: {}\r\nContent-Length: {}\r\nConnection: close\r\n",
        status,
        reason(status),
        content_type,
        body.len()
    );
    for (name, value) in extra {
        head.push_str(name);
        head.push_str(": ");
        head.push_str(value);
        head.push_str("\r\n");
    }
    head.push_str("\r\n");
    stream
        .write_all(head.as_bytes())
        .and_then(|()| stream.write_all(body))
        .and_then(|()| stream.flush())
        .map_err(|error| error.to_string())
}

pub fn json_response<T: Serialize>(stream: &mut TcpStream, status: u16, value: &T) {
    match serde_json::to_vec(value) {
        Ok(body) => {
            let _ = write_response(stream, status, "application/json", &[], &body);
        }
        Err(error) => {
            let body = format!("{{\"error\":\"{error}\"}}");
            let _ = write_response(
                stream,
                500,
                "application/json",
                &[],
                body.as_bytes(),
            );
        }
    }
}

pub fn error_response(stream: &mut TcpStream, status: u16, message: &str) {
    json_response(
        stream,
        status,
        &serde_json::json!({ "error": message }),
    );
}

pub struct Response {
    pub status: u16,
    pub headers: BTreeMap<String, String>,
    pub reader: BufReader<TcpStream>,
}

impl Response {
    pub fn header(&self, name: &str) -> Option<&str> {
        self.headers
            .get(&name.to_ascii_lowercase())
            .map(String::as_str)
    }

    pub fn content_length(&self) -> Option<u64> {
        self.header("content-length")?.parse().ok()
    }

    pub fn read_limited(&mut self, limit: usize) -> Result<Vec<u8>, String> {
        let mut body = Vec::new();
        self.reader
            .by_ref()
            .take(limit as u64 + 1)
            .read_to_end(&mut body)
            .map_err(|error| error.to_string())?;
        if body.len() > limit {
            return Err("Response body too large".to_owned());
        }
        Ok(body)
    }

    pub fn error_message(&mut self) -> String {
        let body = self.read_limited(64 * 1024).unwrap_or_default();
        if let Ok(value) = serde_json::from_slice::<serde_json::Value>(&body)
            && let Some(message) = value.get("error").and_then(|error| error.as_str())
        {
            return message.to_owned();
        }
        let text = String::from_utf8_lossy(&body);
        if text.trim().is_empty() {
            format!("HTTP {}", self.status)
        } else {
            text.trim().to_owned()
        }
    }
}

fn host_header(host: &str, port: u16) -> String {
    if host.contains(':') && !host.starts_with('[') {
        format!("[{host}]:{port}")
    } else {
        format!("{host}:{port}")
    }
}

pub fn get(
    host: &str,
    port: u16,
    path: &str,
    token: Option<&str>,
    extra: &[(&str, &str)],
    timeout: Duration,
) -> Result<Response, String> {
    let connect_timeout = timeout.min(Duration::from_secs(6));
    let mut last_error = None;
    let mut connected = None;
    match (host, port).to_socket_addrs() {
        Ok(addresses) => {
            for address in addresses {
                match TcpStream::connect_timeout(&address, connect_timeout) {
                    Ok(stream) => {
                        connected = Some(stream);
                        break;
                    }
                    Err(error) => last_error = Some(error),
                }
            }
        }
        Err(error) => last_error = Some(error),
    }
    let mut stream = connected.ok_or_else(|| {
        last_error
            .map(|error| error.to_string())
            .unwrap_or_else(|| format!("Cannot resolve {host}"))
    })?;
    let _ = stream.set_read_timeout(Some(timeout));
    let _ = stream.set_write_timeout(Some(timeout));
    let mut request = format!(
        "GET {path} HTTP/1.1\r\nHost: {}\r\nConnection: close\r\n",
        host_header(host, port)
    );
    if let Some(token) = token {
        request.push_str("Authorization: Bearer ");
        request.push_str(token);
        request.push_str("\r\n");
    }
    for (name, value) in extra {
        request.push_str(name);
        request.push_str(": ");
        request.push_str(value);
        request.push_str("\r\n");
    }
    request.push_str("\r\n");
    stream
        .write_all(request.as_bytes())
        .and_then(|()| stream.flush())
        .map_err(|error| error.to_string())?;

    let mut reader = BufReader::new(stream);
    let mut status_line = String::new();
    let read = reader
        .read_line(&mut status_line)
        .map_err(|error| error.to_string())?;
    if read == 0 {
        return Err("The server closed the connection without a response.".to_owned());
    }
    let mut fields = status_line.split_whitespace();
    let _version = fields.next().unwrap_or_default();
    let status = fields
        .next()
        .and_then(|value| value.parse::<u16>().ok())
        .ok_or_else(|| "Malformed HTTP status line".to_owned())?;
    let mut headers = BTreeMap::new();
    let mut total = status_line.len();
    loop {
        let mut line = String::new();
        let read = reader
            .read_line(&mut line)
            .map_err(|error| error.to_string())?;
        if read == 0 {
            break;
        }
        total += read;
        if total > MAX_HEADER_BYTES {
            return Err("Response headers too large".to_owned());
        }
        let trimmed = line.trim_end_matches(['\r', '\n']);
        if trimmed.is_empty() {
            break;
        }
        if let Some((name, value)) = trimmed.split_once(':') {
            headers.insert(name.trim().to_ascii_lowercase(), value.trim().to_owned());
        }
    }
    Ok(Response {
        status,
        headers,
        reader,
    })
}

pub fn get_json<T: serde::de::DeserializeOwned>(
    host: &str,
    port: u16,
    path: &str,
    token: Option<&str>,
    timeout: Duration,
) -> Result<T, String> {
    let mut response = get(host, port, path, token, &[], timeout)?;
    if response.status != 200 {
        return Err(response.error_message());
    }
    let body = response.read_limited(32 * 1024 * 1024)?;
    serde_json::from_slice(&body).map_err(|error| format!("Invalid server response: {error}"))
}
