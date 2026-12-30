//! ZIP reader for voice packages: stored and deflated entries, read from the
//! central directory (packages write sizes in trailing data descriptors).

use flate2::{Crc, read::DeflateDecoder};
use std::{
    fs::{self, File},
    io::{self, Read, Seek, SeekFrom, Write},
    path::{Component, Path, PathBuf},
};

const END_SIGNATURE: u32 = 0x0605_4b50;
const CENTRAL_SIGNATURE: u32 = 0x0201_4b50;
const LOCAL_SIGNATURE: u32 = 0x0403_4b50;
const ZIP64_END_SIGNATURE: u32 = 0x0606_4b50;
const ZIP64_LOCATOR_SIGNATURE: u32 = 0x0706_4b50;
const DIGITAL_SIGNATURE: u32 = 0x0505_4b50;

pub(super) struct Entry {
    pub name: String,
    method: u16,
    crc: u32,
    compressed: u64,
    size: u64,
    local_offset: u64,
}

pub(super) struct Archive {
    file: File,
    pub entries: Vec<Entry>,
}

fn u16_at(bytes: &[u8], at: usize) -> u16 {
    u16::from_le_bytes([bytes[at], bytes[at + 1]])
}
fn u32_at(bytes: &[u8], at: usize) -> u32 {
    u32::from_le_bytes([bytes[at], bytes[at + 1], bytes[at + 2], bytes[at + 3]])
}
fn u64_at(bytes: &[u8], at: usize) -> u64 {
    u64::from_le_bytes(bytes[at..at + 8].try_into().expect("eight bytes"))
}

/// Some writers (including `.sfpk` installers) append ZIP64 end records even
/// when the classic EOCD fields already fit in 32 bits. Return the start of
/// the ZIP64 EOCD record when one sits before the locator at `end`.
fn zip64_directory_end(tail: &[u8], end: usize) -> Option<usize> {
    let locator = end.checked_sub(20)?;
    if u32_at(tail, locator) != ZIP64_LOCATOR_SIGNATURE {
        return None;
    }
    (0..=locator.checked_sub(56)?).rev().find(|&start| {
        u32_at(tail, start) == ZIP64_END_SIGNATURE
            && u64_at(tail, start + 4)
                .checked_add(12)
                .and_then(|size| usize::try_from(size).ok())
                .and_then(|size| start.checked_add(size))
                == Some(locator)
    })
}

fn digital_signature_start(tail: &[u8], directory_end: usize) -> usize {
    let Some(first) = directory_end.checked_sub(6) else { return directory_end; };
    let earliest = first.saturating_sub(65_535);
    (earliest..=first)
        .rev()
        .find(|&start| {
            u32_at(tail, start) == DIGITAL_SIGNATURE
                && start + 6 + usize::from(u16_at(tail, start + 4)) == directory_end
        })
        .unwrap_or(directory_end)
}

impl Archive {
    pub fn open(path: &Path) -> Result<Self, String> {
        let invalid = || format!("{} is not a valid package archive", path.display());
        let mut file = File::open(path).map_err(|e| format!("Cannot open {}: {e}", path.display()))?;
        let length = file.metadata().map_err(|e| e.to_string())?.len();
        let tail_length = length.min(22 + 65_535);
        let mut tail = vec![0; tail_length as usize];
        file.seek(SeekFrom::Start(length - tail_length)).map_err(|e| e.to_string())?;
        file.read_exact(&mut tail).map_err(|e| e.to_string())?;
        let end = (0..tail.len().saturating_sub(21))
            .rev()
            .find(|&at| u32_at(&tail, at) == END_SIGNATURE)
            .ok_or_else(invalid)?;
        let zip64_end = zip64_directory_end(&tail, end);
        let directory_end = digital_signature_start(
            &tail,
            zip64_end.unwrap_or(end),
        );
        let (count, directory_size, directory_offset) = if let Some(start) = zip64_end {
            let count = u64_at(&tail, start + 32);
            let size = u64_at(&tail, start + 40);
            let offset = u64_at(&tail, start + 48);
            (
                usize::try_from(count).map_err(|_| invalid())?,
                usize::try_from(size).map_err(|_| invalid())?,
                offset,
            )
        } else {
            let count = u16_at(&tail, end + 10);
            let size = u32_at(&tail, end + 12);
            let offset = u32_at(&tail, end + 16);
            if count == u16::MAX || size == u32::MAX || offset == u32::MAX {
                return Err(format!("{} uses ZIP64, which is not supported", path.display()));
            }
            (usize::from(count), size as usize, u64::from(offset))
        };
        // SVPK prepends an envelope to a regular ZIP; its ZIP offsets omit that prefix.
        let tail_start = length - tail_length;
        let directory_end_offset = tail_start + directory_end as u64;
        let directory_start = directory_end_offset
            .checked_sub(directory_size as u64)
            .ok_or_else(invalid)?;
        let prefix = directory_start.checked_sub(directory_offset).ok_or_else(invalid)?;
        if directory_size as u64 > length {
            return Err(invalid());
        }
        let mut directory = vec![0; directory_size];
        file.seek(SeekFrom::Start(directory_start)).map_err(|e| e.to_string())?;
        file.read_exact(&mut directory).map_err(|_| invalid())?;
        let mut entries = Vec::with_capacity(count);
        let mut at = 0;
        for _ in 0..count {
            if at + 46 > directory.len() || u32_at(&directory, at) != CENTRAL_SIGNATURE {
                return Err(invalid());
            }
            let flags = u16_at(&directory, at + 8);
            let name_length = usize::from(u16_at(&directory, at + 28));
            let extra_length = usize::from(u16_at(&directory, at + 30));
            let comment_length = usize::from(u16_at(&directory, at + 32));
            let name = directory
                .get(at + 46..at + 46 + name_length)
                .ok_or_else(invalid)?;
            if flags & 1 != 0 {
                return Err(format!("{} contains encrypted entries", path.display()));
            }
            entries.push(Entry {
                name: String::from_utf8_lossy(name).into_owned(),
                method: u16_at(&directory, at + 10),
                crc: u32_at(&directory, at + 16),
                compressed: u32_at(&directory, at + 20).into(),
                size: u32_at(&directory, at + 24).into(),
                local_offset: prefix + u64::from(u32_at(&directory, at + 42)),
            });
            at += 46 + name_length + extra_length + comment_length;
        }
        Ok(Self { file, entries })
    }

    pub fn read(&mut self, name: &str) -> Result<Vec<u8>, String> {
        let index = self
            .entries
            .iter()
            .position(|entry| entry.name == name)
            .ok_or_else(|| format!("Package has no {name}"))?;
        let mut bytes = Vec::new();
        self.copy(index, &mut bytes)?;
        Ok(bytes)
    }

    /// Writes every file entry under `destination`, rejecting paths that would escape it.
    pub fn extract_all(&mut self, destination: &Path) -> Result<(), String> {
        for index in 0..self.entries.len() {
            let name = &self.entries[index].name;
            if name.ends_with('/') {
                continue;
            }
            let target = destination.join(safe_relative(name)?);
            if let Some(parent) = target.parent() {
                fs::create_dir_all(parent).map_err(|e| format!("Cannot create {}: {e}", parent.display()))?;
            }
            let mut output = File::create(&target).map_err(|e| format!("Cannot write {}: {e}", target.display()))?;
            self.copy(index, &mut output)?;
            output.flush().map_err(|e| e.to_string())?;
        }
        Ok(())
    }

    fn copy(&mut self, index: usize, output: &mut impl Write) -> Result<(), String> {
        let entry = &self.entries[index];
        let broken = || format!("Package entry {} is damaged", entry.name);
        let mut header = [0; 30];
        self.file.seek(SeekFrom::Start(entry.local_offset)).map_err(|e| e.to_string())?;
        self.file.read_exact(&mut header).map_err(|_| broken())?;
        if u32_at(&header, 0) != LOCAL_SIGNATURE {
            return Err(broken());
        }
        let skip = u64::from(u16_at(&header, 26)) + u64::from(u16_at(&header, 28));
        self.file.seek(SeekFrom::Current(skip as i64)).map_err(|e| e.to_string())?;
        let data = (&mut self.file).take(entry.compressed);
        let mut checked = Checked { inner: output, crc: Crc::new() };
        let written = match entry.method {
            0 => io::copy(&mut { data }, &mut checked),
            8 => io::copy(&mut DeflateDecoder::new(data), &mut checked),
            method => return Err(format!("Package entry {} uses unsupported compression {method}", entry.name)),
        }
        .map_err(|e| format!("Cannot unpack {}: {e}", entry.name))?;
        if written != entry.size || checked.crc.sum() != entry.crc {
            return Err(broken());
        }
        Ok(())
    }
}

struct Checked<'a, W: Write> {
    inner: &'a mut W,
    crc: Crc,
}

impl<W: Write> Write for Checked<'_, W> {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        let written = self.inner.write(buf)?;
        self.crc.update(&buf[..written]);
        Ok(written)
    }
    fn flush(&mut self) -> io::Result<()> {
        self.inner.flush()
    }
}

fn safe_relative(name: &str) -> Result<PathBuf, String> {
    let path = PathBuf::from(name.replace('\\', "/"));
    let mut clean = PathBuf::new();
    for component in path.components() {
        match component {
            Component::Normal(part) => clean.push(part),
            _ => return Err(format!("Package entry {name} has an unsafe path")),
        }
    }
    if clean.as_os_str().is_empty() {
        return Err(format!("Package entry {name} has an empty path"));
    }
    Ok(clean)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{SystemTime, UNIX_EPOCH};

    fn stored_zip(with_zip64_end_records: bool) -> Vec<u8> {
        let name = b"hello.txt";
        let data = b"hi";
        let mut crc = Crc::new();
        crc.update(data);
        let crc = crc.sum();
        let mut out = Vec::new();
        out.extend_from_slice(&LOCAL_SIGNATURE.to_le_bytes());
        out.extend_from_slice(&20u16.to_le_bytes());
        out.extend_from_slice(&0u16.to_le_bytes());
        out.extend_from_slice(&0u16.to_le_bytes());
        out.extend_from_slice(&[0u8; 4]);
        out.extend_from_slice(&crc.to_le_bytes());
        out.extend_from_slice(&(data.len() as u32).to_le_bytes());
        out.extend_from_slice(&(data.len() as u32).to_le_bytes());
        out.extend_from_slice(&(name.len() as u16).to_le_bytes());
        out.extend_from_slice(&0u16.to_le_bytes());
        out.extend_from_slice(name);
        out.extend_from_slice(data);
        let directory_offset = out.len() as u32;
        out.extend_from_slice(&CENTRAL_SIGNATURE.to_le_bytes());
        out.extend_from_slice(&20u16.to_le_bytes());
        out.extend_from_slice(&20u16.to_le_bytes());
        out.extend_from_slice(&0u16.to_le_bytes());
        out.extend_from_slice(&0u16.to_le_bytes());
        out.extend_from_slice(&[0u8; 4]);
        out.extend_from_slice(&crc.to_le_bytes());
        out.extend_from_slice(&(data.len() as u32).to_le_bytes());
        out.extend_from_slice(&(data.len() as u32).to_le_bytes());
        out.extend_from_slice(&(name.len() as u16).to_le_bytes());
        out.extend_from_slice(&0u16.to_le_bytes());
        out.extend_from_slice(&0u16.to_le_bytes());
        out.extend_from_slice(&0u16.to_le_bytes());
        out.extend_from_slice(&0u16.to_le_bytes());
        out.extend_from_slice(&0u32.to_le_bytes());
        out.extend_from_slice(&0u32.to_le_bytes());
        out.extend_from_slice(name);
        let directory_size = out.len() as u32 - directory_offset;
        if with_zip64_end_records {
            let record_start = out.len() as u64;
            out.extend_from_slice(&ZIP64_END_SIGNATURE.to_le_bytes());
            out.extend_from_slice(&44u64.to_le_bytes());
            out.extend_from_slice(&20u16.to_le_bytes());
            out.extend_from_slice(&20u16.to_le_bytes());
            out.extend_from_slice(&0u32.to_le_bytes());
            out.extend_from_slice(&0u32.to_le_bytes());
            out.extend_from_slice(&1u64.to_le_bytes());
            out.extend_from_slice(&1u64.to_le_bytes());
            out.extend_from_slice(&u64::from(directory_size).to_le_bytes());
            out.extend_from_slice(&u64::from(directory_offset).to_le_bytes());
            out.extend_from_slice(&ZIP64_LOCATOR_SIGNATURE.to_le_bytes());
            out.extend_from_slice(&0u32.to_le_bytes());
            out.extend_from_slice(&record_start.to_le_bytes());
            out.extend_from_slice(&1u32.to_le_bytes());
        }
        out.extend_from_slice(&END_SIGNATURE.to_le_bytes());
        out.extend_from_slice(&0u16.to_le_bytes());
        out.extend_from_slice(&0u16.to_le_bytes());
        out.extend_from_slice(&1u16.to_le_bytes());
        out.extend_from_slice(&1u16.to_le_bytes());
        out.extend_from_slice(&directory_size.to_le_bytes());
        out.extend_from_slice(&directory_offset.to_le_bytes());
        out.extend_from_slice(&0u16.to_le_bytes());
        out
    }

    #[test]
    fn opens_archives_with_or_without_zip64_end_records() {
        let unique = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        for zip64 in [false, true] {
            let path = std::env::temp_dir().join(format!("rynthvx-zip64-{unique}-{zip64}.zip"));
            fs::write(&path, stored_zip(zip64)).unwrap();
            let mut archive = Archive::open(&path).unwrap_or_else(|error| panic!("zip64={zip64}: {error}"));
            assert_eq!(archive.entries.len(), 1);
            assert_eq!(archive.read("hello.txt").unwrap(), b"hi");
            let _ = fs::remove_file(&path);
        }
    }
}
