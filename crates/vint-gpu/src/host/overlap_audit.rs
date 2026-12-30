//! Diagnostic only. Inspect the shadow list against all intervening work
//! back through temporal GI, including its possible radiance producer.
//! These observations can rule out a list move. They cannot authorize one.
//! Bind markers are hints, not executed-command identities. Touch omits
//! computed heap views and cannot distinguish access to all held buffers.

use super::{HostList, PreludeNotes, Step, Touch};
use crate::{barriers::Global, pipeline::host::HostPipeline};
use std::sync::{
    Arc, Mutex, OnceLock,
    atomic::{AtomicUsize, Ordering::Relaxed},
};
use vint_shader::RootType;

const MAX_SAMPLES: usize = 4;
const MAX_WINDOW: usize = 16;
const MAX_GLOBALS: usize = 24;
static SAMPLES: AtomicUsize = AtomicUsize::new(0);

#[inline]
fn enabled() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    cfg!(test) && *ON.get_or_init(|| std::env::var_os("VINT_NATIVE_OVERLAP_AUDIT").is_some_and(|v| v == "1"))
        && SAMPLES.load(Relaxed) < MAX_SAMPLES
}

const RADIANCE: usize = 0;
const GATHER: usize = 1;
const TEMPORAL: usize = 2;
const PREPARE: usize = 3;
const SHADOW: usize = 4;

// Per-list storage avoids a cross-worker lock. A reset assigns a fresh id.
// Allocate the payload only during an explicitly requested audit.
#[derive(Default)]
pub(super) struct Capture(OnceLock<Box<Mutex<Trace>>>);

impl Capture {
    fn update(&self, id: u64, f: impl FnOnce(&mut Trace)) {
        let mut t = self
            .0
            .get_or_init(Default::default)
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        if t.id != id {
            *t = Trace {
                id,
                ..Default::default()
            };
        }
        f(&mut t);
    }

    fn read(&self, id: u64) -> Option<Trace> {
        let t = self.0.get()?.lock().unwrap_or_else(|e| e.into_inner());
        (t.id == id).then(|| t.clone())
    }
}

#[derive(Clone, Default)]
struct Trace {
    id: u64,
    binds: usize,
    graphics: usize,
    // One-based bind ordinals. The first use in this list is enough to
    // locate the region. Duplicate uses remain visible in the count.
    first: [usize; 5],
    counts: [usize; 5],
    heap: usize,
    address: usize,
    replaced: usize,
    transitions: usize,
    globals: usize,
    // Number of earlier binds, SyncBefore/After, AccessBefore/After.
    scopes: Vec<(usize, [u32; 2], [u32; 2])>,
    waits: usize,
    wait_scopes: Vec<(usize, [u32; 2], [u32; 2])>,
}

impl Trace {
    fn marker(&mut self, name: &str) {
        let i = match name {
            "8cb27ccf2d50c606" => RADIANCE,
            "2dc364df5d3278b8" => GATHER,
            "34fb51b8a0312e82" => TEMPORAL,
            "0a5ecfee6b79e13b" => PREPARE,
            "5cf00dc39042edaf" => SHADOW,
            _ => return,
        };
        if self.first[i] == 0 {
            self.first[i] = self.binds;
        }
        self.counts[i] += 1;
    }

    fn barriers(&mut self, globals: &[Global], textures: usize) {
        self.transitions += textures;
        self.globals += globals.len();
        for g in globals.iter().take(MAX_GLOBALS - self.scopes.len()) {
            self.scopes.push((self.binds, g.sync, g.access));
        }
    }

    fn wait(&mut self, g: Global) {
        self.waits += 1;
        if self.wait_scopes.len() < MAX_GLOBALS {
            self.wait_scopes.push((self.binds, g.sync, g.access));
        }
    }
}

#[inline]
pub(crate) fn bind(list: &HostList, p: &HostPipeline) {
    if enabled() {
        record_bind(list, p);
    }
}

#[cold]
fn record_bind(list: &HostList, p: &HostPipeline) {
    list.overlap.update(list.id(), |t| {
        t.binds += 1;
        if !p.compute {
            t.graphics += 1;
            return;
        }
        for stage in &p.stages {
            t.marker(&stage.shader.hash);
            let s = stage.translated();
            // Positive evidence only. Zero reported below cannot establish
            // that every possible descriptor, address or alias was tracked.
            let heap = stage.heap_structures
                || !s.host.root_indexed_views.is_empty()
                || s.host
                    .slot_views
                    .iter()
                    .any(|&(_, i)| i == vint_shader::emit::EVERY_ENTRY)
                || s.used.iter().any(|v| {
                    matches!(
                        v.root,
                        RootType::ResourceHeap | RootType::SamplerHeap | RootType::Other(_)
                    )
                });
            t.heap += usize::from(heap);
            t.address += usize::from(
                stage.plan.memory
                    || stage.plan.structures
                    || stage.walks_listed
                    || s.stores_by_address,
            );
            t.replaced += usize::from(s.replaced);
        }
    });
}

#[inline]
pub(crate) fn barrier(list: &HostList, globals: &[Global], textures: usize) {
    if enabled() {
        list.overlap
            .update(list.id(), |t| t.barriers(globals, textures));
    }
}

#[inline]
pub(crate) fn wait(list: &HostList, g: impl FnOnce() -> Global) {
    if enabled() {
        list.overlap.update(list.id(), |t| t.wait(g()));
    }
}

// Locate two distinct ordered lists, with both GI markers and both shadow
// markers in their respective order. Keep every intervening list, including
// any list on which neither a bind nor a title barrier was observed.
fn window(traces: &[Option<Trace>]) -> Option<(usize, usize, usize)> {
    let shadow = traces.iter().position(|t| {
        t.as_ref()
            .is_some_and(|t| t.first[PREPARE] != 0 && t.first[PREPARE] < t.first[SHADOW])
    })?;
    let gi = traces[..shadow].iter().rposition(|t| {
        t.as_ref()
            .is_some_and(|t| t.first[GATHER] != 0 && t.first[GATHER] < t.first[TEMPORAL])
    })?;
    let start = traces[..gi]
        .iter()
        .rposition(|t| t.as_ref().is_some_and(|t| t.first[RADIANCE] != 0))
        .unwrap_or(gi);
    Some((start, gi, shadow))
}

#[derive(Default)]
struct Footprint {
    touch: Touch,
    transitions: Vec<usize>,
    // CPU-visible deferred work and indirect arguments are independent
    // prerequisites. A zero count does not rule out uninstrumented work.
    copies: usize,
    visible: usize,
    indirect_bytes: u64,
    ends_at_write: bool,
    twins: usize,
}

impl Footprint {
    fn of(list: &HostList) -> Self {
        // Reuse the normal index for one list at a time. Prelude moves,
        // fills and the card comparison belong to the entire submission
        // and are reported separately, never assigned to an arbitrary list.
        let touch = Touch::of(&[list], None, &PreludeNotes::default(), 0);
        let transitions = list
            .entries
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .iter()
            .map(|(texture, _, _)| Arc::as_ptr(texture) as usize)
            .collect();
        let twins = list.twins.lock().unwrap_or_else(|e| e.into_inner()).len();
        let d = list.deferred();
        let copies = d
            .copies
            .iter()
            .filter(|s| {
                matches!(
                    s,
                    Step::Copy(..)
                        | Step::Fill(..)
                        | Step::Run(_)
                        | Step::Host(_)
                        | Step::HostRead(..)
                )
            })
            .count();
        Self {
            touch,
            transitions,
            copies,
            visible: d.writes.len()
                + d.backs.len()
                + d.texture_backs.len()
                + d.readbacks.len()
                + d.readback_backs.len(),
            indirect_bytes: d.indirect_used,
            ends_at_write: d.ends_at_write,
            twins,
        }
    }

    // Host texture identity only. A "write" includes a title transition
    // to a write layout. Count an extra overlap if either list mentions
    // a transition for the same texture, even when both marks say read.
    fn shared_textures(&self, shadow: &Self) -> [usize; 5] {
        let mut counts = [0; 5];
        for (key, a) in &self.touch.textures {
            if let Some(b) = shadow.touch.textures.get(key) {
                counts[2 * usize::from(a.write) + usize::from(b.write)] += 1;
                if self.transitions.contains(key) || shadow.transitions.contains(key) {
                    counts[4] += 1;
                }
            }
        }
        counts
    }
}

#[inline]
pub(super) fn submit(
    runs: &[&HostList],
    queue: usize,
    late: bool,
    notes: &PreludeNotes,
    card: bool,
    marks: usize,
) {
    if enabled() && queue == crate::queues::GRAPHICS && (2..=1024).contains(&runs.len()) {
        inspect(runs, late, notes, card, marks);
    }
}

#[cold]
fn inspect(runs: &[&HostList], late: bool, notes: &PreludeNotes, card: bool, marks: usize) {
    let traces: Vec<_> = runs
        .iter()
        .map(|list| list.overlap.read(list.id()))
        .collect();
    let Some((start, gi, shadow)) = window(&traces) else {
        return;
    };
    let sample = SAMPLES.fetch_add(1, Relaxed) + 1;
    if sample > MAX_SAMPLES {
        return;
    }
    tracing::info!(
        sample,
        start,
        gi,
        shadow,
        late,
        card,
        marks,
        moves = notes.moves.len(),
        fills = notes.read.len(),
        oversized = shadow - start >= MAX_WINDOW,
        "native overlap audit: unresolved. Bind hints only. No proof of executed commands, aliases, implicit heaps, complete barriers or lifetime"
    );
    if shadow - start >= MAX_WINDOW {
        return;
    }
    let target = Footprint::of(runs[shadow]);
    for i in start..=shadow {
        let trace = traces[i].as_ref();
        let snapshot;
        let view = if i == shadow {
            &target
        } else {
            snapshot = Footprint::of(runs[i]);
            &snapshot
        };
        let unknown = Trace::default();
        let t = trace.unwrap_or(&unknown);
        tracing::info!(
            sample, index = i, observed = trace.is_some(),
            binds = t.binds, graphics = t.graphics,
            first = ?t.first, counts = ?t.counts,
            heap = t.heap, by_address = t.address, replaced = t.replaced,
            indirect_bytes = view.indirect_bytes, copies = view.copies,
            visible = view.visible, ends_at_write = view.ends_at_write, twins = view.twins,
            named = view.touch.textures.len(), transitions = view.transitions.len(),
            enhanced_textures = t.transitions, globals = t.globals,
            truncated = t.scopes.len() != t.globals || t.wait_scopes.len() != t.waits,
            scopes = ?t.scopes, waits = t.waits, wait_scopes = ?t.wait_scopes,
            "native overlap audit: radiance, gather, temporal, shadow prep, checkerboard. Global scopes (preceding binds, sync, access)"
        );
        if i != shadow {
            let shared = super::meet(&view.touch, &target.touch);
            tracing::info!(
                sample, index = i, shadow,
                named = ?view.shared_textures(&target),
                range_conflict = shared.ranges, held_unknown = shared.held,
                tracked_order = shared.order,
                "native overlap audit: shared texture RR/RW/WR/WW/transition (W includes write layouts). Missing conflicts do not establish independence"
            );
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn trace(programs: &[&str]) -> Trace {
        let mut t = Trace::default();
        for &program in programs {
            t.binds += 1;
            t.marker(program);
        }
        t
    }

    #[test]
    fn anchors_keep_intervening_lists_and_require_order() {
        let mut traces = [
            Some(trace(&["8cb27ccf2d50c606"])),
            Some(trace(&["2dc364df5d3278b8", "34fb51b8a0312e82"])),
            None,
            Some(Trace {
                graphics: 1,
                ..Default::default()
            }),
            Some(trace(&["0a5ecfee6b79e13b", "5cf00dc39042edaf"])),
        ];
        assert_eq!(window(&traces), Some((0, 1, 4)));
        traces[0] = None;
        assert_eq!(window(&traces), Some((1, 1, 4)));
        traces[4] = Some(trace(&["5cf00dc39042edaf", "0a5ecfee6b79e13b"]));
        assert_eq!(window(&traces), None);
        traces[4] = Some(trace(&["5cf00dc39042edaf"]));
        assert_eq!(window(&traces), None);
    }

    #[test]
    fn list_reset_drops_stale_binds_and_barrier_ordinals() {
        let c = Capture::default();
        let g = Global {
            sync: [1, 0x80],
            access: [16, 128],
        };
        c.update(41, |t| {
            t.barriers(&[g], 2);
            t.binds = 1;
            t.marker("5cf00dc39042edaf");
            t.wait(g);
            t.barriers(&[g; MAX_GLOBALS], 7);
        });
        let old = c.read(41).unwrap();
        assert_eq!(old.globals, MAX_GLOBALS + 1);
        assert_eq!(old.transitions, 9);
        assert_eq!(old.scopes.len(), MAX_GLOBALS);
        assert_eq!(old.scopes[0], (0, g.sync, g.access));
        assert_eq!(old.scopes[1], (1, g.sync, g.access));
        assert_eq!(old.wait_scopes, [(1, g.sync, g.access)]);
        assert!(c.read(42).is_none());
        c.update(42, |t| t.barriers(&[], 1));
        let current = c.read(42).unwrap();
        assert_eq!(current.first, [0; 5]);
        assert_eq!(current.transitions, 1);
        assert!(current.scopes.is_empty());
        assert!(current.wait_scopes.is_empty());
    }

    #[test]
    fn read_transitions_opaque_holds_and_explicit_writes_are_distinct() {
        let mut a = Footprint::default();
        let mut b = Footprint::default();
        for i in 0..4 {
            a.touch.textures.insert(
                i,
                super::super::TexUse {
                    write: i & 2 != 0,
                    bracket: false,
                },
            );
            b.touch.textures.insert(
                i,
                super::super::TexUse {
                    write: i & 1 != 0,
                    bracket: false,
                },
            );
        }
        a.transitions.push(0);
        b.transitions.extend([0, 1]);
        assert_eq!(a.shared_textures(&b), [1, 1, 1, 1, 2]);
        a.touch.held.insert(5);
        b.touch.held.insert(5);
        a.touch.writes.insert(6, vec![(100, 132)]);
        b.touch.reads.insert(6, vec![(132, 180)]);
        let shared = super::super::meet(&a.touch, &b.touch);
        assert!(shared.held && shared.textures && !shared.ranges);
        b.touch.reads.insert(6, vec![(131, 180)]);
        assert!(super::super::meet(&a.touch, &b.touch).ranges);
    }
}
