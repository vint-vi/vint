use super::*;

/// The refusal name an unported slot answers, by the byte offset. `None` for a slot the object base leaves as the generic `E_NOTIMPL`
/// and for every ported slot (whose argument refusals carry their own shape,
/// [`refuse_shape`]).
pub(super) fn refusal_name(offset: usize) -> Option<&'static str> {
    Some(match offset {
        console_slot::COPY_MEMORY_TO_MEMORY_X => "copy-memory-unported",
        console_slot::DRIVER_HINT_X => "driver-hint-unported",
        console_slot::RESET | console_slot::RESET_X => "reset-frame-list",
        console_slot::COPY_TEXTURE_REGION => "copy-texture-unported",
        console_slot::SLOT_4A0 => "allocate-unported",
        console_slot::SET_COMPUTE_ROOT_UNORDERED_ACCESS_VIEW
        | console_slot::SET_GRAPHICS_ROOT_UNORDERED_ACCESS_VIEW => "root-uav-count-unported",
        _ => return None,
    })
}

/// Faults the list of `this`, so nothing further records and it cannot be
/// executed. A null `this` only reaches this from a test.
pub(super) fn fault(this: This) {
    if let Some(list) = this_ref(this) {
        list.faulted.store(true, Ordering::Release);
    }
}

/// One unported list slot the title reached: the list is faulted and the run
/// stops at the slot by the slot's own name, through the census and
/// [`enginehook_contract::refusal::stop`]. The title ignores the `HRESULT` of
/// these slots, so no refusal answers and continues. The `HRESULT` type is the
/// slot's signature only: nothing is returned.
pub(super) fn refuse(this: This, offset: usize) -> HRESULT {
    fault(this);
    let shape = refusal_name(offset).unwrap_or("console-slot-unported");
    SLOT_REFUSALS.refuse(|| {
        let frames = enginehook_seam::stack::title_chain_here(10);
        format!("slot={offset:#x} shape={shape} title_frames={frames}")
    });
    object::E_NOTIMPL
}

/// [`refuse`] with the slot's arguments in the stop, so the log alone names
/// what the title asked for.
pub(super) fn refuse_with(this: This, offset: usize, detail: &str) -> HRESULT {
    fault(this);
    let shape = refusal_name(offset).unwrap_or("console-slot-unported");
    SLOT_REFUSALS.refuse(|| {
        let frames = enginehook_seam::stack::title_chain_here(10);
        format!("slot={offset:#x} shape={shape} {detail} title_frames={frames}")
    });
    object::E_NOTIMPL
}

/// A bottom-of-pipe value write the host cannot take: stopped under `shape`
/// with every argument the title passed, so the stop names the destination
/// and the mode from the log alone.
pub(super) fn refuse_write(this: This, offset: usize, shape: &str, write: ValueWrite) -> HRESULT {
    fault(this);
    SLOT_REFUSALS.refuse(|| {
        format!(
            "slot={offset:#x} shape={shape} address={:#x} value={:#x} flush={:#x} flags={:#x}",
            write.address, write.value, write.flush, write.flags
        )
    });
    object::E_NOTIMPL
}

/// The arguments of `Write32/64BitValueBottomOfPipeX(address, value, flush,
/// flags)` (SDK prototype; `r8d`/`r9d`/stack after `this`, `rdx`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct ValueWrite {
    pub address: u64,
    pub value: u64,
    pub flush: u32,
    pub flags: u32,
}

/// A recording call on a list that cannot record (faulted, its native list
/// not open, or no native list): faulted and stopped at the slot as
/// `console-list-not-recording`, never a silent `E_INVALIDARG` the title
/// ignores and records past.
#[cold]
#[inline(never)]
pub(super) fn refuse_not_recording(this: This) -> HRESULT {
    fault(this);
    NOT_RECORDING.refuse(|| "shape=console-list-not-recording".to_string());
    E_INVALIDARG
}

/// A ported slot whose arguments name a shape the native call cannot take
/// (a foreign object, a handle outside its heap, an unknown enum value). It is
/// a draw-path refusal under `shape`: the list is faulted and the census stops
/// the product build, because a bind or a record the host dropped would let
/// the title draw from whatever state the list still holds.
#[cold]
#[inline(never)]
pub(super) fn refuse_shape(this: This, offset: usize, shape: &str) -> HRESULT {
    fault(this);
    DRAW_REFUSALS.refuse(|| format!("slot={offset:#x} shape={shape}"));
    object::E_NOTIMPL
}

/// The D3D12 group limit per dimension of a `Dispatch` and
/// `DispatchMesh` (`D3D12_CS_DISPATCH_MAX_THREAD_GROUPS_PER_DIMENSION`).
pub(super) const MAX_GROUPS_PER_DIMENSION: u32 = 65_535;

/// The most groups in x a direct `Dispatch` records. The console's counts are
/// 32 bits and the title asks for 230,400 at 5120x2880 and 518,400 at
/// 7680x4320, over the 65,535 D3D12 names. That the card runs them as the
/// console does is what `the_card_runs_every_group_of_a_wide_dispatch` tests,
/// to this count and on both queue kinds.
pub(super) const MAX_WIDE_GROUPS: u32 = 1 << 20;

/// The D3D12 limit on `x * y * z` of a `DispatchMesh`.
pub(super) const MAX_MESH_GROUPS: u64 = 1 << 22;

/// Whether a group count is past the per-dimension limit: one `or` per
/// dimension and one compare (the limit is `2^16 - 1`, so a count is over it
/// exactly when it has a bit at 16 or above).
#[inline(always)]
pub(super) const fn groups_over_limit(x: u32, y: u32, z: u32) -> bool {
    (x | y | z) > MAX_GROUPS_PER_DIMENSION
}

/// Whether a compute dispatch over the per-dimension limit is wide in x
/// alone, up to [`MAX_WIDE_GROUPS`]. Asked only after [`groups_over_limit`].
#[inline(always)]
pub(super) const fn wide_in_x(x: u32, y: u32, z: u32) -> bool {
    x <= MAX_WIDE_GROUPS && !groups_over_limit(0, y, z)
}

/// [`groups_over_limit`] plus the mesh total.
#[inline(always)]
pub(super) const fn mesh_groups_over_limit(x: u32, y: u32, z: u32) -> bool {
    groups_over_limit(x, y, z) || x as u64 * y as u64 * z as u64 > MAX_MESH_GROUPS
}

/// A direct dispatch past the group limits: what the host call would do is
/// not known, so the list is faulted and the run stops under
/// `dispatch-groups-over-limit` with the counts.
#[cold]
#[inline(never)]
pub(super) fn refuse_groups(this: This, offset: usize, [x, y, z]: [u32; 3]) -> HRESULT {
    fault(this);
    DRAW_REFUSALS.refuse(|| groups_fields(offset, [x, y, z]));
    object::E_NOTIMPL
}

/// The fields of the `dispatch-groups-over-limit` stop.
pub(super) fn groups_fields(offset: usize, [x, y, z]: [u32; 3]) -> String {
    format!("slot={offset:#x} shape=dispatch-groups-over-limit x={x} y={y} z={z}")
}

/// A table bind whose engine handle has no host mapping: [`refuse_shape`]
/// under the mapping's own name.
#[cold]
#[inline(never)]
pub(super) fn refuse_table(this: This, offset: usize, shape: &str) -> HRESULT {
    refuse_shape(this, offset, shape)
}

/// The census of unported-slot stops.
pub fn slot_refusals() -> u64 {
    SLOT_REFUSALS.count()
}

/// The census of draw-path refusals: every use, strict or not.
pub fn draw_refusals() -> u64 {
    DRAW_REFUSALS.count()
}

/// The census of untrusted kind words at `+0x10`.
pub fn kind_faults() -> u64 {
    KIND_FAULTS.count()
}

/// The census of retirements attempted without the frame fence.
pub fn retirement_refusals() -> u64 {
    RETIRE_REFUSALS.count()
}

/// The census of creation-time Xbox sync hints answered as a no-op.
pub fn sync_noops() -> u64 {
    SYNC_NOOPS.count()
}

/// The census of index-buffer unbinds (null views).
pub fn index_unbinds() -> u64 {
    INDEX_UNBINDS.count()
}

/// The census of recording-list sync hints answered as cache maintenance.
pub fn sync_cache_maintenance() -> u64 {
    SYNC_CACHE_MAINTENANCE.count()
}

/// The census of recording calls that reached the other list kind.
pub fn wrong_kind_calls() -> u64 {
    WRONG_KIND.count()
}
