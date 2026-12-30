//! Shared JSON clipboard format and its system-clipboard summary marker.
mod content;
mod transport;
#[cfg(windows)]
mod windows;
pub use content::Content;
use serde::{Deserialize, Serialize};
pub const PREFIX: &str = "SVR2CLIP\n";
const LOCAL_PREFIX: &str = "RVXLOCALCLIP";
pub const MAX_BYTES: u64 = 64 * 1024 * 1024;

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Summary {
    pub notes: usize,
    pub groups: usize,
    pub has_parameters: bool,
    pub pitch_controls: usize,
}

pub fn can_paste() -> bool {
    #[cfg(windows)]
    {
        windows::summary().is_some_and(|s| {
            s.notes > 0 || s.groups > 0 || s.has_parameters || s.pitch_controls > 0
        })
    }
    #[cfg(not(windows))]
    {
        true
    }
}

pub fn can_paste_notes() -> bool {
    #[cfg(windows)]
    {
        windows::summary().is_some_and(|s| s.notes > 0)
    }
    #[cfg(not(windows))]
    {
        true
    }
}

pub fn can_paste_groups() -> bool {
    #[cfg(windows)]
    {
        windows::summary().is_some_and(|s| s.groups > 0)
    }
    #[cfg(not(windows))]
    {
        true
    }
}

/// A shared marker must never select an older local file (or vice versa):
/// the official summary describes counts, not the identity of the content.
fn marker(text: &str) -> Option<(Summary, Option<&str>)> {
    let (kind, body) = text.split_once('\n')?;
    let (json, digest) = match kind.trim_end_matches('\r') {
        "SVR2CLIP" => (body, None),
        LOCAL_PREFIX => {
            let (digest, json) = body.split_once('\n')?;
            let digest = digest.trim_end_matches('\r');
            if digest.len() != 64 || !digest.bytes().all(|c| c.is_ascii_hexdigit()) { return None; }
            (json, Some(digest))
        }
        _ => return None,
    };
    Some((serde_json::from_str(json).ok()?, digest))
}

pub fn is_marker(text: &str) -> bool {
    text.starts_with("SVR2CLIP") || text.starts_with(LOCAL_PREFIX)
}

fn private_digest(bytes: &[u8]) -> String {
    use sha2::{Digest, Sha256};
    use std::fmt::Write;
    let mut hex = String::with_capacity(64);
    for byte in Sha256::digest(bytes) {
        write!(&mut hex, "{byte:02x}").expect("writing to a String");
    }
    hex
}

pub fn read(text: &str) -> Result<Content, String> {
    let (summary, digest) = marker(text).ok_or("Invalid clipboard data.")?;
    let bytes = transport::read(digest.is_some())?;
    checked_content(&summary, digest, &bytes)
}

fn checked_content(summary: &Summary, digest: Option<&str>, bytes: &[u8]) -> Result<Content, String> {
    if digest.is_some_and(|hash| hash != private_digest(bytes)) {
        return Err("Clipboard data has changed.".into());
    }
    let content = Content::decode(bytes)?;
    if content.summary() != *summary {
        return Err("Clipboard data has changed.".into());
    }
    Ok(content)
}

pub fn write(content: &Content) -> Result<String, String> {
    content.validate()?;
    let bytes = serde_json::to_vec_pretty(content).map_err(|_| "Invalid clipboard data.")?;
    if bytes.len() as u64 > MAX_BYTES {
        return Err("Clipboard data is too large.".into());
    }
    let private = transport::write(&bytes)?;
    let summary = serde_json::to_string(&content.summary()).map_err(|_| "Invalid clipboard data.")?;
    Ok(if private {
        format!("{LOCAL_PREFIX}\n{}\n{summary}", private_digest(&bytes))
    } else {
        format!("{PREFIX}{summary}")
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn private_marker_rejects_stale_notes_even_if_summaries_match() {
        let first = Content { notes: vec![crate::model::Note::new(0, 480, 60)], ..Default::default() };
        let other = Content { notes: vec![crate::model::Note::new(0, 480, 61)], ..Default::default() };
        assert_eq!(first.summary(), other.summary());
        let json = serde_json::to_string(&first.summary()).unwrap();
        let bytes = serde_json::to_vec(&first).unwrap();
        let text = format!("{LOCAL_PREFIX}\r\n{}\r\n{json}", private_digest(&bytes));
        let (summary, digest) = marker(&text).unwrap();
        assert!(checked_content(&summary, digest, &bytes).is_ok());
        assert!(checked_content(&summary, digest, &serde_json::to_vec(&other).unwrap()).is_err());
        assert_eq!(marker(&format!("SVR2CLIP\r\n{json}")).unwrap(), (summary, None));
    }
}
