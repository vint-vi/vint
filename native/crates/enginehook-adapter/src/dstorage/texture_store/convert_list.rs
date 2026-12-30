//! The converted-asset list: each streamed upgrade that missed the `assets`
//! cache in play, with every fact `enginehook prewarm` needs to convert it
//! with the title closed.
//!
//! Play never compresses or stores: on a miss it appends one record here (no
//! image bytes, a few hundred bytes of facts) and stops by name
//! (`stored-texture-missing`). The prewarm reads the list, converts and stores each
//! record ([`super::prewarm`]) and rewrites the list without the
//! records it converted.
//!
//! # What a record holds (all decoded at the seam, none read back later)
//!
//! - the slot's 14-byte descriptor (the key's input);
//! - the plan facts the conversion reads: dimension, extent, array or depth,
//!   mips, samples, host format, console swizzle and the resource flags
//!   (the whole-chain plan `textures::load` uploads with, decoded once from
//!   the slot record at the block decision);
//! - the image's top mip and its console size (`stream::chain_layout`);
//! - the units that missed ([`super::units`]: mips of
//!   one slice), each with its facts and cache key;
//! - every captured read: archive identity, file offset, source and
//!   destination size, codec, offset in the upgrade's staging, and the host
//!   path the archive was opened with.
//!
//! # File
//!
//! `<cache root>/assets/convert.list`, inside the `assets` kind folder: a new
//! converter version has a folder, and a list, of its own. The header names the same identity, so a list that
//! survived under another one is dropped.
//!
//! ```text
//! header: "EHTXCL02" [len u16][identity utf-8]
//! record: [len u32][xxh3-64 of payload u64][payload]
//! ```
//!
//! Append-only in play ([`enginehook_cache::records`]). A record that does not
//! hold is stepped over, a torn tail goes once the file is kept. The list only
//! says what the next conversion should do: play goes on without it when it
//! cannot be opened or written ([`LIST_IO`], a warning).

use std::collections::HashSet;
use std::fs::File;
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Mutex, OnceLock};

use enginehook_cache::Key;
use enginehook_cache::records::{self, Log, Tail};
use enginehook_contract::plan::{Decode, Dimension, InitialLayout, Purpose, TextureFlags, TexturePlan, TextureShape};
use enginehook_contract::refusal::Refusal;
use enginehook_contract::texture::Swizzle;
use enginehook_d3d12::workers::{self, Job};
use enginehook_telemetry::count;

use super::stored::ReadId;
use super::units::UnitId;

/// File magic and format version.
const MAGIC: &[u8; 8] = b"EHTXCL02";
/// The list's name inside the `assets` folder.
pub const FILE: &str = "convert.list";
/// Pending bytes play keeps before it hands them to a background append.
pub const APPEND_BYTES: usize = 64 << 10;

/// The list could not be opened, read or written.
pub const LIST_IO: Refusal = Refusal::new("stored-list-io");
/// The list was opened twice.
pub const LIST_TWICE: Refusal = Refusal::new("stored-list-installed-twice");

const FLAG_RT: u8 = 1;
const FLAG_DS: u8 = 2;
const FLAG_UAV: u8 = 4;
const FLAG_DENY: u8 = 8;

/// The plan facts the conversion reads (`ChainSource::new` and `convert`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Facts {
    pub dimension: Dimension,
    pub width: u32,
    pub height: u32,
    pub depth_or_array: u16,
    pub mips: u16,
    pub samples: u32,
    pub format: u32,
    pub swizzle: u32,
    /// Render target, depth stencil, UAV, deny SRV (`FLAG_*`).
    pub flags: u8,
}

impl Facts {
    /// The facts of an upload plan: a GPU-only console-tiled texture (the
    /// only shape the streaming upload converts); `None` for any other, which
    /// play's own upload refuses by name.
    pub fn of(plan: &TexturePlan) -> Option<Facts> {
        let Decode::Detile { swizzle } = plan.decode else { return None };
        if plan.purpose != Purpose::GpuOnly {
            return None;
        }
        let f = plan.flags;
        let bit = |on: bool, b: u8| if on { b } else { 0 };
        let s = plan.shape;
        Some(Facts {
            dimension: s.dimension,
            width: s.width,
            height: s.height,
            depth_or_array: s.depth_or_array,
            mips: s.mips,
            samples: s.samples,
            format: plan.format,
            swizzle: swizzle.0,
            flags: bit(f.render_target, FLAG_RT) | bit(f.depth_stencil, FLAG_DS) | bit(f.unordered_access, FLAG_UAV) | bit(f.deny_shader_resource, FLAG_DENY),
        })
    }

    /// The facts of a streamed slot from its 14-byte descriptor alone (the
    /// prewarm's store walk): what `slot::shell_plan` makes of the
    /// slot record `descriptor_init` fills from it (`texture::decode::shape`:
    /// kind 1/2 is 2D, a block format's extent rounded up to 4; host format
    /// of the engine format; the stream's console mode). A walk that derived
    /// other facts than play would key other units: the facts are in the key.
    pub fn of_desc(desc: &[u8; 14]) -> Result<Facts, Refusal> {
        let (shape, _) = crate::dstorage::textures::stream::desc_shape(desc)?;
        let dimension = match desc[6] {
            1 | 2 => Dimension::Texture2D,
            3 => Dimension::Texture3D,
            _ => return Err(crate::dstorage::textures::stream::SHAPE),
        };
        let (mut width, mut height) = (u32::from(u16::from_le_bytes([desc[0], desc[1]])), u32::from(u16::from_le_bytes([desc[2], desc[3]])));
        if crate::texture::decode::is_block(desc[7]) {
            width = width.next_multiple_of(4);
            height = height.next_multiple_of(4);
        }
        let format = enginehook_contract::texture::host_format(u32::from(desc[7])).ok_or(crate::dstorage::textures::stream::SHAPE)?;
        Ok(Facts {
            dimension,
            width,
            height,
            depth_or_array: u16::from_le_bytes([desc[4], desc[5]]),
            mips: u16::from(desc[10]),
            samples: 1,
            format,
            swizzle: shape.swizzle.0,
            flags: 0,
        })
    }

    /// The plan the conversion runs on: these facts; every other field of a
    /// plan (cast format, initial layout, clear value, CPU sides) is not read
    /// by the conversion and stays at its neutral value.
    pub fn plan(&self) -> TexturePlan {
        TexturePlan {
            shape: TextureShape {
                dimension: self.dimension,
                width: self.width,
                height: self.height,
                depth_or_array: self.depth_or_array,
                mips: self.mips,
                samples: self.samples,
            },
            format: self.format,
            flags: TextureFlags {
                render_target: self.flags & FLAG_RT != 0,
                depth_stencil: self.flags & FLAG_DS != 0,
                unordered_access: self.flags & FLAG_UAV != 0,
                deny_shader_resource: self.flags & FLAG_DENY != 0,
                ..TextureFlags::default()
            },
            purpose: Purpose::GpuOnly,
            decode: Decode::Detile { swizzle: Swizzle(self.swizzle) },
            cast: 0,
            layout: InitialLayout::Common,
            clear: None,
        }
    }
}

/// One unit of an upgrade that missed: its facts and key.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Unit {
    pub id: UnitId,
    pub key: Key,
}

/// One captured read and the host path of its archive.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ListedRead {
    pub id: ReadId,
    pub path: Vec<u16>,
}

/// One listed upgrade.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Listed {
    pub desc: [u8; 14],
    pub facts: Facts,
    pub top: u32,
    /// The console image's size (`stream::chain_layout(..).size`).
    pub image: u64,
    pub units: Vec<Unit>,
    pub reads: Vec<ListedRead>,
}

/// The 16 bytes a content key was made of.
pub fn key_bytes(key: Key) -> [u8; 16] {
    let a = (u64::from(key.size()) << 32) | u64::from(key.file());
    let b = key.offset() | (u64::from(key.codec()) << 56);
    let mut out = [0; 16];
    out[..8].copy_from_slice(&a.to_le_bytes());
    out[8..].copy_from_slice(&b.to_le_bytes());
    out
}

/// The header for `identity`.
fn header(identity: &str) -> Vec<u8> {
    let mut out = Vec::with_capacity(10 + identity.len());
    out.extend_from_slice(MAGIC);
    out.extend_from_slice(&(identity.len() as u16).to_le_bytes());
    out.extend_from_slice(identity.as_bytes());
    out
}

/// The plan facts as bytes (the record's and the key's encoding).
pub fn encode_facts(out: &mut Vec<u8>, facts: &Facts) {
    out.push(match facts.dimension {
        Dimension::Texture1D => 1,
        Dimension::Texture2D => 2,
        Dimension::Texture3D => 3,
    });
    for v in [facts.width, facts.height] {
        out.extend_from_slice(&v.to_le_bytes());
    }
    out.extend_from_slice(&facts.depth_or_array.to_le_bytes());
    out.extend_from_slice(&facts.mips.to_le_bytes());
    for v in [facts.samples, facts.format, facts.swizzle] {
        out.extend_from_slice(&v.to_le_bytes());
    }
    out.push(facts.flags);
}

/// Appends one framed record to `out` (pure; no allocation beyond `out`).
pub fn encode<'a>(
    out: &mut Vec<u8>,
    desc: &[u8; 14],
    facts: &Facts,
    top: u32,
    image: u64,
    units: &[Unit],
    reads: impl ExactSizeIterator<Item = (ReadId, &'a [u16])>,
) {
    let start = out.len();
    out.extend_from_slice(&[0; 12]);
    out.extend_from_slice(desc);
    encode_facts(out, facts);
    out.extend_from_slice(&top.to_le_bytes());
    out.extend_from_slice(&image.to_le_bytes());
    out.extend_from_slice(&(units.len() as u16).to_le_bytes());
    for u in units {
        for v in [u.id.first, u.id.count, u.id.top] {
            out.extend_from_slice(&v.to_le_bytes());
        }
        for v in [u.id.archive, u.id.logical, u.id.size, u.id.codecs] {
            out.extend_from_slice(&v.to_le_bytes());
        }
        out.extend_from_slice(&key_bytes(u.key));
    }
    out.extend_from_slice(&(reads.len() as u16).to_le_bytes());
    for (id, path) in reads {
        out.extend_from_slice(&id.archive.to_le_bytes());
        out.extend_from_slice(&id.offset.to_le_bytes());
        out.extend_from_slice(&id.source_size.to_le_bytes());
        out.extend_from_slice(&id.destination_size.to_le_bytes());
        out.push(id.codec);
        out.extend_from_slice(&id.staging_offset.to_le_bytes());
        out.extend_from_slice(&(path.len() as u16).to_le_bytes());
        for unit in path {
            out.extend_from_slice(&unit.to_le_bytes());
        }
    }
    let len = (out.len() - start - 12) as u32;
    let sum = xxhash_rust::xxh3::xxh3_64(&out[start + 12..]);
    out[start..start + 4].copy_from_slice(&len.to_le_bytes());
    out[start + 4..start + 12].copy_from_slice(&sum.to_le_bytes());
}

/// [`encode`] of a whole [`Listed`].
pub fn encode_listed(out: &mut Vec<u8>, l: &Listed) {
    encode(out, &l.desc, &l.facts, l.top, l.image, &l.units, l.reads.iter().map(|r| (r.id, r.path.as_slice())));
}

struct Cursor<'a>(&'a [u8]);

impl Cursor<'_> {
    fn take<const N: usize>(&mut self) -> Option<[u8; N]> {
        let (head, rest) = self.0.split_first_chunk::<N>()?;
        self.0 = rest;
        Some(*head)
    }
    fn u8(&mut self) -> Option<u8> {
        self.take::<1>().map(|b| b[0])
    }
    fn u16(&mut self) -> Option<u16> {
        self.take().map(u16::from_le_bytes)
    }
    fn u32(&mut self) -> Option<u32> {
        self.take().map(u32::from_le_bytes)
    }
    fn u64(&mut self) -> Option<u64> {
        self.take().map(u64::from_le_bytes)
    }
}

/// One record's payload (pure); `None` for one this version did not write.
fn decode_payload(payload: &[u8]) -> Option<Listed> {
    let mut c = Cursor(payload);
    let desc = c.take::<14>()?;
    let dimension = match c.u8()? {
        1 => Dimension::Texture1D,
        2 => Dimension::Texture2D,
        3 => Dimension::Texture3D,
        _ => return None,
    };
    let facts = Facts {
        dimension,
        width: c.u32()?,
        height: c.u32()?,
        depth_or_array: c.u16()?,
        mips: c.u16()?,
        samples: c.u32()?,
        format: c.u32()?,
        swizzle: c.u32()?,
        flags: c.u8()?,
    };
    let top = c.u32()?;
    let image = c.u64()?;
    let units = (0..c.u16()?)
        .map(|_| {
            let id = UnitId { first: c.u32()?, count: c.u32()?, top: c.u32()?, archive: c.u64()?, logical: c.u64()?, size: c.u64()?, codecs: c.u64()? };
            Some(Unit { id, key: Key::from_content(c.take::<16>()?) })
        })
        .collect::<Option<Vec<_>>>()?;
    let reads = (0..c.u16()?)
        .map(|_| {
            let id = ReadId {
                archive: c.u64()?,
                offset: c.u64()?,
                source_size: c.u32()?,
                destination_size: c.u32()?,
                codec: c.u8()?,
                staging_offset: c.u64()?,
            };
            let path = (0..c.u16()?).map(|_| c.u16()).collect::<Option<Vec<_>>>()?;
            Some(ListedRead { id, path })
        })
        .collect::<Option<Vec<_>>>()?;
    c.0.is_empty().then_some(Listed { desc, facts, top, image, units, reads })
}

/// What a whole list file holds.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct Parsed {
    pub records: Vec<Listed>,
    /// Whole records this version does not decode, framed: a newer one's.
    pub unread: Vec<Vec<u8>>,
    /// The end of the last whole record; `None` for a file under another header.
    pub end: Option<usize>,
}

/// The records of a whole list file `bytes` under `identity` (pure).
pub fn parse(bytes: &[u8], identity: &str) -> Parsed {
    let head = header(identity);
    let mut out = Parsed::default();
    if bytes.starts_with(&head) {
        let scan = records::scan(bytes, head.len(), |_, payload| match decode_payload(payload) {
            Some(listed) => out.records.push(listed),
            None => out.unread.push(records::frame(payload)),
        });
        out.end = Some(scan.end);
    }
    out
}

/// The list's identity string: the title image and the converter version.
pub fn identity(image_hash: &str) -> String {
    format!("{image_hash} {}", super::stored::CONVERTER_VERSION)
}

fn parsed(path: &Path, identity: &str) -> std::io::Result<Parsed> {
    match std::fs::read(path) {
        Ok(bytes) => Ok(parse(&bytes, identity)),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(Parsed::default()),
        Err(e) => Err(e),
    }
}

/// Reads the list at `path` (a missing file is empty).
pub fn read(path: &Path, identity: &str) -> Result<Vec<Listed>, Refusal> {
    parsed(path, identity).map(|p| p.records).map_err(|_| LIST_IO)
}

/// Replaces the list at `path` with `records` and what it holds that this
/// version does not decode (written aside, synced, then renamed over it).
pub fn rewrite(path: &Path, identity: &str, records: &[Listed]) -> Result<(), Refusal> {
    let unread = parsed(path, identity).map_err(|_| LIST_IO)?.unread;
    let mut bytes = header(identity);
    for r in records {
        encode_listed(&mut bytes, r);
    }
    unread.iter().for_each(|frame| bytes.extend_from_slice(frame));
    records::write_atomic(path, &bytes).map_err(|_| LIST_IO)
}

// ---------------------------------------------------------------- play

/// Play's appender: the listed keys (deduped), the bytes not yet appended,
/// and the file.
struct Appender<F = File> {
    /// `None`: the list could not be opened (said then); nothing is written.
    log: Mutex<Option<Log<F>>>,
    listed: Mutex<HashSet<Key>>,
    pending: Mutex<Vec<u8>>,
    /// A background append is queued or running.
    posted: AtomicBool,
}

static APPENDER: OnceLock<Appender> = OnceLock::new();

/// Opens the list in the `assets` folder `dir` for play: keeps its valid
/// records (their keys are not listed again), puts a list of another identity
/// aside, and registers the append of what is still pending at a stop and at
/// the title's end. A list that cannot be opened is a warning: play notes
/// nothing.
pub fn open_for_play(dir: &Path, identity: &str) -> Result<(), Refusal> {
    APPENDER.set(Appender::open(&dir.join(FILE), identity)).map_err(|_| LIST_TWICE)?;
    enginehook_contract::sink::add_store_flush("assets-list", |_| {
        use enginehook_contract::sink::Flushed;
        match APPENDER.get().map(Appender::append_pending) {
            Some(Ok(())) => Flushed::Done,
            _ => Flushed::Failed,
        }
    });
    Ok(())
}

impl Appender {
    fn open(path: &Path, identity: &str) -> Self {
        let opened = parsed(path, identity).and_then(|list| {
            if !list.unread.is_empty() {
                tracing::warn!(refusal = "stored-list-record-unknown", records = list.unread.len(), "streaming: the list of textures to convert has records of a newer version: kept, not used");
            }
            let log = records::open(path, &header(identity), list.end.map(|end| end as u64))?;
            Ok((log, list.records.iter().flat_map(|r| r.units.iter().map(|u| u.key)).collect()))
        });
        match opened {
            Ok((log, listed)) => Self::over(Some(log), listed),
            Err(error) => {
                tracing::warn!(refusal = LIST_IO.name(), %error, "streaming: the list of textures to convert cannot be opened; what this run misses is not noted");
                Self::over(None, HashSet::new())
            }
        }
    }
}

impl<F: Tail> Appender<F> {
    fn over(log: Option<Log<F>>, listed: HashSet<Key>) -> Self {
        Self { log: Mutex::new(log), listed: Mutex::new(listed), pending: Mutex::new(Vec::with_capacity(APPEND_BYTES * 2)), posted: AtomicBool::new(false) }
    }

    fn append_pending(&self) -> std::io::Result<()> {
        // The file first: two appends keep the order they took their bytes in.
        let mut log = self.log.lock().unwrap_or_else(|p| p.into_inner());
        let bytes = std::mem::take(&mut *self.pending.lock().unwrap_or_else(|p| p.into_inner()));
        match &mut *log {
            Some(log) if !bytes.is_empty() => log.append(&bytes).map(|_| ()),
            _ => Ok(()),
        }
    }

    /// The background append. A failed one loses the notes it held: those
    /// textures are listed when a later run misses them again.
    fn append_in_background(&self) {
        self.posted.store(false, Ordering::Release);
        if let Err(error) = self.append_pending() {
            enginehook_telemetry::once! {
                tracing::warn!(refusal = LIST_IO.name(), %error, "streaming: missed textures not noted for the next conversion (first of the run)");
            }
        }
    }
}

/// A background append of play's pending records.
struct AppendJob;

impl Job for AppendJob {
    fn run(self) {
        if let Some(appender) = APPENDER.get() {
            appender.append_in_background();
        }
    }
}

/// Lists one upgrade that missed (play, at the block decision): the units
/// not listed before, with the facts of [`Listed`] (`facts` decoded at the
/// seam, [`Facts::of`]). Never writes the file on the caller: past
/// [`APPEND_BYTES`] the pending bytes go to a background job of the worker
/// pool.
pub fn note<'a>(
    desc: &[u8; 14],
    facts: &Facts,
    top: u32,
    image: u64,
    units: &mut Vec<Unit>,
    reads: impl ExactSizeIterator<Item = (ReadId, &'a [u16])>,
) -> Result<(), Refusal> {
    let appender = APPENDER.get().ok_or(super::stored::NOT_INSTALLED)?;
    {
        let mut listed = appender.listed.lock().unwrap_or_else(|p| p.into_inner());
        units.retain(|u| listed.insert(u.key));
    }
    if units.is_empty() {
        return Ok(());
    }
    count!(super::stored::STORED_LISTED, units.len());
    let full = {
        let mut pending = appender.pending.lock().unwrap_or_else(|p| p.into_inner());
        encode(&mut pending, desc, facts, top, image, units, reads);
        pending.len() >= APPEND_BYTES
    };
    if full && !appender.posted.swap(true, Ordering::AcqRel) {
        let pool = workers::shared().map_err(|_| LIST_IO)?;
        if pool.post_background(AppendJob).is_err() {
            // The pool's background queue is full: the bytes stay pending
            // and the next miss posts again.
            appender.posted.store(false, Ordering::Release);
        }
    }
    Ok(())
}

#[cfg(test)]
#[path = "tests_convert_list.rs"]
mod tests;
