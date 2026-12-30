//! The readback seam of the textures the engine reads on the CPU through
//! their "CPU address".
//!
//! - **Decision (create)**: the engine asks the texture's CPU address and stores it at `obj+0x10` for its readers.
//!   [`cpu_address_readback`] books one `Purpose::Readback` buffer in the reader's layout (rows of `width * texel` bytes,
//!   else `texture-readback-pitch`), ties it to the texture (`ResourceBook::readback`) and publishes it to the console
//!   layer (`enginehook_d3d12::texture::readback`); the mapped pointer is the answer. The texture stays GPU-only in VRAM.
//! - **Copy**: by the engine decisions that write the pair and group
//!   textures ([`super::producer`], [`super::slot_clear`]): each records the
//!   copy at its own end; a barrier alone neither opens nor ends a write.
//! - **Readiness (gate)**; a call that moves the slot from state 1 (count 1) to 2 makes it readable to view 0's readers.
//!   [`readiness_gate`] takes both slot textures' latest copies (and, when the slot's flags say its query groups are read,
//!   the slot's texture of every group, [`group_objects`]) and waits on the queue each copy was submitted to (direct, or
//!   the async compute queue whose list ended the write) for its value (bounded by [`WAIT_MS`]; past it, or on a failed
//!   wait, a `STRICT STOP` naming the texture, the fence value, the completed value and the callers), then runs the
//!   engine's own function. No copy recorded since the last take ([`unwritten`]): the slot was promoted with no write ended
//!   on it since, so the child already holds the texture's content (each earlier copy was waited at its take, or the
//!   engine's own init clear wrote it through the CPU address) and the promotion runs; with a write begun and not ended
//!   (`texture-readback-write-unended`) it stops. A copy whose list is not submitted is `texture-readback-not-submitted`.
//! - **Retirement**: the parent's final release releases the child
//!   ([`release_child`]).

use std::sync::atomic::{AtomicUsize, Ordering};

use enginehook_contract::plan::{BufferFlags, BufferPlan, Plan, Purpose};
use enginehook_contract::refusal::{Field, Refusal, Value};
use enginehook_core::resources::{Key, QueueUse, ReadbackChild};
use enginehook_d3d12::texture::readback::{self as host, Taken};
use enginehook_telemetry::count;
use windows::Win32::Graphics::Direct3D12::ID3D12Resource;
use windows::core::Interface;

use super::{DEVICE_MISSING, NOT_INSTALLED, STAND_IN_READBACK, UNKNOWN_KEY};
use crate::device::{self, DeviceOwner};

/// A gate call whose state pointer is not one of the five slot states.
pub const SLOT: Refusal = Refusal::new("texture-readback-slot");
/// A slot object whose texture holder, record or resource is null.
pub const PARENT_MISSING: Refusal = Refusal::new("texture-readback-parent-missing");
/// A slot texture with no readback child (its CPU address was never asked).
pub const UNREGISTERED: Refusal = Refusal::new("texture-readback-unregistered");
/// No copy was recorded since the slot's last promotion: the write's end
/// barrier did not reach a list before the engine made the slot readable
/// (e.g. a render-target clear never left its layout).
pub const NOT_RECORDED: Refusal = Refusal::new("texture-readback-not-recorded");
/// A hooked producer opened a write of the texture (the UAV writer) whose
/// read-state barrier, and so its copy, was not recorded when the engine makes
/// the slot readable.
pub const WRITE_UNENDED: Refusal = Refusal::new("texture-readback-write-unended");
/// The copy is recorded in a list the queue has not submitted.
pub const NOT_SUBMITTED: Refusal = Refusal::new("texture-readback-not-submitted");
/// The fence wait for the copy (the direct queue's, or the compute queue's
/// the copy was submitted to) failed (device lost) or did not complete
/// within [`WAIT_MS`].
pub const WAIT: Refusal = Refusal::new("texture-readback-wait");

pub const GROUP_COUNT: Refusal = Refusal::new("texture-readback-group-count");

/// Bound of one wait for a submitted copy. The reader runs at least one frame
/// after the copy's list was submitted, so the wait normally returns at once;
/// a copy not complete by then is a GPU hang or a lost device: a named stop,
/// never a silent answer and never a retry.
pub(super) const WAIT_MS: u32 = 2_000;

/// The gate's build facts, decoded from its verified row at install.
pub(super) struct GateFacts {
    pub callee: usize,
    pub states: usize,
    pub slots: usize,
    pub state_stride: usize,
    pub objects: [usize; 2],
    pub object_stride: usize,
    pub group: GroupFacts,
}

/// The query groups of an engine function (image RVAs; `sites/texture.toml`,
/// form `readiness-gate`): slot `s` of group `g` is the object at
/// `base + g*stride + s*object_stride`; groups `0..=[count]` exist (at most
/// `most`); the CPU reads a slot's groups only when
/// `[slot_flags + 4*s] & mask`.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(super) struct GroupFacts {
    pub base: usize,
    pub stride: usize,
    pub object_stride: usize,
    pub count: usize,
    pub most: usize,
    pub slot_flags: usize,
    pub mask: u32,
}

static CALLEE: AtomicUsize = AtomicUsize::new(0);
static STATES: AtomicUsize = AtomicUsize::new(0);
static SLOTS: AtomicUsize = AtomicUsize::new(0);
static STATE_STRIDE: AtomicUsize = AtomicUsize::new(0);
static OBJECTS: [AtomicUsize; 2] = [AtomicUsize::new(0), AtomicUsize::new(0)];
static OBJECT_STRIDE: AtomicUsize = AtomicUsize::new(0);
/// [`GroupFacts`] with absolute addresses, set before the row is patched.
static GROUP: std::sync::OnceLock<GroupFacts> = std::sync::OnceLock::new();

/// Publishes the gate's facts (absolute addresses) before the row is patched.
pub(super) fn set_gate(image_base: usize, facts: &GateFacts) {
    STATES.store(image_base + facts.states, Ordering::Release);
    SLOTS.store(facts.slots, Ordering::Release);
    STATE_STRIDE.store(facts.state_stride, Ordering::Release);
    OBJECTS[0].store(image_base + facts.objects[0], Ordering::Release);
    OBJECTS[1].store(image_base + facts.objects[1], Ordering::Release);
    OBJECT_STRIDE.store(facts.object_stride, Ordering::Release);
    let g = facts.group;
    let _ = GROUP.set(GroupFacts {
        base: image_base + g.base,
        count: image_base + g.count,
        slot_flags: image_base + g.slot_flags,
        ..g
    });
    CALLEE.store(image_base + facts.callee, Ordering::Release);
}

/// The slot of a state pointer: `(state - states) / stride`, exact and below
/// the slot count.
pub(crate) fn slot_of(state: usize, states: usize, stride: usize, slots: usize) -> Option<usize> {
    let offset = state.checked_sub(states)?;
    (stride != 0 && offset % stride == 0 && offset / stride < slots).then_some(offset / stride)
}

/// The group objects of `slot` the gate waits for: none when the slot's
/// flags lack the mask (the reader does not read its groups), else group
/// `0..=count`; a count past `most` is [`GROUP_COUNT`]. Pure.
pub(super) fn group_objects(g: &GroupFacts, slot: usize, flags: u32, count: u32) -> Result<Vec<usize>, Refusal> {
    if flags & g.mask == 0 {
        return Ok(Vec::new());
    }
    let groups = count as usize + 1;
    if groups > g.most {
        return Err(GROUP_COUNT);
    }
    Ok((0..groups).map(|i| g.base + i * g.stride + slot * g.object_stride).collect())
}

/// The `Purpose::Readback` buffer of `resource`'s child, booked and tied:
/// rows as the reader expects them (`rows`), copied at the engine's own
/// write-end call (`at_write_end`) or else by the hooked producers of the
/// pair and group textures (a produced child).
pub(super) fn attach(owner: &DeviceOwner, resource: usize, rows: host::Rows, at_write_end: bool) -> Result<usize, Refusal> {
    let parent = owner.keys().get(resource).ok_or(UNKNOWN_KEY)?;
    if owner.book().with(parent, |_, plan| matches!(plan, Plan::Texture(texture) if texture.flags.stand_in))? {
        return Err(STAND_IN_READBACK);
    }
    let raw = resource as *mut std::ffi::c_void;
    // SAFETY: a resource the create seam published and the keys map holds.
    let texture = unsafe { ID3D12Resource::from_raw_borrowed(&raw) }.ok_or(PARENT_MISSING)?;
    let (child, size) = host::footprint(owner.backend().device(), texture, rows)?;
    let plan = Plan::Buffer(BufferPlan { size, stride: 0, flags: BufferFlags::default(), purpose: Purpose::Readback });
    let (key, published) = owner.book().create(plan)?;
    let tie = ReadbackChild {
        parent,
        child: key,
        mapped: published.mapped,
        row_pitch: child.row_pitch,
        rows: child.height,
        last_copy: 0,
    };
    let registered = owner.book().readback().attach(tie).and_then(|()| {
        let child = host::Child { buffer: published.resource as *mut _, at_write_end, ..child };
        // Not copied at a write-end call: a pair or group texture, written
        // only by the hooked producers (`super::producer`, `super::slot_clear`).
        let published = if at_write_end { host::register(raw, child) } else { host::register_produced(raw, child) };
        published.inspect_err(|_| {
            owner.book().readback().detach(parent);
        })
    });
    if let Err(refusal) = registered {
        let _ = owner.book().release(key, QueueUse::NONE);
        return Err(refusal);
    }
    count!(super::READBACK_CHILDREN);
    Ok(published.mapped)
}

/// Replaces the call of an engine function: answers the mapped pointer of the
/// texture's readback child. Under a slot create's statement
/// (`super::slot_readback`) the child is copied at the engine's write end
/// instead of the barrier that leaves the write layout.
pub extern "system" fn cpu_address_readback(source: u64, resource: u64) -> u64 {
    let Some(owner) = device::owner() else {
        super::call_sites::stop_at_call(DEVICE_MISSING, source, resource)
    };
    let at_write_end = super::slot_readback::take_write_end_statement();
    match attach(owner, resource as usize, host::Rows::Packed, at_write_end) {
        Ok(mapped) => mapped as u64,
        Err(refusal) => super::call_sites::stop_at_call(refusal, source, resource),
    }
}

/// The native resource of slot `slot`'s object `which`.
///
/// # Safety
/// The gate's facts are installed; the objects are the engine's live statics.
unsafe fn slot_resource(which: usize, slot: usize) -> Result<usize, Refusal> {
    let object = OBJECTS[which].load(Ordering::Acquire) + slot * OBJECT_STRIDE.load(Ordering::Acquire);
    // SAFETY: by this function's contract.
    unsafe { object_resource(object) }
}

/// The native resource of the engine object at `object`:
/// `*(*(*(obj) + 8) + 0x20)` (texture holder, record, `+0x20`).
///
/// # Safety
/// `object` is one of the gate's installed engine statics.
pub(super) unsafe fn object_resource(object: usize) -> Result<usize, Refusal> {
    // SAFETY: by this function's contract; each pointer is checked before use.
    unsafe {
        let holder = (object as *const usize).read();
        if holder == 0 {
            return Err(PARENT_MISSING);
        }
        let record = ((holder + 8) as *const usize).read();
        if record == 0 {
            return Err(PARENT_MISSING);
        }
        match ((record + 0x20) as *const usize).read() {
            0 => Err(PARENT_MISSING),
            resource => Ok(resource),
        }
    }
}

/// Why a copy is not ready, with the facts its stop names.
#[derive(Debug)]
pub(super) struct NotReady {
    pub refusal: Refusal,
    pub resource: usize,
    /// The copy's submit value (0: none taken).
    pub value: u64,
    /// The direct queue's completed value when the wait gave up (0: not read).
    pub completed: u64,
    /// The failed wait's own error, when there was one.
    pub error: Option<String>,
}

impl NotReady {
    fn named(refusal: Refusal, resource: usize) -> Self {
        Self { refusal, resource, value: 0, completed: 0, error: None }
    }

    /// Stops with every field plus `extra` and the callers.
    #[cold]
    #[inline(never)]
    pub(super) fn stop(&self, extra: &[Field<'_>]) -> ! {
        let error = self.error.as_deref().unwrap_or("-");
        let mut fields: Vec<Field<'_>> = vec![
            ("resource", Value::Hex(self.resource as u64)),
            ("fence_value", Value::U(self.value)),
            ("completed", Value::U(self.completed)),
            ("error", Value::Show(&error)),
        ];
        fields.extend(extra.iter().map(|(k, v)| (*k, *v)));
        super::call_sites::stop_located(self.refusal, &fields)
    }
}

/// A slot texture with no copy since the gate's last take
/// (`texture-readback-not-recorded` from [`ready`]): readable as it is when
/// no write of it is open, the child then being the texture's content
/// (`host::write_open`); a begun, unended write is [`WRITE_UNENDED`].
pub(super) fn unwritten(resource: usize) -> Result<(), Refusal> {
    match host::write_open(resource as *mut _) {
        Some(false) => {
            count!(super::READBACK_UNWRITTEN);
            Ok(())
        }
        Some(true) => Err(WRITE_UNENDED),
        None => Err(UNREGISTERED),
    }
}

/// Waits (bounded) for the latest copy of `resource`'s child, books its
/// fence and answers the value.
pub(super) fn ready(owner: &DeviceOwner, resource: usize) -> Result<u64, NotReady> {
    let (clock, value) = match host::take(resource as *mut _) {
        Taken::Submitted(value) => (0, value),
        // The write ended on an async compute list: the copy is on that
        // queue, so its own fence proves it.
        Taken::Compute { clock, value } => (clock, value),
        Taken::Unregistered => return Err(NotReady::named(UNREGISTERED, resource)),
        Taken::NotRecorded => return Err(NotReady::named(NOT_RECORDED, resource)),
        Taken::NotSubmitted => return Err(NotReady::named(NOT_SUBMITTED, resource)),
    };
    if clock == 0 {
        let timeline = owner.frame().timeline();
        if let Err(error) = timeline.wait_for(value, WAIT_MS) {
            let completed = timeline.completed().unwrap_or(0);
            return Err(NotReady { refusal: error.wait_refusal(WAIT), resource, value, completed, error: Some(error.to_string()) });
        }
        // The tie's last copy is a direct queue value (the buffer locks
        // compare it with the direct timeline): a compute copy is not booked.
        if let Some(parent) = owner.keys().get(resource) {
            owner.book().readback().copied(parent, value);
        }
    } else if let Err(error) = owner.order().clocks().wait_compute(clock, value, WAIT_MS) {
        let completed = enginehook_core::resources::Backend::queue_completed(owner.backend()).0.get(clock).copied().unwrap_or(0);
        return Err(NotReady { refusal: error.wait_refusal(WAIT), resource, value, completed, error: Some(error.to_string()) });
    }
    count!(super::READBACK_WAITS);
    Ok(value)
}

type Advance = extern "system" fn(*mut u32) -> u64;

/// Replaces the engine's call: before a promotion 1 -> 2 (state 1, count 1)
/// both slot textures' copies must be complete; then the engine's own advance
/// runs.
pub extern "system" fn readiness_gate(state: *mut u32) -> u64 {
    let callee = CALLEE.load(Ordering::Acquire);
    if callee == 0 {
        super::call_sites::stop_located(NOT_INSTALLED, &[("state", Value::Hex(state as u64))]);
    }
    // SAFETY: the engine passes a slot's `{state, count}` pair.
    let (now, left) = unsafe { (state.read(), state.add(1).read()) };
    if now == 1 && left == 1 {
        let slot = slot_of(
            state as usize,
            STATES.load(Ordering::Acquire),
            STATE_STRIDE.load(Ordering::Acquire),
            SLOTS.load(Ordering::Acquire),
        );
        // Every stop of the gate names the slot state it was asked about.
        let stop = |refusal: Refusal, object: usize| -> ! {
            super::call_sites::stop_located(
                refusal,
                &[
                    ("state", Value::Hex(state as u64)),
                    ("slot", slot.map_or(Value::Name("-"), |s| Value::U(s as u64))),
                    ("object", Value::Hex(object as u64)),
                ],
            )
        };
        let Some(owner) = device::owner() else { stop(DEVICE_MISSING, 0) };
        let Some(slot) = slot else { stop(SLOT, 0) };
        let wait = |object: usize, resource: Result<usize, Refusal>| {
            let resource = resource.unwrap_or_else(|refusal| stop(refusal, object));
            let not_ready = match ready(owner, resource) {
                Ok(_) => return,
                // No copy since the last take: no write ended on the texture since (the
                // writer writes only state-0 slots). The child holds the texture's content
                // unless a write is open.
                Err(n) if n.refusal == NOT_RECORDED => match unwritten(resource) {
                    Ok(()) => return,
                    Err(refusal) => NotReady::named(refusal, resource),
                },
                Err(n) => n,
            };
            // Who opened an unended write (`readback::OPENED_WRITER` 1).
            let opened = host::opened_by(resource as *mut _).unwrap_or(0);
            not_ready.stop(&[
                ("state", Value::Hex(state as u64)),
                ("slot", Value::U(slot as u64)),
                ("object", Value::Hex(object as u64)),
                ("opened_by", Value::U(u64::from(opened))),
            ]);
        };
        for which in 0..2 {
            let object = OBJECTS[which].load(Ordering::Acquire) + slot * OBJECT_STRIDE.load(Ordering::Acquire);
            // SAFETY: installed facts; the engine's live statics.
            wait(object, unsafe { slot_resource(which, slot) });
        }
        let Some(group) = GROUP.get() else { stop(NOT_INSTALLED, 0) };
        // SAFETY: the engine's dwords at installed, verified addresses.
        let (flags, count) =
            unsafe { (((group.slot_flags + 4 * slot) as *const u32).read(), (group.count as *const u32).read()) };
        let objects = group_objects(group, slot, flags, count).unwrap_or_else(|refusal| stop(refusal, group.count));
        for object in objects {
            // SAFETY: an object of the engine's group statics.
            wait(object, unsafe { object_resource(object) });
        }
    }
    // SAFETY: the engine's function, verified against the row's rel32.
    let engine: Advance = unsafe { std::mem::transmute::<usize, Advance>(callee) };
    engine(state)
}

/// The parent's final release: the child leaves the console layer's table
/// and the book retires it behind every engine queue.
pub(super) fn release_child(owner: &DeviceOwner, parent: Key, resource: usize) -> Result<(), Refusal> {
    if let Some(tie) = owner.book().readback().detach(parent) {
        host::unregister(resource as *mut _);
        owner.book().release(tie.child, QueueUse::NONE)?;
    }
    Ok(())
}
