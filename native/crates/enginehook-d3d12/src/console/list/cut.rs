//! The cut at a late label wait: the console list ends its native command
//! list where the wait stands and records on into a new native list of the
//! same allocator, as a PC title splits its command lists at a cross-queue
//! wait.
//!
//! Shape (engine fork/join): a direct list writes a label (`0x240`) and later
//! waits (`0x250`) on a label another queue's list produces, and that list
//! itself waits on the label this list wrote. D3D12 has no wait inside a
//! native list; hoisting the wait above the write deadlocks, dropping it
//! races. So:
//!
//! - **Record** (cold, only at a late wait): close the current native list
//!   (part `k`), take a spare native list of the same kind (or create one
//!   once; spares are kept across generations), reset it on the list's
//!   allocator, bind the shader-visible heaps and re-apply the carried bind
//!   state ([`super::carry`]). Part `k`'s labels end with it; the wait is a
//!   pending wait of part `k + 1`.
//! - **Execute** (`console/queue/submission.rs`): every part is one execute
//!   unit: `ExecuteCommandLists(part k)`, `Signal(writes of k)`,
//!   `Wait(the late label)`, `ExecuteCommandLists(part k + 1)`, through the
//!   same segment logic as whole lists.
//!
//! Failure: a state that cannot cross ([`super::carry::Bound::check`]), a
//! list with no allocator or native list, or a host close, create or reset
//! the host refuses is a named refusal at the wait slot; the list is faulted
//! and never executes.

use super::*;
use windows::core::Interface;

/// The list has no allocator to open the next part on.
pub const CUT_ALLOCATOR: &str = "label-cut-allocator-missing";
/// The list has no native list, or its kind word is untrusted.
pub const CUT_NATIVE: &str = "label-cut-native-missing";
/// The host refused the current part's close.
pub const CUT_CLOSE: &str = "label-cut-close";
/// The host refused to create the next part's native list.
pub const CUT_CREATE: &str = "label-cut-create";
/// The host refused the next part's reset onto the allocator.
pub const CUT_RESET: &str = "label-cut-reset";
/// The shader-visible heaps could not be bound on the next part.
pub const CUT_HEAPS: &str = "label-cut-heaps";
/// More parts in one recording than one submission can execute.
pub const CUT_PARTS: &str = "label-cut-parts";

/// The most parts one list's recording may hold (one cut per late wait; the
/// engine's passes give a few per frame).
pub const MAX_PARTS: usize = 16;
// `ConsoleList::parts_commands` holds one bit per ended part.
const _: () = assert!(MAX_PARTS <= u32::BITS as usize);

enginehook_telemetry::counters! {
    pub LABEL_CUTS = "console/list-label-cuts";
}

impl ConsoleList {
    /// Ends the current native list here and opens the next part. The state
    /// checks run before any host call; a host failure after the close
    /// leaves the list to be faulted by the caller (it never executes).
    pub(super) fn cut(&mut self) -> std::result::Result<(), &'static str> {
        self.carry.get().check()?;
        if self.parts.len() + 1 >= MAX_PARTS {
            return Err(CUT_PARTS);
        }
        let allocator = self.allocator.ok_or(CUT_ALLOCATOR)?;
        let kind = self.kind().ok_or(CUT_NATIVE)?;
        let mut next = match self.spare.pop() {
            Some(next) => next,
            None => {
                let current = self.native.as_ref().ok_or(CUT_NATIVE)?;
                let mut device: Option<ID3D12Device> = None;
                // SAFETY: a live host list answers the device it was created on.
                unsafe { current.raw().GetDevice(&mut device) }.map_err(|_| CUT_CREATE)?;
                let device = device.ok_or(CUT_CREATE)?;
                ListHandle::create_closed(&device, kind).map_err(|_| CUT_CREATE)?
            }
        };
        if let Some(current) = self.native.as_ref() {
            self.pass_gap(current.raw());
        }
        let stretch = self.trail_end();
        self.events_cut();
        let current = self.native.as_mut().ok_or(CUT_NATIVE)?;
        // The current part closes before the next opens: one allocator
        // records one list at a time.
        if current.close().is_err() {
            self.spare.push(next);
            return Err(CUT_CLOSE);
        }
        let reset = next.reset_on(&allocator);
        let ended = std::mem::replace(current, next);
        self.parts_commands |= u32::from(*self.commands.get_mut()) << self.parts.len();
        *self.commands.get_mut() = false;
        self.parts.push(ended);
        reset.map_err(|_| CUT_RESET)?;
        let total = self.work_total();
        let labels = self.labels.get_mut().unwrap_or_else(|poison| poison.into_inner());
        labels.end_work(total);
        labels.end_part();
        let native = self.native.as_ref().ok_or(CUT_NATIVE)?;
        // The capabilities are the device's; only the interfaces are the
        // new list's.
        self.newer = native.raw().cast().ok();
        if self.barriers.is_some() {
            self.barriers = native.raw().cast().ok();
        }
        if self.bias_list.is_some() {
            self.bias_list = native.raw().cast().ok();
        }
        if self.heaps_bound.load(Ordering::Relaxed) && !crate::descriptor::heaps::bind_to(native.raw()) {
            return Err(CUT_HEAPS);
        }
        let direct = matches!(native, ListHandle::Direct(_));
        self.carry.get().apply(native.raw(), direct, self.newer.as_ref(), self.bias_list.as_ref())?;
        super::shading_rate::count_draws(self);
        self.rate.new_native();
        super::shading_rate::settle(self);
        self.pass_part();
        if stretch {
            self.trail_resume();
        }
        enginehook_telemetry::count!(LABEL_CUTS);
        Ok(())
    }

    /// The native lists this recording executes, in order: the ended parts,
    /// then the list's own.
    pub fn part_count(&self) -> usize {
        self.parts.len() + 1
    }

    /// The native list of part `part`.
    pub fn part(&self, part: usize) -> Option<&ListHandle> {
        match part.cmp(&self.parts.len()) {
            std::cmp::Ordering::Less => self.parts.get(part),
            std::cmp::Ordering::Equal => self.native.as_ref(),
            std::cmp::Ordering::Greater => None,
        }
    }

    /// A new generation: the ended parts become spares (their previous
    /// execution may still run; D3D12 allows the reset of a list in flight,
    /// only its allocator must be idle, which is the engine's own rotation).
    pub(super) fn recycle_parts(&mut self) {
        self.spare.append(&mut self.parts);
    }
}

/// A late wait on `this`: cut the list, then record the wait as the new
/// part's pending wait. A refusal faults the list and stops by name.
pub(super) fn cut_at_wait(this: This, label: u8, wait: ValueWait) {
    // SAFETY: a live console list box (the caller proved it recording); the
    // title records on one thread per list, so no other reference uses it
    // during the call.
    let list = unsafe { &mut *this.cast::<ConsoleList>().cast_mut() };
    let answer = list.cut().and_then(|()| list.record_label(|sync| sync.record_wait(label, wait.reference)));
    match answer {
        Ok(crate::console::labels::WaitAnswer::Pending) => {
            enginehook_telemetry::count!(super::LABEL_LATE_WAITS);
        }
        Ok(_) => {
            enginehook_telemetry::count!(super::WAIT_REFUSED);
            refuse_wait(this, console_slot::WAIT_VALUE_64, "label-cut-wait-not-pending", wait);
        }
        Err(shape) => {
            enginehook_telemetry::count!(super::WAIT_REFUSED);
            refuse_wait(this, console_slot::WAIT_VALUE_64, shape, wait);
        }
    }
}
