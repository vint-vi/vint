//! The Bink decode gate.
//!
//! On the console the GPU sampled a decoded set in place and the engine has no
//! "set free again" decision of its own: the engine hands the decoder the next
//! set by calling `BinkDoFrameAsyncMulti` or `BinkDoFrame`. It fetches those
//! imports at five places, every reference to their IAT slots in the image:
//! three `call [IAT]` and two `mov reg, [IAT]` its loops then call through:
//! the catch-up loop (`r14`), which decodes every frame of a movie that
//! follows the cutscene clock, and the seek loop (`r15`). Natively the
//! consumer of a set is our copy into the GPU texture, so a decode start is
//! where the set is handed back to its writer: each fetch gets the gate
//! instead of the import, and the gate waits on the CPU until every copy
//! recorded from that player's planes has completed, then runs the import. The
//! copies are submitted at their ready call, so the wait is normally already
//! over (one completed-value read). Which set Bink decodes into next is Bink's
//! own choice and is not read: every outstanding copy of the player is waited,
//! never a guess of the next set.
//!
//! The gate also counts the player's decodes. The frame-ready mark runs on
//! every frame advance in state 9, decoded or not (on the console it only
//! flushes the cache). Those decodes are the only writers of the planes. So a
//! set whose last copy came after the player's latest decode holds the bytes
//! already copied: [`set_changed`] says so, and the ready mark skips the copy
//! instead of copying the same frame again.
//!
//! The state is per Bink handle (the decode calls' `rcx`, read by the ready
//! call from the player's row field): the decode count, the decode count at
//! each set's last copy, the newest copy value and, for the stop lines, the
//! ready count per set.

use std::sync::Mutex;
use std::sync::atomic::{AtomicUsize, Ordering};

use enginehook_contract::refusal::{Refusal, Value};
use enginehook_d3d12::fence::STALL_MS;
use enginehook_telemetry::count;

use super::{DEVICE_MISSING, NOT_INSTALLED};
use crate::device;

enginehook_telemetry::counters! {
    pub GATE_CALLS = "video/plane/decode-gate-calls";
    // Gate calls that found a copy not yet complete and waited for it.
    pub GATE_WAITS = "video/plane/decode-gate-waits";
}

/// Sets per player the stop bookkeeping holds (BINKFRAMEBUFFERS sets).
pub const MAX_SETS: usize = 8;
/// Entries kept before an idle player's one is taken over.
pub const KEPT_PLAYERS: usize = 8;

/// A ready set index past [`MAX_SETS`].
pub const GATE_SETS: Refusal = Refusal::new("video-plane-gate-sets");

#[derive(Clone, Copy)]
struct Player {
    handle: u64,
    /// Ready calls seen for this handle.
    readies: u64,
    /// Per set: `readies` at its last ready (0: never).
    last_ready: [u64; MAX_SETS],
    /// The newest copy value recorded from the player's planes.
    newest: u64,
    /// Decode starts the gate let through for this handle.
    decodes: u64,
    /// Per set: `decodes + 1` when it was last copied (0: never copied).
    copied_at: [u64; MAX_SETS],
}

impl Player {
    fn fresh(handle: u64) -> Self {
        Player { handle, readies: 0, last_ready: [0; MAX_SETS], newest: 0, decodes: 0, copied_at: [0; MAX_SETS] }
    }
}

static PLAYERS: Mutex<Vec<Player>> = Mutex::new(Vec::new());

fn players() -> std::sync::MutexGuard<'static, Vec<Player>> {
    PLAYERS.lock().unwrap_or_else(|p| p.into_inner())
}

/// Ready calls since `set`'s previous ready on `handle` (`None`: first).
pub fn readies_since(handle: u64, set: usize) -> Option<u64> {
    let players = players();
    let p = players.iter().find(|p| p.handle == handle)?;
    let last = *p.last_ready.get(set)?;
    (last != 0).then(|| p.readies - last)
}

/// The entry of `handle`. Past [`KEPT_PLAYERS`] a new player takes the entry
/// of one with nothing in flight (`completed`), else the table grows: it
/// holds [`KEPT_PLAYERS`] entries or as many as were in flight at once.
fn entry(players: &mut Vec<Player>, handle: u64, completed: u64) -> usize {
    if let Some(at) = players.iter().position(|p| p.handle == handle) {
        return at;
    }
    if players.len() >= KEPT_PLAYERS
        && let Some(idle) = players.iter().position(|p| p.newest <= completed)
    {
        players[idle] = Player::fresh(handle);
        return idle;
    }
    players.push(Player::fresh(handle));
    players.len() - 1
}

/// Whether `set` of `handle` may hold bytes not yet copied: never copied, or
/// a decode started since its last copy.
pub fn set_changed(handle: u64, set: usize) -> Result<bool, Refusal> {
    if set >= MAX_SETS {
        return Err(GATE_SETS);
    }
    let players = players();
    Ok(players.iter().find(|p| p.handle == handle).is_none_or(|p| p.copied_at[set] != p.decodes + 1))
}

/// Books a ready of `set` on `handle`. `newest`: the copy recorded now (0:
/// the set was unchanged and not copied).
pub fn note_ready(handle: u64, set: usize, newest: u64, completed: u64) -> Result<(), Refusal> {
    if set >= MAX_SETS {
        return Err(GATE_SETS);
    }
    let mut players = players();
    let at = entry(&mut players, handle, completed);
    let p = &mut players[at];
    p.readies += 1;
    p.last_ready[set] = p.readies;
    if newest != 0 {
        p.newest = p.newest.max(newest);
        p.copied_at[set] = p.decodes + 1;
    }
    Ok(())
}

/// Books one decode start on `handle` (the gate, before the import runs).
pub(super) fn note_decode(handle: u64, completed: u64) {
    let mut players = players();
    let at = entry(&mut players, handle, completed);
    players[at].decodes += 1;
}

/// The newest copy recorded from `handle`'s planes (0: none).
pub fn newest_copy(handle: u64) -> u64 {
    players().iter().find(|p| p.handle == handle).map_or(0, |p| p.newest)
}

/// The IAT slots of the two decode imports, from the verified rows.
static ASYNC_MULTI: AtomicUsize = AtomicUsize::new(0);
static DO_FRAME: AtomicUsize = AtomicUsize::new(0);

/// Which import a gate row calls.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Decode {
    AsyncMulti,
    DoFrame,
}

pub(super) fn set_import(which: Decode, slot: usize) {
    match which {
        Decode::AsyncMulti => ASYNC_MULTI.store(slot, Ordering::Release),
        Decode::DoFrame => DO_FRAME.store(slot, Ordering::Release),
    }
}

impl Decode {
    /// The gate that stands in for this import.
    pub(super) fn hook(self) -> usize {
        match self {
            Decode::AsyncMulti => decode_gate_async_multi as *const () as usize,
            Decode::DoFrame => decode_gate_do_frame as *const () as usize,
        }
    }
}

/// The rows that load the import into a register.
pub const LOAD_SITES: usize = 2;

/// How the title fetches the import at a gate row.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Fetch {
    /// `call qword ptr [rip+disp32]`.
    Call,
    /// `mov reg, qword ptr [rip+disp32]`: a loop calls `reg` later.
    Load(LoadReg),
}

/// The register of a [`Fetch::Load`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LoadReg {
    R14,
    R15,
}

impl LoadReg {
    /// `mov reg, hook; ret`: what the load's call stub runs. It writes no
    /// other register and no flag, as the load it replaces.
    pub(super) fn load(self, hook: usize) -> [u8; 11] {
        let mut stub = [0u8; 11];
        stub[0] = 0x49;
        stub[1] = match self {
            LoadReg::R14 => 0xBE,
            LoadReg::R15 => 0xBF,
        };
        stub[2..10].copy_from_slice(&(hook as u64).to_le_bytes());
        stub[10] = 0xC3;
        stub
    }
}

/// A gate row: the instruction `bytes` at `rva` must be one of the
/// [`Fetch`] forms and its displacement must reach the slot `import_rva`.
/// `call` is the row's import name.
pub(super) fn decode_row(rva: usize, bytes: &[u8], import_rva: usize, call: Option<&str>) -> Option<(Decode, Fetch)> {
    let (fetch, disp) = match *bytes {
        [0xFF, 0x15, a, b, c, d] => (Fetch::Call, [a, b, c, d]),
        [0x4C, 0x8B, 0x35, a, b, c, d] => (Fetch::Load(LoadReg::R14), [a, b, c, d]),
        [0x4C, 0x8B, 0x3D, a, b, c, d] => (Fetch::Load(LoadReg::R15), [a, b, c, d]),
        _ => return None,
    };
    if (rva + bytes.len()) as i64 + i64::from(i32::from_le_bytes(disp)) != import_rva as i64 {
        return None;
    }
    let which = match call? {
        "async-multi" => Decode::AsyncMulti,
        "do-frame" => Decode::DoFrame,
        _ => return None,
    };
    Some((which, fetch))
}

type Import = extern "system" fn(u64, u64, u64, u64) -> u64;

fn gate(slot: &AtomicUsize, handle: u64, rdx: u64, r8: u64, r9: u64) -> u64 {
    count!(GATE_CALLS);
    let outcome = (|| -> Result<Import, Refusal> {
        let slot = slot.load(Ordering::Acquire);
        if slot == 0 {
            return Err(NOT_INSTALLED);
        }
        let uploader = device::owner().ok_or(DEVICE_MISSING)?.backend().uploader();
        let value = newest_copy(handle);
        if value != 0 && uploader.executed(value) < value {
            count!(GATE_WAITS);
            uploader.wait_executed(value, STALL_MS)?;
        }
        note_decode(handle, uploader.executed(value));
        // SAFETY: the IAT slot of the row's import, verified against the
        // call's displacement at install; the loader bound it.
        let import = unsafe { (slot as *const usize).read() };
        if import == 0 {
            return Err(NOT_INSTALLED);
        }
        // SAFETY: the bound Bink import; up to four register arguments,
        // forwarded unchanged (both imports take at most three).
        Ok(unsafe { std::mem::transmute::<usize, Import>(import) })
    })();
    match outcome {
        Ok(import) => import(handle, rdx, r8, r9),
        Err(refusal) => super::call_sites::stop_located(
            refusal,
            &[("handle", Value::Hex(handle)), ("copy_fence", Value::U(newest_copy(handle)))],
        ),
    }
}

/// Stands in for `BinkDoFrameAsyncMulti` in the frame advance.
pub extern "system" fn decode_gate_async_multi(handle: u64, rdx: u64, r8: u64, r9: u64) -> u64 {
    gate(&ASYNC_MULTI, handle, rdx, r8, r9)
}

/// Stands in for `BinkDoFrame` in the frame advance.
pub extern "system" fn decode_gate_do_frame(handle: u64, rdx: u64, r8: u64, r9: u64) -> u64 {
    gate(&DO_FRAME, handle, rdx, r8, r9)
}
