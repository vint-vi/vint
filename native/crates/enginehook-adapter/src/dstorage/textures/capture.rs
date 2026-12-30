//! The engine's own reads of an upgrade, held instead of issued: they name the
//! content (file, offsets, sizes) the stored units are looked up by, and are
//! dropped unread.

use std::cell::Cell;
use std::sync::OnceLock;

use enginehook_contract::refusal::Refusal;
use enginehook_telemetry::{count, timed};

use super::engine::{Facts, READ_QUEUE, READ_STAGING};
use super::stream::{self, LayoutRecord};
use crate::dstorage::title::com::{self, Queue};

/// The read window every upgrade gives the engine: addresses only. The
/// engine's reads into it are held and dropped unread (every upgrade is a
/// stored load), so nothing ever writes or reads it: it only gives the reads
/// the staging offsets their keys carry. One reservation without commit
/// serves every thread, and a stray access faults at once.
pub const WINDOW_BYTES: usize = 4 << 30;

pub(super) const WINDOW_REFUSED: Refusal = Refusal::new("texture-stream-window-os-refused");

/// The window's base, for an upgrade of `len` bytes.
pub fn read_window(len: usize) -> Result<usize, Refusal> {
    use windows_sys::Win32::System::Memory::{MEM_RESERVE, PAGE_NOACCESS, VirtualAlloc};
    static WINDOW: OnceLock<usize> = OnceLock::new();
    if len > WINDOW_BYTES {
        return Err(READ_STAGING);
    }
    // SAFETY: a fresh reservation in this process, kept for its life.
    let base = *WINDOW.get_or_init(|| unsafe { VirtualAlloc(std::ptr::null(), WINDOW_BYTES, MEM_RESERVE, PAGE_NOACCESS) } as usize);
    if base == 0 { Err(WINDOW_REFUSED) } else { Ok(base) }
}

/// A captured read: the decoded request and its file (one reference held).
pub(super) type Captured = (crate::dstorage::title::request::Read, *const crate::dstorage::title::com::File);

thread_local! {
    /// Set while an upgrade's reads are issued: the queue the latest went to.
    static CAPTURE: Cell<Option<usize>> = const { Cell::new(None) };
    static CAPTURING: Cell<bool> = const { Cell::new(false) };
    /// The upgrade's reads, held until the cache decides (reused buffer).
    static READS: std::cell::RefCell<Vec<Captured>> = const { std::cell::RefCell::new(Vec::new()) };
}

/// Called by the queue for every decoded request: while an upgrade's reads
/// are issued, holds the read (with its file reference) instead of queueing
/// it. Answers whether it was held.
pub(in crate::dstorage) fn capture_read(read: crate::dstorage::title::request::Read, file: *const crate::dstorage::title::com::File) -> bool {
    if !CAPTURING.with(Cell::get) {
        return false;
    }
    READS.with(|reads| reads.borrow_mut().push((read, file)));
    true
}

/// Called by the queue for every enqueued request.
///
/// The queue may change inside one upgrade. The engine keeps a ring of
/// batches, each with its own queue, and the engine closes the open one
/// (status, `Submit`) when the requests of the next call do not fit it. The
/// latest queue is then the open batch's.
pub(in crate::dstorage) fn note_queue(queue: *mut Queue) {
    if CAPTURING.with(Cell::get) {
        CAPTURE.with(|seen| seen.set(Some(queue as usize)));
    }
}

/// Runs the engine's `reads` call as a CPU site (the staging is host RAM)
/// with every request held, and answers the queue of the last one and the
/// held reads (moved into `out`). That queue is the open batch's, whose
/// sequence the job waits for: the upgrade's proof goes there, before its
/// status.
pub(super) fn captured(reads: impl FnOnce(), out: &mut Vec<Captured>) -> Result<*mut Queue, Refusal> {
    CAPTURING.with(|c| c.set(true));
    CAPTURE.with(|c| c.set(None));
    READS.with(|held| held.borrow_mut().clear());
    timed!(super::STREAM_ENGINE_TIME, crate::dstorage::title::hooks::as_cpu_site(reads));
    CAPTURING.with(|c| c.set(false));
    READS.with(|held| out.append(&mut held.borrow_mut()));
    match CAPTURE.with(Cell::take) {
        Some(queue) => Ok(queue as *mut Queue),
        None => {
            com::drop_reads(out);
            out.clear();
            Err(READ_QUEUE)
        }
    }
}

/// Whether every held read writes inside the `len` bytes at `staging`
/// (pure). The requests are the engine's (its builder splits each submit
/// into ranges): checked once here, before any of them is issued into the
/// staging allocation.
pub(super) fn reads_inside(reads: &[Captured], staging: usize, len: usize) -> bool {
    reads.iter().all(|(read, _)| {
        (read.destination as usize)
            .checked_sub(staging)
            .and_then(|at| at.checked_add(read.destination_size as usize))
            .is_some_and(|end| end <= len)
    })
}

/// The engine's reads for one upgrade, held: none is ever issued, they name
/// the content. Their file references go with this.
pub(super) struct EngineReads {
    /// The queue of the last one: the open batch's.
    pub(super) queue: *mut Queue,
    pub(super) reads: Vec<Captured>,
    pub(super) submits: Vec<crate::dstorage::texture_store::units::SubmitAt>,
    pub(super) staging: usize,
    /// Bytes of the console image the mips lie in.
    pub(super) image: usize,
    /// The file offset of the chain's stream 0.
    pub(super) chain: u64,
}

impl EngineReads {
    pub(super) fn archive(&self) -> Result<u64, Refusal> {
        let (_, file) = self.reads.first().ok_or(crate::dstorage::texture_store::stored::NO_READS)?;
        // SAFETY: the held read keeps one reference to its file.
        Ok(unsafe { &**file }.identity())
    }
}

impl Drop for EngineReads {
    fn drop(&mut self) {
        com::drop_reads(&self.reads);
    }
}

/// Runs the engine's own read calls for `read` with their requests held.
///
/// # Safety
/// `page` is a live page record of `record`; the facts are the verified rows.
pub(super) unsafe fn engine_reads(f: &Facts, page: usize, record: &LayoutRecord, shape: &stream::StreamTexture, read: stream::StreamRead) -> Result<EngineReads, Refusal> {
    let image = usize::try_from(stream::chain_layout(shape, read.top)?.size).map_err(|_| stream::SHAPE)?;
    let end = usize::try_from(read.end(record)).map_err(|_| stream::SHAPE)?;
    let window = end.max(image);
    let staging = read_window(window)?;
    // SAFETY: the `stream_source` fact is an engine function taking the selector, decoded from its
    // verified call.
    let source = unsafe { std::mem::transmute::<usize, extern "system" fn(u32) -> usize>(f.stream_source) };
    // SAFETY: the `file_offset` fact is an engine function taking the page record and the stream.
    let offset = unsafe { std::mem::transmute::<usize, extern "system" fn(usize, u32) -> u64>(f.file_offset) };
    // SAFETY: the `submit` fact is the engine's queue submit, called with the arguments the
    // engine passes.
    let submit = unsafe { std::mem::transmute::<usize, extern "system" fn(usize, u64, usize, u64, u64) -> usize>(f.submit) };
    // SAFETY: `page` is the live page record; +4 is its source selector byte.
    let selector = unsafe { (page as *const u8).add(4).read() };
    let mut reads = Vec::new();
    let mut submits = Vec::new();
    let queue = captured(
        || {
            for s in read.submits(record) {
                let logical = offset(page, s.stream) + s.file_extra;
                submits.push(crate::dstorage::texture_store::units::SubmitAt { logical, dest: s.dest, size: s.size });
                submit(source(u32::from(selector)), logical, staging, s.dest, s.size);
            }
        },
        &mut reads,
    )?;
    count!(super::STREAM_READS);
    let asked = EngineReads { queue, reads, submits, staging, image, chain: offset(page, 0) };
    if !reads_inside(&asked.reads, staging, window) {
        return Err(READ_STAGING);
    }
    Ok(asked)
}

#[cfg(test)]
mod tests;
