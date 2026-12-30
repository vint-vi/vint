//! Diagnostics build only: the top-level nodes as
//! [`enginehook_d3d12::measure::first_trace`] asks for them. What it knows of
//! a structure lies in the structure's own entry and goes with it.

use enginehook_d3d12::measure::first_trace::{FirstBuild, Sent, Structures, Watch};
use enginehook_d3d12::measure::gpu_trail::Programs;

use super::{Content, Nodes, Top};

impl Nodes {
    /// Runs `with` on the top-level node published at `va`.
    fn on_top<R>(&self, va: u64, with: impl FnOnce(&mut Top) -> R) -> Option<R> {
        self.lock().tops.get_mut(&va).map(with)
    }
}

impl Structures for Nodes {
    fn frame(&self) -> u64 {
        crate::device::owner().map_or(0, |owner| owner.book().freed().frame())
    }

    fn first_build(&self, va: u64) -> Option<FirstBuild> {
        self.on_top(va, |top| match top.content {
            _ if top.watch.is_built() => FirstBuild::Submitted,
            Content::Never => FirstBuild::NotRecorded,
            Content::Empty | Content::Instances(_) => FirstBuild::Recorded,
        })
    }

    fn built(&self, va: u64, at: Sent) -> bool {
        self.on_top(va, |top| top.watch.built(at)).unwrap_or(false)
    }

    fn traced(&self, va: u64, programs: Programs, at: Sent) -> bool {
        self.on_top(va, |top| top.watch.traced(programs, at)).unwrap_or(false)
    }

    fn ended(&self, frame: u64) -> (Vec<(u64, Watch)>, bool) {
        let mut inner = self.lock();
        let ended = inner.tops.iter_mut().filter_map(|(&va, top)| Some((va, top.watch.ended(frame)?))).collect();
        (ended, inner.tops.values().any(|top| top.watch.is_open()))
    }
}
