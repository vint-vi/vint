//! The book's report at a `STRICT STOP` or a crash: what is booked, which
//! booked resource the failing addresses belong to, and the last creates.
//!
//! Registered once the device owner is published
//! ([`enginehook_contract::sink::set_memory_report`]); the stop and the
//! loader's crash handler call it. It never waits: the slab is taken with
//! `try_lock` (`book busy` when held, e.g. a crash inside a book call), it
//! calls no D3D12 method and reads only booked fields. Output is bounded:
//! one summary (readiness judged against the copy clock, not only the
//! booked state), at most [`HITS_MOST`] entries per address, the
//! [`CREATORS_MOST`] largest creators of live entries and the
//! [`RECENT_SHOWN`] last creates.
//!
//! An entry's creator is what the create booked without a stack walk: the
//! seam's call site, the engine entry it serves and the create's number
//! (`enginehook_core::resources::Origin`). The title's frames are walked by the
//! stop itself, for the call that failed.

use std::fmt::Write as _;
use std::time::Duration;

use enginehook_core::resources::{
    Busy, EntryView, Freed, Hit, Origin, Outcome, PURPOSES, PlanSummary, State, Tally, purpose_name,
};
use enginehook_d3d12::resource::HostResource;
use enginehook_d3d12::resource::alloc::HeapKind;
use enginehook_d3d12::machine::memory::target_log::{self, Target};
use enginehook_d3d12::machine::memory::memory_detail::{
    CREATORS_SHOWN, CreatorRow, DEDICATED_SHOWN, DedicatedRow, Detail, Group, Key, Placement,
};

/// The most entries listed for one address.
const HITS_MOST: usize = 2;
/// The most addresses one report looks up.
const ADDRESSES_MOST: usize = 24;
/// The creators the report lists (largest live bytes first).
const CREATORS_MOST: usize = 12;
/// The last creates the report lists.
const RECENT_SHOWN: usize = 8;

/// Registers the report.
pub(super) fn register() {
    if enginehook_telemetry::enabled() {
        enginehook_d3d12::machine::memory::memory_detail::set_provider(detail);
        enginehook_d3d12::machine::memory::memory_detail::register_cache(crate::dstorage::textures::residency::held_twice_row);
        enginehook_d3d12::machine::memory::memory_detail::register_cache(crate::dstorage::textures::given_up::rows);
    }
    enginehook_contract::sink::set_memory_report(report);
    enginehook_d3d12::removal::set_given_back(super::given_back::report);
}

pub(super) fn bytes(n: u64) -> String {
    const MIB: u64 = 1 << 20;
    if n >= MIB { format!("{:.1} MiB", n as f64 / MIB as f64) } else { format!("{n} B") }
}

fn tally(t: Tally) -> String {
    format!("{} / {}", t.count, bytes(t.bytes))
}

fn state(s: State) -> String {
    match s {
        State::Allocated { pending } if pending.is_none() => "allocated (no content submitted)".to_owned(),
        State::Allocated { pending } => format!("allocated (content pending: {pending})"),
        State::Ready => "ready".to_owned(),
        State::Retiring { copy, queue } => {
            let q: Vec<String> = queue.0.iter().map(u64::to_string).collect();
            format!("retiring (content {copy}, queue use {})", q.join("/"))
        }
    }
}

fn entry(view: &EntryView<'_, HostResource>) -> String {
    let p = view.published;
    format!(
        "#{}.{} {} state={} resource={:#x} gpu_va={:#x} mapped={:#x} by {}",
        view.key.index,
        view.key.generation,
        PlanSummary::of(view.plan),
        state(view.state),
        p.resource,
        p.gpu_va,
        p.mapped,
        creator(view.origin, view.created)
    )
}

/// `<seam file>:<line> [<engine entry>] create <n>`; a view has no number.
pub(super) fn creator(origin: Origin, created: u64) -> String {
    match created {
        0 => origin.to_string(),
        n => format!("{origin} create {n}"),
    }
}

fn busy(out: &mut String, what: &str) {
    let _ = writeln!(out, "{what}: book busy (its lock is held; not waited for)");
}

/// For each address with no live hit, the freed entries it belonged to
/// (newest destroy first, at most [`HITS_MOST`]): the book's record of its
/// last destroys. Lock-free; failure path only.
fn freed_hits<B: enginehook_core::resources::Backend>(
    book: &enginehook_core::resources::ResourceBook<B>,
    addresses: &[(&str, u64)],
    live: &[Vec<String>],
) -> Vec<Vec<String>> {
    let mut found: Vec<Vec<String>> = vec![Vec::new(); addresses.len()];
    if live.iter().all(|hits| !hits.is_empty()) {
        return found;
    }
    let newest = book.freed().total();
    book.freed().read(|f| {
        for (i, (_, address)) in addresses.iter().enumerate() {
            if !live[i].is_empty() || found[i].len() >= HITS_MOST {
                continue;
            }
            if let Some(hit) = f.hit(*address) {
                found[i].push(freed_line(hit, f, newest));
            }
        }
    });
    found
}

/// One freed hit: where in the entry, what it was, who created it, and
/// when it was released and destroyed (on the copy and direct-queue clocks).
pub(super) fn freed_line(hit: Hit, f: &Freed, newest: u64) -> String {
    let place = match hit {
        Hit::Mapped { offset } => format!("inside the CPU mapping at +{offset:#x} of"),
        Hit::Gpu { offset } => format!("inside the GPU range at +{offset:#x} of"),
        Hit::Object => "is the native object pointer of".to_owned(),
    };
    let p = f.published;
    format!(
        "{place} FREED #{}.{} {} resource={:#x} gpu_va={:#x} mapped={:#x}; released at copy {} direct {}, destroyed at copy clock {} direct {} (destroy {} of {newest}, {} destroys ago, at frame {}); created by {}",
        f.key.index,
        f.key.generation,
        f.plan,
        p.resource,
        p.gpu_va,
        p.mapped,
        f.released_copy,
        f.released_direct,
        f.destroyed_copy,
        f.destroyed_direct,
        f.number,
        newest - f.number,
        f.frame,
        creator(f.origin, f.created)
    )
}

/// Where the fault VA lies against the engine's R3..R5 arena: its CPU
/// allocation (an engine CPU pointer used as a GPU VA) or its GPU range.
fn arena_place(out: &mut String, name: &str, va: u64) {
    use enginehook_d3d12::descriptor::arena;
    let place = arena::place(va);
    let cpu = arena::plan().map_or(0, |plan| plan.cpu_base as u64);
    let _ = writeln!(
        out,
        "{name}={va:#x}: arena place={} offset={:#x} (arena cpu={cpu:#x} gpu={:#x})",
        place.name(),
        place.offset(),
        arena::gpu_va().unwrap_or(0)
    );
}

/// The book slots one locked batch of the breakdown walk covers.
const DETAIL_BATCH: usize = 512;
/// The attempts a batch makes on a busy book before the interval is skipped,
/// and the wait between two.
const DETAIL_BUSY_TRIES: u32 = 64;
const DETAIL_BUSY_PAUSE: Duration = Duration::from_micros(100);

/// What the breakdown copies from one entry while its shard is held.
#[derive(Clone, Copy)]
struct Snap {
    placement: Placement,
    retiring: bool,
    origin: Origin,
    /// Only for a dedicated allocation (the ones listed).
    plan: Option<PlanSummary>,
    /// A large resource the card writes, for [`target_log`].
    target: Option<Target>,
}

/// The book's side of the measuring build's `mem-detail` breakdown: live
/// bytes by (kind, heap kind, category), by creator, and the largest
/// dedicated allocations. It runs on the report's own thread. The walk holds
/// one book shard for one batch of [`DETAIL_BATCH`] slots at a time, only to
/// copy each entry's [`Snap`]; grouping, sorting and naming happen with no
/// lock held, so the threads that book and release wait at most one batch.
/// Batches are no snapshot: an entry booked or freed during the walk may be
/// counted once, twice or not at all. A shard that stays busy for
/// [`DETAIL_BUSY_TRIES`] attempts skips the interval. The creator is the
/// booked origin, named only for the rows that are shown.
fn detail() -> Option<Detail> {
    use std::collections::HashMap;
    let owner = super::owner()?;
    let mut groups: HashMap<Key, Group> = HashMap::new();
    let mut creators: HashMap<(Origin, Option<HeapKind>), (u64, u64, u64)> = HashMap::new();
    let mut dedicated: Vec<(u64, Key, Origin, PlanSummary)> = Vec::new();
    let mut out = Detail::default();
    let copy = |view: EntryView<'_, HostResource>| {
        let placement = view.host.placement(view.plan);
        Snap {
            placement,
            retiring: matches!(view.state, State::Retiring { .. }),
            origin: view.origin,
            plan: placement.key.dedicated.then(|| PlanSummary::of(view.plan)),
            // Not a view (create 0): its memory is its source's.
            target: (view.created != 0 && target_log::follows(&placement)).then(|| Target {
                create: view.created,
                resource: view.published.resource,
                bytes: placement.gpu_bytes,
                key: placement.key,
                plan: PlanSummary::of(view.plan),
            }),
        }
    };
    let add = |snap: Snap| {
        let p = snap.placement;
        out.entries += 1;
        out.targets.extend(snap.target);
        if snap.retiring {
            out.retiring_bytes += p.gpu_bytes + p.cpu_bytes;
        }
        let g = groups.entry(p.key).or_insert(Group { key: p.key, count: 0, gpu_bytes: 0, cpu_bytes: 0 });
        g.count += 1;
        g.gpu_bytes += p.gpu_bytes;
        g.cpu_bytes += p.cpu_bytes;
        let c = creators.entry((snap.origin, p.key.class)).or_insert((0, 0, 0));
        c.0 += 1;
        c.1 += p.gpu_bytes;
        c.2 += p.cpu_bytes;
        if let Some(plan) = snap.plan {
            out.dedicated_bytes += p.gpu_bytes;
            dedicated.push((p.gpu_bytes, p.key, snap.origin, plan));
            if dedicated.len() >= 4 * DEDICATED_SHOWN {
                dedicated.sort_unstable_by_key(|d| std::cmp::Reverse(d.0));
                dedicated.truncate(DEDICATED_SHOWN);
            }
        }
    };
    owner.book().try_for_each_batched(DETAIL_BATCH, DETAIL_BUSY_TRIES, DETAIL_BUSY_PAUSE, copy, add).ok()?;
    out.groups = groups.into_values().collect();
    out.waiting = crate::bvh_memory::waiting();
    dedicated.sort_unstable_by_key(|d| std::cmp::Reverse(d.0));
    out.dedicated = dedicated
        .into_iter()
        .take(DEDICATED_SHOWN)
        .map(|(gpu_bytes, key, origin, plan)| DedicatedRow {
            gpu_bytes,
            key,
            plan: plan.to_string(),
            creator: origin.to_string(),
        })
        .collect();
    let mut rows: Vec<_> = creators.into_iter().collect();
    rows.sort_unstable_by_key(|(_, (_, gpu, cpu))| std::cmp::Reverse(gpu + cpu));
    out.creators = rows
        .into_iter()
        .take(CREATORS_SHOWN)
        .map(|((origin, class), (count, gpu_bytes, cpu_bytes))| CreatorRow {
            name: origin.to_string(),
            class,
            count,
            gpu_bytes,
            cpu_bytes,
        })
        .collect();
    Some(out)
}

/// The registered [`enginehook_contract::sink::MemoryReport`].
fn report(addresses: &[(&str, u64)], out: &mut String) {
    let Some(owner) = super::owner() else {
        let _ = writeln!(out, "no device owner yet: nothing booked");
        return;
    };
    let book = owner.book();
    let measure = |plan: &_, host: &HostResource| host.measure(plan);
    match book.try_summary(measure) {
        Ok(s) => {
            let live = s.allocated.count + s.ready.count + s.retiring.count;
            let _ = writeln!(
                out,
                "summary: {live} live; allocated {}, ready {} (of which {} proven, not yet polled), retiring {} (of which {} held by a view); proven {}",
                tally(s.allocated),
                tally(s.ready),
                tally(s.landed),
                tally(s.retiring),
                tally(s.held),
                s.completed
            );
            let purposes: Vec<String> = PURPOSES
                .iter()
                .zip(s.by_purpose)
                .map(|(p, t)| format!("{} {}", purpose_name(*p), tally(t)))
                .collect();
            let _ = writeln!(out, "by purpose: {}", purposes.join(", "));
        }
        Err(Busy) => busy(out, "summary"),
    }
    // The DRED page fault (published only by `enginehook-d3d12`
    // measuring and diagnostics builds) is looked up like a stop field: its VA, and the
    // object of every allocation node DRED named (a booked resource's
    // object pointer, live or freed). A CPU mapping hit means a CPU pointer
    // reached the GPU.
    const FAR_BIT: u64 = 1 << 37;
    let fault = enginehook_d3d12::measure::dred::page_fault();
    let addresses = &{
        let mut all: Vec<(&str, u64)> = Vec::with_capacity(addresses.len() + 2);
        if let Some(fault) = &fault {
            if fault.va != 0 {
                all.push(("dred-page-fault", fault.va));
                arena_place(out, "dred-page-fault", fault.va);
                // Some lost devices had faulted near 0x22_0000_0000, far above
                // every allocation: the same address without bit 37 is looked up
                // too, to tell a flipped high bit from an unrelated value.
                if fault.va & FAR_BIT != 0 {
                    let near = fault.va ^ FAR_BIT;
                    all.push(("dred-page-fault-less-2^37", near));
                    arena_place(out, "dred-page-fault-less-2^37", near);
                }
            }
            let objects = fault.existing.iter().map(|n| ("dred-existing-object", n.object));
            let freed = fault.freed.iter().map(|n| ("dred-freed-object", n.object));
            all.extend(objects.chain(freed).filter(|(_, object)| *object != 0));
        }
        all.extend_from_slice(addresses);
        all
    }[..];
    let addresses = &addresses[..addresses.len().min(ADDRESSES_MOST)];
    let values: Vec<u64> = addresses.iter().map(|(_, v)| *v).collect();
    let mut hits: Vec<Vec<String>> = vec![Vec::new(); addresses.len()];
    let looked = book.try_lookup(&values, measure, |i, hit, view| {
        if hits[i].len() < HITS_MOST {
            let place = match hit {
                Hit::Mapped { offset } => format!("inside the CPU mapping at +{offset:#x} of"),
                Hit::Gpu { offset } => format!("inside the GPU range at +{offset:#x} of"),
                Hit::Object => "is the native object pointer of".to_owned(),
            };
            hits[i].push(format!("{place} {}", entry(view)));
        }
    });
    match looked {
        Ok(()) => {
            let freed = freed_hits(&book, addresses, &hits);
            for (((name, value), found), was) in addresses.iter().zip(&hits).zip(&freed) {
                if found.is_empty() && was.is_empty() {
                    let _ = writeln!(
                        out,
                        "{name}={value:#x}: in no booked resource, live or among the last {} freed",
                        book.freed().total().min(enginehook_core::resources::RECENT_FREES as u64)
                    );
                }
                for line in found.iter().chain(was) {
                    let _ = writeln!(out, "{name}={value:#x}: {line}");
                }
            }
        }
        Err(Busy) => busy(out, "address lookup"),
    }
    if fault.is_some() {
        let _ = writeln!(out, "top-level structures at frame {}: {}", book.freed().frame(), crate::bvh_memory::top_level_line());
    }
    match book.try_creators(measure, CREATORS_MOST) {
        Ok(creators) => {
            let _ = writeln!(out, "live entries by creator (largest {CREATORS_MOST}):");
            for c in creators {
                let _ = writeln!(out, "  {} by {}", tally(c.tally), c.origin);
            }
        }
        Err(Busy) => busy(out, "creators"),
    }
    let recent = book.recent();
    let _ = writeln!(out, "last creates (of {}, newest first, at most {RECENT_SHOWN}):", recent.total());
    let mut shown = 0;
    let skipped = recent.read(|r| {
        if shown == RECENT_SHOWN {
            return;
        }
        shown += 1;
        let outcome = match r.outcome {
            Outcome::Booked(key) => format!("booked #{}.{}", key.index, key.generation),
            Outcome::Refused(Some(refusal)) => format!("refused {refusal}"),
            Outcome::Refused(None) => "refused (name not recorded)".to_owned(),
        };
        let _ = writeln!(out, "  create {} {} by {} -> {outcome}", r.number, r.plan, r.origin);
    });
    if skipped != 0 {
        let _ = writeln!(out, "  ({skipped} create(s) still running or being written, skipped)");
    }
}

#[cfg(test)]
#[path = "memory_report_tests.rs"]
mod tests;
