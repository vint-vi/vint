//! The Bink video planes.
//!
//! - **Create.** The three creators create every plane through `create_common`
//!   with the same arguments and the plane's console memory at request
//!   `+0x10`. Their calls go to [`plane_create`], which states the memory's
//!   role (`WindowRole::PlaneMemory`) for the one create under it and runs the
//!   engine's own `create_common` (the row's verified callee). The create then
//!   books a GPU-only texture with a persistent CPU plane
//!   (`enginehook_d3d12::texture::plane`).
//! - **Write.** The engine locks each plane once; the native lock answers the
//!   plane's persistent rows and the unlock ends nothing (`super::lock`). The
//!   decoder writes through that pointer.
//! - **Frame ready.** The engine's own "this set is finished for the GPU"
//!   decision (it writes back the CPU cache lines of every present plane of
//!   set `FrameNum`). Its call goes to [`frame_ready`], which records one copy
//!   per present plane of that set into its texture (the uploader's batch,
//!   executed before any later engine submission) instead of the cache
//!   write-back, which has no PC meaning.
//!
//! Every engine field read here is a row field of the `frame-ready` site.

use std::sync::OnceLock;

use enginehook_contract::refusal::{Refusal, Value};
use enginehook_d3d12::resource::HostResource;
use enginehook_d3d12::texture::cpu::CpuSide;
use enginehook_telemetry::count;

use super::record::WindowRole;
use super::{DEVICE_MISSING, NOT_INSTALLED};
use crate::device::{self, DeviceOwner};

enginehook_telemetry::counters! {
    pub READY_CALLS = "video/plane/ready-calls";
    // Ready calls that found a decoded set (the engine's own predicate).
    pub READY_SETS = "video/plane/ready-sets";
    // Copies recorded (one per present plane of a ready set).
    pub READY_COPIES = "video/plane/copies";
    // Ready marks of a set with no decode since its last copy: no copy.
    pub READY_UNCHANGED = "video/plane/ready-unchanged";
    pub READY_REFUSED = "video/plane/refused";
}

/// A ready set index outside the frame-buffer sets.
pub const READY_SET: Refusal = Refusal::new("video-plane-ready-set");
/// A present plane of a ready set with no record or no booked resource.
pub const READY_UNBOOKED: Refusal = Refusal::new("video-plane-unbooked");
/// A present plane whose booked texture has no persistent CPU plane.
pub const READY_NOT_PLANE: Refusal = Refusal::new("video-plane-not-plane");
/// The uploader answered the copy with fence 0 (it never does).
pub const READY_ZERO_FENCE: Refusal = Refusal::new("video-plane-zero-fence");

/// A creator's call (ten arguments, the engine record or 0).
#[allow(clippy::too_many_arguments)]
pub extern "system" fn plane_create(
    a1: u64,
    a2: u64,
    a3: u64,
    a4: u64,
    a5: u64,
    a6: u64,
    a7: u64,
    a8: u64,
    a9: u64,
    a10: u64,
) -> u64 {
    count!(super::PLANE_CALLS);
    super::backing::create_common_as(WindowRole::PlaneMemory, [a1, a2, a3, a4, a5, a6, a7, a8, a9, a10])
}

/// The engine fields the ready call reads (offsets in the player; row fields).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ReadyFacts {
    /// `byte [player+busy] == 0` and `byte [player+state] == ready_state`: the
    /// engine's own predicate in an engine function.
    pub busy: usize,
    pub state: usize,
    pub ready_state: u8,
    /// `dword [player+sets]`: frame-buffer sets (BINKFRAMEBUFFERS.TotalFrames).
    pub sets: usize,
    /// `dword [player+frame]`: the set just decoded (FrameNum).
    pub frame: usize,
    /// `dword [player+present + set*set_stride + plane*plane_stride]`: the
    /// plane is in use.
    pub present: usize,
    pub set_stride: usize,
    pub plane_stride: usize,
    /// `qword [player+records]`: the plane records, `planes` per set.
    pub records: usize,
    pub planes: usize,
    /// `qword [player+handle]`: the Bink handle the decode calls pass in
    /// `rcx` (`mov rcx, [rsi+50h]` before each of them).
    pub handle: usize,
}

/// One ready set: its index, the handle and the planes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Ready {
    pub set: usize,
    pub handle: u64,
    pub planes: Planes,
}

/// Planes per set the ready call reads at most (Y, cR, cB, A, H).
pub const MAX_PLANES: usize = 5;

/// The planes of a ready set, `(present, record)`, first `planes` used.
pub type Planes = [(bool, usize); MAX_PLANES];

static FACTS: OnceLock<ReadyFacts> = OnceLock::new();

pub(super) fn set_ready(facts: ReadyFacts) {
    let _ = FACTS.set(facts);
}

/// The planes of one ready set: `(present, record)` per plane. Reads the
/// player's fields only. `None`: the engine's predicate says no frame.
///
/// # Safety
/// `player` is the engine's Bink player, readable through every row offset.
pub unsafe fn ready_planes(player: *const u8, facts: &ReadyFacts) -> Result<Option<Ready>, Refusal> {
    // SAFETY: by this function's contract.
    unsafe {
        let byte = |off: usize| player.add(off).read();
        let dword = |off: usize| player.add(off).cast::<i32>().read_unaligned();
        if byte(facts.busy) != 0 || byte(facts.state) != facts.ready_state {
            return Ok(None);
        }
        let (sets, set) = (dword(facts.sets), dword(facts.frame));
        if set < 0 || set >= sets {
            return Err(READY_SET);
        }
        let set = set as usize;
        let records = player.add(facts.records).cast::<usize>().read_unaligned() as *const usize;
        if facts.planes > MAX_PLANES {
            return Err(READY_SET);
        }
        let mut out: Planes = [(false, 0); MAX_PLANES];
        for (plane, slot) in out.iter_mut().enumerate().take(facts.planes) {
            let present = dword(facts.present + set * facts.set_stride + plane * facts.plane_stride) != 0;
            let record = if present && !records.is_null() { records.add(set * facts.planes + plane).read_unaligned() } else { 0 };
            *slot = (present, record);
        }
        let handle = player.add(facts.handle).cast::<u64>().read_unaligned();
        Ok(Some(Ready { set, handle, planes: out }))
    }
}

/// The plane's last copy value, for a stop (0 when it cannot be read).
fn last_copy(owner: &DeviceOwner, record: usize) -> u64 {
    if record == 0 {
        return 0;
    }
    // SAFETY: an engine texture record (the creators wrote its `+0x20`).
    let resource = unsafe { (record as *const u8).add(super::record::off::RESOURCE).cast::<usize>().read_unaligned() };
    let Some(key) = owner.keys().get(resource) else { return 0 };
    owner
        .book()
        .with(key, |host, _| match host {
            HostResource::Texture(t) => match t.cpu() {
                CpuSide::Plane(plane) => plane.last_copy(),
                _ => 0,
            },
            _ => 0,
        })
        .unwrap_or(0)
}

/// One copy for a present plane's record; answers the batch value.
fn copy_plane(owner: &DeviceOwner, record: usize) -> Result<u64, Refusal> {
    if record == 0 {
        return Err(READY_UNBOOKED);
    }
    // SAFETY: an engine texture record (the creators wrote its `+0x20`).
    let resource = unsafe { (record as *const u8).add(super::record::off::RESOURCE).cast::<usize>().read_unaligned() };
    let key = owner.keys().get(resource).ok_or(READY_UNBOOKED)?;
    let uploader = owner.backend().uploader();
    let value = owner.book().with_produced(key, |host, _| {
        let HostResource::Texture(texture) = host else { return Err(READY_NOT_PLANE) };
        let CpuSide::Plane(plane) = texture.cpu() else { return Err(READY_NOT_PLANE) };
        let value = plane.commit(uploader, texture)?;
        std::num::NonZeroU64::new(value).ok_or(READY_ZERO_FENCE).map(Some)
    })??;
    value.map(|v| v.get()).ok_or(READY_ZERO_FENCE)
}

/// What a ready call that refused knew, for its stop line.
#[derive(Default)]
struct Context {
    set: Option<usize>,
    plane: Option<usize>,
    frame_num: i64,
    copy: u64,
    completed: u64,
    readies_since: Option<u64>,
}

/// Replaces the engine's call: one copy per present plane of the decoded set,
/// then the batch is submitted at once (the decode gate waits on these copies
/// before the decoder may reuse the set: `super::plane_gate`).
pub extern "system" fn frame_ready(player: *const u8) {
    count!(READY_CALLS);
    let mut cx = Context::default();
    let outcome = (|| -> Result<usize, Refusal> {
        let facts = FACTS.get().ok_or(NOT_INSTALLED)?;
        if player.is_null() {
            return Err(READY_SET);
        }
        // SAFETY: the engine passes its player; the field is a row offset.
        cx.frame_num = i64::from(unsafe { player.add(facts.frame).cast::<i32>().read_unaligned() });
        // SAFETY: the engine passes its player.
        let Some(ready) = (unsafe { ready_planes(player, facts)? }) else { return Ok(0) };
        cx.set = Some(ready.set);
        cx.readies_since = super::plane_gate::readies_since(ready.handle, ready.set);
        count!(READY_SETS);
        let owner = device::owner().ok_or(DEVICE_MISSING)?;
        let uploader = owner.backend().uploader();
        // The mark runs on every advance, decoded or not: a set with no
        // decode since its last copy already sits in the texture.
        if !super::plane_gate::set_changed(ready.handle, ready.set)? {
            count!(READY_UNCHANGED);
            super::plane_gate::note_ready(ready.handle, ready.set, 0, uploader.executed(0))?;
            return Ok(0);
        }
        let mut copies = 0;
        let mut newest = 0;
        for (plane, (present, record)) in ready.planes.into_iter().enumerate() {
            if present {
                cx.plane = Some(plane);
                let value = copy_plane(owner, record).inspect_err(|_| {
                    cx.copy = last_copy(owner, record);
                    cx.completed = uploader.executed(cx.copy);
                })?;
                newest = newest.max(value);
                copies += 1;
            }
        }
        cx.plane = None;
        super::plane_gate::note_ready(ready.handle, ready.set, newest, uploader.executed(newest))?;
        // Submitted now, not at the next engine submission: the copy starts
        // as early as possible, so the decode gate rarely waits.
        uploader.submit_open()?;
        Ok(copies)
    })();
    match outcome {
        Ok(copies) => {
            let _copies = copies as u64;
            count!(READY_COPIES, _copies);
        }
        Err(refusal) => {
            count!(READY_REFUSED);
            let opt = |v: Option<usize>| v.map_or(-1, |v| v as i64);
            super::call_sites::stop_located(
                refusal,
                &[
                    ("player", Value::Hex(player as u64)),
                    ("set", Value::I(opt(cx.set))),
                    ("plane", Value::I(opt(cx.plane))),
                    ("frame_num", Value::I(cx.frame_num)),
                    ("copy_fence", Value::U(cx.copy)),
                    ("completed", Value::U(cx.completed)),
                    ("readies_since_set", Value::I(cx.readies_since.map_or(-1, |v| v as i64))),
                ],
            )
        }
    }
}
