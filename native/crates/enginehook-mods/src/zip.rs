//! Reads a mod that comes as one zip, with limits: a zip from a stranger must
//! not fill the disk, write outside its folder or take the memory.
//!
//! Stored and deflated entries only; no encryption, no links, no zip64, no
//! spanning. A zip outside these is refused in a plain sentence and the
//! player unpacks it by hand.

use std::fs::File;
use std::io::{Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};

use crate::layout::{TreeFile, safe_relative};

pub const MAX_ENTRIES: usize = 65_536;
/// Unpacked bytes of one zip.
pub const MAX_TOTAL: u64 = 16 << 30;
/// Unpacked bytes of one file (it is inflated in memory).
pub const MAX_ENTRY: u64 = 1 << 30;
/// A file may be this many times larger than it is packed, above 1 MiB.
pub const MAX_RATIO: u64 = 200;
const MAX_DIRECTORY: u64 = 64 << 20;

/// Why a zip is not read, in the words the player gets.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Refused(pub String);

fn refused<T>(what: impl Into<String>) -> Result<T, Refused> {
    Err(Refused(what.into()))
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Entry {
    /// Safe relative path, `/` between parts.
    pub rel: String,
    pub method: u16,
    pub crc: u32,
    pub packed: u64,
    pub size: u64,
    pub header_at: u64,
}

#[derive(Debug)]
pub struct Archive {
    pub path: PathBuf,
    pub entries: Vec<Entry>,
    pub total: u64,
}

fn u16_at(b: &[u8], at: usize) -> u16 {
    u16::from_le_bytes([b[at], b[at + 1]])
}

fn u32_at(b: &[u8], at: usize) -> u32 {
    u32::from_le_bytes([b[at], b[at + 1], b[at + 2], b[at + 3]])
}

impl Archive {
    /// Reads the zip's directory and checks every entry against the limits.
    /// No entry's data is read.
    pub fn open(path: &Path) -> Result<Self, Refused> {
        let mut file = File::open(path).or_else(|e| refused(format!("it cannot be opened: {e}")))?;
        let len = file.metadata().map(|m| m.len()).or_else(|e| refused(format!("it cannot be read: {e}")))?;
        if len < 22 {
            return refused("it is not a zip file");
        }
        // The end record is in the last 22 + 65,535 bytes.
        let tail_len = len.min(22 + 65_535);
        let mut tail = vec![0u8; tail_len as usize];
        let io = |e: std::io::Error| Refused(format!("it cannot be read: {e}"));
        file.seek(SeekFrom::Start(len - tail_len)).map_err(io)?;
        file.read_exact(&mut tail).map_err(io)?;
        let Some(end) = (0..=tail.len() - 22).rev().find(|&i| tail[i..i + 4] == [0x50, 0x4b, 0x05, 0x06]) else {
            return refused("it is not a zip file");
        };
        let count = u16_at(&tail, end + 10) as usize;
        let dir_size = u64::from(u32_at(&tail, end + 12));
        let dir_at = u64::from(u32_at(&tail, end + 16));
        if u16_at(&tail, end + 4) != 0 || u16_at(&tail, end + 6) != 0 || u16_at(&tail, end + 8) as usize != count {
            return refused("it is one part of a zip in several parts");
        }
        if count == 0xFFFF || dir_size == 0xFFFF_FFFF || dir_at == 0xFFFF_FFFF {
            return refused("it is a very large zip (zip64), which EngineHook does not read");
        }
        if dir_size > MAX_DIRECTORY || dir_at.checked_add(dir_size).is_none_or(|e| e > len) {
            return refused("its list of files is damaged");
        }
        let mut dir = vec![0u8; dir_size as usize];
        file.seek(SeekFrom::Start(dir_at)).map_err(io)?;
        file.read_exact(&mut dir).map_err(io)?;

        let mut entries = Vec::new();
        let mut total = 0u64;
        let mut at = 0usize;
        let mut names = std::collections::HashSet::new();
        for _ in 0..count {
            if dir.len() < at + 46 || dir[at..at + 4] != [0x50, 0x4b, 0x01, 0x02] {
                return refused("its list of files is damaged");
            }
            let made_by = u16_at(&dir, at + 4);
            let flags = u16_at(&dir, at + 8);
            let method = u16_at(&dir, at + 10);
            let crc = u32_at(&dir, at + 16);
            let packed = u64::from(u32_at(&dir, at + 20));
            let size = u64::from(u32_at(&dir, at + 24));
            let (n, m, k) = (u16_at(&dir, at + 28) as usize, u16_at(&dir, at + 30) as usize, u16_at(&dir, at + 32) as usize);
            let attributes = u32_at(&dir, at + 38);
            let header_at = u64::from(u32_at(&dir, at + 42));
            let Some(name) = dir.get(at + 46..at + 46 + n) else {
                return refused("its list of files is damaged");
            };
            at += 46 + n + m + k;
            let Ok(name) = std::str::from_utf8(name) else {
                return refused("a file name in it is not UTF-8");
            };
            if name.ends_with('/') || name.ends_with('\\') {
                continue;
            }
            if flags & 1 != 0 {
                return refused("it is protected by a password");
            }
            // Unix made it and the entry is a symbolic link.
            if made_by >> 8 == 3 && (attributes >> 16) & 0o170000 == 0o120000 {
                return refused(format!("it holds a link (\"{name}\")"));
            }
            if packed == 0xFFFF_FFFF || size == 0xFFFF_FFFF || header_at == 0xFFFF_FFFF {
                return refused("it is a very large zip (zip64), which EngineHook does not read");
            }
            if method != 0 && method != 8 {
                return refused(format!("\"{name}\" is packed in a way EngineHook does not read (method {method})"));
            }
            let Some(parts) = safe_relative(name) else {
                return refused(format!("it holds a path that would leave its folder (\"{name}\")"));
            };
            if parts.len() > crate::layout::MAX_DEPTH {
                return refused(format!("\"{name}\" is nested too deep"));
            }
            if size > MAX_ENTRY {
                return refused(format!("\"{name}\" is larger than 1 GiB"));
            }
            // A tiny mod.json must not request a multi-gigabyte input
            // allocation when the desktop launcher previews a ZIP.
            if packed > size + (1 << 20) || header_at + 30 + packed > len {
                return refused(format!("\"{name}\" has an invalid compressed size"));
            }
            if (method == 0 && size != packed) || (size > (1 << 20) && size / packed.max(1) > MAX_RATIO) {
                return refused(format!("\"{name}\" unpacks to far more than it holds"));
            }
            total += size;
            if total > MAX_TOTAL {
                return refused("it unpacks to more than 16 GiB");
            }
            if entries.len() >= MAX_ENTRIES {
                return refused("it holds more than 65,536 files");
            }
            let rel = parts.join("/");
            if !names.insert(rel.to_ascii_lowercase()) {
                return refused(format!("it holds \"{name}\" twice"));
            }
            entries.push(Entry { rel, method, crc, packed, size, header_at });
        }
        Ok(Self { path: path.to_path_buf(), entries, total })
    }

    pub fn tree(&self) -> Vec<TreeFile> {
        let mut tree: Vec<TreeFile> = self.entries.iter().filter(|e| !e.rel.split('/').any(|p| p.starts_with('.'))).map(|e| TreeFile { rel: e.rel.clone(), size: e.size }).collect();
        tree.sort_by(|a, b| a.rel.cmp(&b.rel));
        tree
    }

    /// One entry's bytes, checked against its size and checksum.
    pub fn read(&self, file: &mut File, entry: &Entry) -> Result<Vec<u8>, Refused> {
        let io = |e: std::io::Error| Refused(format!("it cannot be read: {e}"));
        let damaged = || Refused(format!("\"{}\" in it is damaged", entry.rel));
        let mut header = [0u8; 30];
        file.seek(SeekFrom::Start(entry.header_at)).map_err(io)?;
        file.read_exact(&mut header).map_err(|_| damaged())?;
        if header[..4] != [0x50, 0x4b, 0x03, 0x04] {
            return Err(damaged());
        }
        let skip = u64::from(u16_at(&header, 26)) + u64::from(u16_at(&header, 28));
        file.seek(SeekFrom::Current(skip as i64)).map_err(io)?;
        let mut packed = vec![0u8; entry.packed as usize];
        file.read_exact(&mut packed).map_err(|_| damaged())?;
        let bytes = if entry.method == 0 {
            packed
        } else {
            let mut out = vec![0u8; entry.size as usize];
            let n = libdeflater::Decompressor::new().deflate_decompress(&packed, &mut out).map_err(|_| damaged())?;
            if n as u64 != entry.size {
                return Err(damaged());
            }
            out
        };
        if libdeflater::crc32(&bytes) != entry.crc {
            return Err(damaged());
        }
        Ok(bytes)
    }

    /// Rebuilds the cached folder. Only a successful extraction publishes
    /// its completion mark ([`unpacked`]).
    pub fn unpack(&self, dest: &Path) -> Result<(), Refused> {
        let io = |e: std::io::Error| Refused(format!("its files cannot be written: {e}"));
        if dest.symlink_metadata().is_ok_and(|m| m.file_type().is_symlink() || crate::layout::is_reparse_point(&m)) {
            return refused("its unpacking folder is a link or junction");
        }
        let mark = mark_of(dest);
        match std::fs::remove_file(&mark) {
            Ok(()) => {}
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(e) => return Err(io(e)),
        }
        if dest.exists() {
            std::fs::remove_dir_all(dest).map_err(io)?;
        }
        std::fs::create_dir_all(dest).map_err(io)?;
        let mut file = File::open(&self.path).map_err(|e| Refused(format!("it cannot be opened: {e}")))?;
        for entry in &self.entries {
            let bytes = self.read(&mut file, entry)?;
            let to = entry.rel.split('/').fold(dest.to_path_buf(), |p, part| p.join(part));
            if let Some(parent) = to.parent() {
                std::fs::create_dir_all(parent).map_err(io)?;
            }
            let mut out = File::create_new(&to).map_err(io)?;
            out.write_all(&bytes).and_then(|()| out.sync_all()).map_err(io)?;
        }
        enginehook_contract::durable::save(&mark, self.entries.len().to_string()).map_err(io)
    }
}

/// The mark beside an unpacked folder: `<folder>.complete`.
fn mark_of(dest: &Path) -> PathBuf {
    let mut name = dest.file_name().map(|n| n.to_os_string()).unwrap_or_default();
    name.push(".complete");
    dest.with_file_name(name)
}

/// Whether `dest` holds a zip unpacked to its end.
pub fn unpacked(dest: &Path) -> bool {
    dest.is_dir() && mark_of(dest).is_file()
}

/// Where the zip `path` of `mods_dir` is unpacked: a folder named after the
/// zip, its size and its time, so that a changed zip is unpacked anew.
pub fn unpacked_dir(mods_dir: &Path, path: &Path) -> std::io::Result<PathBuf> {
    let meta = std::fs::metadata(path)?;
    let modified = meta.modified()?.duration_since(std::time::UNIX_EPOCH).map(|d| d.as_nanos()).unwrap_or(0);
    let name = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    let digest = blake3::hash(format!("{name}\n{}\n{modified}", meta.len()).as_bytes());
    let stem = crate::manifest::normalize_id(crate::manifest::stem(&name));
    Ok(mods_dir.join(crate::OWN_DIR).join("unpacked").join(format!("{stem}-{}", &digest.to_hex()[..16])))
}
