//! A console list's side of the GPU trail (`crate::measure::gpu_trail`): where its stretches begin and end.
//!
//! - The first pipeline bind of a part begins one; so does an
//!   acceleration-structure build with none open. A list with neither
//!   (barriers, copies, clears) has no stretch.
//! - The title's pass marker (slot `0x238`) ends the open one and begins the
//!   next, in the same host call as the title's own write.
//! - A run of acceleration-structure builds has a stretch of its own: its
//!   first build ends the open one, the next pipeline bind ends the run. Marks
//!   between two builds of a run would part the batch a Vulkan layer makes of
//!   them.
//! - Every [`SPLIT_DRAWS`] draws of a list the open one ends and the next
//!   begins with the same marker: a pass of a thousand draws is named to the
//!   hundred.
//! - The list's close and a label cut end it; the cut's far side begins a
//!   new one with the same marker and program.
//!
//! A bind costs one load and one branch ([`Trail::wants`]).

use super::*;
use crate::measure::gpu_trail::{self, Programs, What, Write};
#[cfg(any(test, feature = "diagnostics"))]
use windows::Win32::Graphics::Direct3D12::ID3D12Resource;

/// Draws of one list part after which its open stretch is split: a power of
/// two (one test of the draw count per draw). A measuring build splits
/// sooner, so that its report of a hang names fewer programs.
pub(super) const SPLIT_DRAWS: u32 = if enginehook_telemetry::enabled() { 16 } else { 128 };
const _: () = assert!(SPLIT_DRAWS.is_power_of_two());

/// The open stretch, touched by the recording thread only.
pub(super) struct Trail {
    /// The next pipeline bind has something to do: begin a stretch, or name
    /// the first program of the one a marker began.
    wants: AtomicBool,
    /// The open stretch's number, 0 for none.
    seq: std::sync::atomic::AtomicU32,
    /// The list's current marker value, 0 before its first.
    marker: std::sync::atomic::AtomicU32,
    /// [`ConsoleList::work_total`] when the stretch began.
    base: std::sync::atomic::AtomicU32,
    /// The open stretch is a run of acceleration-structure builds.
    builds: AtomicBool,
}

impl Trail {
    pub(super) const fn new() -> Self {
        use std::sync::atomic::AtomicU32;
        Self {
            wants: AtomicBool::new(true),
            seq: AtomicU32::new(0),
            marker: AtomicU32::new(0),
            base: AtomicU32::new(0),
            builds: AtomicBool::new(false),
        }
    }

    /// A new recording generation.
    pub(super) fn reset(&self) {
        self.wants.store(true, Ordering::Relaxed);
        self.seq.store(0, Ordering::Relaxed);
        self.marker.store(0, Ordering::Relaxed);
        self.builds.store(false, Ordering::Relaxed);
    }

    /// The marker value of the pass being recorded, 0 before the list's first.
    pub(super) fn pass(&self) -> u32 {
        self.marker.load(Ordering::Relaxed)
    }

    /// The open stretch's number (tests).
    #[cfg(test)]
    pub(super) fn open(&self) -> u32 {
        self.seq.load(Ordering::Relaxed)
    }
}

/// A pipeline bind on `this`, after [`super::quad_mask`] noted the object.
#[inline(always)]
pub(super) fn bound(this: This) {
    if let Some(list) = this_ref(this) {
        if list.trail.wants.load(Ordering::Relaxed) {
            list.trail_bound();
        }
    }
}

/// Acceleration-structure work about to be recorded on `this`.
pub(super) fn accel(this: This) {
    let Some(list) = this_ref(this) else { return };
    if !list.trail.builds.swap(true, Ordering::Relaxed) || list.trail.seq.load(Ordering::Relaxed) == 0 {
        list.trail_next(Programs::default());
        // The next bind ends the run.
        list.trail.wants.store(true, Ordering::Relaxed);
        list.event_builds();
    }
    gpu_trail::accel(list.trail.seq.load(Ordering::Relaxed));
}

/// The title's pass marker: `va`/`value` is its own write, `cell` the marker
/// cell inside the frame's 18. Cell 0 takes the frame value, which names no
/// pass: only the title's write is recorded.
pub(super) fn marker(this: This, native: &ListHandle, va: u64, value: u32, cell: u64) {
    let own = gpu_trail::write_out(va, value);
    let Some(list) = this_ref(this).filter(|_| cell != 0) else {
        native.write_marks([Some(own), None, None]);
        return;
    };
    let ended = list.trail_ended();
    list.trail.marker.store(value, Ordering::Relaxed);
    list.trail.builds.store(false, Ordering::Relaxed);
    let begun = list.trail_begun(Programs::default());
    // The next bind names the stretch's first program.
    list.trail.wants.store(true, Ordering::Relaxed);
    native.write_marks([Some(own), ended, begun]);
    list.event_pass(value);
}

/// Ends the open stretch and begins the next inside the same pass, in one
/// host call. The next begins with the program bound now.
#[cold]
pub(super) fn split(list: &ConsoleList) {
    let Some(native) = list.native.as_ref() else { return };
    let ended = list.trail_ended();
    if ended.is_none() {
        return;
    }
    let begun = list.trail_begun(list.draw.programs());
    list.trail.wants.store(false, Ordering::Relaxed);
    list.trail.builds.store(false, Ordering::Relaxed);
    native.write_marks([ended, begun, None]);
}

/// Records `work` between the two marker writes of its own step, on a compute
/// list with an open stretch; on any other list it only records it.
/// `arguments` holds the record of an indirect execute, at the offset beside it.
#[cfg(any(test, feature = "diagnostics"))]
pub(super) fn step(
    this: This,
    native: &ListHandle,
    work: gpu_trail::steps::Work,
    arguments: Option<(&ID3D12Resource, u64)>,
    record: impl FnOnce(),
) {
    let begun = step_begin(this, native, work, arguments);
    record();
    if let Some(seq) = begun {
        native.write_marks([gpu_trail::steps::end(seq), None, None]);
    }
}

/// Begins a step: the copy of its indirect record, then its started write.
#[cfg(any(test, feature = "diagnostics"))]
pub(super) fn step_begin(
    this: This,
    native: &ListHandle,
    work: gpu_trail::steps::Work,
    arguments: Option<(&ID3D12Resource, u64)>,
) -> Option<u32> {
    let list = this_ref(this).filter(|list| list.kind == ListKind::Compute.console_type())?;
    let (seq, write) = gpu_trail::steps::begin(list.trail.seq.load(Ordering::Relaxed), list.draw.programs(), work)?;
    if let (Some((buffer, offset)), Some(list7)) = (arguments, list.barriers.as_ref()) {
        gpu_trail::steps::copy_record(native.raw(), list7, seq, buffer, offset);
    }
    native.write_marks([Some(write), None, None]);
    Some(seq)
}

impl ConsoleList {
    #[cold]
    fn trail_bound(&self) {
        let programs = self.draw.programs();
        let builds = self.trail.builds.swap(false, Ordering::Relaxed);
        match self.trail.seq.load(Ordering::Relaxed) {
            seq if seq == 0 || builds => self.trail_next(programs),
            seq => gpu_trail::first_program(seq, programs),
        }
        self.trail.wants.store(false, Ordering::Relaxed);
        self.event_bound();
    }

    /// Takes the next stretch; answers its write.
    fn trail_begun(&self, first: Programs) -> Option<Write> {
        let what = What::Title { compute: self.kind == ListKind::Compute.console_type() };
        let marker = self.trail.marker.load(Ordering::Relaxed);
        let (seq, write) = gpu_trail::begin(what, self as *const Self as usize, marker, first)?;
        self.trail.seq.store(seq, Ordering::Relaxed);
        self.trail.base.store(self.work_total(), Ordering::Relaxed);
        Some(write)
    }

    /// Closes the open stretch's entry; answers its write.
    fn trail_ended(&self) -> Option<Write> {
        let seq = self.trail.seq.swap(0, Ordering::Relaxed);
        if seq == 0 {
            return None;
        }
        let work = self.work_total().wrapping_sub(self.trail.base.load(Ordering::Relaxed));
        gpu_trail::end(seq, self.draw.programs(), work)
    }

    /// Begins a stretch in the open part. The writes never count as host
    /// commands of the part ([`ConsoleList::native`] is not taken): a list
    /// of bind state alone is still omitted from its execute.
    fn trail_begin(&self, first: Programs) {
        if let Some(native) = self.native.as_ref() {
            native.write_marks([self.trail_begun(first), None, None]);
        }
    }

    /// Ends the open stretch, if any, and begins the next in one host call.
    fn trail_next(&self, first: Programs) {
        if let Some(native) = self.native.as_ref() {
            let ended = self.trail_ended();
            native.write_marks([ended, self.trail_begun(first), None]);
        }
    }

    /// The open part closes: its stretch ends. Answers whether one was open.
    pub(super) fn trail_end(&self) -> bool {
        let Some(native) = self.native.as_ref() else { return false };
        let ended = self.trail_ended();
        native.write_marks([ended, None, None]);
        ended.is_some()
    }

    /// The far side of a label cut that ended a stretch.
    pub(super) fn trail_resume(&self) {
        self.trail_begin(self.draw.programs());
    }
}
