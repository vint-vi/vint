//! The prewarm's store walk: every texture of every `.ttpf` store under the
//! title root, as the records play would list for its upgrades
//! ([`super::convert_list::Listed`]), so the prewarm converts them with the
//! same code.
//!
//! Per page of a store ([`super::ttpf`]): the layout record of its pair, the
//! stream texture and the engine's read of the first residency
//! (`stream::plan(record, texture, 0, n)`: every mip; a chain-flag cube reads
//! each stream standalone, so every state `1..=n` is walked), its submits at
//! their logical offsets, each split into the engine's requests, the units and
//! their keys ([`super::units`], the function play keys with) and the plan
//! facts of the descriptor ([`Facts::of_desc`]).

use std::path::{Path, PathBuf};

use enginehook_contract::refusal::Refusal;

use super::convert_list::{Facts, Listed, ListedRead, Unit};
use crate::dstorage::title::request::{ConsoleRequest, decode};
use super::stored::ReadId;
use super::units::{RequestAt, SubmitAt, coarsest_mip, spans, unit_id, unit_key};
use crate::dstorage::textures::stream::{self, LayoutRecord, StreamPlan};
use super::ttpf::{self, Page, Store};

/// A unit whose bytes lie in no single submit (never cached).
pub const UNKEYED: Refusal = Refusal::new("prewarm-unit-unkeyed");

/// Every `.ttpf` file under `root` (any depth: `data/ttdb/**` and
/// `pack/*/data/ttdb/**`), sorted by path.
pub fn stores(root: &Path) -> Vec<PathBuf> {
    let mut out = Vec::new();
    let mut dirs = vec![root.to_path_buf()];
    while let Some(dir) = dirs.pop() {
        let Ok(entries) = std::fs::read_dir(&dir) else { continue };
        for entry in entries.flatten() {
            let path = entry.path();
            match entry.file_type() {
                Ok(t) if t.is_dir() => dirs.push(path),
                Ok(t) if t.is_file() && path.extension().is_some_and(|e| e.eq_ignore_ascii_case("ttpf")) => out.push(path),
                _ => {}
            }
        }
    }
    out.sort();
    out
}

/// The path of `path` under `root`, wide, with `\` separators.
pub fn relative(root: &Path, path: &Path) -> Option<Vec<u16>> {
    use std::os::windows::ffi::OsStrExt;
    let rel = path.strip_prefix(root).ok()?;
    let mut out = Vec::new();
    for (i, part) in rel.components().enumerate() {
        if i > 0 {
            out.push(0x5C);
        }
        out.extend(part.as_os_str().encode_wide());
    }
    Some(out)
}

/// The codec code of one split request, decoded by play's own request
/// decode (its refusals included).
fn codec_code(chunk: &ttpf::Chunk) -> Result<u8, Refusal> {
    let request = ConsoleRequest {
        options: chunk.options,
        destination: std::ptr::NonNull::<u8>::dangling().as_ptr(),
        page_offset: 0,
        destination_size: chunk.destination_size,
        file: std::ptr::null_mut(),
        offset: chunk.physical,
        source_size: chunk.source_size,
        intermediate_size: 0,
        tag: 0,
        name: std::ptr::null(),
    };
    decode(&request).map(|read| read.codec.code())
}

/// The states the walk reads for `record`: the first residency, and for a
/// chain-flag record every standalone stream.
fn states(record: &LayoutRecord) -> Vec<u32> {
    let n = record.streams();
    if record.chains() { (1..=n).collect() } else { vec![n] }
}

/// The records of one page of a store (see the module). `path` is the
/// store's host path (wide), `archive` its identity. Units without one
/// logical range are left out (counted by the caller as [`UNKEYED`]).
pub fn page_records(split: impl Fn(u64, u64) -> Result<Vec<ttpf::Chunk>, Refusal>, page: &Page, path: &[u16], archive: u64) -> Result<(Vec<Listed>, usize), Refusal> {
    let record = LayoutRecord::from_bytes(&ttpf::layout_record(page.a1, page.a2)?);
    let texture = stream::texture(&record)?;
    let facts = Facts::of_desc(&record.desc)?;
    let mut out = Vec::new();
    let mut unkeyed = 0;
    for state in states(&record) {
        let StreamPlan::Read { read, .. } = stream::plan(&record, &texture, 0, state)? else { return Err(stream::STATE) };
        let image = stream::chain_layout(&texture, read.top)?.size;
        let mut submits = Vec::new();
        let mut reads = Vec::new();
        for s in read.submits(&record) {
            let logical = ttpf::stream_offset(page.base(), &record, s.stream) + s.file_extra;
            submits.push(SubmitAt { logical, dest: s.dest, size: s.size });
            for chunk in split(logical, s.size)? {
                let id = ReadId {
                    archive,
                    offset: chunk.physical,
                    source_size: chunk.source_size,
                    destination_size: chunk.destination_size,
                    codec: codec_code(&chunk)?,
                    staging_offset: s.dest + (chunk.logical - logical),
                };
                reads.push(ListedRead { id, path: path.to_vec() });
            }
        }
        let requests: Vec<RequestAt> = reads.iter().map(|r| RequestAt { staging: r.id.staging_offset, size: r.id.destination_size, codec: r.id.codec }).collect();
        let mut units = Vec::new();
        for span in spans(&texture, read.top, read.first_mip, read.last_mip, coarsest_mip(&record)?)? {
            match unit_id(&span, read.top, archive, &submits, &requests) {
                Some(id) => units.push(Unit { id, key: unit_key(&record.desc, &facts, &id) }),
                None => unkeyed += 1,
            }
        }
        out.push(Listed { desc: record.desc, facts, top: read.top, image, units, reads });
    }
    Ok((out, unkeyed))
}

/// One store opened for the walk: its file, pages, host path and identity.
pub struct Walked {
    pub store: Store,
    pub path: Vec<u16>,
    pub archive: u64,
}

impl Walked {
    /// Opens the store at `path` under the title root `root`.
    pub fn open(root: &Path, path: &Path) -> Result<Walked, Refusal> {
        use std::os::windows::ffi::OsStrExt;
        let store = Store::open(path)?;
        let wide: Vec<u16> = path.as_os_str().encode_wide().collect();
        let rel = relative(root, path).ok_or(ttpf::STORE_IO)?;
        let (len, written) = super::stored::file_stamp(&wide);
        Ok(Walked { store, path: wide, archive: super::stored::archive_identity(&rel, len, written) })
    }

    /// The records of page `index`.
    pub fn records(&self, index: usize) -> Result<(Vec<Listed>, usize), Refusal> {
        page_records(|l, s| self.store.split(l, s), &self.store.pages[index], &self.path, self.archive)
    }
}

#[cfg(test)]
#[path = "tests_walk.rs"]
mod tests;
