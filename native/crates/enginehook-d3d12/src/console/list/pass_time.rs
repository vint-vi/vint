//! The measuring build's GPU time on a console list (`crate::measure::gpu_time`): the
//! slots tell the list's cursors what happened, and the cursors answer where
//! a timestamp goes.
//!
//! Two compile-time tiers:
//! - `telemetry` (partial): only the per-pass and per-list hooks — the
//!   title's pass-marker writes, label cuts and the list's close and reset.
//!   Each native part also gets an open and a close timestamp
//!   (`gpu_time::frame_on`), which time the executes and what the part holds
//!   outside the markers; nothing is resolved in the list. Until a part's
//!   first marker the work slots note their kind, first and last pipeline
//!   (`gpu_time::unmarked`): one load and test per command, two of each per
//!   pipeline bind and the title's render phase at the first work after one,
//!   never a timestamp. In a statistics generation the mesh
//!   executes, root-signature and quad-mask variant binds are counted too
//!   (`gpu_time::tally`): one flag test in every other generation.
//! - `telemetry-full`: also the hot hooks (every draw, dispatch, indirect
//!   execute, pipeline and render-target bind), which feed the program and
//!   pass cursors and the mesh runs.
//!
//! Without `telemetry` [`PassCursor`] is zero-sized and every hook here is an
//! empty inline call.

/// Non-dispatch GPU work that ends the open program run and gets a row of
/// its own (full tier; elsewhere the hook compiles nothing).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Other {
    /// Acceleration-structure builds with their injected decode passes, by
    /// the span that times them.
    AccelBuild(crate::measure::gpu_time::SpanKind),
    /// An acceleration-structure copy.
    AccelCopy,
    /// Texture and resource copies.
    Copy,
}

/// A command a list part records that cannot open a pass: counted for the
/// full tier's list split (`gpu_time::lists`), one bit of the part's kinds of
/// work in the partial tier (`gpu_time::unmarked`), nothing without telemetry.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Cmd {
    /// A title barrier call.
    Barrier,
    /// A render-target or depth clear.
    Clear,
    Resolve,
    /// A buffer copy or `CopyResource`.
    Copy,
    /// The title's own GPU timestamp write and its resolve.
    Query,
    /// Work the backend inserts (depth companion and readback copies,
    /// ordered label barriers).
    Own,
}

#[cfg(feature = "telemetry")]
mod on {
    use std::cell::UnsafeCell;

    use windows::Win32::Graphics::Direct3D12::ID3D12GraphicsCommandList;

    use super::super::{this_ref, ConsoleList, This};
    use crate::measure::gpu_time::marker::Marker;
    #[cfg(feature = "telemetry-full")]
    use crate::measure::gpu_time::pass::Cursor;
    use crate::measure::gpu_time::program::Cursor as ProgramCursor;
    use crate::measure::gpu_time::program_on;
    #[cfg(not(feature = "telemetry-full"))]
    use crate::measure::gpu_time::unmarked::{MarkedHead, Ops, PartNote};

    /// The list's cursors, touched only by its recording thread (as the
    /// carried bind state) and by its close.
    pub struct PassCursor {
        /// The `gpu-pass` spans (full tier).
        #[cfg(feature = "telemetry-full")]
        pass: Box<UnsafeCell<Cursor>>,
        /// The program block: engine passes, and in the full tier the
        /// program runs and the mesh runs.
        program: Box<UnsafeCell<ProgramCursor>>,
        /// The list split's part (full tier, `gpu_time::lists`).
        #[cfg(feature = "telemetry-full")]
        part: Box<UnsafeCell<crate::measure::gpu_time::lists::Part>>,
        /// The open native part's id on its ring (partial tier; 0: none).
        #[cfg(not(feature = "telemetry-full"))]
        stamp: std::cell::Cell<u64>,
        /// What the open part recorded before its first marker (partial tier).
        #[cfg(not(feature = "telemetry-full"))]
        note: PartNote,
        /// The open part's acceleration-structure work (partial tier, bits of
        /// `gpu_time::exposed::ACCEL_NAMES`).
        #[cfg(not(feature = "telemetry-full"))]
        accel: std::cell::Cell<u8>,
        /// The generation counts its mesh executes (`gpu_time::tally`): the
        /// one flag the hooks test in every other generation.
        counting: std::cell::Cell<bool>,
        /// The generation's barriers and labels are sorted
        /// (`gpu_time::barriers`, partial tier).
        #[cfg(not(feature = "telemetry-full"))]
        sorting: std::cell::Cell<bool>,
        #[cfg(not(feature = "telemetry-full"))]
        census: Box<UnsafeCell<crate::measure::gpu_time::barriers::ListCensus>>,
        compute_list: bool,
    }

    // SAFETY: one recording thread at a time (type doc).
    unsafe impl Sync for PassCursor {}
    // SAFETY: as above.
    unsafe impl Send for PassCursor {}

    impl PassCursor {
        pub fn new(compute_list: bool) -> Self {
            Self {
                #[cfg(feature = "telemetry-full")]
                pass: Box::new(UnsafeCell::new(Cursor::new(compute_list))),
                program: Box::new(UnsafeCell::new(ProgramCursor::for_list(compute_list))),
                #[cfg(feature = "telemetry-full")]
                part: Box::new(UnsafeCell::new(crate::measure::gpu_time::lists::Part::default())),
                #[cfg(not(feature = "telemetry-full"))]
                stamp: std::cell::Cell::new(0),
                #[cfg(not(feature = "telemetry-full"))]
                note: PartNote::default(),
                #[cfg(not(feature = "telemetry-full"))]
                accel: std::cell::Cell::new(0),
                counting: std::cell::Cell::new(false),
                #[cfg(not(feature = "telemetry-full"))]
                sorting: std::cell::Cell::new(false),
                #[cfg(not(feature = "telemetry-full"))]
                census: Box::default(),
                compute_list,
            }
        }

        #[cfg(feature = "telemetry-full")]
        #[allow(clippy::mut_from_ref)]
        pub(super) fn part(&self) -> &mut crate::measure::gpu_time::lists::Part {
            // SAFETY: one recording thread, one call at a time (type doc).
            unsafe { &mut *self.part.get() }
        }

        #[allow(clippy::mut_from_ref)]
        pub(in crate::console::list) fn program(&self) -> &mut ProgramCursor {
            // SAFETY: one recording thread, one call at a time (type doc).
            unsafe { &mut *self.program.get() }
        }

        /// One recorded command of kind `op` (partial tier).
        #[cfg(not(feature = "telemetry-full"))]
        #[inline(always)]
        pub(super) fn note(&self, op: Ops) {
            self.note.note(op, crate::measure::gpu_time::cull_on::phase);
            if let Some(census) = self.sorted() {
                census.command(op);
            }
        }

        /// The census of a generation that sorts its barriers.
        #[cfg(not(feature = "telemetry-full"))]
        #[inline(always)]
        #[allow(clippy::mut_from_ref)]
        fn sorted(&self) -> Option<&mut crate::measure::gpu_time::barriers::ListCensus> {
            // SAFETY: one recording thread, one call at a time (type doc).
            self.sorting.get().then(|| unsafe { &mut *self.census.get() })
        }

        /// A pipeline bind (partial tier).
        #[cfg(not(feature = "telemetry-full"))]
        #[inline(always)]
        pub(super) fn bind(&self, host: usize) {
            self.note.pipeline(host);
        }

        /// Acceleration-structure work of kind bit `bit` (partial tier).
        #[cfg(not(feature = "telemetry-full"))]
        pub(super) fn accel(&self, bit: u8) {
            self.accel.set(self.accel.get() | bit);
        }

        /// The cursor of a generation that counts its mesh executes.
        #[inline(always)]
        fn tallied(&self) -> Option<&mut ProgramCursor> {
            self.counting.get().then(|| self.program())
        }

        #[cfg(feature = "telemetry-full")]
        #[allow(clippy::mut_from_ref)]
        pub(super) fn get(&self) -> &mut Cursor {
            // SAFETY: one recording thread, one call at a time (type doc).
            unsafe { &mut *self.pass.get() }
        }
    }

    /// The title's pass-marker write at `offset` bytes into its marker block
    /// (`markers.rs`): the open engine pass ends and the marker's begins.
    pub(in crate::console::list) fn marker(this: This, list: &ID3D12GraphicsCommandList, offset: u64, value: u32) {
        let Some(owner) = this_ref(this) else { return };
        #[cfg(feature = "telemetry-full")]
        super::note(owner, list, crate::measure::gpu_time::lists::Op::Marker);
        let program = owner.pass.program();
        if program.wants_block() {
            program_on::reserve(program);
        }
        let index = program.marker(Marker::at(offset, value));
        if let Some(index) = index {
            program_on::stamp(list, program, index);
        }
        #[cfg(not(feature = "telemetry-full"))]
        if let (Some(head), Some(end)) = (owner.pass.note.marker(index.is_some()), index) {
            // No rings: no part, nothing to time.
            let part = owner.pass.stamp.get();
            if part != 0 {
                program.heads.push(MarkedHead { part, end, head });
                program.name_head(part, Some(end), head);
            }
        }
        program_on::stats_ops(list, program);
    }

    /// One mesh execute about to be recorded (`gpu_time::tally`): one flag
    /// test outside the statistics generations.
    #[inline(always)]
    pub(super) fn tally_mesh(owner: &ConsoleList, list: &ID3D12GraphicsCommandList) {
        let Some(program) = owner.pass.tallied() else { return };
        if program.wants_block() {
            program_on::reserve(program);
        }
        #[cfg(feature = "telemetry-full")]
        let pipeline = program.bound();
        #[cfg(not(feature = "telemetry-full"))]
        let pipeline = owner.pass.note.bound();
        program.mesh_tally(pipeline, cfg!(not(feature = "telemetry-full")));
        program_on::stats_ops(list, program);
    }

    /// A graphics root signature bind (its host pointer).
    #[inline(always)]
    pub(in crate::console::list) fn root_signature(this: This, host: usize) {
        if let Some(program) = this_ref(this).and_then(|list| list.pass.tallied()) {
            program.tally.root(host);
        }
    }

    /// A bind of the bound pipeline's quad-mask variant.
    #[inline(always)]
    pub(in crate::console::list) fn quad_variant(this: This) {
        if let Some(program) = this_ref(this).and_then(|list| list.pass.tallied()) {
            program.tally.quad_variant();
        }
    }

    /// A `DispatchMesh` of the title, about to be recorded.
    #[inline(always)]
    pub(in crate::console::list) fn mesh_direct(this: This) {
        if let Some(program) = this_ref(this).and_then(|list| list.pass.tallied()) {
            program.tally.direct();
        }
    }

    impl ConsoleList {
        /// The open part ends (partial tier): the open pass or head ends in
        /// `list`, and the part closes for its execute. The list's statistics
        /// queries still have to be recorded.
        #[cfg(not(feature = "telemetry-full"))]
        fn part_end(&self, list: &ID3D12GraphicsCommandList) -> (u64, Option<crate::measure::gpu_time::unmarked::Head>) {
            let (part, head) = (self.pass.stamp.replace(0), self.pass.note.close());
            let program = self.pass.program();
            if let Some(index) = program.end() {
                program_on::stamp(list, program, index);
            }
            if let Some(head) = head.filter(|_| part != 0) {
                program.name_head(part, None, head);
            }
            (part, head)
        }

        /// A checked `Barrier` call of the title (`gpu_time::barriers`).
        #[cfg(not(feature = "telemetry-full"))]
        pub(in crate::console::list) fn sort_barriers(&self, barriers: impl Iterator<Item = crate::measure::gpu_time::barriers::Shape>) {
            if let Some(census) = self.pass.sorted() {
                let marker = self.pass.program().current().map(|m| (m.cell, m.value));
                census.place(self.pass.stamp.get(), marker);
                census.call(crate::measure::gpu_time::cull_on::phase(), barriers);
            }
        }

        /// A label wait (`write` false) or write the title recorded here.
        #[cfg(not(feature = "telemetry-full"))]
        pub(in crate::console::list) fn sort_label(&self, label: u8, write: bool) {
            let Some(census) = self.pass.sorted() else { return };
            let phase = crate::measure::gpu_time::cull_on::phase();
            if write {
                census.label_write(phase, label);
            } else {
                census.label_wait(phase, label);
            }
        }

        /// A label cut: the open span ends in the closing part.
        pub(in crate::console::list) fn pass_gap(&self, list: &ID3D12GraphicsCommandList) {
            #[cfg(feature = "telemetry-full")]
            crate::measure::gpu_time::lists_on::close_begin(list, self.pass.part());
            #[cfg(feature = "telemetry-full")]
            {
                let cursor = self.pass.get();
                if let Some(index) = cursor.end() {
                    crate::measure::gpu_time::pass_on::stamp(list, cursor, index);
                }
            }
            #[cfg(not(feature = "telemetry-full"))]
            let (part, head) = self.part_end(list);
            #[cfg(not(feature = "telemetry-full"))]
            if let Some(census) = self.pass.sorted() {
                census.part_end();
            }
            let program = self.pass.program();
            #[cfg(feature = "telemetry-full")]
            if let Some(index) = program.end() {
                program_on::stamp(list, program, index);
            }
            program_on::stats_ops(list, program);
            #[cfg(feature = "telemetry-full")]
            crate::measure::gpu_time::lists_on::close_end(list, self.pass.part());
            #[cfg(not(feature = "telemetry-full"))]
            crate::measure::gpu_time::frame_on::close(list, self.pass.compute_list, part, head, self.pass.accel.get());
        }

        /// The far side of a label cut: the new native list is a new part.
        pub(in crate::console::list) fn pass_part(&self) {
            #[cfg(feature = "telemetry-full")]
            if let Some(native) = self.native.as_ref() {
                crate::measure::gpu_time::lists_on::open(native.raw(), self.pass.part(), self.pass.compute_list);
            }
            #[cfg(not(feature = "telemetry-full"))]
            if let Some(native) = self.native.as_ref() {
                self.pass.stamp.set(crate::measure::gpu_time::frame_on::open(native.raw(), self.pass.compute_list));
                self.pass.accel.set(0);
                // `Some` only on the far side of a label cut.
                self.pass.note.open(self.pass.program().current());
            }
        }

        /// A recorded command that opens no pass (`Cmd`).
        #[cfg_attr(not(feature = "telemetry-full"), inline(always))]
        pub(in crate::console::list) fn pass_cmd(&self, _cmd: super::Cmd) {
            #[cfg(not(feature = "telemetry-full"))]
            self.pass.note(super::cold::cmd_ops(_cmd));
            #[cfg(feature = "telemetry-full")]
            if let Some(native) = self.native.as_ref() {
                super::note(self, native.raw(), super::cmd_op(_cmd));
            }
        }

        /// The native close: the block is resolved in the closing list.
        pub(in crate::console::list) fn pass_close(&self, list: &ID3D12GraphicsCommandList) {
            #[cfg(feature = "telemetry-full")]
            crate::measure::gpu_time::lists_on::close_begin(list, self.pass.part());
            #[cfg(feature = "telemetry-full")]
            crate::measure::gpu_time::pass_on::close(list, self.pass.get());
            #[cfg(not(feature = "telemetry-full"))]
            let (part, head) = self.part_end(list);
            #[cfg(not(feature = "telemetry-full"))]
            if let Some(census) = self.pass.sorted() {
                crate::measure::gpu_time::barriers_on::close(census);
                self.pass.sorting.set(false);
            }
            program_on::close(list, self.pass.program());
            #[cfg(feature = "telemetry-full")]
            crate::measure::gpu_time::lists_on::close_end(list, self.pass.part());
            #[cfg(not(feature = "telemetry-full"))]
            crate::measure::gpu_time::frame_on::close(list, self.pass.compute_list, part, head, self.pass.accel.get());
        }

        /// A new generation.
        pub(in crate::console::list) fn pass_reset(&self) {
            #[cfg(feature = "telemetry-full")]
            self.pass.get().reset();
            let program = self.pass.program();
            program.reset();
            program.counting = !self.pass.compute_list && crate::measure::gpu_time::stats_generation();
            self.pass.counting.set(program.counting);
            #[cfg(not(feature = "telemetry-full"))]
            {
                self.pass.sorting.set(crate::measure::gpu_time::stats_generation());
                if let Some(census) = self.pass.sorted() {
                    census.begin(self.pass.compute_list);
                    if crate::measure::gpu_time::barriers_on::listed() {
                        census.keep_lines();
                    }
                }
            }
            #[cfg(not(feature = "telemetry-full"))]
            self.pass.note.reset();
            self.pass_part();
        }
    }
}

/// The full tier's list-split helpers (`gpu_time::lists`).
#[cfg(feature = "telemetry-full")]
mod split {
    use windows::Win32::Graphics::Direct3D12::ID3D12GraphicsCommandList;

    use super::super::ConsoleList;
    use crate::measure::gpu_time::lists::Op;

    /// One recorded op of `owner`'s current part: counted, and the part's
    /// first-call timestamp written when it is the first.
    pub(in crate::console::list) fn note(owner: &ConsoleList, list: &ID3D12GraphicsCommandList, op: Op) {
        let part = owner.pass.part();
        if part.note(op) {
            crate::measure::gpu_time::lists_on::first(list, part);
        }
    }

    pub(in crate::console::list) fn cmd_op(cmd: super::Cmd) -> Op {
        match cmd {
            super::Cmd::Barrier => Op::Barrier,
            super::Cmd::Clear => Op::Clear,
            super::Cmd::Resolve => Op::Resolve,
            super::Cmd::Copy => Op::Copy,
            super::Cmd::Query => Op::Query,
            super::Cmd::Own => Op::Own,
        }
    }
}

#[cfg(feature = "telemetry-full")]
use split::{cmd_op, note};

/// The hot hooks of the full tier (per draw, dispatch, execute and bind).
#[cfg(feature = "telemetry-full")]
mod hot {
    use windows::Win32::Graphics::Direct3D12::{ID3D12GraphicsCommandList, ID3D12Resource, D3D12_CPU_DESCRIPTOR_HANDLE};

    use super::super::{this_ref, This};
    use crate::measure::gpu_time::pass::Cursor;
    use crate::measure::gpu_time::program::Cursor as ProgramCursor;
    use crate::measure::gpu_time::lists::Op;
    use crate::measure::gpu_time::{pass_on, program_on, Work};

    fn cursor(this: This) -> Option<&'static mut Cursor> {
        this_ref(this).map(|list| list.pass.get())
    }

    fn mark(list: &ID3D12GraphicsCommandList, cursor: &mut Cursor, index: Option<u16>) {
        if let Some(index) = index {
            pass_on::stamp(list, cursor, index);
        }
    }

    fn ready(cursor: &mut Cursor) {
        if cursor.wants_block() {
            pass_on::reserve(cursor);
        }
    }

    fn program(this: This) -> Option<&'static mut ProgramCursor> {
        let program = this_ref(this).map(|l| l.pass.program())?;
        if program.wants_block() {
            program_on::reserve(program);
        }
        if program.detail {
            program.phase = crate::measure::gpu_time::cull_on::phase();
        }
        Some(program)
    }

    /// `OMSetRenderTargets` with the native handles the host took.
    pub(in crate::console::list) fn targets(
        this: This,
        list: &ID3D12GraphicsCommandList,
        colors: &[D3D12_CPU_DESCRIPTOR_HANDLE],
        depth: Option<D3D12_CPU_DESCRIPTOR_HANDLE>,
    ) {
        let Some(cursor) = cursor(this) else { return };
        ready(cursor);
        let mut handles = [0usize; crate::measure::gpu_time::pass::TARGETS];
        let count = colors.len().min(handles.len());
        for (slot, handle) in colors.iter().take(count).enumerate() {
            handles[slot] = handle.ptr;
        }
        let targets = pass_on::targets_of(&handles[..count], depth.map(|d| d.ptr));
        let index = cursor.targets(targets);
        mark(list, cursor, index);
    }

    /// One draw, dispatch or non-mesh indirect execute.
    pub(in crate::console::list) fn work(this: This, list: &ID3D12GraphicsCommandList, work: Work) {
        if let Some(owner) = this_ref(this) {
            let op = match work {
                Work::Draw => Op::Draw,
                Work::Dispatch => Op::Dispatch,
                Work::Indirect | Work::None => Op::Indirect,
            };
            super::note(owner, list, op);
        }
        if work == Work::Draw {
            crate::measure::shadow_lights::draw();
        }
        let Some(cursor) = cursor(this) else { return };
        ready(cursor);
        let index = cursor.work(work);
        mark(list, cursor, index);
        if let Some(program) = program(this) {
            if let Some(index) = program.work(work) {
                program_on::stamp(list, program, index);
            }
            program_on::stats_ops(list, program);
        }
    }

    /// One mesh execute on argument buffer `key` at `offset`: an indirect
    /// execute for the pass and program cursors, and a member of the list's
    /// run of consecutive mesh executes (`gpu_time::mesh`), which writes a
    /// timestamp only where a run begins.
    pub(in crate::console::list) fn mesh(this: This, list: &ID3D12GraphicsCommandList, key: usize, offset: u64) {
        crate::measure::gpu_time::note_execute(key);
        if let Some(owner) = this_ref(this) {
            super::note(owner, list, Op::Indirect);
        }
        let Some(cursor) = cursor(this) else { return };
        ready(cursor);
        let index = cursor.work(Work::Indirect);
        mark(list, cursor, index);
        if let Some(program) = program(this) {
            if let Some(index) = program.work_mesh() {
                program_on::stamp(list, program, index);
            }
            if let Some(index) = program.mesh_begin(key, offset) {
                program_on::stamp(list, program, index);
            }
            program_on::stats_ops(list, program);
        }
        if let Some(owner) = this_ref(this) {
            super::on::tally_mesh(owner, list);
        }
    }

    /// The group count of the newest mesh execute, sampled while the title's
    /// argument buffer is in copy-source access (`gpu_time::work`).
    pub(in crate::console::list) fn mesh_sample(this: This, list: &ID3D12GraphicsCommandList, arguments: &ID3D12Resource, offset: u64) {
        if let Some(program) = this_ref(this).map(|l| l.pass.program()) {
            program_on::mesh_sample(list, program, arguments, offset);
        }
    }

    /// A non-mesh indirect execute on `signature`: the bound program's group
    /// counts, when it is due a sample (`gpu_time::indirect_groups`).
    pub(in crate::console::list) fn indirect_groups(
        this: This,
        list: &ID3D12GraphicsCommandList,
        signature: usize,
        arguments: &ID3D12Resource,
        offset: u64,
    ) {
        if let Some(owner) = this_ref(this) {
            let pipeline = owner.pass.program().bound();
            crate::measure::gpu_time::indirect_groups::sample(list, owner.barriers.as_ref(), signature, arguments, offset, pipeline);
        }
    }

    /// A direct dispatch of the bound program: its largest group counts
    /// (`gpu_time::indirect_groups`).
    pub(in crate::console::list) fn dispatch_groups(this: This, groups: [u32; 3]) {
        if let Some(owner) = this_ref(this) {
            crate::measure::gpu_time::indirect_groups::direct(owner.pass.program().bound(), groups);
        }
    }

    /// Non-dispatch GPU work recorded on the list: ends the open program run, so the
    /// work is a row of its own.
    pub fn other(this: This, list: &ID3D12GraphicsCommandList, what: super::Other) {
        if let Some(owner) = this_ref(this) {
            super::note(owner, list, Op::TextureCopy);
        }
        let pseudo = match what {
            super::Other::AccelBuild(_) | super::Other::AccelCopy => crate::measure::gpu_time::program::ACCEL_BUILD,
            super::Other::Copy => crate::measure::gpu_time::program::COPY,
        };
        if let Some(program) = program(this) {
            if let Some(index) = program.other(pseudo) {
                program_on::stamp(list, program, index);
            }
            program_on::stats_ops(list, program);
        }
    }

    /// A pipeline bind (the console object's base host pipeline).
    pub(in crate::console::list) fn pipeline(this: This, host: usize) {
        if let Some(list) = this_ref(this) {
            list.pass.get().pipeline(host);
            list.pass.program().pipeline(host);
        }
    }
}

/// The hot hooks below the full tier: the partial tier notes the kind of work
/// (`gpu_time::unmarked`), the default build compiles nothing.
#[cfg(not(feature = "telemetry-full"))]
mod cold {
    use windows::Win32::Graphics::Direct3D12::{ID3D12GraphicsCommandList, ID3D12Resource, D3D12_CPU_DESCRIPTOR_HANDLE};

    use super::super::This;
    #[cfg(feature = "telemetry")]
    use crate::measure::gpu_time::unmarked::Ops;
    use crate::measure::gpu_time::Work;

    #[cfg(feature = "telemetry")]
    #[inline(always)]
    fn note(this: This, op: Ops) {
        if let Some(list) = super::super::this_ref(this) {
            list.pass.note(op);
        }
    }

    #[cfg(feature = "telemetry")]
    #[inline(always)]
    pub(super) fn cmd_ops(cmd: super::Cmd) -> Ops {
        match cmd {
            super::Cmd::Barrier => Ops::BARRIER,
            super::Cmd::Clear => Ops::CLEAR,
            super::Cmd::Resolve => Ops::RESOLVE,
            super::Cmd::Copy => Ops::COPY,
            super::Cmd::Query => Ops::QUERY,
            super::Cmd::Own => Ops::OWN,
        }
    }

    #[inline(always)]
    pub(in crate::console::list) fn targets(
        _this: This,
        _list: &ID3D12GraphicsCommandList,
        _colors: &[D3D12_CPU_DESCRIPTOR_HANDLE],
        _depth: Option<D3D12_CPU_DESCRIPTOR_HANDLE>,
    ) {
    }

    #[inline(always)]
    pub(in crate::console::list) fn work(_this: This, _list: &ID3D12GraphicsCommandList, _work: Work) {
        #[cfg(feature = "telemetry")]
        if _work == Work::Draw {
            crate::measure::shadow_lights::draw();
        }
        #[cfg(feature = "telemetry")]
        note(
            _this,
            match _work {
                Work::Draw => Ops::DRAW,
                Work::Dispatch => Ops::DISPATCH,
                Work::Indirect | Work::None => Ops::INDIRECT,
            },
        );
    }

    #[inline(always)]
    pub(in crate::console::list) fn mesh(_this: This, _list: &ID3D12GraphicsCommandList, _key: usize, _offset: u64) {
        #[cfg(feature = "telemetry")]
        if let Some(owner) = super::super::this_ref(_this) {
            owner.pass.note(Ops::MESH);
            super::on::tally_mesh(owner, _list);
        }
    }

    #[inline(always)]
    pub(in crate::console::list) fn mesh_sample(_this: This, _list: &ID3D12GraphicsCommandList, _arguments: &ID3D12Resource, _offset: u64) {}

    #[inline(always)]
    pub(in crate::console::list) fn indirect_groups(
        _this: This,
        _list: &ID3D12GraphicsCommandList,
        _signature: usize,
        _arguments: &ID3D12Resource,
        _offset: u64,
    ) {
    }

    #[inline(always)]
    pub(in crate::console::list) fn dispatch_groups(_this: This, _groups: [u32; 3]) {}

    #[inline(always)]
    pub fn other(_this: This, _list: &ID3D12GraphicsCommandList, _what: super::Other) {
        #[cfg(feature = "telemetry")]
        if let Some(list) = super::super::this_ref(_this) {
            let accel = match _what {
                super::Other::AccelBuild(kind) => crate::measure::gpu_time::exposed::accel_bit(kind),
                super::Other::AccelCopy => crate::measure::gpu_time::exposed::ACCEL_COPY,
                super::Other::Copy => {
                    list.pass.note(Ops::COPY);
                    return;
                }
            };
            list.pass.note(Ops::ACCEL);
            list.pass.accel(accel);
        }
    }

    #[inline(always)]
    pub(in crate::console::list) fn pipeline(_this: This, _host: usize) {
        #[cfg(feature = "telemetry")]
        if let Some(list) = super::super::this_ref(_this) {
            list.pass.bind(_host);
        }
    }
}

#[cfg(not(feature = "telemetry"))]
mod off {
    use windows::Win32::Graphics::Direct3D12::ID3D12GraphicsCommandList;

    use super::super::{ConsoleList, This};

    /// Zero-sized without the `telemetry` feature.
    pub struct PassCursor;

    impl PassCursor {
        #[inline(always)]
        pub fn new(_compute_list: bool) -> Self {
            Self
        }
    }

    #[inline(always)]
    pub(in crate::console::list) fn marker(_this: This, _list: &ID3D12GraphicsCommandList, _offset: u64, _value: u32) {}

    #[inline(always)]
    pub(in crate::console::list) fn root_signature(_this: This, _host: usize) {}

    #[inline(always)]
    pub(in crate::console::list) fn quad_variant(_this: This) {}

    #[inline(always)]
    pub(in crate::console::list) fn mesh_direct(_this: This) {}

    impl ConsoleList {
        #[inline(always)]
        pub(in crate::console::list) fn pass_gap(&self, _list: &ID3D12GraphicsCommandList) {}
        #[inline(always)]
        pub(in crate::console::list) fn pass_close(&self, _list: &ID3D12GraphicsCommandList) {}
        #[inline(always)]
        pub(in crate::console::list) fn pass_reset(&self) {}
        #[inline(always)]
        pub(in crate::console::list) fn pass_part(&self) {}
        #[inline(always)]
        pub(in crate::console::list) fn pass_cmd(&self, _cmd: super::Cmd) {}
    }
}

/// A command that opens no pass, recorded on the list `this` (`Cmd`):
/// nothing without telemetry.
#[inline(always)]
pub(super) fn cmd(this: super::This, cmd: Cmd) {
    #[cfg(feature = "telemetry")]
    if let Some(owner) = super::this_ref(this) {
        owner.pass_cmd(cmd);
    }
    #[cfg(not(feature = "telemetry"))]
    let _ = (this, cmd);
}

#[cfg(not(feature = "telemetry-full"))]
pub(super) use cold::{dispatch_groups, indirect_groups, mesh, mesh_sample, pipeline, targets, work};
#[cfg(not(feature = "telemetry-full"))]
pub use cold::other;
#[cfg(feature = "telemetry-full")]
pub(super) use hot::{dispatch_groups, indirect_groups, mesh, mesh_sample, pipeline, targets, work};
#[cfg(feature = "telemetry-full")]
pub use hot::other;
#[cfg(not(feature = "telemetry"))]
pub use off::PassCursor;
#[cfg(not(feature = "telemetry"))]
pub(super) use off::{marker, mesh_direct, quad_variant, root_signature};
#[cfg(feature = "telemetry")]
pub use on::PassCursor;
#[cfg(feature = "telemetry")]
pub(super) use on::{marker, mesh_direct, quad_variant, root_signature};
