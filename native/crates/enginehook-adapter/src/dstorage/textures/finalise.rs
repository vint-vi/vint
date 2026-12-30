//! The native finalise of seam `content/texture-stream`: the retire's call, reached for every ring entry with
//! `state != 0` once the queue's completed batch sequence passed the job's `+0x58`.
//!
//! The engine closes a transition in two steps: the finalise swaps the record's backing (`+0x18 = entry[1]`,
//! old block back in `entry[1]`), bumps slot `+0x0B` for the old block (arms B/C), and the drain's phase B
//! (only for `entry[1] != 0`) frees that block, then writes slot `+0x0C = state`, decrements `+0x0B` and, at
//! 0, `+0x0E = state` and the view. Natively there is no block and no old block: phase B never runs, so the
//! finalise here closes the transition in one step. No backing swap (`+0x18` stays 0), no `+0x0B` increment,
//! slot `+0x0C = state`, `+0x0E = state` when no downgrade is pending (`+0x0B == 0`), the record's `+0x08` /
//! `+0x0C` as the engine's completion leaves them, then the view the engine writes, natively on the slot's
//! truncated texture (`slot_view::write`). The texture the transition replaced (its key in `entry[1]`,
//! written by the native block, `residency::pack`) goes to the engine's deferred release right after that
//! view write (`residency::release_replaced`: the frame close retires it through the release seam, at the
//! third close from here), and `entry[1]` is zeroed so the retire never runs the engine's phase B, whose
//! arena tests and free have no native object.
//!
//! The record can name a later raise's texture by then: the view goes on the newest texture of the slot that
//! has its levels, which this transition's own always does (`residency::showable`).
//!
//! Arm D on an evicted record. Natively the record names no texture, so the slot view write is the null view.
//!
//! Arm D on an evicted record after a first residency's block; what it can see is later jobs' blocks. It need
//! not: the block loop stops at a head job whose frame gate (`job+0x88`) is not reached or whose readiness
//! call does not answer 1, and the retire runs all the same, so a later job may be flushed (slot bytes
//! changed) with its block still to run. Here they had run: a deep downgrade `4 -> 1` (J1), the eviction
//! `1 -> 0` (J2) and an upgrade `0 -> 1` (J3: the flush takes its tag from slot `+0x0D`, 0 after J2's flush)
//! all ran their blocks before J1's batch retired. The console's block for `tag == 0` puts J3's new create in
//! the record at once, so J1's arm D sees `+0x08 != 0` and its `view_update_b` names J3's block at mip 15
//! while J3's reads are still in flight. Natively J3's block publishes only `+0x20` (`+0x08` comes with its
//! arm A finalise), and the slot view names only resident mips (`slot_view`): J1 writes the slot state and
//! leaves the view the null descriptor the eviction wrote (nothing writes it in between: J3's block writes no
//! view, the flush clamp view only lowers `+0x0E`, already 0, and J3 retires after J1); J3's own finalise
//! names its texture after the copy fence. The fact that J3 exists is the slot's pending-upgrade count
//! `+0x0A` (flush `++` for `tag < state`, retire `--` before the finalise). The same holds for every arm,
//! whatever `+0x08` says by then (J1 a first residency itself, arm A, writes it): the eviction's flush put
//! `+0x0E` at 0 and its retire, after J1's, still counts in `+0x0B`, so J1 leaves `+0x0E` at 0
//! ([`View::LastIfHeld`]). With `+0x0E` above 0 no eviction is on its way. A zero `+0x08` while `+0x20` names
//! a texture and no upgrade is pending stays `texture-stream-finalise-size` (check
//! `size-zero-names-texture-no-upgrade`).

use enginehook_contract::refusal::{Refusal, Value, stop_with};
use enginehook_telemetry::count;
use enginehook_telemetry::reload::{self, Event, Op};

use super::stream::{self, LayoutRecord, RECORD_BYTES};
use super::engine::facts;
use super::residency::ResourceReplace;
use super::sites::SEAM_STREAM;
use crate::device::DeviceOwner;
use crate::texture::record::off;

/// `entry[1]` at the finalise is not a word the native block writes (0, or
/// the replaced texture's key, `residency::pack`): something else wrote the
/// job entry's block word.
pub const FINALISE_ENTRY: Refusal = Refusal::new("texture-stream-finalise-entry");
/// The slot record has a backing address at `+0x18` (natively always 0).
pub const FINALISE_BACKING: Refusal = Refusal::new("texture-stream-finalise-backing");
/// The completion's record size is zero or outside the layout's streams
/// while the record still names a texture: `view_update_b` would write the
/// null descriptor over a resident texture. The stop names the [`Check`].
pub const FINALISE_SIZE: Refusal = Refusal::new("texture-stream-finalise-size");
/// After the finalise, no downgrade pending (`+0x0B == 0`) and still
/// `min(+0x0C, +0x0E) == 0`: the loader's slot test would never answer
/// resident.
pub const SLOT_NOT_RESIDENT: Refusal = Refusal::new("texture-stream-slot-not-resident");

/// The finalise check that refused, named in the stop line (several checks
/// share one refusal).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Check {
    /// `entry[1]` is no word the native block writes.
    EntryWord,
    /// The record has a backing address at `+0x18`.
    Backing,
    /// `streams - state` names no stream of the layout (arms B/C).
    PrefixIndex,
    /// `layout+0x2C < subblock` (arms A/B, deep state).
    DeepSize,
    /// The completion's size is 0 KiB (arms A/B/C).
    ZeroSize,
    /// Arm D, `+0x08 == 0`, `+0x20` names a texture and no upgrade is
    /// pending on the slot (`+0x0A == 0`): no eviction-then-first-residency
    /// sequence explains the record.
    SizeZeroNamesTexture,
    /// `min(+0x0C, +0x0E) == 0` with no downgrade pending.
    SlotNotResident,
    /// No device owner.
    Device,
    /// The slot view write or the release of the replaced texture.
    ViewOrRelease,
    /// The release of the replaced texture of a slot without a record.
    EmptyRelease,
}

impl Check {
    pub fn name(self) -> &'static str {
        match self {
            Check::EntryWord => "entry-word",
            Check::Backing => "backing",
            Check::PrefixIndex => "prefix-index",
            Check::DeepSize => "deep-size",
            Check::ZeroSize => "zero-size",
            Check::SizeZeroNamesTexture => "size-zero-names-texture-no-upgrade",
            Check::SlotNotResident => "slot-not-resident",
            Check::Device => "device",
            Check::ViewOrRelease => "view-or-release",
            Check::EmptyRelease => "empty-release",
        }
    }
}

/// A finalise refusal and the check that raised it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Refused {
    pub refusal: Refusal,
    pub check: Check,
}

const fn refused(refusal: Refusal, check: Check) -> Refused {
    Refused { refusal, check }
}

pub mod slot {
    pub const RECORD: usize = 0x00;
    /// Upgrades flushed and not yet retired: the flush increments it for
    /// `tag < state`, the retire decrements it before the finalise.
    pub const PENDING_UP: usize = 0x0A;
    pub const PENDING_DOWN: usize = 0x0B;
    pub const STAGED: usize = 0x0C;
    pub const CLAMP: usize = 0x0E;
}

/// Record fields the completion writes.
mod rec {
    pub const SIZE_KIB: usize = 0x08;
    pub const ALIGN: usize = 0x0C;
    pub const BACKING: usize = 0x18;
    pub const RESOURCE: usize = 0x20;
}

/// The engine's resident `+0x0C` low bits of a completed block.
pub const BLOCK_ALIGN: u16 = 0x400;

/// The finalise arm: how the block and its new mips relate.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Arm {
    /// `tag == 0`: first residency.
    A,
    /// `tag != 0`, `max >= tag`: from a standalone prefix.
    B,
    /// `tag != 0`, `max < tag`, `max >= state`: deep to standalone prefix.
    C,
    /// `tag != 0`, `max < tag`, `max < state`: deep to deep.
    D,
}

pub fn arm(record: &LayoutRecord, tag: u32, state: u32) -> Arm {
    let max = record.max();
    if tag == 0 {
        Arm::A
    } else if max >= tag {
        Arm::B
    } else if max >= state {
        Arm::C
    } else {
        Arm::D
    }
}

/// `count[streams - state]` in 4 KiB units: the standalone prefix of `state`.
fn prefix_pages(record: &LayoutRecord, state: u32) -> Result<u32, Refused> {
    let fail = refused(FINALISE_SIZE, Check::PrefixIndex);
    let index = record.streams().checked_sub(state).ok_or(fail)?;
    let pages = *record.count.get(index as usize).ok_or(fail)?;
    Ok(u32::from(pages))
}

/// `layout+0x2C - subblock`: the deep block size.
fn deep_bytes(record: &LayoutRecord) -> Result<u32, Refused> {
    record.bytes.checked_sub(u32::from(record.subblock)).ok_or(refused(FINALISE_SIZE, Check::DeepSize))
}

/// The record's `(+0x08 KiB, +0x0C low bits)` at completion, or `None` when
/// the engine writes none (arm D). `created` answers the descriptor init's
/// pair for the record's descriptor (arm A outside the XG branch).
pub fn record_values(
    record: &LayoutRecord,
    arm: Arm,
    state: u32,
    created: impl FnOnce() -> (u32, u16),
) -> Result<Option<(u32, u16)>, Refused> {
    let standalone = record.max() >= state;
    let (kib, align) = match arm {
        Arm::A if stream::xg_branch(&record.desc) => {
            let bytes = if standalone { record.bytes } else { deep_bytes(record)? };
            (bytes >> 10, BLOCK_ALIGN)
        }
        Arm::A => {
            let (kib, align) = created();
            (kib, align & 0xFFF)
        }
        Arm::B => {
            let bytes = if standalone { prefix_pages(record, state)? << 12 } else { deep_bytes(record)? };
            (bytes >> 10, BLOCK_ALIGN)
        }
        Arm::C => (prefix_pages(record, state)? * 4, BLOCK_ALIGN),
        Arm::D => return Ok(None),
    };
    if kib == 0 {
        return Err(refused(FINALISE_SIZE, Check::ZeroSize));
    }
    Ok(Some((kib, align)))
}

/// The view's most detailed mip for the slot's clamp `min(+0x0C, +0x0E)`.
pub fn view_mip(record: &LayoutRecord, staged: u8, clamp: u8) -> u32 {
    match staged.min(clamp) {
        0 => 15,
        m => record.streams().wrapping_sub(u32::from(m)),
    }
}

/// The slot view the finalise writes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum View {
    /// `slot_view::write(rec, mip)` (15 on a record naming no texture: the
    /// null descriptor).
    Write(u32),
    /// The slot is on its way to state 0 and an upgrade is counted: the last mip,
    /// if a texture of the slot has it. If none does the eviction already ran, the
    /// record names the texture of an ask made after it, and the view stays the
    /// eviction's null descriptor until that ask's own finalise
    /// (`slot_view::write_held`).
    LastIfHeld,
}

/// The slot transition at completion. Every check runs before the first
/// write; answers the arm and the slot view to write.
///
/// # Safety
/// `slot` is a live 16-byte slot, `record_ptr` its record (writable through
/// `+0x20`), `entry` the live ring entry.
pub unsafe fn complete(
    slot: *mut u8,
    record_ptr: *mut u8,
    entry: *mut u64,
    record: &LayoutRecord,
    created: impl FnOnce() -> (u32, u16),
) -> Result<(Arm, View), Refused> {
    // SAFETY: by this function's contract `entry` is a live two-word ring entry.
    let word = unsafe { entry.read() };
    let (tag, state) = ((word & 7) as u32, (word >> 61) as u32);
    // SAFETY: as above, its second word.
    if super::residency::unpack(unsafe { entry.add(1).read() }).is_err() {
        return Err(refused(FINALISE_ENTRY, Check::EntryWord));
    }
    // SAFETY: `record_ptr` is writable through +0x20 by this function's contract, so the backing
    // field is readable.
    if unsafe { record_ptr.add(rec::BACKING).cast::<u64>().read_unaligned() } != 0 {
        return Err(refused(FINALISE_BACKING, Check::Backing));
    }
    let arm = arm(record, tag, state);
    let values = record_values(record, arm, state, created)?;
    // Arm D with `+0x08 == 0`: `view_update_b`'s null-descriptor branch,
    // reached by the engine only on a record a later block evicted.
    // SAFETY: the size field lies inside the record `record_ptr` names.
    let evicted = values.is_none() && unsafe { record_ptr.add(rec::SIZE_KIB).cast::<u32>().read_unaligned() } == 0;
    // After the eviction, `+0x20` names a texture only when a first
    // residency's block published it (the flush took that job's tag from
    // slot `+0x0D`, 0 since the eviction's flush); its upgrade is still
    // counted in `+0x0A` (decremented by the retire, which reaches it after
    // this entry).
    // SAFETY: the resource field (+0x20) lies inside the record.
    let published = evicted && unsafe { record_ptr.add(rec::RESOURCE).cast::<u64>().read_unaligned() } != 0;
    // SAFETY: `slot` is a live 16-byte slot and the pending-up count is inside it.
    if published && unsafe { slot.add(slot::PENDING_UP).read() } == 0 {
        return Err(refused(FINALISE_SIZE, Check::SizeZeroNamesTexture));
    }
    // The slot this entry would leave: `+0x0C` takes the state, and so does
    // `+0x0E` when nothing is pending down, so `min(+0x0C, +0x0E) == 0`
    // with nothing pending is exactly a state-0 entry on such a slot.
    // SAFETY: as above, the pending-down count of the live slot.
    if state == 0 && unsafe { slot.add(slot::PENDING_DOWN).read() } == 0 {
        return Err(refused(SLOT_NOT_RESIDENT, Check::SlotNotResident));
    }
    // SAFETY: every write is a field of the live record (through +0x20) or of the live 16-byte
    // slot, under the retire's drain lock (this function's contract).
    unsafe {
        if let Some((kib, align)) = values {
            record_ptr.add(rec::SIZE_KIB).cast::<u32>().write_unaligned(kib);
            let at = record_ptr.add(rec::ALIGN).cast::<u16>();
            at.write_unaligned((at.read_unaligned() & 0xF000) | align);
        }
        slot.add(slot::STAGED).write(state as u8);
        if slot.add(slot::PENDING_DOWN).read() == 0 {
            slot.add(slot::CLAMP).write(state as u8);
        }
        let (staged, clamp) = (slot.add(slot::STAGED).read(), slot.add(slot::CLAMP).read());
        if evicted {
            count!(super::STREAM_FINAL_EVICTED);
        }
        let mip = view_mip(record, staged, clamp);
        let asked_again = clamp == 0 && slot.add(slot::PENDING_UP).read() != 0;
        Ok((arm, if asked_again { View::LastIfHeld } else { View::Write(mip) }))
    }
}

/// The end of a transition: the view on what the slot has, then the texture it
/// replaced (`word`, the job entry's second word) to the engine's deferred
/// release. In this order, and no view goes on that texture any more.
///
/// # Safety
/// `rec` is the slot's live record with its view object; `replace` is the engine
/// function; the caller holds the drain lock.
pub(super) unsafe fn close(owner: &DeviceOwner, replace: ResourceReplace, rec: *mut u8, view: View, word: u64) -> Result<(), Refusal> {
    // SAFETY: by this function's contract.
    unsafe {
        let mips = u16::from(rec.add(off::MIPS).read());
        super::residency::part(owner, rec, mips, word)?;
        match view {
            View::Write(mip) => super::slot_view::write(owner, rec, mip)?,
            View::LastIfHeld => {
                if !super::slot_view::write_held(owner, rec, super::slot_view::LAST_MIP)? {
                    count!(super::RESIDENCY_VIEWS_LEFT);
                }
            }
        }
        super::residency::release_replaced(owner, replace, word)
    }
}

/// Redirect of the retire's call.
pub extern "system" fn finalise(page: usize, entry: *mut u64) -> u64 {
    enginehook_contract::progress::note(enginehook_contract::progress::Signal::Load);
    let f = facts();
    // SAFETY: the retire's page record and ring entry; the facts name the
    // engine's tables. The retire holds the drain lock.
    unsafe {
        let index = (page as *const u32).read() & 0xFFF;
        let layout = f.layout_table + RECORD_BYTES * index as usize;
        let record = LayoutRecord::from_bytes(&*(layout as *const [u8; RECORD_BYTES]));
        let slot = ((f.slot_table as *const usize).read() + 16 * usize::from((page as *const u8).add(6).cast::<u16>().read())) as *mut u8;
        let record_ptr = slot.add(slot::RECORD).cast::<*mut u8>().read();
        let stop = |refusal, check| -> ! { refuse_finalise(refused(refusal, check), slot, record_ptr, entry.read(), &record) };
        let owner = crate::device::owner().unwrap_or_else(|| stop(super::engine::DEVICE_MISSING, Check::Device));
        if record_ptr.is_null() {
            // The engine's own early return (no record, nothing to finalise);
            // a texture this transition replaced is still released.
            count!(super::STREAM_FINAL_EMPTY);
            if let Err(refusal) = super::residency::release_replaced(owner, f.replace(), entry.add(1).read()) {
                stop(refusal, Check::EmptyRelease);
            }
            entry.add(1).write(0);
            return 0;
        }
        let created = || descriptor_values(f.descriptor_init, layout + 8);
        match complete(slot, record_ptr, entry, &record, created) {
            Ok((arm, view)) => {
                match arm {
                    Arm::A => count!(super::STREAM_FINAL_A),
                    Arm::B => count!(super::STREAM_FINAL_B),
                    Arm::C => count!(super::STREAM_FINAL_C),
                    Arm::D => count!(super::STREAM_FINAL_D),
                }
                // The native slot view.
                if let Err(refusal) = close(owner, f.replace(), record_ptr, view, entry.add(1).read()) {
                    stop(refusal, Check::ViewOrRelease);
                }
                entry.add(1).write(0);
                let word = entry.read();
                reload::record(Event { from: (word & 7) as u8, to: (word >> 61) as u8, who: slot as u64, ..Event::new(Op::Ready) });
                0
            }
            Err(failure) => refuse_finalise(failure, slot, record_ptr, entry.read(), &record),
        }
    }
}

/// The record's `(+0x08, +0x0C)` before any override. The engine function
/// reads only `desc` and writes only the scratch record.
///
/// # Safety
/// `init` is the engine's descriptor init; `desc` its 14-byte descriptor.
unsafe fn descriptor_values(init: usize, desc: usize) -> (u32, u16) {
    #[repr(C, align(16))]
    struct Scratch([u8; 0x60]);
    let mut scratch = Scratch([0; 0x60]);
    let zero = Scratch([0; 0x60]);
    // SAFETY: by this function's contract `init` is the engine's descriptor init with this
    // signature.
    let init = unsafe { std::mem::transmute::<usize, extern "system" fn(*mut u8, usize, u8, u16, u8, u16, *const u8) -> u8>(init) };
    init(scratch.0.as_mut_ptr(), desc, 1, 8, 0, 2, zero.0.as_ptr());
    let kib = u32::from_le_bytes([scratch.0[8], scratch.0[9], scratch.0[10], scratch.0[11]]);
    let align = u16::from_le_bytes([scratch.0[12], scratch.0[13]]);
    (kib, align)
}

/// The finalise stop with the check that refused, the slot bytes, the
/// record fields (`+0x08`, `+0x0C`, `+0x18`, `+0x20`) and the layout's arm,
/// `max` and stream count, named in the log alone. Cold.
#[cold]
#[inline(never)]
fn refuse_finalise(failure: Refused, slot: *mut u8, record: *mut u8, entry: u64, layout: &LayoutRecord) -> ! {
    count!(super::STREAM_REFUSED);
    // SAFETY: the live slot (16 bytes) and its record (through `+0x28`),
    // when the slot has one.
    let (bytes, size, align, backing, resource) = unsafe {
        let bytes = *(slot as *const [u8; 16]);
        if record.is_null() {
            (bytes, 0, 0, 0, 0)
        } else {
            (
                bytes,
                record.add(rec::SIZE_KIB).cast::<u32>().read_unaligned(),
                record.add(rec::ALIGN).cast::<u16>().read_unaligned(),
                record.add(rec::BACKING).cast::<u64>().read_unaligned(),
                record.add(rec::RESOURCE).cast::<u64>().read_unaligned(),
            )
        }
    };
    let slot_bytes: String = bytes.iter().map(|b| format!("{b:02x}")).collect();
    let (tag, state) = ((entry & 7) as u32, (entry >> 61) as u32);
    let arm = match arm(layout, tag, state) {
        Arm::A => "A",
        Arm::B => "B",
        Arm::C => "C",
        Arm::D => "D",
    };
    stop_with(
        SEAM_STREAM,
        failure.refusal,
        &[
            ("check", Value::Name(failure.check.name())),
            ("slot", Value::Hex(slot as u64)),
            ("slot_bytes", Value::Show(&slot_bytes)),
            ("tag", Value::U(u64::from(tag))),
            ("state", Value::U(u64::from(state))),
            ("arm", Value::Name(arm)),
            ("max", Value::U(u64::from(layout.max()))),
            ("streams", Value::U(u64::from(layout.streams()))),
            ("record", Value::Hex(record as u64)),
            ("record_size_kib", Value::U(u64::from(size))),
            ("record_align", Value::Hex(u64::from(align))),
            ("record_backing", Value::Hex(backing)),
            ("record_resource", Value::Hex(resource)),
        ],
    )
}

#[cfg(test)]
#[path = "tests_finalise.rs"]
mod tests;
