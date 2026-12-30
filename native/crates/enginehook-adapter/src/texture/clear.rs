//! A target's optimized clear value, read at the create decision.
//!
//! The engine's own create (replaced by the seam) builds its
//! `D3D12_CLEAR_VALUE`: format = compact `+0x3F`; bind & 0x20 (RT, tested first)
//! copies 16 bytes, bind & 0x40 (DS) the float depth and the stencil byte, from
//! the record's state entry `E = [[state_table] + 8 * (slot - 1)]` (slot =
//! record `+0x12`) at `E + 0x84 + 96 * u16[E + 0x80]`.
//!
//! The seam reads the entry once and puts the value into the plan; the
//! backend passes it to the placed create, so the title's clears of that
//! value take the fast-clear path. A target with no value known at the
//! decision keeps `None` and is counted (`texture/target-clear-missing`).

use std::sync::atomic::{AtomicUsize, Ordering};

use enginehook_contract::plan::{ClearValue, TexturePlan};
use enginehook_contract::texture::{host_format, is_typeless};
use enginehook_d3d12::target_format;
use enginehook_telemetry::count;

use super::decode::bind;
use super::record::Record;

/// Offset of the subresource count `n` (u16) in a state entry.
const ENTRY_COUNT: usize = 0x80;
/// Offset of the per-context state array; the clear value follows its
/// `n * 96` bytes.
const ENTRY_STATES: usize = 0x84;
/// Bytes of state entries per subresource (12 contexts x 8 bytes).
const STATES_PER_SUBRESOURCE: usize = 96;

/// Address of the engine's state-table pointer (the site row's `state_table`
/// field), set once at install; 0 = not installed.
static STATE_TABLE: AtomicUsize = AtomicUsize::new(0);

/// Records the loaded address of the state-table pointer.
pub(super) fn set_state_table(address: usize) {
    STATE_TABLE.store(address, Ordering::Release);
}

/// Why a target has no clear value at its decision.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Missing {
    /// The record has no state slot (`+0x12 == 0`).
    NoSlot,
    /// The state table is not installed or the slot's entry is null.
    NoEntry,
    /// The engine's format is typeless and no typed view format is declared:
    /// D3D12 takes a clear value only in a typed format.
    Typeless,
    /// The engine's format has no host row.
    Format,
}

/// The 16 bytes at the clear value of the record's state entry.
///
/// # Safety
/// `table` is 0 or the address of the engine's state-table pointer; the
/// record's slot names an entry the engine built for it (it filled the
/// record before calling the create).
pub(super) unsafe fn read_entry(table: usize, slot: u16) -> Result<[u8; 16], Missing> {
    if slot == 0 {
        return Err(Missing::NoSlot);
    }
    if table == 0 {
        return Err(Missing::NoEntry);
    }
    // SAFETY: by this function's contract: the global holds the table base,
    // the table has an entry per slot (1-based).
    let entries = unsafe { (table as *const usize).read() };
    if entries == 0 {
        return Err(Missing::NoEntry);
    }
    // SAFETY: as above.
    let entry = unsafe { (entries as *const usize).add(usize::from(slot) - 1).read() };
    if entry == 0 {
        return Err(Missing::NoEntry);
    }
    // SAFETY: a target's entry is `96 n + 132` bytes rounded up with room for the
    // 16-byte clear value.
    unsafe {
        let n = usize::from(((entry + ENTRY_COUNT) as *const u16).read_unaligned());
        Ok(((entry + ENTRY_STATES + STATES_PER_SUBRESOURCE * n) as *const [u8; 16]).read_unaligned())
    }
}

/// The clear value of `record` from the entry's 16 bytes `raw`, in the
/// engine's order (RT before DS). `cast` is the plan's declared view format
/// (0 = none): the typed format for a typeless colour target. `None` for a
/// record that is no target. A colour target's format is the one its texture is
/// made in (`target_format::of`, as in the decode).
pub fn clear_value(record: &Record, raw: &[u8; 16], cast: u32) -> Option<Result<ClearValue, Missing>> {
    let word = |i: usize| u32::from_le_bytes([raw[4 * i], raw[4 * i + 1], raw[4 * i + 2], raw[4 * i + 3]]);
    let format = |view_format: u32| -> Result<u32, Missing> {
        let format = host_format(u32::from(record.format)).ok_or(Missing::Format)?;
        if !is_typeless(format) {
            return Ok(format);
        }
        (view_format != 0 && !is_typeless(view_format)).then_some(view_format).ok_or(Missing::Typeless)
    };
    if record.bind & bind::RT != 0 {
        return Some(format(cast).map(|format| ClearValue::Color { format: target_format::of(format), rgba: [word(0), word(1), word(2), word(3)] }));
    }
    if record.bind & bind::DS != 0 {
        return Some(format(0).map(|format| ClearValue::DepthStencil { format, depth: word(0), stencil: raw[4] }));
    }
    None
}

/// Sets `plan.clear` for a render or depth target from the engine's state
/// entry, or leaves `None` and counts why. Anything else is untouched.
///
/// # Safety
/// As [`read_entry`]: `record` is the record of the create in progress.
pub unsafe fn attach(record: &Record, plan: &mut TexturePlan) {
    if !(plan.flags.render_target || plan.flags.depth_stencil) {
        return;
    }
    // SAFETY: by this function's contract.
    let read = unsafe { read_entry(STATE_TABLE.load(Ordering::Acquire), record.state_slot) };
    let value = read.and_then(|raw| clear_value(record, &raw, plan.cast).unwrap_or(Err(Missing::NoEntry)));
    match value {
        Ok(value) => {
            count!(super::TARGET_CLEAR_KNOWN);
            plan.clear = Some(value);
        }
        Err(why) => {
            count!(super::TARGET_CLEAR_MISSING);
            enginehook_telemetry::once! {
                tracing::info!(?why, format = record.format, bind = record.bind, "texture: target created without a clear value");
            }
        }
    }
}
