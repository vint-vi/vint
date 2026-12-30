//! The heap reserve's thread: applies [`super::reserve`]'s policy to the
//! allocator's pools, so the kernel heap allocations (`CreateHeap`) and
//! releases happen here, not on the title's thread inside a create.
//!
//! Every [`TICK_MS`] (or at once when an allocation leaves a pool short,
//! [`ReserveWake::plan`]) the thread samples each pool under its lock, plans
//! the tick, and makes or gives back blocks outside the locks. A pool the
//! budget (or a failed fill) keeps under its target counts as short only when
//! it loses another empty block ([`reserve::wake_under`]): asking at every
//! allocation in it would plan thousands of times a second for nothing. The blocks it makes are ordinary pool blocks ([`Backing::Pooled`]),
//! accounted in the allocator's local bytes like any other: the engine's
//! gauge sees them. When the reserve is empty and a request finds no room,
//! the request still makes its block itself (counted `alloc/reserve-miss`):
//! that is the allocator's normal path, not a fallback.
//!
//! The thread also ends the rounds of the build outputs' shared blocks
//! ([`Allocator::tend_build_blocks`]) and frees the placed resources a title thread retired
//! ([`Allocator::free_later`]), at once when woken for them and before it
//! plans; that wake alone plans nothing and takes no pool lock of its own.
//!
//! It makes and destroys the upload ring's staging segments too
//! (`resource::stage`), first in every round: a
//! recording thread may be waiting for one.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, OnceLock, Weak};
use std::time::{Duration, Instant};

use enginehook_core::budget::GAUGE;
use enginehook_telemetry::{count, timed};

use super::heaps::{Allocator, Backing, HeapCategory, SizeClass, pool_block_bytes, pool_key};
use super::reserve::{self, PoolReserve, PoolView, Sample, Step, TICK_MS};
use crate::heap::HeapKind;

/// The thread's wake-up: set by a title thread, cleared by the thread when it
/// starts a round. The flags are sequentially consistent: a wake that finds
/// one still set is seen by the round that clears it.
#[derive(Default)]
pub(crate) struct ReserveWake {
    pending: AtomicBool,
    /// A pool is short: the round plans.
    plan: AtomicBool,
    /// The title's frame reset ended: the round first gives the written
    /// pools' empty blocks back ([`Allocator::give_back_written`]).
    give_back: AtomicBool,
    stop: AtomicBool,
    thread: OnceLock<std::thread::Thread>,
}

impl ReserveWake {
    /// Wakes the thread unless a wake is already pending: it frees what
    /// [`Allocator::free_later`] took. Never blocks.
    pub(crate) fn wake(&self) {
        if self.pending.load(Ordering::SeqCst) || self.pending.swap(true, Ordering::SeqCst) {
            return;
        }
        if let Some(t) = self.thread.get() {
            t.unpark();
        }
    }

    /// Wakes the thread to sample and refill the pools. One load when that
    /// is already asked.
    pub(crate) fn plan(&self) {
        if !self.plan.load(Ordering::SeqCst) && !self.plan.swap(true, Ordering::SeqCst) {
            self.wake();
        }
    }

    /// Starts a round: answers whether it was asked to plan.
    fn take(&self) -> bool {
        self.pending.swap(false, Ordering::SeqCst);
        self.plan.swap(false, Ordering::SeqCst)
    }
}

/// The running reserve thread; stopping it is dropping this.
pub struct ReserveThread {
    allocator: Weak<Allocator>,
    worker: Option<std::thread::JoinHandle<()>>,
}

impl Drop for ReserveThread {
    fn drop(&mut self) {
        if let Some(a) = self.allocator.upgrade() {
            a.reserve_wake().stop.store(true, Ordering::Release);
        }
        if let Some(worker) = self.worker.take() {
            worker.thread().unpark();
            let _ = worker.join();
        }
    }
}

/// The pools the boot pre-reserve fills: the default-memory streaming pools
/// (sampled textures, GPU-only buffers, GPU-written memory, acceleration
/// structures) in both sizes, the blocks of the ray-tracing build outputs (4
/// MiB each: medium only)
/// and the small CPU-written buffer pool. The backend's own classes, not a
/// title fact.
fn hot(class: HeapKind, category: HeapCategory, size: SizeClass, tier2: bool, gpu_upload: bool) -> bool {
    match class {
        HeapKind::Default => match category {
            HeapCategory::Textures | HeapCategory::Buffers | HeapCategory::Accel => true,
            HeapCategory::Build => size == SizeClass::Medium,
            HeapCategory::Written => tier2,
            HeapCategory::RtDs => !tier2,
            HeapCategory::Msaa => false,
        },
        HeapKind::GpuUpload => gpu_upload && category == HeapCategory::Buffers && size == SizeClass::Small,
        HeapKind::Upload | HeapKind::Readback => false,
    }
}

/// The pools requests reach only while the title makes its targets:
/// multisampled textures, which no streaming path creates. One made later
/// makes its own block, as in any pool without a spare.
fn setup_only(category: HeapCategory) -> bool {
    category == HeapCategory::Msaa
}

/// Starts the reserve thread of `allocator`. Its first tick fills the boot
/// pre-reserve, sized from the gauge's budget ([`reserve::boot_blocks`]).
/// `tend_staging` runs once per round, before anything else.
pub fn spawn(allocator: &Arc<Allocator>, mut tend_staging: impl FnMut() + Send + 'static) -> std::io::Result<ReserveThread> {
    let weak = Arc::downgrade(allocator);
    let pools = allocator.pool_count();
    let (tier2, gpu_upload) = allocator.reserve_facts();
    let boot = reserve::allowance(GAUGE.budget(), GAUGE.used());
    let hot_pools = (0..pools)
        .filter(|&i| {
            let (c, k, s) = pool_key(i);
            hot(c, k, s, tier2, gpu_upload)
        })
        .count() as u64;
    let states: Vec<PoolReserve> = (0..pools)
        .map(|i| {
            let (c, k, s) = pool_key(i);
            if setup_only(k) {
                return PoolReserve::for_setup();
            }
            let seed = if hot(c, k, s, tier2, gpu_upload) {
                reserve::boot_blocks(boot, hot_pools, pool_block_bytes(allocator.block_bytes(), (c, k, s)))
            } else {
                0
            };
            PoolReserve::seeded(seed)
        })
        .collect();
    let thread_weak = weak.clone();
    let worker = std::thread::Builder::new()
        .name("enginehook-heap-reserve".to_owned())
        .spawn(move || run(&thread_weak, states, &mut tend_staging))?;
    let _ = allocator.reserve_wake().thread.set(worker.thread().clone());
    Ok(ReserveThread { allocator: weak, worker: Some(worker) })
}

/// The thread's state between ticks.
struct Tending {
    states: Vec<PoolReserve>,
    views: Vec<PoolView>,
    steps: Vec<Step>,
    /// What each pool was last told ([`super::pool::Pool::set_reserve`]):
    /// told again, under its lock, only when it changes.
    told: Vec<Option<(u32, u32)>>,
    /// Empty blocks requests had taken from each pool at the last tick.
    taken: Vec<u64>,
}

fn run(weak: &Weak<Allocator>, states: Vec<PoolReserve>, tend_staging: &mut dyn FnMut()) {
    // This thread takes pool locks title threads wait on: off their
    // processors it is not preempted by them while it holds one.
    let _ = crate::workers::place_current(crate::workers::Work::Waited);
    let n = states.len();
    let mut tending =
        Tending { states, views: Vec::with_capacity(n), steps: Vec::with_capacity(n), told: vec![None; n], taken: vec![0; n] };
    let tick = Duration::from_millis(TICK_MS);
    let mut due = Instant::now();
    let mut round = due;
    loop {
        let now = Instant::now();
        if now < due {
            std::thread::park_timeout(due - now);
        }
        let Some(a) = weak.upgrade() else { return };
        if a.reserve_wake().stop.load(Ordering::Acquire) {
            return;
        }
        count!(super::RESERVE_WAKES);
        let short = a.reserve_wake().take();
        tend_staging();
        if Instant::now() >= round {
            a.tend_build_blocks();
            round = Instant::now() + tick;
        }
        // What title threads handed over: a block it empties is there for
        // this tick's plan.
        a.free_retired();
        if short || Instant::now() >= due {
            if a.reserve_wake().give_back.swap(false, Ordering::SeqCst) {
                a.trim_written(&mut tending.states);
            }
            timed!(super::RESERVE_PLANS, a.tend(&mut tending));
            due = Instant::now() + tick;
        }
    }
}

/// The pools a frame reset empties: the default memory the GPU writes.
fn written(class: HeapKind, category: HeapCategory) -> bool {
    class == HeapKind::Default && matches!(category, HeapCategory::Written | HeapCategory::RtDs | HeapCategory::Msaa)
}

impl Allocator {
    /// Asks the thread to give back the empty blocks of the pools for
    /// GPU-written memory and to forget the demand that filled them (the end
    /// of the title's frame reset). Returns at once.
    pub fn give_back_written(&self) {
        self.reserve_wake().give_back.store(true, Ordering::SeqCst);
        self.reserve_wake().plan();
    }

    /// The thread's side of [`Allocator::give_back_written`].
    fn trim_written(&self, states: &mut [PoolReserve]) {
        for (i, state) in states.iter_mut().enumerate() {
            let key @ (class, category, _) = pool_key(i);
            if !written(class, category) {
                continue;
            }
            let sample = {
                let pool = self.pool(i);
                Sample { consumed: pool.consumed(), empty: pool.empty_blocks(), blocks: pool.blocks() as u32 }
            };
            self.trim(i, class, pool_block_bytes(self.block_bytes(), key), state.forget(sample));
        }
    }

    /// One reserve tick: sample, plan, apply. The thread only.
    fn tend(&self, t: &mut Tending) {
        t.views.clear();
        for i in 0..self.pool_count() {
            let sample = {
                let pool = self.pool(i);
                Sample { consumed: pool.consumed(), empty: pool.empty_blocks(), blocks: pool.blocks() as u32 }
            };
            let _taken = sample.consumed.wrapping_sub(std::mem::replace(&mut t.taken[i], sample.consumed));
            if _taken > 0 {
                count!(super::RESERVE_TAKEN, _taken);
            }
            t.views.push(PoolView { block_bytes: pool_block_bytes(self.block_bytes(), pool_key(i)), sample });
        }
        let allowance = reserve::allowance(GAUGE.budget(), GAUGE.used());
        reserve::plan(&mut t.states, &t.views, allowance, &mut t.steps);
        for (i, step) in t.steps.iter().enumerate() {
            let (class, category, _) = pool_key(i);
            if class == HeapKind::GpuUpload && !self.reserve_facts().1 {
                continue;
            }
            let PoolView { block_bytes, sample } = t.views[i];
            let target = t.states[i].target(block_bytes);
            let cap = reserve::pool_cap(block_bytes);
            // Before a fill: the pool must keep what it is given.
            let tell = (reserve::wake_under(target, sample.empty, *step), cap.max(target));
            if t.told[i] != Some(tell) {
                self.pool(i).set_reserve(tell.0, tell.1);
                t.told[i] = Some(tell);
            }
            match *step {
                Step::Fill(n) => {
                    if !self.fill(i, class, category, block_bytes, n) {
                        // As with no room: the next tick tries again.
                        let mut pool = self.pool(i);
                        let under = target.min(pool.empty_blocks());
                        pool.set_reserve(under, tell.1);
                        t.told[i] = Some((under, tell.1));
                    }
                }
                Step::Trim(n) => self.trim(i, class, block_bytes, n),
                Step::Hold => {}
            }
        }
    }

    /// Makes `n` empty blocks for pool `i`; false when one could not be made.
    fn fill(&self, i: usize, class: HeapKind, category: HeapCategory, block_bytes: u64, n: u32) -> bool {
        for _ in 0..n {
            let made = timed!(super::RESERVE_CREATE_TIME, self.create_block(class, category, block_bytes, Backing::Pooled));
            match made {
                Ok(block) => {
                    if self.pool(i).insert_empty(block).is_err() {
                        self.account_destroy(class, category, block_bytes);
                        return false;
                    }
                    count!(super::RESERVE_FILL, block_bytes);
                }
                Err(why) => {
                    // No request is waiting on this block: the next request
                    // that finds no room makes its own and refuses by name if
                    // that fails too. Nothing is stood in.
                    count!(super::RESERVE_FAIL, block_bytes);
                    enginehook_telemetry::every!(
                        64,
                        tracing::warn!(why = why.name(), ?class, ?category, block_bytes, "heap reserve fill failed");
                    );
                    return false;
                }
            }
        }
        true
    }

    fn trim(&self, i: usize, class: HeapKind, block_bytes: u64, n: u32) {
        for _ in 0..n {
            let Some(block) = self.pool(i).take_empty() else { return };
            self.account_destroy(class, pool_key(i).1, block_bytes);
            count!(super::RESERVE_TRIM, block_bytes);
            drop(block);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{HeapCategory, HeapKind, ReserveWake, SizeClass, hot, setup_only, written};

    #[test]
    fn a_setup_pool_is_given_back_at_a_reset_and_never_pre_reserved() {
        use HeapCategory::{Accel, Buffers, Build, Msaa, RtDs, Textures, Written};
        assert!(setup_only(Msaa) && written(HeapKind::Default, Msaa));
        for size in [SizeClass::Small, SizeClass::Medium] {
            assert!(!hot(HeapKind::Default, Msaa, size, true, true) && !hot(HeapKind::Default, Msaa, size, false, true));
        }
        for category in [Accel, Buffers, Build, RtDs, Textures, Written] {
            assert!(!setup_only(category), "it keeps its spare");
        }
    }

    #[test]
    fn a_frame_reset_gives_back_only_what_the_gpu_writes() {
        use HeapCategory::{Accel, Buffers, Build, Msaa, RtDs, Textures, Written};
        for category in [Written, RtDs, Msaa] {
            assert!(written(HeapKind::Default, category));
            assert!(!written(HeapKind::Upload, category));
        }
        for category in [Accel, Buffers, Build, Textures] {
            assert!(!written(HeapKind::Default, category), "streaming keeps its reserve");
        }
    }

    #[test]
    fn a_free_wakes_without_a_plan_and_a_short_pool_asks_for_one_once() {
        let wake = ReserveWake::default();
        let _ = wake.thread.set(std::thread::current());
        wake.wake();
        assert!(!wake.take(), "nothing to plan");
        wake.wake();
        wake.plan();
        wake.plan();
        assert!(wake.take(), "a plan asked while a wake was pending is not lost");
        assert!(!wake.take(), "one round answers every ask before it");
    }
}
