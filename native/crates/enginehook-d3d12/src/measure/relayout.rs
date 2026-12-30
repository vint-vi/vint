//! Measuring build: whether another queue may read a texture while an upload
//! list moves its layout. Counted `texture/overwrite-relayout`; here one line per case
//! says which texture, how many views of it were made, and what the compute
//! queues ran meanwhile. The direct queue runs the move itself, so its own lists are
//! before it or after it.
//!
//! **Reading the line.** `no reader`: no shader view was ever made of the
//! texture, or no compute work between the record and the end of the copy:
//! nobody could read it in between. `possible`: both were there; the work is listed with its labels.
//! It is no proof that this work read this texture.

use std::collections::HashMap;
use std::fmt::Write as _;
use std::sync::atomic::{AtomicU32, Ordering::Relaxed};
use std::sync::{Mutex, PoisonError};

use enginehook_core::point::QueueId;
use windows::Win32::Graphics::Direct3D12::{D3D12_BARRIER_LAYOUT, D3D12_BARRIER_LAYOUT_COMMON, ID3D12Resource};
use windows::core::Interface as _;

use crate::console::queue::ledger::{self, Issue};

/// Lines of a run; the counter goes on.
const LINES: u32 = 64;
/// Pieces of work a line names.
const NAMED: usize = 8;

static SAID: AtomicU32 = AtomicU32::new(0);
/// Shader views made, by the resource's address. An address used again keeps
/// the count of the texture before: too many is not too few.
static VIEWS: Mutex<Option<HashMap<usize, u32>>> = Mutex::new(None);

/// A shader view of `resource` was made.
pub(crate) fn viewed(resource: Option<&ID3D12Resource>) {
    if let Some(resource) = resource {
        *VIEWS.lock().unwrap_or_else(PoisonError::into_inner).get_or_insert_default().entry(resource.as_raw() as usize).or_default() += 1;
    }
}

fn views(resource: usize) -> u32 {
    VIEWS.lock().unwrap_or_else(PoisonError::into_inner).as_ref().and_then(|views| views.get(&resource).copied()).unwrap_or(0)
}

fn texture(resource: &ID3D12Resource) -> String {
    // SAFETY: a live resource's description.
    let desc = unsafe { resource.GetDesc() };
    format!("{}x{}x{} mips={} format={} at {:#x}", desc.Width, desc.Height, desc.DepthOrArraySize, desc.MipLevels, desc.Format.0, resource.as_raw() as usize)
}

/// The copy out of a static texture that rests in another layout than `COMMON`.
pub struct Window {
    texture: String,
    resource: usize,
    rest: D3D12_BARRIER_LAYOUT,
    /// Per compute queue what it had finished before the copy was recorded.
    before: Vec<(QueueId, u64)>,
}

impl Window {
    /// Before the copy is recorded; nothing for a texture read in `COMMON`.
    pub fn open(resource: &ID3D12Resource, rest: D3D12_BARRIER_LAYOUT) -> Option<Self> {
        (rest != D3D12_BARRIER_LAYOUT_COMMON).then(|| Self {
            texture: texture(resource),
            resource: resource.as_raw() as usize,
            rest,
            before: ledger::compute_work().into_iter().map(|(queue, done, _)| (queue, done)).collect(),
        })
    }

    /// The copy ran.
    pub fn close(self) {
        if SAID.fetch_add(1, Relaxed) >= LINES {
            return;
        }
        let work: Vec<(QueueId, Vec<Issue>)> = ledger::compute_work().into_iter().map(|(queue, _, issues)| (queue, meanwhile(&self.before, queue, issues))).collect();
        let views = views(self.resource);
        let (verdict, work) = verdict(views, &work);
        tracing::info!(target: "perf", texture = %self.texture, rest = self.rest.0, views, "layout moved for a CPU read: {verdict}{work}");
    }
}

/// The work of `queue` that was not finished `before`.
fn meanwhile(before: &[(QueueId, u64)], queue: QueueId, issues: Vec<Issue>) -> Vec<Issue> {
    let done = before.iter().find(|(of, _)| *of == queue).map_or(0, |(_, done)| *done);
    issues.into_iter().filter(|issue| issue.value > done && issue.lists != 0).collect()
}

fn verdict(views: u32, work: &[(QueueId, Vec<Issue>)]) -> (&'static str, String) {
    let ran = work.iter().map(|(_, issues)| issues.len()).sum::<usize>();
    if views == 0 {
        return ("no reader (no view)", format!("; compute submissions meanwhile: {ran}"));
    }
    if ran == 0 {
        return ("no reader (no compute work meanwhile)", String::new());
    }
    let mut named = format!("; compute submissions meanwhile: {ran}");
    for (queue, issue) in work.iter().flat_map(|(queue, issues)| issues.iter().map(move |issue| (queue, issue))).take(NAMED) {
        let labels = |labels: &mut dyn Iterator<Item = (u8, u64)>| labels.map(|(label, _)| label.to_string()).collect::<Vec<_>>().join(",");
        let _ = write!(named, " [{queue}#{} lists={} waits={} writes={}]", issue.value, issue.lists, labels(&mut issue.asked.entries()), labels(&mut issue.writes.entries()));
    }
    ("possible", named)
}

/// An upload over a live texture that moves its layout: no caller is known.
pub fn overwritten(resource: &ID3D12Resource, from: D3D12_BARRIER_LAYOUT, to: D3D12_BARRIER_LAYOUT) {
    if SAID.fetch_add(1, Relaxed) < LINES {
        let work = ledger::compute_work().iter().map(|(_, done, issues)| issues.iter().filter(|issue| issue.value > *done && issue.lists != 0).count()).sum::<usize>();
        tracing::info!(target: "perf", texture = %texture(resource), from = from.0, to = to.0, work, "layout moved for an upload over a live texture (work: compute submissions not finished)");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const QUEUE: QueueId = QueueId::Compute(0);

    fn issue(value: u64, lists: u32) -> Issue {
        let mut issue = Issue::EMPTY;
        (issue.value, issue.lists) = (value, lists);
        issue
    }

    #[test]
    fn only_work_not_finished_before_the_copy_counts() {
        let kept = meanwhile(&[(QUEUE, 2)], QUEUE, vec![issue(1, 1), issue(2, 1), issue(3, 0), issue(4, 2)]);
        assert_eq!(kept.iter().map(|issue| issue.value).collect::<Vec<_>>(), [4]);
        assert_eq!(meanwhile(&[], QUEUE, vec![issue(1, 1)]).len(), 1, "a queue made meanwhile");
    }

    #[test]
    fn a_reader_needs_a_view_and_work() {
        let ran = [(QUEUE, vec![issue(4, 2)])];
        assert!(verdict(0, &ran).0.starts_with("no reader"));
        assert!(verdict(1, &[(QUEUE, Vec::new())]).0.starts_with("no reader"));
        let (what, work) = verdict(1, &ran);
        assert!(what == "possible" && work.contains("lists=2"), "{work}");
    }
}
