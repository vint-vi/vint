use super::*;

/// The console list object the title holds.
///
/// The head is the title's direct field layout, byte for byte: at `+0x10` the
/// kind, at `+0x18` the inline packet write cursor with the draw/dispatch limit
/// at `+0x28` and the state-packet limit at `+0x30` (both words inside `put`),
/// at `+0x140` the four flag bytes, at `+0x144` the 128 graphics
/// root-parameter header words, at `+0x344` the 128 compute headers, and at
/// `+0x544` the 32-byte pipeline shadow ending at `+0x564`.
///
/// Everything after the header is native state the title never sees. The box
/// is cache-line aligned so the bind path's fields stay on the two lines their
/// offsets name (field comment at `heaps_bound`); the head's offsets are
/// unchanged.
#[repr(C, align(64))]
pub struct ConsoleList {
    pub(super) object: Object,
    pub(super) kind: u32,
    /// The inline packet cursor at `+0x18` through the reserved words up to
    /// `+0x140`: 37 words hold the cursor, both limits and the reserved area.
    pub(super) put: [u64; 37],
    /// `+0x140`: state, pipeline, draw-issued and second-state flag bytes.
    pub(super) flags: [u8; 4],
    /// `+0x144`: the graphics root-parameter header table.
    pub(super) graphics_root_headers: [u32; 128],
    /// `+0x344`: the compute root-parameter header table.
    pub(super) compute_root_headers: [u32; 128],
    /// `+0x544..+0x564`: the 32-byte pipeline shadow the title copies from the
    /// pipeline object's `+0x10..+0x2F` before `SetPipelineState`.
    pub(super) pipeline_shadow: [u32; 8],
    /// The title's `Close` at creation and any later one: recorded, never
    /// turned into a native close while recording.
    pub(super) closed: AtomicBool,
    /// Set by the title's `Close` on a **frame list** (desc flags 2). A sealed
    /// list is never recorded into or reset; the engine re-executes it every frame
    /// as it is.
    pub(super) sealed: AtomicBool,
    /// Set once a slot this file cannot record was reached: a faulted list
    /// records nothing more and refuses to be executed.
    pub(super) faulted: AtomicBool,
    /// Set only by the `List::reset` [`ConsoleList::new`] performs: the native
    /// list is open and recording slots may record into it.
    pub(super) recording_open: AtomicBool,
    /// Set by [`ConsoleList::close_native`]: the title's `Close` (frame list,
    /// or pool list after its `ResetX`) or the queue lane's close of an
    /// unsealed frame list.
    pub(super) native_closed: AtomicBool,
    /// Set by [`ConsoleList::retire_after_fence`], the frame lane's proof that
    /// the GPU finished the work recorded from this list. The box frees its
    /// host objects only after it, and refuses by name otherwise. Cleared by
    /// [`ConsoleList::close_native`] (a new submission is in flight) and by
    /// [`ConsoleList::reset_pool`] (the next generation starts).
    pub(super) retired: AtomicBool,
    // The bind path's fields (every bind slot reads them, on the recording
    // thread): with `faulted` and `recording_open` they share the cache line
    // at `+0x540`, and `carry`/`draw` open the next one, so a bind touches
    // two lines of this box instead of four. The title never sees them.
    /// The open part holds at least one host command: everything but bind
    /// state. Set by
    /// [`ConsoleList::native`], the one way to the native list for a caller
    /// that records work; the state slots take
    /// [`ConsoleList::native_for_state`] and leave it.
    pub(super) commands: AtomicBool,
    /// Whether this recording generation has the two shader-visible heaps
    /// bound (`SetDescriptorHeaps` at each reset, or at the first table bind
    /// of a list opened before the heaps existed).
    pub(super) heaps_bound: AtomicBool,
    /// A pool list (device slot `0x248`, desc flags 6): created closed with no
    /// allocator, bound to one at each title `Reset`. The frame queue never
    /// reopens it; the title resets it itself.
    pub(super) pool: bool,
    /// The native list, open for recording: the direct arm or the compute arm
    /// of the one kind-generic handle.
    pub(super) native: Option<ListHandle>,
    /// The bind state a cut at a late label wait re-applies
    /// ([`super::carry`]).
    pub(super) carry: super::carry::Carry,
    /// The pixel-draw binding facts of `+0x258`/`+0x470`
    /// ([`super::quad_mask`]): bound pipeline, quad mask, mask constant index.
    pub(super) draw: super::quad_mask::PixelDraw,
    /// The open stretch of the hang report's trail ([`super::trail`]).
    pub(super) trail: super::trail::Trail,
    /// The names open on the native list for a profiler ([`super::events`]).
    pub(super) events: super::events::Events,
    /// The label waits and writes (`0x250`/`0x240` on the engine's label
    /// array) recorded since the last submission, one set per part, read by
    /// the queue at submit (`console::labels`).
    pub(super) labels: crate::locks::TimedMutex<crate::console::labels::ListLabels>,
    /// The fence value the queue recorded for this pool list's latest
    /// submission, or 0 when the list has not been submitted since the title's
    /// last `ResetX`. The queue refuses a pool list whose value is still set.
    /// A sealed frame list never records one.
    pub(super) submitted: AtomicU64,
    /// The recording generation: bumped by [`ConsoleList::reset_pool`]
    /// so a read or a submission is tied to the recording it belongs to.
    pub(super) generation: AtomicU64,
    /// The highest update-counter value a `0x250` wait on the update cell
    /// asked for since the last submission (0: none). Taken by the queue at
    /// submit; the timeline holds the execute until the CPU stored it.
    pub(super) update_wait: AtomicU64,
    /// The native lists a late label wait ended in this generation, in
    /// order; they execute before [`Self::native`] ([`super::cut`]).
    pub(super) parts: Vec<ListHandle>,
    /// Bit `k`: ended part `k` holds host commands ([`Self::commands`] when
    /// its cut ended it).
    pub(super) parts_commands: u32,
    /// Bit 0: a barrier of this recording names no sync before it; bit 1:
    /// one names none after it ([`super::barrier_groups::Split::unsynced`]).
    pub(super) unsynced: std::sync::atomic::AtomicU8,
    /// Closed native lists of earlier generations' parts, reused by the next
    /// cut.
    pub(super) spare: Vec<ListHandle>,
    /// The queue clock and value of the submission since the last reset.
    pub(super) sent: Option<(usize, u64)>,
    /// Native lists of submissions D3D12 had not been given when the title
    /// opened this list again, with their clock and value ([`super::handed`]).
    pub(super) held: Vec<(ListHandle, usize, u64)>,
    /// The native allocator of the open recording, borrowed: the device's set
    /// (`console::native_allocators`) owns it. Dropping the borrow is a no-op.
    /// A cut opens its next part on it.
    pub(super) allocator: Option<AllocatorRef>,
    /// The native list's `ID3D12GraphicsCommandList6` interface, read once at
    /// creation: the depth-bounds, shading-rate and mesh slots record on it.
    pub(super) newer: Option<windows::Win32::Graphics::Direct3D12::ID3D12GraphicsCommandList6>,
    /// The host device's optional features those slots need (`CAP_*`), read
    /// once at creation.
    pub(super) caps: u8,
    /// The title's shading rate and the native list's ([`super::shading_rate`]).
    pub(super) rate: super::shading_rate::ShadingRate,
    /// The native list's `ID3D12GraphicsCommandList7`, read once at creation
    /// when the device has enhanced barriers (`barrier_list_of`): slot `0x490`
    /// records on it.
    pub(super) barriers: Option<windows::Win32::Graphics::Direct3D12::ID3D12GraphicsCommandList7>,
    /// The native list's `ID3D12GraphicsCommandList9`, read once at creation
    /// where the card sets the depth bias in the list
    /// ([`super::depth_bias::bias_list_of`]).
    pub(super) bias_list: Option<windows::Win32::Graphics::Direct3D12::ID3D12GraphicsCommandList9>,
    /// Draws and indirect executes recorded since the last native close:
    /// one plain load and store per draw on the recording thread (a list
    /// records on one thread), added to the process progress count once at
    /// [`ConsoleList::close_native`] (`enginehook_contract::progress`, the
    /// stall watchdog's draws per frame).
    pub(super) draws: std::sync::atomic::AtomicU32,
    /// `CopyTextureRegionX` and `CopyResourceX` calls recorded since the last
    /// native close, same discipline as `draws`; printed only by a close the
    /// host refuses (D3D12 defers an invalid recorded command to `Close`).
    pub(super) copies: [std::sync::atomic::AtomicU32; 2],
    /// `Dispatch` calls recorded since the last native close, same
    /// discipline as `draws`: with draws and copies, the part work the
    /// submission plan weighs a cut by ([`ConsoleList::work_total`]).
    pub(super) dispatches: std::sync::atomic::AtomicU32,
    /// The console allocator box the title's last `ResetX` bound (0: none,
    /// a list created on a native allocator borrow): the owner of the upload
    /// data this recording places ([`crate::console::allocator_data`]).
    pub(super) data_allocator: usize,
    /// The native allocator of this recording, until its submission.
    pub(super) lease: Option<crate::console::allocator::Lease>,
    /// The measuring build's pass timestamps ([`super::pass_time`]);
    /// zero-sized otherwise.
    pub(super) pass: super::pass_time::PassCursor,
    /// The readback copies this recording made: the submission stamps only
    /// these ([`crate::texture::readback::ListCopies`]).
    pub(super) readback: crate::texture::readback::ListCopies,
    /// What this recording builds and traces ([`super::traced_work`]).
    #[cfg(feature = "diagnostics")]
    pub(super) structures: crate::measure::first_trace::Notes,
}

// The head is the title's layout; a field moved here breaks every direct read
// the title makes.
const _: () = assert!(offset_of!(ConsoleList, object) == 0x00);
const _: () = assert!(offset_of!(ConsoleList, kind) == 0x10);
const _: () = assert!(offset_of!(ConsoleList, put) == 0x18);
const _: () = assert!(offset_of!(ConsoleList, flags) == 0x140);
const _: () = assert!(offset_of!(ConsoleList, graphics_root_headers) == 0x144);
const _: () = assert!(offset_of!(ConsoleList, compute_root_headers) == 0x344);
const _: () = assert!(offset_of!(ConsoleList, pipeline_shadow) == 0x544);
const _: () = assert!(offset_of!(ConsoleList, pipeline_shadow) + 32 == 0x564);
// The bind path's hot fields share two cache lines of the 64-aligned box
// (see the field comment).
const _: () = assert!(std::mem::align_of::<ConsoleList>() == 64);
const _: () = assert!(offset_of!(ConsoleList, faulted) / 64 == offset_of!(ConsoleList, native) / 64);
const _: () = assert!(offset_of!(ConsoleList, heaps_bound) / 64 == offset_of!(ConsoleList, recording_open) / 64);
const _: () = assert!(offset_of!(ConsoleList, carry) / 64 == (offset_of!(ConsoleList, draw) + 15) / 64);

impl ConsoleList {
    /// A console list box around the closed list `native`, **reopened** onto
    /// the title's borrowed `allocator` so its recording has an open host list.
    ///
    /// [`DirectList::create_on`](crate::command::List::create_on) closes the list
    /// before returning; the reset here is the decision that starts recording.
    /// That creation close is the object's own state, not a hidden list-lifetime
    /// convention: the title's one `Close` at creation is answered by the `Close`
    /// slot as a flag and the first record follows it. A reset the host refuses is
    /// the named [`Step::CommandListReset`] error, and no console list is
    /// published. The allocator is borrowed: this object never adds or releases a
    /// reference to it.
    pub fn new(
        kind: ListKind,
        mut native: ListHandle,
        allocator: AllocatorRef,
    ) -> Result<Self> {
        native.reset_on(&allocator)?;
        let barriers = barrier_list_of(&native);
        let bias_list = super::depth_bias::bias_list_of(&native);
        let heaps_bound = opened(&native);
        let (newer, caps) = newer_of(&native);
        Ok(ConsoleList {
            object: Object::new(&TABLE),
            kind: kind.console_type(),
            put: [0; 37],
            flags: [0; 4],
            graphics_root_headers: [0; 128],
            compute_root_headers: [0; 128],
            pipeline_shadow: [0; 8],
            closed: AtomicBool::new(false),
            sealed: AtomicBool::new(false),
            faulted: AtomicBool::new(false),
            recording_open: AtomicBool::new(true),
            native_closed: AtomicBool::new(false),
            retired: AtomicBool::new(false),
            submitted: AtomicU64::new(0),
            generation: AtomicU64::new(1),
            update_wait: AtomicU64::new(0),
            labels: crate::locks::TimedMutex::new(&crate::locks::LIST_LABELS, crate::console::labels::ListLabels::new()),
            carry: super::carry::Carry::new(),
            parts: Vec::new(),
            spare: Vec::new(),
            sent: None,
            held: Vec::new(),
            draw: super::quad_mask::PixelDraw::new(),
            trail: super::trail::Trail::new(),
            events: super::events::Events::new(),
            native: Some(native),
            allocator: Some(allocator),
            pool: false,
            commands: AtomicBool::new(false),
            parts_commands: 0,
            unsynced: std::sync::atomic::AtomicU8::new(0),
            heaps_bound: AtomicBool::new(heaps_bound),
            newer,
            caps,
            rate: super::shading_rate::ShadingRate::new(),
            barriers,
            bias_list,
            draws: std::sync::atomic::AtomicU32::new(0),
            copies: [std::sync::atomic::AtomicU32::new(0), std::sync::atomic::AtomicU32::new(0)],
            dispatches: std::sync::atomic::AtomicU32::new(0),
            data_allocator: 0,
            lease: None,
            pass: super::pass_time::PassCursor::new(kind == ListKind::Compute),
            readback: crate::texture::readback::ListCopies::new(),
            #[cfg(feature = "diagnostics")]
            structures: crate::measure::first_trace::Notes::new(),
        })
    }

    /// A pool list: the closed native list `native` (created with no
    /// allocator) as the title's list. It is not recording; the title's
    /// `Reset(allocator, null)` ([`ConsoleList::reset_pool`]) binds an
    /// allocator and opens it.
    pub fn new_pool(kind: ListKind, native: ListHandle) -> Self {
        let (newer, caps) = newer_of(&native);
        let barriers = barrier_list_of(&native);
        let bias_list = super::depth_bias::bias_list_of(&native);
        ConsoleList {
            object: Object::new(&TABLE),
            kind: kind.console_type(),
            put: [0; 37],
            flags: [0; 4],
            graphics_root_headers: [0; 128],
            compute_root_headers: [0; 128],
            pipeline_shadow: [0; 8],
            closed: AtomicBool::new(true),
            sealed: AtomicBool::new(false),
            faulted: AtomicBool::new(false),
            recording_open: AtomicBool::new(false),
            native_closed: AtomicBool::new(false),
            retired: AtomicBool::new(false),
            submitted: AtomicU64::new(0),
            generation: AtomicU64::new(0),
            update_wait: AtomicU64::new(0),
            labels: crate::locks::TimedMutex::new(&crate::locks::LIST_LABELS, crate::console::labels::ListLabels::new()),
            carry: super::carry::Carry::new(),
            parts: Vec::new(),
            spare: Vec::new(),
            sent: None,
            held: Vec::new(),
            draw: super::quad_mask::PixelDraw::new(),
            trail: super::trail::Trail::new(),
            events: super::events::Events::new(),
            native: Some(native),
            allocator: None,
            pool: true,
            commands: AtomicBool::new(false),
            parts_commands: 0,
            unsynced: std::sync::atomic::AtomicU8::new(0),
            heaps_bound: AtomicBool::new(false),
            newer,
            caps,
            rate: super::shading_rate::ShadingRate::new(),
            barriers,
            bias_list,
            draws: std::sync::atomic::AtomicU32::new(0),
            copies: [std::sync::atomic::AtomicU32::new(0), std::sync::atomic::AtomicU32::new(0)],
            dispatches: std::sync::atomic::AtomicU32::new(0),
            data_allocator: 0,
            lease: None,
            pass: super::pass_time::PassCursor::new(kind == ListKind::Compute),
            readback: crate::texture::readback::ListCopies::new(),
            #[cfg(feature = "diagnostics")]
            structures: crate::measure::first_trace::Notes::new(),
        }
    }

    /// The title's `Close`, the one native close of every list kind.
    ///
    /// - A frame list: closes the native list once and seals it (see the
    ///   `sealed` field). A second `Close` on a sealed list is the title's flag
    ///   again.
    /// - A pool list at creation (generation 0): the native list is born closed,
    ///   so the `Close` is the title's flag.
    /// - A pool list after its `ResetX`: the recording context's hand-off ends the
    ///   generation's recording. The native list closes here, so the next `ResetX`
    ///   the context issues on the same allocator finds no open list on it, and
    ///   the queue's submission executes the list closed as it is. A second
    ///   `Close` in the same generation is the named
    ///   `console-list-already-closed`, never a second host close.
    pub fn title_close(&mut self) -> Result<()> {
        self.closed.store(true, Ordering::Release);
        if self.pool {
            if self.recording_open() {
                return self.close_native();
            }
            if self.generation() == 0 {
                return Ok(());
            }
            return Err(Error::Unsupported {
                step: Step::CommandListClose,
                shape: "console-list-already-closed",
            });
        }
        if self.sealed() || !self.recording_open() {
            return Ok(());
        }
        self.events_end();
        let Some(native) = self.native.as_mut() else {
            return Err(Error::NullResource {
                step: Step::CommandListClose,
                shape: "native-list",
            });
        };
        native.close()?;
        if let Some(lease) = &self.lease {
            lease.keep();
        }
        self.return_allocator();
        let total = self.work_total();
        self.labels.get_mut().unwrap_or_else(|poison| poison.into_inner()).end_work(total);
        self.recording_open.store(false, Ordering::Release);
        self.native_closed.store(true, Ordering::Release);
        self.sealed.store(true, Ordering::Release);
        Ok(())
    }

    /// Whether the title sealed this frame list at its creation `Close`: the
    /// list holds no host command; a submission that names it executes the
    /// closed native list as it is and records no value on it.
    pub fn sealed(&self) -> bool {
        self.sealed.load(Ordering::Acquire)
    }

    /// Whether this is a pool list.
    pub fn is_pool(&self) -> bool {
        self.pool
    }

    /// The title's `Reset(allocator, null)` on a pool list: binds `allocator`
    /// (the title's own slot-`0x48` object, borrowed for this call) and opens
    /// the native list for the next recording generation.
    ///
    /// The title resets only after its own completion wait, so no frame fence
    /// is asked here. A list that is still open (never closed natively) is the
    /// named `console-list-already-open`; a faulted list is
    /// `console-list-faulted`.
    pub fn reset_pool(&mut self, allocator: &AllocatorRef) -> Result<()> {
        if self.faulted() {
            return Err(Error::Unsupported {
                step: Step::CommandListReset,
                shape: "console-list-faulted",
            });
        }
        if self.recording_open() {
            return Err(Error::Unsupported {
                step: Step::CommandListReset,
                shape: "console-list-already-open",
            });
        }
        let Some(native) = self.native.as_mut() else {
            return Err(Error::NullResource {
                step: Step::CommandListReset,
                shape: "native-list",
            });
        };
        native.reset_on(allocator)?;
        let bound = opened(native);
        self.heaps_bound.store(bound, Ordering::Relaxed);
        if self.kind == ListKind::Compute.console_type() {
            // An open compute list holds the releases made while it records
            // until its submission (`console::queue::OpenLists`).
            crate::console::queue::compute_list_opened(self as *const Self as usize)
                .map_err(|shape| Error::Unsupported { step: Step::CommandListReset, shape })?;
        } else {
            // An open direct list holds the releases made while it records
            // until its own submission completed (`console::queue::DirectLists`).
            crate::console::queue::direct_list_opened(self as *const Self as usize)
                .map_err(|shape| Error::Unsupported { step: Step::CommandListReset, shape })?;
        }
        self.closed.store(false, Ordering::Release);
        self.recording_open.store(true, Ordering::Release);
        self.native_closed.store(false, Ordering::Release);
        self.submitted.store(0, Ordering::Release);
        self.labels.get_mut().unwrap_or_else(|poison| poison.into_inner()).clear();
        self.allocator = Some(*allocator);
        self.recycle_parts();
        self.commands.store(false, Ordering::Relaxed);
        self.parts_commands = 0;
        self.unsynced.store(0, Ordering::Relaxed);
        self.carry.get().clear();
        #[cfg(feature = "telemetry")]
        crate::descriptor::fill::note_list();
        self.retired.store(false, Ordering::Release);
        self.generation.fetch_add(1, Ordering::AcqRel);
        self.readback.clear();
        self.draw.reset();
        self.rate.reset();
        self.trail.reset();
        self.events.reset();
        self.pass_reset();
        #[cfg(feature = "diagnostics")]
        self.structures.take();
        Ok(())
    }

    /// The list's kind, or `None` when the title-writable word at `+0x10` is
    /// neither `0` nor `2`. A null or corrupt kind is never read as `Direct`.
    pub fn kind(&self) -> Option<ListKind> {
        ListKind::from_console(self.kind)
    }

    /// Whether the title has closed this list. That close is the title's flag:
    /// the native list stays open for the recording that follows it.
    pub fn is_closed(&self) -> bool {
        self.closed.load(Ordering::Acquire)
    }

    /// Whether the native list is open for recording: set only by the reset
    /// [`Self::new`] performs, cleared by [`Self::close_native`].
    pub fn recording_open(&self) -> bool {
        self.recording_open.load(Ordering::Acquire)
    }

    /// Whether a slot this file cannot record was reached. A faulted list
    /// records nothing and must not be executed.
    pub fn faulted(&self) -> bool {
        self.faulted.load(Ordering::Acquire)
    }

    /// Whether the queue lane performed the native close.
    pub fn native_closed(&self) -> bool {
        self.native_closed.load(Ordering::Acquire)
    }

    /// The native list handle, when it is still held, for a caller that
    /// records commands into it: the open part counts as holding commands from
    /// here on, so its execution is never omitted. Bind state takes
    /// [`Self::native_for_state`]; a new caller that is not proved to record
    /// bind state only uses this one.
    pub fn native(&self) -> Option<&ListHandle> {
        if !self.commands.load(Ordering::Relaxed) {
            self.first_command();
        }
        self.native.as_ref()
    }

    /// [`Self::native`] for the slots that record **bind state only**
    /// (pipeline, root signature and arguments, heaps, targets, viewport and
    /// the other fixed-function state, `ClearState`): state that ends with its
    /// native list and that the GPU acts on only through a later command of the
    /// same list.
    pub(super) fn native_for_state(&self) -> Option<&ListHandle> {
        self.native.as_ref()
    }

    /// Whether part `part` holds host commands. A part whose native list is
    /// missing answers `true`: its submission keeps the named refusal.
    pub fn part_has_commands(&self, part: usize) -> bool {
        if part < self.parts.len() {
            return self.parts_commands & (1 << part) != 0;
        }
        self.native.is_none() || self.commands.load(Ordering::Relaxed)
    }

    /// One checked `Barrier` call named no sync `[before, after]` a barrier.
    #[inline]
    pub(crate) fn note_unsynced(&self, [before, after]: [bool; 2]) {
        if before | after {
            self.unsynced.fetch_or(u8::from(before) | u8::from(after) << 1, Ordering::Relaxed);
        }
    }

    /// Whether this recording holds a barrier with no sync `[before, after]`
    /// it: its resource has no earlier, or no later, use in the same
    /// `ExecuteCommandLists`.
    pub fn unsynced(&self) -> [bool; 2] {
        let bits = self.unsynced.load(Ordering::Relaxed);
        [bits & 1 != 0, bits & 2 != 0]
    }

    /// Closes the native list, so the queue can execute it, and records that
    /// the close happened.
    ///
    /// A pool list's close is the title's `Close` ([`Self::title_close`]);
    /// the queue closes only an unsealed frame list. Either way it happens
    /// exactly once per generation: a
    /// second call is the named `console-list-already-closed`, never a second
    /// host close. A close the host refuses is a named
    /// [`Step::CommandListClose`] failure, never a recorded success.
    pub fn close_native(&mut self) -> Result<()> {
        if self.native_closed() {
            return Err(Error::Unsupported {
                step: Step::CommandListClose,
                shape: "console-list-already-closed",
            });
        }
        if let Some(native) = self.native.as_ref() {
            self.pass_close(native.raw());
        }
        self.trail_end();
        self.events_end();
        let Some(list) = self.native.as_mut() else {
            return Err(Error::NullResource {
                step: Step::CommandListClose,
                shape: "native-list",
            });
        };
        list.close()?;
        super::shading_rate::count_draws(self);
        self.return_allocator();
        let labels = self.labels.get_mut().unwrap_or_else(|poison| poison.into_inner());
        labels.end_work(Self::work_of(&self.draws, &self.dispatches, &self.copies));
        labels.reset_work_base();
        let draws = self.draws.swap(0, Ordering::Relaxed);
        self.dispatches.store(0, Ordering::Relaxed);
        for copies in &self.copies {
            copies.store(0, Ordering::Relaxed);
        }
        enginehook_contract::progress::add(enginehook_contract::progress::Signal::Draws, u64::from(draws));
        self.recording_open.store(false, Ordering::Release);
        self.native_closed.store(true, Ordering::Release);
        // The submission that follows this close is in flight: the list is no
        // longer retired.
        self.retired.store(false, Ordering::Release);
        Ok(())
    }

    /// The submission gate the queue lane calls before
    /// [`Queue::execute`](crate::queue::Queue::execute).
    ///
    /// A faulted list never executes, and a list whose native close did not run
    /// never executes: both are named [`Step::Execute`] refusals, not a repaired
    /// list.
    pub fn ready_for_execute(&self) -> Result<()> {
        if self.faulted() {
            return Err(Error::Unsupported {
                step: Step::Execute,
                shape: "console-list-faulted",
            });
        }
        if !self.native_closed() {
            return Err(Error::Unsupported {
                step: Step::Execute,
                shape: "console-list-not-closed",
            });
        }
        Ok(())
    }

    /// Whether the frame lane recorded the fence that proves the GPU finished
    /// the work recorded from this list.
    pub fn retire_proven(&self) -> bool {
        self.retired.load(Ordering::Acquire)
    }

    /// Keeps the lease of the native allocator the list was opened on. The
    /// recording before it, if no queue ever got it, is given up.
    pub fn hold_allocator(&mut self, lease: crate::console::allocator::Lease) {
        if let Some(unsubmitted) = self.lease.replace(lease) {
            unsubmitted.given_up();
        }
    }

    /// Whether the GPU has finished what `label` at `value` stands for, on
    /// the queues this recording goes to.
    pub(super) fn label_reached(&self, label: u8, value: u64) -> bool {
        self.lease.as_ref().is_some_and(|lease| lease.engine().reached(label, value))
    }

    /// The list and its parts are closed: other lists may record on their
    /// native allocator, which stays held until the submission.
    fn return_allocator(&mut self) {
        let (lists, work) = (self.part_count() as u32, self.work_total());
        if let Some(lease) = &mut self.lease {
            // Upload data is placed while the list records.
            self.data_allocator = 0;
            lease.closed(lists, work);
        }
    }

    /// Binds the console allocator of the title's `ResetX`: upload data this
    /// generation places lives in it until the engine resets it.
    pub fn bind_data_allocator(&mut self, allocator: &crate::console::allocator::ConsoleAllocator) {
        self.data_allocator = allocator as *const _ as usize;
    }

    /// The console allocator this recording's upload data goes to.
    pub fn data_allocator(&self) -> Option<&crate::console::allocator::ConsoleAllocator> {
        // SAFETY: the box the title's `ResetX` named; the lease holds a
        // reference on it until the close, which clears the address.
        unsafe { (self.data_allocator as *const crate::console::allocator::ConsoleAllocator).as_ref() }
    }

    /// The number of this recording on its console allocator
    /// ([`crate::console::allocator::Lease::recording`]).
    pub fn data_recording(&self) -> Option<u64> {
        self.lease.as_ref().map(crate::console::allocator::Lease::recording)
    }

    /// Records the frame lane's completion proof: after the fence that covers
    /// this list's submission, the box may free its native list and allocator.
    ///
    /// Without it the drop is the named `retire-unproven` refusal: host memory a
    /// running submission may still read is leaked, never freed.
    pub fn retire_after_fence(&mut self) {
        self.retired.store(true, Ordering::Release);
    }

    /// Records the fence value the queue proved for this pool list's latest
    /// submission. A list with a nonzero value has been submitted since the
    /// title's last `ResetX` and must not be submitted again before it.
    pub fn mark_submitted(&mut self, value: u64) {
        self.submitted.store(value, Ordering::Release);
    }

    /// The queue this list's latest submission went to (`clock`: its index in
    /// `QueueUse`) and the value on that clock: the readback copies recorded
    /// in this generation (`crate::texture::readback`, only the entries this
    /// list noted) and the title's copies into readback buffers it reads on
    /// the CPU are stamped with it (one load each when this list recorded
    /// none). The native allocator is held until that value completed.
    pub fn stamp_clock(&mut self, clock: usize, value: u64) {
        self.sent = Some((clock, value));
        // VINT, 2026-12-30. Retire reflection descriptors by queue fence.
        if clock == 0 {
            crate::ray_regeneration::submitted((self as *const Self as usize, self.generation()), value);
        }
        if let Some(lease) = self.lease.take() {
            lease.submitted(clock, value);
        }
        self.readback.submitted_on(self as *const Self as usize, self.generation(), clock, value);
        #[cfg(feature = "diagnostics")]
        crate::present::probe::submitted(self as *const Self as usize, self.generation(), clock, value);
        if self.readback.take_title() {
            crate::resource::readback_copy::submitted(self as *const Self as usize, self.generation(), clock, value);
        }
    }

    /// A readback copy into table entry `at` (`crate::texture::readback`)
    /// was recorded on this list: named to the list's recording and noted
    /// for its submission.
    pub(super) fn recorded_readback(&self, at: usize) {
        self.recorded_readback_target(at, 0);
    }

    /// [`Self::recorded_readback`] of a copy into the target at byte
    /// `offset` of a latest-completed child.
    pub(super) fn recorded_readback_target(&self, at: usize, offset: u64) {
        crate::texture::readback::recorded_target(at, offset, self as *const Self as usize, self.generation());
        self.readback.note(at);
    }

    /// Takes what this recording built and traced.
    #[cfg(feature = "diagnostics")]
    pub(crate) fn take_structures(&self) -> Vec<crate::measure::first_trace::Step> {
        self.structures.take()
    }

    /// Records a wait for the update counter to reach `value` (the highest
    /// one wins; no history).
    pub fn wait_update(&self, value: u64) {
        self.update_wait.fetch_max(value, Ordering::AcqRel);
    }

    /// The work (draws, indirect executes, dispatches, copies) recorded
    /// since the last native close; the cut and the close record each part's
    /// share ([`crate::console::labels::ListLabels::end_work`]).
    pub(super) fn work_total(&self) -> u32 {
        Self::work_of(&self.draws, &self.dispatches, &self.copies)
    }

    fn work_of(
        draws: &std::sync::atomic::AtomicU32,
        dispatches: &std::sync::atomic::AtomicU32,
        copies: &[std::sync::atomic::AtomicU32; 2],
    ) -> u32 {
        let load = |c: &std::sync::atomic::AtomicU32| c.load(Ordering::Relaxed);
        load(draws).wrapping_add(load(dispatches)).wrapping_add(load(&copies[0])).wrapping_add(load(&copies[1]))
    }

    /// Part `part`'s recorded work (`labels::UNKNOWN_WORK` when not recorded).
    pub fn part_work(&self, part: usize) -> u32 {
        self.labels.lock().unwrap_or_else(|poison| poison.into_inner()).part_work(part)
    }

    /// The pending update wait, cleared (0: none).
    pub fn take_update_wait(&self) -> u64 {
        self.update_wait.swap(0, Ordering::AcqRel)
    }

    /// Whether an update-counter wait is pending, left in place.
    pub fn update_waits(&self) -> bool {
        self.update_wait.load(Ordering::Acquire) != 0
    }

    /// Records one label wait or write on the current part's label sync.
    pub fn record_label<T>(
        &self,
        record: impl FnOnce(&mut crate::console::labels::LabelSync) -> std::result::Result<T, &'static str>,
    ) -> std::result::Result<T, &'static str> {
        let mut labels = self.labels.lock().unwrap_or_else(|poison| poison.into_inner());
        record(&mut labels.current)
    }

    /// Reads part `part`'s label sync in place (no copy); a part past the
    /// recording reads as empty.
    pub fn read_labels(
        &self,
        part: usize,
        read: &mut dyn FnMut(&crate::console::labels::LabelSync) -> std::result::Result<(), &'static str>,
    ) -> std::result::Result<(), &'static str> {
        let labels = self.labels.lock().unwrap_or_else(|poison| poison.into_inner());
        read(labels.part(part).unwrap_or(&crate::console::labels::LabelSync::EMPTY))
    }

    /// Empties the pending label sync after the submission that carried it.
    pub fn clear_labels(&self) {
        self.labels.lock().unwrap_or_else(|poison| poison.into_inner()).clear();
    }

    /// The latest submission's fence value, or 0 when the list has not been
    /// submitted since the title's last `ResetX`.
    pub fn submitted_value(&self) -> u64 {
        self.submitted.load(Ordering::Acquire)
    }

    /// Counts `draws` on the open recording without recording any.
    #[cfg(test)]
    pub(crate) fn set_draws_for_test(&self, draws: u32) {
        self.draws.store(draws, Ordering::Relaxed);
    }

    /// The recording generation the list is on.
    pub fn generation(&self) -> u64 {
        self.generation.load(Ordering::Acquire)
    }
}

/// The first commands of a freshly reset list, before the title records:
/// the two shader-visible heaps. Answers whether they are bound. A new
/// placed render or depth target's first-use discard is not here: it runs on
/// the uploader's direct route, before every later submission (`texture::discard`).
fn opened(native: &ListHandle) -> bool {
    crate::descriptor::heaps::bind_to(native.raw())
}

/// The retirement proof: host objects are freed only after the frame fence,
/// and an unproven retirement is a named refusal that leaks instead of freeing
/// memory a running submission may still read.
impl Drop for ConsoleList {
    fn drop(&mut self) {
        // A list dropped while open is never submitted: it holds no release.
        crate::console::queue::list_gone(self as *const Self as usize);
        let Some(native) = self.native.take() else {
            // No native list was ever published: nothing host-side to retire.
            return;
        };
        // A pool list never submitted since its last reset has no work in
        // flight; nothing else can prove it without a frame fence.
        // A sealed frame list holds no host command and records no value; it
        // is released at teardown, after the queues that re-execute it.
        let proven = self.retire_proven()
            || ((self.pool || self.sealed()) && self.submitted_value() == 0);
        let parts = std::mem::take(&mut self.parts);
        let spare = std::mem::take(&mut self.spare);
        let held = std::mem::take(&mut self.held);
        if proven {
            // The allocator is a borrow; dropping it releases nothing, so the
            // title's allocator keeps the reference its own teardown releases.
            drop(native);
            drop(parts);
            drop(spare);
            drop(held);
            // Closed and never submitted. One open or sealed keeps its
            // native allocator from reuse instead.
            if self.pool && self.native_closed.load(Ordering::Relaxed) {
                if let Some(lease) = self.lease.take() {
                    lease.given_up();
                }
            }
            return;
        }
        RETIRE_REFUSALS.refuse(|| {
            format!(
                "shape=retire-unproven native_closed={} recording_open={}",
                self.native_closed(),
                self.recording_open()
            )
        });
        // The census counted it; off the product gate the refusal is named and
        // the native list is leaked rather than freed under a live submission.
        std::mem::forget(native);
        std::mem::forget(parts);
        std::mem::forget(spare);
        std::mem::forget(held);
    }
}

// No host handle is printed: the line names the console state a reader checks,
// and the native list only as present or absent.
impl std::fmt::Debug for ConsoleList {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ConsoleList")
            .field("kind", &self.kind())
            .field("closed", &self.is_closed())
            .field("recording_open", &self.recording_open())
            .field("faulted", &self.faulted())
            .field("native_closed", &self.native_closed())
            .field("native", &self.native.is_some())
            .finish()
    }
}
