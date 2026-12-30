use super::*;

/// The one table every console device answers with: the slots this file
/// implements, the anchored-but-unported ones as named stops, and the object
/// base's `E_NOTIMPL` for the slots no note anchors.
pub static TABLE: Table<DEVICE_SLOTS> = Table(console_table());

/// The device table's request counters. The domain is the set of slots this
/// table installs (the anchored census): every installed slot counts one
/// request and exactly one outcome, so `requests = applied + refused` holds and
/// [`installed_slots`] names the domain. A slot no note anchors keeps the
/// object base's `E_NOTIMPL` and is outside the domain.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct SlotStats {
    /// Installed slots reached.
    pub requests: u64,
    /// Slots that created the host object and answered it.
    pub applied: u64,
    /// Slots that answered a named refusal (never a soft answer). Most stop;
    /// the documented frame-statistics failure is the one tolerated refusal.
    pub refused: u64,
}

impl SlotStats {
    /// Whether the counter equation holds: every request has one outcome.
    pub const fn balanced(&self) -> bool {
        self.requests == self.applied + self.refused
    }
}

/// One slot's outcome.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Outcome {
    /// The host object was created and answered.
    Applied,
    /// The slot stopped with its named refusal.
    Refused,
}

// The slot counters. The performance build counts through the telemetry
// counters, which compile to nothing unless a measuring build enables them:
// a descriptor write is a per-bind path and pays no global atomic.
#[cfg(not(test))]
mod slots {
    enginehook_telemetry::counters! {
        pub SLOT_APPLIED = "console/device/slot-applied";
        pub SLOT_REFUSED = "console/device/slot-refused";
    }
}
#[cfg(not(test))]
pub use slots::COUNTERS as SLOT_COUNTERS;

/// The test build keeps one relaxed atomic per outcome so the equation
/// `requests = applied + refused` is asserted exactly, in every concurrent
/// reading.
#[cfg(test)]
static APPLIED: AtomicU64 = AtomicU64::new(0);
#[cfg(test)]
static REFUSED: AtomicU64 = AtomicU64::new(0);

/// Counts one request by its one outcome.
#[inline]
fn count(outcome: Outcome) {
    #[cfg(test)]
    match outcome {
        Outcome::Applied => APPLIED.fetch_add(1, Ordering::Relaxed),
        Outcome::Refused => REFUSED.fetch_add(1, Ordering::Relaxed),
    };
    #[cfg(not(test))]
    match outcome {
        // Every descriptor create and copy answers here: a hot counter.
        Outcome::Applied => enginehook_telemetry::count_hot!(slots::SLOT_APPLIED),
        Outcome::Refused => enginehook_telemetry::count!(slots::SLOT_REFUSED),
    }
}

/// Counts one request that stopped with a named refusal.
pub(super) fn count_refused() {
    count(Outcome::Refused);
}

/// Counts one request that created and answered the host object.
pub(super) fn count_applied() {
    count(Outcome::Applied);
}

/// The device table's counters (test builds; a measuring build reads the
/// telemetry counters instead).
#[cfg(test)]
pub fn slot_stats() -> SlotStats {
    let applied = APPLIED.load(Ordering::Relaxed);
    let refused = REFUSED.load(Ordering::Relaxed);
    SlotStats {
        requests: applied + refused,
        applied,
        refused,
    }
}

/// How many device slots this table installs: the counter domain. A slot the
/// table leaves as the object base's `E_NOTIMPL` is a slot no note anchors and
/// is not counted.
pub fn installed_slots() -> usize {
    let base: [*const (); DEVICE_SLOTS] = object::missing_table::<0, DEVICE_SLOTS>();
    (0..DEVICE_SLOTS)
        .filter(|index| TABLE.0[*index] != base[*index])
        .count()
}

/// The named stop for one device slot, with its slot.
#[cold]
#[inline(never)]
#[track_caller]
pub(super) fn stop_slot(offset: usize) -> ! {
    let shape = refusal_name(offset).unwrap_or("unaccounted-device-slot");
    count_refused();
    stop_with(shape, &[("slot", Value::Hex(offset as u64))])
}

/// The typed `this` of a slot, or `None` for a null pointer.
pub(super) fn this_ref(this: This) -> Option<&'static ConsoleDevice> {
    // SAFETY: every slot answers with the box `create` published, which lives
    // until its final release.
    unsafe { this.cast::<ConsoleDevice>().as_ref() }
}

/// The list kind a `CreateCommandListX` descriptor names, or the named refusal
/// for a kind this crate cannot build.
///
/// The descriptor's `Type` is `0` (direct) or `2` (compute), the same two types
/// the slot-`0x48` allocator takes; every other value names an unknown shape.
/// The descriptor must also match the allocator it adopts
/// ([`allocator_list_kind`]): the kind is the allocator's, and a mismatch is
/// [`allocator_kind_mismatch`]'s named stop.
pub fn list_shape(type_field: u32) -> Result<ListKind> {
    ListKind::from_console(type_field).ok_or(Error::Unsupported {
        step: Step::CommandListCreation,
        shape: "list-kind",
    })
}

/// `D3D12XBOX_COMMAND_LIST_DESC.Flags` of the frame lists: one list per
/// allocator, reopened by the frame lane.
pub const LIST_FLAGS_FRAME: u32 = 2;

/// `D3D12XBOX_COMMAND_LIST_DESC.Flags` of the pool lists: many lists created
/// on one allocator the title then releases.
pub const LIST_FLAGS_POOL: u32 = 6;

/// The one decode of a `CreateCommandListX` descriptor.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ListPlan {
    /// A frame list: adopts the title's allocator, registered with the queue.
    Frame(ListKind),
    /// A pool list: `CreateCommandList1`, born closed, no allocator.
    Pool(ListKind),
}

/// Decodes the descriptor's `Type` and `Flags` once. An unknown type is
/// `list-kind`, any flags other than 2 or 6 is `list-flags`.
pub fn list_plan(desc: &CommandListDesc) -> Result<ListPlan> {
    let kind = list_shape(desc.list_type)?;
    match desc.flags {
        LIST_FLAGS_FRAME => Ok(ListPlan::Frame(kind)),
        LIST_FLAGS_POOL => Ok(ListPlan::Pool(kind)),
        _ => Err(unsupported(Step::CommandListCreation, "list-flags")),
    }
}

/// The kind of the slot-`0x48` allocator a list adopts, read from the published
/// type: `0` direct, `2` compute.
///
/// The descriptor's type is only a match check; the allocator is the object the
/// list records into, so its published type is the deciding fact. A type
/// outside the title's two is the named `allocator-type` stop, the same name
/// the allocator slot uses for an unknown type.
pub fn allocator_list_kind(published_type: u32) -> Result<ListKind> {
    ListKind::from_console(published_type).ok_or(unsupported(
        Step::CommandListCreation,
        "allocator-type",
    ))
}

/// The stop name shared by the descriptor/allocator mismatch: the title's five
/// descriptors and five allocators are created as pairs, so a list whose
/// descriptor names a different type than its allocator is a shape this slot
/// refuses rather than a host create.
pub const ALLOCATOR_KIND_MISMATCH: &str = "console-list-allocator-kind";

/// The `CreateCommandAllocator(type, iid, out)` decision, device-free: the
/// type is the title's `0` (direct) or `2` (compute), the IID is
/// [`ALLOCATOR_IID`], and `out` has somewhere to publish the pointer.
///
/// The checks run before the device or any host call. An unknown type, a
/// different IID and a null out are named refusals; the slot never invents an
/// allocator for them.
pub(super) fn allocator_shape(list_type: u32, iid: *const Iid, out: *mut This) -> Result<()> {
    if !matches!(list_type, 0 | 2) {
        return Err(unsupported(Step::AllocatorCreation, "allocator-type"));
    }
    match unsafe { iid.as_ref() } {
        Some(value) if *value == ALLOCATOR_IID => {}
        _ => return Err(unsupported(Step::AllocatorCreation, "allocator-iid")),
    }
    if out.is_null() {
        return Err(unsupported(Step::AllocatorCreation, "allocator-out"));
    }
    Ok(())
}

/// The second console list a published allocator is asked to back.
///
/// The title's ten allocator/list pairs are one list per allocator; a list resets its own
/// allocator at each frame begin, so a second list sharing one would reset it
/// after the first had recorded. Refused by name until the allocator's reset has
/// one frame-scoped owner.
pub const ALLOCATOR_TAKEN: &str = "console-list-allocator-taken";

/// The descriptor/allocator match decision, device-free: a `CreateCommandListX`
/// descriptor and the slot-`0x48` allocator it adopts must name the same type.
///
/// The kind is the allocator's ([`allocator_list_kind`]); the descriptor's type
/// is the match check. A mismatch is [`ALLOCATOR_KIND_MISMATCH`] before any host
/// create D3D12 would reject.
pub fn list_kind_matches(desc_type: u32, allocator_type: u32) -> Result<ListKind> {
    let kind = allocator_list_kind(allocator_type)?;
    if desc_type != allocator_type {
        return Err(unsupported(
            Step::CommandListCreation,
            ALLOCATOR_KIND_MISMATCH,
        ));
    }
    Ok(kind)
}

/// The queue shape a `CreateCommandQueue` descriptor names: every documented
/// field must be the title's own value. The wrapper has exactly one direct
/// queue and never creates a second, so an undocumented descriptor is refused
/// rather than partly honoured.
pub fn queue_shape(desc: &D3D12_COMMAND_QUEUE_DESC) -> Result<()> {
    if desc.Type != D3D12_COMMAND_LIST_TYPE_DIRECT {
        return Err(unsupported(Step::QueueCreation, "queue-kind"));
    }
    if desc.Priority != 0 {
        return Err(unsupported(Step::QueueCreation, "queue-priority"));
    }
    if desc.Flags.0 != 0 {
        return Err(unsupported(Step::QueueCreation, "queue-flags"));
    }
    if desc.NodeMask != 1 {
        return Err(unsupported(Step::QueueCreation, "queue-node-mask"));
    }
    Ok(())
}

/// The four async compute queues the title makes at slot `0x180`. A fifth is a
/// shape this object refuses by name.
pub const COMPUTE_QUEUES: usize = 4;

/// `D3D12XBOX_COMMAND_QUEUE_DESC`: the console queue descriptor at slot `0x180`
/// is 16 bytes `{Type, Flags, EngineOrPipeIndex, QueueIndex}`.
#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct CommandQueueDescX {
    pub list_type: u32,
    pub flags: u32,
    pub engine_or_pipe: u32,
    pub queue: u32,
}

const _: () = assert!(std::mem::size_of::<CommandQueueDescX>() == 16);

/// The four measured compute-pipe selectors, `(EngineOrPipeIndex, QueueIndex)`.
pub const X_QUEUES: [(u32, u32); COMPUTE_QUEUES] = [(1, 0), (2, 0), (3, 0), (0, 1)];

/// The shape a `CreateCommandQueueX` descriptor names.
///
/// `D3D12_COMMAND_LIST_TYPE` is DIRECT=0, BUNDLE=1, COMPUTE=2, COPY=3. The four
/// measured descriptors carry `Type=2`, so they are **async compute** queues,
/// not copy queues; the earlier `COPY` decode in the notes was wrong. The host
/// creates one native COMPUTE queue per console queue and records the
/// pipe/queue selector as the engine's own console fact. Every field must be
/// one of the measured values; an undocumented shape is a named refusal, never
/// a partly honoured queue.
pub fn queue_x_shape(desc: &CommandQueueDescX) -> Result<()> {
    if desc.list_type != D3D12_COMMAND_LIST_TYPE_COMPUTE.0 as u32 {
        return Err(unsupported(Step::QueueCreation, "queue-x-kind"));
    }
    if desc.flags != 0 {
        return Err(unsupported(Step::QueueCreation, "queue-x-flags"));
    }
    if !X_QUEUES.contains(&(desc.engine_or_pipe, desc.queue)) {
        return Err(unsupported(Step::QueueCreation, "queue-x-pipe"));
    }
    Ok(())
}

/// A named refusal at `step`.
pub(super) fn unsupported(step: Step, shape: &'static str) -> Error {
    Error::Unsupported { step, shape }
}

/// The name a refusal carries, for the stop it becomes.
pub(super) fn shape_of(error: &Error) -> &'static str {
    match error {
        Error::Unsupported { shape, .. } | Error::NullResource { shape, .. } => shape,
        other => other.name(),
    }
}
