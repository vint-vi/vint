//! The seam's rows decoded once into its plan: where the update, the request
//! and the boot graph's global are, the manager's layout, and where the title
//! keeps the draw distance outside its settings.

use enginehook_contract::refusal::Refusal;
use enginehook_seam::call_target;
use enginehook_seam::sitetable::SiteEntry;
use enginehook_settings::knobs::{self, KNOB_COUNT, KNOBS, Store};

use super::{BAD_ROW, SEAM};

/// The manager's layout as the update row's fields give it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Layout {
    /// The current settings wrapper in the manager.
    pub current: usize,
    /// The collection in a wrapper.
    pub collection: usize,
    /// A wrapper's size.
    pub wrapper_len: usize,
    /// The manager's "request queued" byte (+0xF40 waits).
    pub apply_flag: usize,
    /// The manager's "parked for the frame reset" byte (+0x1638 waits).
    pub deferred_flag: usize,
}

/// Everything the install needs.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Plan<'a> {
    pub update_rva: usize,
    pub update_bytes: &'a [u8],
    pub request_rva: usize,
    pub request_bytes: &'a [u8],
    pub clear_rva: usize,
    pub clear_bytes: &'a [u8],
    /// The entry of the title's boot-graph end, detoured.
    pub graph_end_rva: usize,
    pub graph_end_bytes: &'a [u8],
    /// The title's request diff (which members need the frame reset),
    /// compared only: the knob table's `deferred` marks are its facts.
    pub diff_rva: usize,
    pub diff_bytes: &'a [u8],
    /// The boot graph's global, from the clear's rip-relative operand.
    pub boot_graph_rva: usize,
    pub world: WorldScale<'a>,
    pub layout: Layout,
}

/// The draw distance outside the settings: one global of the title. Its
/// settings apply copies the member there, and its world start puts 1.0 back.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct WorldScale<'a> {
    /// The one call of the title's distance start, redirected.
    pub call_rva: usize,
    pub call_bytes: &'a [u8; 5],
    /// The function that call names.
    pub start_rva: usize,
    /// The start's store of 1.0 and the apply's store of the member, both
    /// compared only.
    pub start_store: (usize, &'a [u8]),
    pub apply_store: (usize, &'a [u8]),
    /// The global both stores write (`f32`).
    pub scale_rva: usize,
}

/// `mov qword [rip+disp32], 0` (`48 C7 05 disp32 00000000`): the global's
/// RVA.
pub fn clear_target(rva: usize, bytes: &[u8]) -> Option<usize> {
    let [0x48, 0xC7, 0x05, d0, d1, d2, d3, 0, 0, 0, 0] = *bytes else { return None };
    let disp = i64::from(i32::from_le_bytes([d0, d1, d2, d3]));
    usize::try_from(rva as i64 + bytes.len() as i64 + disp).ok()
}

/// What `rip`-relative `disp` names for an instruction ending at `end`.
fn rip_target(end: usize, disp: [u8; 4]) -> Option<usize> {
    usize::try_from(i64::try_from(end).ok()? + i64::from(i32::from_le_bytes(disp))).ok()
}

/// `vbroadcastss xmm0, [rip+one]; vmovups [rip+disp], xmm0`: the global that
/// takes the start's value.
pub fn start_store_target(rva: usize, bytes: &[u8]) -> Option<usize> {
    let [0xC4, 0xE2, 0x79, 0x18, 0x05, _, _, _, _, 0xC5, 0xF8, 0x11, 0x05, disp @ ..] = bytes else { return None };
    rip_target(rva + bytes.len(), disp.try_into().ok()?)
}

/// `vmovss xmm0, [rsi+member]; vmovss [rip+disp], xmm0`: the member's offset in
/// the collection and the global that takes it.
pub fn apply_store_target(rva: usize, bytes: &[u8]) -> Option<(u32, usize)> {
    let [0xC5, 0xFA, 0x10, 0x86, m0, m1, m2, m3, 0xC5, 0xFA, 0x11, 0x05, disp @ ..] = bytes else { return None };
    Some((u32::from_le_bytes([*m0, *m1, *m2, *m3]), rip_target(rva + bytes.len(), disp.try_into().ok()?)?))
}

/// The draw distance the user chose, as the member's raw value; `None`: it is
/// left to the title.
pub fn chosen_scale(choices: &[Option<u8>; KNOB_COUNT]) -> Option<u32> {
    let index = knobs::by_key(knobs::DRAW_DISTANCE)?;
    KNOBS[index].kind.bits(choices[index]?)
}

type Row<'a> = (usize, &'a SiteEntry);

/// The world's rows: the call names a function, and the start and the apply
/// write one and the same global, the apply from the draw distance's member.
fn world_scale<'a>(call: Row<'a>, start: Row<'a>, apply: Row<'a>) -> Option<WorldScale<'a>> {
    let scale_rva = start_store_target(start.0, &start.1.bytes)?;
    let (member, applied) = apply_store_target(apply.0, &apply.1.bytes)?;
    let knob = &KNOBS[knobs::by_key(knobs::DRAW_DISTANCE)?];
    if applied != scale_rva || member != knob.offset || !scale_rva.is_multiple_of(4) {
        return None;
    }
    Some(WorldScale {
        call_rva: call.0,
        call_bytes: call.1.bytes.as_slice().try_into().ok()?,
        start_rva: call_target(call.0, &call.1.bytes)?,
        start_store: (start.0, &start.1.bytes),
        apply_store: (apply.0, &apply.1.bytes),
        scale_rva,
    })
}

fn int(entry: &SiteEntry, key: &str) -> Result<usize, Refusal> {
    entry.fields.get(key).and_then(|f| f.as_int()).and_then(|v| usize::try_from(v).ok()).ok_or(BAD_ROW)
}

/// The displaced entry of the update and of the boot-graph end, the same
/// in both: `push rsi; sub rsp, 20h`.
pub const UPDATE_ENTRY: [u8; 5] = [0x56, 0x48, 0x83, 0xEC, 0x20];

/// The plan from the seam's rows (exactly one of each form).
pub fn plan<'a>(rows: &[&'a SiteEntry]) -> Result<Plan<'a>, Refusal> {
    let mut update = None;
    let mut request = None;
    let mut clear = None;
    let mut diff = None;
    let mut graph_end = None;
    let (mut world_call, mut start_store, mut apply_store) = (None, None, None);
    for entry in rows {
        entry.verify().map_err(|_| BAD_ROW)?;
        if entry.seam != SEAM {
            return Err(BAD_ROW);
        }
        let rva = entry.rva.and_then(|rva| usize::try_from(rva).ok()).ok_or(BAD_ROW)?;
        let slot = match entry.fields.get("form").and_then(|f| f.as_str()) {
            Some("update-detour") => &mut update,
            Some("request-entry") => &mut request,
            Some("boot-graph-clear") => &mut clear,
            Some("reset-diff") => &mut diff,
            Some("boot-graph-end-detour") => &mut graph_end,
            Some("world-start-call") => &mut world_call,
            Some("world-start-store") => &mut start_store,
            Some("apply-store") => &mut apply_store,
            _ => return Err(BAD_ROW),
        };
        if slot.replace((rva, *entry)).is_some() {
            return Err(BAD_ROW);
        }
    }
    let ((update_rva, update), (request_rva, request), (clear_rva, clear), (diff_rva, diff)) =
        (update.ok_or(BAD_ROW)?, request.ok_or(BAD_ROW)?, clear.ok_or(BAD_ROW)?, diff.ok_or(BAD_ROW)?);
    let (graph_end_rva, graph_end) = graph_end.ok_or(BAD_ROW)?;
    let world = world_scale(world_call.ok_or(BAD_ROW)?, start_store.ok_or(BAD_ROW)?, apply_store.ok_or(BAD_ROW)?)
        .ok_or(BAD_ROW)?;
    if update.bytes != UPDATE_ENTRY || graph_end.bytes != UPDATE_ENTRY {
        return Err(BAD_ROW);
    }
    let layout = Layout {
        current: int(update, "current")?,
        collection: int(update, "collection")?,
        wrapper_len: int(update, "wrapper_len")?,
        apply_flag: int(update, "apply_flag")?,
        deferred_flag: int(update, "deferred_flag")?,
    };
    // The collection's members must lie inside a wrapper, and the wrapper
    // and both flags inside the manager after the current wrapper.
    let last_level = KNOBS.iter().filter_map(|k| Some(k.span()?.end)).max().unwrap_or(0);
    if layout.collection + last_level > layout.wrapper_len
        || layout.apply_flag < layout.current + layout.wrapper_len
        || layout.deferred_flag < layout.current + layout.wrapper_len
    {
        return Err(BAD_ROW);
    }
    let boot_graph_rva = clear_target(clear_rva, &clear.bytes).ok_or(BAD_ROW)?;
    Ok(Plan {
        update_rva,
        update_bytes: &update.bytes,
        request_rva,
        request_bytes: &request.bytes,
        clear_rva,
        clear_bytes: &clear.bytes,
        graph_end_rva,
        graph_end_bytes: &graph_end.bytes,
        diff_rva,
        diff_bytes: &diff.bytes,
        boot_graph_rva,
        world,
        layout,
    })
}

/// Why the manager cannot take a request now.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Held {
    /// The title's boot graph has not ended (its end not returned, or its
    /// global still set).
    Booting,
    /// A request is queued for the title's next update (`+0x2488`).
    Queued,
    /// A request is parked for the title's frame reset (`+0x248B`): the
    /// render thread's frame applies it and clears the byte.
    FrameReset,
}

impl Held {
    /// The menu's line for it.
    pub const fn text(self) -> &'static str {
        match self {
            Held::Booting => "Waiting for the game to finish loading",
            Held::Queued => "Waiting for the game's settings update",
            Held::FrameReset => "Waiting for the game's frame reset",
        }
    }
}

/// Whether the manager can take a request now: neither of its own requests
/// waits, and the title's boot graph has run (its end returned, global
/// clear). The boot comes first (nothing else is meaningful before it),
/// then a parked reset, then a queued update.
pub fn gate(apply_flag: u8, deferred_flag: u8, graph_ended: bool, graph_now: usize) -> Result<(), Held> {
    if !graph_ended || graph_now != 0 {
        Err(Held::Booting)
    } else if deferred_flag != 0 {
        Err(Held::FrameReset)
    } else if apply_flag != 0 {
        Err(Held::Queued)
    } else {
        Ok(())
    }
}

/// The copy of `current` with `stores` put into its collection at
/// `collection` (each `width` bytes, little-endian). A store outside the
/// copy or of another width is refused.
pub fn request_copy(current: &[u8], collection: usize, stores: &[Store]) -> Option<Vec<u64>> {
    let mut words = vec![0u64; current.len().div_ceil(8)];
    // SAFETY: `words` holds at least `current.len()` bytes.
    let bytes = unsafe { std::slice::from_raw_parts_mut(words.as_mut_ptr().cast::<u8>(), current.len()) };
    bytes.copy_from_slice(current);
    for store in stores {
        let width = usize::from(store.width);
        if width != 1 && width != 4 {
            return None;
        }
        let at = collection.checked_add(store.offset as usize)?;
        bytes.get_mut(at..at.checked_add(width)?)?.copy_from_slice(&store.value.to_le_bytes()[..width]);
    }
    Some(words)
}
