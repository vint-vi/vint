//! The names of a console list's work in a profiler (`crate::measure::gpu_events`,
//! `docs/gpu-events.md`): which event is open on the native list.
//!
//! Three events nest, each closed before the one around it:
//! - the title's **draw list**, from the first command of the native list;
//! - the title's **pass**, from its marker (slot `0x238`) to the next one. The
//!   title marks where a pass begins and never where it ends;
//! - a run of acceleration-structure **builds**, to the next pipeline bind.
//!
//! They close before the native list does. A cut at a late label wait closes
//! them, and the first command of the next native list opens them again.
//!
//! A list with no host command records no event, so it is still omitted from
//! its execute. Nothing is asked per command: the hooks are the first command
//! of a native list ([`ConsoleList::native`]) and the cold places of the hang
//! report's trail ([`super::trail`]). The title may leave a draw list
//! without any of them; the work up to the next one then keeps the old name.

use super::*;
use crate::measure::gpu_events::{self as gpu, Name, OWN, TITLE, title};
use std::sync::atomic::{AtomicU8, AtomicU32};
use windows::Win32::Graphics::Direct3D12::ID3D12GraphicsCommandList;

const BUILDS_NAME: Name = Name::event("acceleration structure builds", TITLE);
const CUT_NAME: Name = Name::point("EngineHook: list split at a wait", OWN);

/// Which events are open ([`Events::open`]).
const LIST: u8 = 1;
const PASS: u8 = 2;
const BUILDS: u8 = 4;

/// The list's events, touched by its recording thread only.
pub(super) struct Events {
    open: AtomicU8,
    /// The title's draw list the open event names.
    draw_list: AtomicU32,
    /// The value of the pass being recorded, 0 for none.
    pass: AtomicU32,
    /// The native list goes on after a cut.
    cut: AtomicBool,
}

impl Events {
    pub(super) const fn new() -> Self {
        Self { open: AtomicU8::new(0), draw_list: AtomicU32::new(0), pass: AtomicU32::new(0), cut: AtomicBool::new(false) }
    }

    /// A new recording generation: the events of the one before closed with it.
    pub(super) fn reset(&self) {
        self.open.store(0, Ordering::Relaxed);
        self.pass.store(0, Ordering::Relaxed);
        self.cut.store(false, Ordering::Relaxed);
    }

    fn has(&self, event: u8) -> bool {
        self.open.load(Ordering::Relaxed) & event != 0
    }

    fn begin(&self, native: &ID3D12GraphicsCommandList, event: u8, name: &Name) {
        gpu::begin(native, name);
        self.open.fetch_or(event, Ordering::Relaxed);
    }

    /// Closes `outer` and what is open inside it.
    fn end(&self, native: &ID3D12GraphicsCommandList, outer: u8) {
        let ending = self.open.load(Ordering::Relaxed) & !(outer - 1);
        for _ in 0..ending.count_ones() {
            gpu::end(native);
        }
        self.open.fetch_and(outer - 1, Ordering::Relaxed);
    }

    /// Opens the draw list's event, if none is open, and the pass a cut
    /// closed.
    fn enter(&self, native: &ID3D12GraphicsCommandList) {
        if self.has(LIST) {
            return;
        }
        let index = gpu::draw_list();
        self.draw_list.store(index, Ordering::Relaxed);
        self.begin(native, LIST, &title::draw_list(index));
        if self.cut.swap(false, Ordering::Relaxed) {
            gpu::mark(native, &CUT_NAME);
        }
        match self.pass.load(Ordering::Relaxed) {
            0 => {}
            pass => self.begin(native, PASS, &title::pass(pass)),
        }
    }

    /// Closes the draw list's event when the title is in another one now; its
    /// pass ended with it.
    fn follow(&self, native: &ID3D12GraphicsCommandList) {
        if self.has(LIST) && gpu::draw_list() != self.draw_list.load(Ordering::Relaxed) {
            self.end(native, LIST);
            self.pass.store(0, Ordering::Relaxed);
        }
    }
}

impl ConsoleList {
    fn named(&self) -> Option<&ID3D12GraphicsCommandList> {
        gpu::on().then(|| self.native.as_ref().map(ListHandle::raw)).flatten()
    }

    /// The first host command of the native list is about to be recorded.
    #[cold]
    #[inline(never)]
    pub(super) fn first_command(&self) {
        self.commands.store(true, Ordering::Relaxed);
        // The debug layer checks a list when it is submitted, far from who
        // recorded it: the name says where in the title that was.
        #[cfg(feature = "diagnostics")]
        if let Some(native) = self.native.as_ref() {
            crate::measure::debug_name::set(native.raw(), format_args!("title list begun in draw list {}", gpu::draw_list()));
        }
        if let Some(native) = self.named() {
            self.events.enter(native);
        }
    }

    /// The title's marker of the pass `value`.
    pub(super) fn event_pass(&self, value: u32) {
        let Some(native) = self.named() else { return };
        self.events.end(native, PASS);
        self.events.pass.store(0, Ordering::Relaxed);
        self.events.follow(native);
        self.events.enter(native);
        self.events.pass.store(value, Ordering::Relaxed);
        self.events.begin(native, PASS, &title::pass(value));
    }

    /// The first pipeline bind of the native list or after a marker or a run
    /// of builds. A bind is no command: it opens nothing.
    pub(super) fn event_bound(&self) {
        let Some(native) = self.named() else { return };
        self.events.end(native, BUILDS);
        if self.events.has(LIST) {
            self.events.follow(native);
            self.events.enter(native);
        }
    }

    /// The first build of a run.
    pub(super) fn event_builds(&self) {
        let Some(native) = self.named() else { return };
        if !self.events.has(BUILDS) {
            self.events.follow(native);
            self.events.enter(native);
            self.events.begin(native, BUILDS, &BUILDS_NAME);
        }
    }

    /// The native list is about to close.
    pub(super) fn events_end(&self) {
        if self.events.has(LIST)
            && let Some(native) = self.native.as_ref()
        {
            self.events.end(native.raw(), LIST);
        }
    }

    /// As [`Self::events_end`], and the recording goes on in another list.
    pub(super) fn events_cut(&self) {
        self.events_end();
        self.events.cut.store(true, Ordering::Relaxed);
    }
}
