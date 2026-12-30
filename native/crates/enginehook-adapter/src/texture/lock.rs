//! Seam `lock/texture`: the texture arm of the engine's CPU lock (tag `0x980`) and the engine's
//! unlock.
//!
//! - **CPU-written** (`Purpose::Upload`): the lock hands the engine's writer the rows of the
//!   texture's content image (normal RAM, the D3D12 footprint, everything written before: a mode-2
//!   lock keeps the content, and the UI glyph atlas writes only its new glyphs), with the D3D12 row
//!   pitch at `lockrec+0x08`. The unlock is the engine's end of that write: it copies the
//!   subresource into a free GPU-upload staging slot, records one copy into the texture in the
//!   uploader's batch and books its fence as the content's readiness. The lock runs on a held host
//!   outside the book lock: when every staging copy is still read it waits for the oldest copy's
//!   fence (`texture::cpu`), and a refused write stops with its texture, slots and copy clock
//!   ([`stop_cpu_write`]).
//! - **Readback** (`Purpose::Readback`): the lock answers only after the copy into the READBACK
//!   buffer completed on every engine queue that carries it, else `readback-no-producer` /
//!   `readback-not-ready` (no wait). The reader reads fixed offsets in the console linear layout;
//!   the lock hands the host rows only where they sit at the same offset with the same pitch as the
//!   console layout ([`console_rows`]), else `texture-readback-layout-unported`. No repack copy is
//!   made where none is needed.
//!
//! - **Linear upload source** (`TextureFlags::copy_source`, arm B class 1 with no view bind): the
//!   lock hands the rows of the upload buffer at once; the engine's copy recorder writes them and
//!   records its own footprint copy out of the buffer, so the unlock ends nothing.
//!
//! The lock writes `+0x10 = 0`, and the native unlock ends the write itself; every other lock
//! answer also writes 0, which the engine's own unlock already treats as nothing to unmap.

use enginehook_contract::refusal::{Refusal, Value, hex, stop_with};
use enginehook_core::resources::{Backend, Key};
use enginehook_d3d12::resource::HostResource;
use enginehook_d3d12::texture::cpu::{CpuSide, Rows, SLOTS, WriteFault};
use enginehook_telemetry::count;

use super::record::{Record, TAG_TEXTURE, off};
use super::{HOST_NOT_TEXTURE, RECORD_NULL, UNKNOWN_KEY};
use crate::buffer::record::lock_off;
use crate::device::DeviceOwner;

/// Seam of the texture lock and the unlock.
pub const SEAM_LOCK: &str = "lock/texture";

enginehook_telemetry::counters! {
    pub LOCK_REQUESTS = "lock/texture/requests";
    pub LOCK_APPLIED = "lock/texture/applied";
    pub LOCK_REFUSED = "lock/texture/refused";
    pub UNLOCK_REQUESTS = "unlock/requests";
    // A CPU write ended: one copy recorded.
    pub UNLOCK_COMMITTED = "unlock/texture-committed";
    // Nothing to end (a buffer, or a readback read).
    pub UNLOCK_NOTHING = "unlock/nothing";
    pub UNLOCK_REFUSED = "unlock/refused";
}

/// A lock of a GPU-only texture.
pub const LOCK_ON_GPU_ONLY: Refusal = Refusal::new("lock-on-gpu-only");
/// A CPU-written volume whose host rows are not the console linear layout
/// its writer strides by.
pub const CPU_WRITE_LAYOUT: Refusal = Refusal::new("texture-cpu-write-layout-unported");
/// The readback rows are not where the engine's reader expects them.
pub const READBACK_LAYOUT: Refusal = Refusal::new("texture-readback-layout-unported");
/// The record's format has no element size for the console layout.
pub const READBACK_FORMAT: Refusal = Refusal::new("texture-readback-format");
/// An unlock whose `+0x10` names a resource: no native lock writes one.
pub const UNLOCK_FOREIGN: Refusal = Refusal::new("unlock-foreign-lock");
/// A written extent stated for a texture's unlock (only a CPU-written
/// buffer's write-end row states one).
pub const UNLOCK_EXTENT_ON_TEXTURE: Refusal = Refusal::new("unlock-extent-on-texture");
/// The uploader answered a CPU write's copy with fence 0 (it never does:
/// batch values start at 1); the copy is recorded but has no proof.
pub const CPU_WRITE_ZERO_FENCE: Refusal = Refusal::new("texture-cpu-write-zero-fence");

/// `lockrec+0x0C`: the second pitch the engine's lock writes (slice pitch).
const SLICE_PITCH: usize = 0x0C;

/// The console linear rows of `sub`: row pitch
/// `align256((w >> m) * bits / 8)`, `h >> m` rows per mip, mips back to back,
/// slices of the whole chain. Answers `(offset, row pitch)` for a single-plane
/// 1D/2D record (the decode admits no other CPU-access shape). `sub` is
/// `slice * mips + mip` (the lock's `+0x38`).
pub fn console_rows(record: &Record, element_bytes: u32, sub: u32) -> Option<(u64, u32)> {
    let mips = u32::from(record.mips);
    if mips == 0 {
        return None;
    }
    let (slice, mip) = (sub / mips, sub % mips);
    // `(w >> m) * bits >> 3`, bits = 8 x element bytes (non-block formats).
    let pitch = |m: u32| ((u32::from(record.width) >> m) * element_bytes + 255) & 0x3FFF_FF00;
    let mip_size = |m: u32| u64::from(u32::from(record.height) >> m) * u64::from(pitch(m));
    let chain: u64 = (0..mips).map(mip_size).sum();
    let before: u64 = (0..mip).map(mip_size).sum();
    Some((u64::from(slice) * chain + before, pitch(mip)))
}

/// The host rows serve only where they have that layout, else
/// `texture-cpu-write-layout-unported` (checked before the writer gets the
/// pointer). 1D/2D writers stride by the answered pitch: no check.
pub fn volume_rows_ok(record: &Record, rows: &Rows) -> Result<(), Refusal> {
    if record.kind != 3 {
        return Ok(());
    }
    let element = enginehook_contract::texture::format(u32::from(record.format))
        .ok_or(CPU_WRITE_LAYOUT)?
        .bytes;
    let pitch = (u32::from(record.width) * element + 255) & !255;
    if rows.row_pitch != pitch || rows.slice_pitch != u64::from(pitch) * u64::from(record.height) {
        return Err(CPU_WRITE_LAYOUT);
    }
    Ok(())
}

/// Writes the lock answer: `+0x00` pointer, `+0x08` row pitch, `+0x0C`
/// slice pitch, `+0x10` 0, `+0x18` size.
///
/// # Safety
/// `lockrec` is writable for `lock_off::LEN` bytes.
unsafe fn write_answer(lockrec: *mut u8, rows: &Rows) {
    // SAFETY: by this function's contract.
    unsafe {
        lockrec.add(lock_off::PTR).cast::<u64>().write_unaligned(rows.ptr as u64);
        lockrec.add(lock_off::PITCH).cast::<u32>().write_unaligned(rows.row_pitch);
        lockrec.add(SLICE_PITCH).cast::<u32>().write_unaligned(rows.slice_pitch as u32);
        lockrec.add(lock_off::UNMAP).cast::<u64>().write_unaligned(0);
        lockrec.add(lock_off::SIZE).cast::<u32>().write_unaligned(rows.size as u32);
    }
}

fn answer(owner: &DeviceOwner, record: &Record, resource: usize, sub: u32) -> Result<Rows, Refusal> {
    let key = owner.keys().get(resource).ok_or(UNKNOWN_KEY)?;
    let backend = owner.backend();
    let mut rows = None;
    let mut fault = None;
    // On a held host outside the book lock (a CPU write may wait for its
    // oldest copy); nothing is produced, so nothing is booked. The fence
    // values are read inside the arm that needs them: a write lock reads only
    // the copy clock, a readback lock only the queue clocks.
    owner.book().with_produced(key, |host, _| {
        let HostResource::Texture(texture) = host else { return Err(HOST_NOT_TEXTURE) };
        rows = Some(match texture.cpu() {
            CpuSide::None => return Err(LOCK_ON_GPU_ONLY),
            CpuSide::Write(write) => match write.lock(sub, backend.uploader()) {
                Ok(rows) => {
                    volume_rows_ok(record, &rows)?;
                    rows
                }
                Err(why) => {
                    fault = Some(why);
                    return Err(why.refusal);
                }
            },
            // The Bink plane: the same persistent rows at every lock.
            CpuSide::Plane(plane) => plane.lock(sub)?,
            // The engine's linear upload source: it writes the rows and
            // records its own footprint copy out of them.
            CpuSide::Source(source) => source.lock(sub)?,
            CpuSide::Readback(readback) => {
                let rows = readback.lock(sub, &backend.queue_completed())?;
                let element = enginehook_contract::texture::format(u32::from(record.format))
                    .ok_or(READBACK_FORMAT)?
                    .bytes;
                let console = console_rows(record, element, sub).ok_or(READBACK_LAYOUT)?;
                if console != (rows.offset, rows.row_pitch) {
                    return Err(READBACK_LAYOUT);
                }
                rows
            }
        });
        Ok(None)
    })??;
    if let Some(fault) = fault {
        stop_cpu_write(owner, key, record, &fault);
    }
    rows.ok_or(HOST_NOT_TEXTURE)
}

/// The stop of a refused CPU write: the texture (book key, format, extent,
/// mips), the subresource, every staging slot's copy value and what that
/// copy was (executed, submitted, recorded in the open batch), the copy
/// clock, the wait, the engine frames begun and the title callers.
#[cold]
#[inline(never)]
fn stop_cpu_write(owner: &DeviceOwner, key: Key, record: &Record, fault: &WriteFault) -> ! {
    use std::fmt::Write as _;
    let mut slots = String::new();
    for (s, &value) in fault.fences.iter().enumerate() {
        let _ = write!(slots, "{}{s}:{value}:{}", if s == 0 { "" } else { " " }, fault.copy_state(value));
    }
    let frames = enginehook_seam::stack::title_chain_here(6);
    stop_with(
        SEAM_LOCK,
        fault.refusal,
        &[
            ("key", Value::U(u64::from(key.index))),
            ("generation", Value::U(u64::from(key.generation))),
            ("format", hex(record.format)),
            ("width", Value::U(u64::from(record.width))),
            ("height", Value::U(u64::from(record.height))),
            ("depth_or_array", Value::U(u64::from(record.depth_or_array))),
            ("mips", Value::U(u64::from(record.mips))),
            ("sub", Value::U(u64::from(fault.sub))),
            ("slot_count", Value::U(SLOTS as u64)),
            ("slots", Value::Show(&slots)),
            ("last_slot", Value::U(fault.last as u64)),
            ("waited_for", Value::U(fault.waited)),
            ("wait_us", Value::U(fault.wait_us)),
            ("copy_completed", Value::U(fault.completed)),
            ("copy_submitted", Value::U(fault.signalled)),
            ("copy_open", Value::U(fault.open)),
            ("frames_begun", Value::U(owner.frame().frames())),
            ("title_frames", Value::Show(&frames)),
        ],
    )
}

/// What a lock that is not refused did.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Locked {
    /// The answer was written into the lock record: the lock returns 1.
    Answered,
    /// A readback read before its copy completed (a staging before its first,
    /// `super::latest`; a buffer the title copies into,
    /// `crate::buffer::readback`): nothing written, the lock returns 0, the
    /// engine's own failure branch.
    Declined,
}

/// Answers the texture arm of the lock (`rec` its `+0x30`). Writes the answer
/// or nothing.
///
/// # Safety
/// `lockrec` is readable and writable for `lock_off::LEN` bytes; `rec` is a
/// readable engine texture record of `RECORD_READ_LEN` bytes.
pub unsafe fn lock(owner: &DeviceOwner, lockrec: *mut u8, rec: *const u8) -> Result<Locked, Refusal> {
    count!(LOCK_REQUESTS);
    // SAFETY: by this function's contract.
    let (record, resource, sub, mode) = unsafe {
        (
            Record::read(rec),
            rec.add(off::RESOURCE).cast::<usize>().read_unaligned(),
            lockrec.add(lock_off::OFFSET).cast::<u32>().read_unaligned(),
            lockrec.add(lock_off::MODE).read(),
        )
    };
    // A GPU-written texture read through its latest-completed readback child
    // (`super::latest`); every other texture by its CPU side.
    let rows = super::latest::lock_rows(owner, &record, resource, mode, sub)
        .unwrap_or_else(|| answer(owner, &record, resource, sub).map(Some));
    match rows {
        Ok(Some(rows)) => {
            // SAFETY: by this function's contract.
            unsafe { write_answer(lockrec, &rows) };
            count!(LOCK_APPLIED);
            Ok(Locked::Answered)
        }
        Ok(None) => Ok(Locked::Declined),
        Err(why) => {
            count!(LOCK_REFUSED);
            Err(why)
        }
    }
}

/// What an unlock did.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Unlocked {
    /// A CPU write ended (a texture's, or a CPU-written buffer's): one copy
    /// recorded at this batch value.
    Committed(u64),
    /// Nothing to end (another buffer lock, or a readback read).
    Nothing,
}

/// The native unlock (`lockrec` is its `rcx`). The engine's own unlock unmaps
/// `+0x10` when it is non-zero; every native lock writes 0 there, so a
/// non-zero value is a lock this port never answered.
///
/// # Safety
/// `lockrec` is readable for `lock_off::LEN` bytes and its `+0x30` is null
/// or a readable engine record of `RECORD_READ_LEN` bytes.
pub unsafe fn unlock(owner: &DeviceOwner, lockrec: *const u8) -> Result<Unlocked, Refusal> {
    // SAFETY: by this function's contract.
    unsafe { unlock_with(owner, lockrec, None) }
}

/// [`unlock`] of a write whose writer stated the bytes it stored from the
/// start (`written`, a CPU-written buffer's write-end row,
/// `buffer::cpu_write::light_grid_write_end`): the copy carries just them.
/// A stated extent on a texture is [`UNLOCK_EXTENT_ON_TEXTURE`].
///
/// # Safety
/// As [`unlock`].
pub unsafe fn unlock_with(owner: &DeviceOwner, lockrec: *const u8, written: Option<u64>) -> Result<Unlocked, Refusal> {
    if lockrec.is_null() {
        return Err(RECORD_NULL);
    }
    // SAFETY: by this function's contract.
    let (unmap, rec, sub) = unsafe {
        (
            lockrec.add(lock_off::UNMAP).cast::<u64>().read_unaligned(),
            lockrec.add(lock_off::RECORD).cast::<usize>().read_unaligned() as *const u8,
            lockrec.add(lock_off::OFFSET).cast::<u32>().read_unaligned(),
        )
    };
    if unmap != 0 {
        return Err(UNLOCK_FOREIGN);
    }
    if rec.is_null() {
        return Err(RECORD_NULL);
    }
    // SAFETY: as above.
    let (record, resource) =
        unsafe { (Record::read(rec), rec.add(off::RESOURCE).cast::<usize>().read_unaligned()) };
    if record.tag() != TAG_TEXTURE {
        // A CPU-written buffer ends its write here; any other buffer has
        // nothing to end.
        return Ok(match crate::buffer::cpu_write::unlock(owner, resource, written)? {
            Some(value) => Unlocked::Committed(value),
            None => Unlocked::Nothing,
        });
    }
    if written.is_some() {
        return Err(UNLOCK_EXTENT_ON_TEXTURE);
    }
    if enginehook_d3d12::texture::readback::is_latest(resource as *mut _) {
        // A read of a latest-completed readback child (`super::latest`): nothing to end.
        return Ok(Unlocked::Nothing);
    }
    let key = owner.keys().get(resource).ok_or(UNKNOWN_KEY)?;
    let uploader = owner.backend().uploader();
    // The commit runs outside the book lock on a held host; its copy fence
    // is booked as the content's readiness (the texture stays alive past a
    // release until the copy ran).
    let committed = owner.book().with_produced(key, |host, _| {
        let HostResource::Texture(texture) = host else { return Err(HOST_NOT_TEXTURE) };
        match texture.cpu() {
            // A batch value is never 0 (the upload fence starts above it).
            CpuSide::Write(write) => write
                .commit(sub, uploader, texture)
                .and_then(|value| std::num::NonZeroU64::new(value).ok_or(CPU_WRITE_ZERO_FENCE).map(Some)),
            // The engine unlocks a Bink plane before the decoder writes it:
            // its write ends at the frame-ready decision (`super::plane`).
            CpuSide::Readback(_) | CpuSide::Plane(_) | CpuSide::Source(_) => Ok(None),
            CpuSide::None => Err(LOCK_ON_GPU_ONLY),
        }
    })??;
    Ok(match committed {
        Some(value) => Unlocked::Committed(value.get()),
        None => Unlocked::Nothing,
    })
}

/// Replaces the engine's unlock at its entry (`rcx` lock record).
pub extern "system" fn resource_unlock(lockrec: *const u8) {
    use enginehook_contract::refusal::stop;
    count!(UNLOCK_REQUESTS);
    let outcome = (|| -> Result<Unlocked, Refusal> {
        let owner = crate::device::owner().ok_or(super::DEVICE_MISSING)?;
        // SAFETY: the engine's unlock call passes the lock record its lock filled.
        unsafe { unlock(owner, lockrec) }
    })();
    match outcome {
        Ok(Unlocked::Committed(_)) => count!(UNLOCK_COMMITTED),
        Ok(Unlocked::Nothing) => count!(UNLOCK_NOTHING),
        Err(why) => {
            count!(UNLOCK_REFUSED);
            stop(SEAM_LOCK, why)
        }
    }
}
