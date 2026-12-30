//! Append-only pack files `packs/data-NNN.pak`.
//!
//! Reads are positional (`seek_read`/`read_at`): no shared cursor and no lock.
//! The pack slots are a fixed table of `OnceLock<File>`, so a reader finds an
//! open handle with one atomic load. Packs are opened once and kept. One
//! writer appends; the append tail sits behind a mutex only that writer takes.
//!
//! Packs of earlier processes are **sealed**: opened read-only, never written
//! again. The first append of a process starts a new pack. A sealed pack can
//! be opened by DirectStorage, whose open shares reads only (a pack held for
//! writing is refused); [`Packs::sealed`] says which packs those are. It and
//! [`Packs::pack_count`] read one atomic word the writer publishes after each
//! tail change, never the tail mutex the writer holds across disk writes.
//!
//! Every process that writes starts one pack, so the id space bounds the
//! number of writing runs, not the data: the slot table covers every `u16`
//! id (65536 slots of one `OnceLock<File>`, about 1 MiB per cache kind).

use std::fs::{self, File, OpenOptions};
use std::io;
use std::mem::MaybeUninit;
use std::path::{Path, PathBuf};
use std::sync::OnceLock;
use std::sync::atomic::{AtomicU32, Ordering};

use enginehook_contract::progress::DiskWork;
use enginehook_contract::refusal::Refusal;
use parking_lot::Mutex;

use crate::refusals::{CACHE_IO, CACHE_PACK_FULL, CACHE_PACK_MISSING};

/// ~4 GiB per pack.
pub const DEFAULT_ROLL_SIZE: u64 = 4 << 30;
/// The writer's coalescing chunk: appended entries gather in memory and go to
/// the pack in one write once this much is buffered.
pub const WRITE_CHUNK: usize = 8 << 20;
/// Pack ids are `u16` in the index: the slot table covers all of them.
pub const MAX_PACKS: usize = 1 << 16;

struct Tail {
    pack: u16,
    len: u64,
    /// This process created the tail pack and holds it for writing.
    writable: bool,
    /// Appended bytes not yet written: they belong at `len - buf.len()`.
    buf: Vec<u8>,
}

pub struct Packs {
    dir: PathBuf,
    roll_size: u64,
    slots: Box<[OnceLock<File>]>,
    tail: Mutex<Tail>,
    /// `tail.pack << 1 | tail.writable`, stored after every tail change.
    published: AtomicU32,
}

fn publish_word(pack: u16, writable: bool) -> u32 {
    (u32::from(pack) << 1) | u32::from(writable)
}

pub(crate) fn pack_path(dir: &Path, id: u16) -> PathBuf {
    dir.join(format!("data-{id:03}.pak"))
}

fn open_file(path: &Path, create: bool) -> io::Result<File> {
    OpenOptions::new().read(true).write(true).create(create).truncate(false).open(path)
}

fn open_sealed(path: &Path) -> io::Result<File> {
    OpenOptions::new().read(true).open(path)
}

impl Packs {
    /// Opens every existing pack (ids 0, 1, ... until one is missing)
    /// read-only (sealed), or creates `data-000.pak` for writing when there
    /// is none.
    pub fn open(dir: &Path, roll_size: u64) -> Result<Self, Refusal> {
        fs::create_dir_all(dir).map_err(|_| CACHE_IO)?;
        let slots: Box<[OnceLock<File>]> = (0..MAX_PACKS).map(|_| OnceLock::new()).collect();
        let first = pack_path(dir, 0);
        if !first.exists() {
            let file = open_file(&first, true).map_err(|_| CACHE_IO)?;
            let _ = slots[0].set(file);
            let tail = Tail { pack: 0, len: 0, writable: true, buf: Vec::new() };
            return Ok(Self::with_tail(dir, roll_size, slots, tail));
        }
        let mut last = 0u16;
        let mut len = 0u64;
        let mut id = 0usize;
        while id < MAX_PACKS {
            let path = pack_path(dir, id as u16);
            if id > 0 && !path.exists() {
                break;
            }
            let file = open_sealed(&path).map_err(|_| CACHE_IO)?;
            len = file.metadata().map_err(|_| CACHE_IO)?.len();
            last = id as u16;
            let _ = slots[id].set(file);
            id += 1;
        }
        let tail = Tail { pack: last, len, writable: false, buf: Vec::new() };
        Ok(Self::with_tail(dir, roll_size, slots, tail))
    }

    fn with_tail(dir: &Path, roll_size: u64, slots: Box<[OnceLock<File>]>, tail: Tail) -> Self {
        let published = AtomicU32::new(publish_word(tail.pack, tail.writable));
        Self { dir: dir.to_path_buf(), roll_size, slots, tail: Mutex::new(tail), published }
    }

    /// The published tail: its pack id and whether this process writes it.
    fn published(&self) -> (u16, bool) {
        let word = self.published.load(Ordering::Acquire);
        ((word >> 1) as u16, word & 1 != 0)
    }

    /// Whether `pack` is sealed (never written by this process): the packs
    /// DirectStorage may open.
    pub fn sealed(&self, pack: u16) -> bool {
        let (tail, writable) = self.published();
        pack < tail || (pack == tail && !writable)
    }

    /// The file of `pack`.
    pub fn path(&self, pack: u16) -> PathBuf {
        pack_path(&self.dir, pack)
    }

    /// Reads exactly `buf.len()` bytes at `offset` of `pack`.
    pub fn read_at(&self, pack: u16, offset: u64, buf: &mut [u8]) -> Result<(), Refusal> {
        let file = self.slots.get(usize::from(pack)).and_then(OnceLock::get).ok_or(CACHE_PACK_MISSING)?;
        let mut done = 0;
        while done < buf.len() {
            match read_some(file, &mut buf[done..], offset + done as u64) {
                Ok(0) => return Err(CACHE_IO),
                Ok(n) => done += n,
                Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
                Err(_) => return Err(CACHE_IO),
            }
        }
        Ok(())
    }

    /// Reads `len` bytes at `offset` of `pack` into `out`, replacing its
    /// contents. The buffer is not zeroed first: every byte comes from the
    /// file, and a read that stops short leaves `out` empty.
    pub fn read_into(&self, pack: u16, offset: u64, len: usize, out: &mut Vec<u8>) -> Result<(), Refusal> {
        let file = self.slots.get(usize::from(pack)).and_then(OnceLock::get).ok_or(CACHE_PACK_MISSING)?;
        out.clear();
        out.reserve(len);
        let mut done = 0;
        while done < len {
            match read_spare(file, &mut out.spare_capacity_mut()[done..len], offset + done as u64) {
                Ok(0) => return Err(CACHE_IO),
                Ok(n) => done += n,
                Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
                Err(_) => return Err(CACHE_IO),
            }
        }
        // SAFETY: the reads above wrote the first `len` bytes, within the
        // capacity reserved for them.
        unsafe { out.set_len(len) };
        Ok(())
    }

    /// Appends `data`, rolling to a new pack when the current one would pass
    /// the roll size. Returns where it will land. The bytes are only gathered
    /// in a chunk: they are readable once [`write_out`](Self::write_out) (or
    /// [`sync`](Self::sync)) has written them, and the caller must not name
    /// the position in the index before that. A roll writes out and syncs the
    /// pack it leaves. Called by the writer only.
    pub fn append(&self, data: &[u8]) -> Result<(u16, u64), Refusal> {
        let mut tail = self.tail.lock();
        // A sealed tail (an earlier process's pack) is never written: the
        // first append starts this process's own pack.
        if !tail.writable || (tail.len > 0 && tail.len + data.len() as u64 > self.roll_size) {
            let next = usize::from(tail.pack) + 1;
            if next >= MAX_PACKS {
                return Err(CACHE_PACK_FULL);
            }
            if tail.writable {
                self.write_buf(&mut tail)?;
                let left = self.slots[usize::from(tail.pack)].get().ok_or(CACHE_PACK_MISSING)?;
                let _disk = DiskWork::enter();
                left.sync_data().map_err(|_| CACHE_IO)?;
            }
            let file = open_file(&pack_path(&self.dir, next as u16), true).map_err(|_| CACHE_IO)?;
            let _ = self.slots[next].set(file);
            let buf = std::mem::take(&mut tail.buf);
            *tail = Tail { pack: next as u16, len: 0, writable: true, buf };
            self.published.store(publish_word(tail.pack, true), Ordering::Release);
        }
        if tail.buf.capacity() == 0 {
            tail.buf.reserve(WRITE_CHUNK + (WRITE_CHUNK >> 3));
        }
        let at = tail.len;
        tail.buf.extend_from_slice(data);
        tail.len += data.len() as u64;
        Ok((tail.pack, at))
    }

    /// Bytes appended but not yet written to the pack.
    pub fn buffered(&self) -> usize {
        self.tail.lock().buf.len()
    }

    /// Writes the gathered chunk to the pack with one call.
    pub fn write_out(&self) -> Result<(), Refusal> {
        let mut tail = self.tail.lock();
        self.write_buf(&mut tail)
    }

    fn write_buf(&self, tail: &mut Tail) -> Result<(), Refusal> {
        if tail.buf.is_empty() {
            return Ok(());
        }
        let _disk = DiskWork::enter();
        let file = self.slots[usize::from(tail.pack)].get().ok_or(CACHE_PACK_MISSING)?;
        let at = tail.len - tail.buf.len() as u64;
        let mut done = 0;
        while done < tail.buf.len() {
            match write_some(file, &tail.buf[done..], at + done as u64) {
                Ok(0) => return Err(CACHE_IO),
                Ok(n) => done += n,
                Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
                Err(_) => return Err(CACHE_IO),
            }
        }
        tail.buf.clear();
        Ok(())
    }

    /// Writes out the chunk and makes the pack durable (before the index that
    /// names its entries is written).
    pub fn sync(&self) -> Result<(), Refusal> {
        self.write_out()?;
        let (pack, writable) = self.published();
        if !writable {
            return Ok(());
        }
        match self.slots[usize::from(pack)].get() {
            Some(f) => {
                let _disk = DiskWork::enter();
                f.sync_data().map_err(|_| CACHE_IO)
            }
            None => Ok(()),
        }
    }

    pub fn pack_count(&self) -> usize {
        usize::from(self.published().0) + 1
    }
}

#[cfg(windows)]
pub(crate) fn read_some(f: &File, buf: &mut [u8], off: u64) -> io::Result<usize> {
    std::os::windows::fs::FileExt::seek_read(f, buf, off)
}
/// [`read_some`] into memory that holds nothing yet: the first bytes of `buf`,
/// as many as the result says, are written.
#[cfg(windows)]
fn read_spare(f: &File, buf: &mut [MaybeUninit<u8>], off: u64) -> io::Result<usize> {
    use std::os::windows::io::AsRawHandle;
    use windows_sys::Win32::Foundation::ERROR_HANDLE_EOF;
    use windows_sys::Win32::Storage::FileSystem::ReadFile;
    use windows_sys::Win32::System::IO::OVERLAPPED;

    // SAFETY: all-zero is a valid `OVERLAPPED`.
    let mut at: OVERLAPPED = unsafe { std::mem::zeroed() };
    at.Anonymous.Anonymous.Offset = off as u32;
    at.Anonymous.Anonymous.OffsetHigh = (off >> 32) as u32;
    let (want, mut got) = (u32::try_from(buf.len()).unwrap_or(u32::MAX), 0);
    // SAFETY: the pack handles are synchronous, so the call has ended when it
    // returns; it writes at most `want` bytes into `buf`.
    if unsafe { ReadFile(f.as_raw_handle(), buf.as_mut_ptr().cast(), want, &mut got, &mut at) } != 0 {
        return Ok(got as usize);
    }
    let e = io::Error::last_os_error();
    if e.raw_os_error() == Some(ERROR_HANDLE_EOF as i32) { Ok(0) } else { Err(e) }
}
#[cfg(windows)]
pub(crate) fn write_some(f: &File, buf: &[u8], off: u64) -> io::Result<usize> {
    std::os::windows::fs::FileExt::seek_write(f, buf, off)
}
#[cfg(unix)]
pub(crate) fn read_some(f: &File, buf: &mut [u8], off: u64) -> io::Result<usize> {
    std::os::unix::fs::FileExt::read_at(f, buf, off)
}
#[cfg(unix)]
fn read_spare(f: &File, buf: &mut [MaybeUninit<u8>], off: u64) -> io::Result<usize> {
    buf.fill(MaybeUninit::new(0));
    // SAFETY: the line above wrote every byte.
    read_some(f, unsafe { &mut *(std::ptr::from_mut(buf) as *mut [u8]) }, off)
}
#[cfg(unix)]
pub(crate) fn write_some(f: &File, buf: &[u8], off: u64) -> io::Result<usize> {
    std::os::unix::fs::FileExt::write_at(f, buf, off)
}

#[cfg(test)]
#[path = "pack/tests.rs"]
mod tests;
