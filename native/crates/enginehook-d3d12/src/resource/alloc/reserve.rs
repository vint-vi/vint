//! The heap reserve's policy: how many empty blocks each pool keeps ready,
//! so a create never makes a heap on the title's thread in steady state.
//!
//! What a PC allocator with a streaming budget does (D3D12MA's minimum block
//! count plus a background top-up): a heap is a kernel video-memory
//! allocation that can take tens of milliseconds, so it is made ahead of
//! demand on the reserve thread ([`super::reserve_thread`]), and an emptied
//! block is given back lazily, by the same thread, with hysteresis.
//!
//! Pure: no device, no lock, no clock. The thread feeds it one [`Sample`]
//! per pool per tick and applies the [`Step`] it answers.
//!
//! - **Demand**: blocks a pool took from empty in the tick. The pool's peak
//!   decays slowly ([`DECAY_SHIFT`]), so a streaming burst keeps its reserve
//!   for seconds after it.
//! - **Target**: the peak times [`LEAD`] ticks (the reserve covers what the
//!   pool took in its busiest recent ticks while the thread refills), at
//!   least the pool's floor (one spare once the pool was used, the old
//!   behaviour) and at most its [`POOL_MAX_BYTES`] share.
//! - **Budget**: all reserves together hold at most [`allowance`] bytes: a
//!   share of the engine budget, and never more than half the room left
//!   under it. The engine's gauge counts reserve heaps as used memory.
//! - **Trim**: a pool more than [`slack`] blocks over its target for
//!   [`HOLD_TICKS`] ticks gives one block back per tick. The slack is there
//!   for a burst that comes back: a pool nothing was taken from for about
//!   13 s has none, so it keeps its floor and no second empty block.
//!   Over the budget a pool
//!   gives back at once, down to its floor, and an idle pool
//!   ([`PoolReserve::held`]) gives its spare back too: at the
//!   limit of the card an idle spare is content the title cannot load.
//! - **Setup pools** ([`PoolReserve::for_setup`]): requests come only while
//!   the title makes its targets, so once idle they keep no spare at all.

/// The reserve thread's period, and the unit of every tick count here.
pub const TICK_MS: u64 = 50;
/// Peak fixed point: demand is kept in 1/256 blocks.
const FIXED: u32 = 8;
/// The peak loses 1/128 per tick: about 4.4 s to halve at [`TICK_MS`].
const DECAY_SHIFT: u32 = 7;
/// Ticks of peak demand the reserve holds.
pub const LEAD: u32 = 2;
/// Ticks a pool stays over target plus slack before it gives a block back.
pub const HOLD_TICKS: u32 = 40;
/// The most one pool's reserve holds.
pub const POOL_MAX_BYTES: u64 = 512 << 20;
/// All reserves together hold at most 1/16 of the engine budget.
pub const BUDGET_SHARE_DIV: u64 = 16;
/// The boot pre-reserve spends half of the allowance, split over the hot pools.
pub const BOOT_SHARE_DIV: u64 = 2;

/// Bytes all reserves may hold: 1/[`BUDGET_SHARE_DIV`] of the engine budget,
/// at most half of what is left under it. 0 when the budget is unknown or
/// spent: then only the floors stay.
pub const fn allowance(engine_budget: u64, used: u64) -> u64 {
    let share = engine_budget / BUDGET_SHARE_DIV;
    let room = engine_budget.saturating_sub(used) / 2;
    if share < room { share } else { room }
}

/// Blocks a pool may hold in reserve at most.
pub const fn pool_cap(block_bytes: u64) -> u32 {
    let n = POOL_MAX_BYTES / block_bytes;
    if n == 0 { 1 } else if n > u32::MAX as u64 { u32::MAX } else { n as u32 }
}

/// Blocks over the target a pool may hold before the hold count starts.
pub const fn slack(target: u32) -> u32 {
    let half = target / 2;
    if half == 0 { 1 } else { half }
}

/// The boot pre-reserve of one hot pool, in blocks: its share of half the
/// allowance at boot, at least one block, at most the pool cap.
pub fn boot_blocks(allowance: u64, hot_pools: u64, block_bytes: u64) -> u32 {
    if allowance == 0 || hot_pools == 0 {
        return 0;
    }
    let share = allowance / BOOT_SHARE_DIV / hot_pools;
    ((share / block_bytes).max(1) as u32).min(pool_cap(block_bytes))
}

/// One pool as the thread saw it under its lock.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Sample {
    /// [`super::pool::Pool::consumed`] now.
    pub consumed: u64,
    /// Empty blocks now.
    pub empty: u32,
    /// Live blocks now (used or empty).
    pub blocks: u32,
}

/// What the thread does to one pool this tick.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Step {
    /// Make this many blocks and add them empty.
    Fill(u32),
    /// Give this many empty blocks back.
    Trim(u32),
    Hold,
}

/// The reserve state of one pool, kept by the thread.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct PoolReserve {
    /// Decaying peak demand, in 1/256 blocks per tick.
    peak: u32,
    last_consumed: u64,
    /// Ticks in a row the pool held more than target plus slack.
    over: u32,
    /// The pool was ever used or seeded: it keeps one spare at least.
    active: bool,
    /// The pool serves only the title's target setup: no spare once idle.
    setup: bool,
}

impl PoolReserve {
    /// A pool seeded with `blocks` of boot pre-reserve: the seed is a peak,
    /// so it decays like demand when the pool is not used.
    pub fn seeded(blocks: u32) -> Self {
        let peak = (blocks.saturating_add(LEAD - 1) / LEAD).saturating_mul(1 << FIXED);
        Self { peak, last_consumed: 0, over: 0, active: blocks > 0, setup: false }
    }

    /// A pool whose requests come only at the title's target setup.
    pub fn for_setup() -> Self {
        Self { setup: true, ..Self::default() }
    }

    /// Nothing was taken from the pool for so long that its peak is gone.
    fn idle(&self) -> bool {
        self.peak == 0
    }

    /// The pool's floor: one spare once it was used (what a pool kept before
    /// the reserve), none before, and none in an idle setup pool.
    pub fn floor(&self) -> u32 {
        u32::from(self.active && !(self.setup && self.idle()))
    }

    /// The spares kept past the budget band: the floor while the pool is in
    /// use, none once its peak demand decayed to nothing.
    fn held(&self) -> u32 {
        if self.idle() { 0 } else { self.floor() }
    }

    /// Blocks the pool should hold empty, before the budget.
    pub fn target(&self, block_bytes: u64) -> u32 {
        let want = (self.peak.saturating_mul(LEAD)).div_ceil(1 << FIXED);
        want.max(self.floor()).min(pool_cap(block_bytes).max(self.floor()))
    }

    /// Forgets the demand seen so far, up to `s`: a burst that is over (the
    /// title's frame reset) keeps no reserve. The floor stays. Answers the
    /// empty blocks to give back at once.
    pub fn forget(&mut self, s: Sample) -> u32 {
        self.peak = 0;
        self.over = 0;
        self.last_consumed = s.consumed;
        s.empty.saturating_sub(self.floor())
    }

    /// Takes one tick's sample: the demand since the last tick moves the peak.
    pub fn observe(&mut self, s: Sample) {
        let took = s.consumed.saturating_sub(self.last_consumed);
        self.last_consumed = s.consumed;
        if took > 0 || s.blocks > 0 {
            self.active = true;
        }
        let now = (took.min(u64::from(u32::MAX >> FIXED)) as u32) << FIXED;
        let decayed = self.peak - (self.peak >> DECAY_SHIFT).max(u32::from(self.peak > 0));
        self.peak = now.max(decayed);
    }

    /// The step for a pool holding `empty` blocks against `target`, given
    /// `room` blocks the budget still lets the reserves add, and whether the
    /// reserves are past the budget band ([`plan`]).
    pub fn step(&mut self, empty: u32, target: u32, room: u32, over_budget: bool) -> Step {
        if over_budget {
            // Past the budget band: one block a tick back, never below the
            // floor of a pool in use, so the gauge moves smoothly.
            self.over = 0;
            return if empty > self.held() { Step::Trim(1) } else { Step::Hold };
        }
        if empty < target {
            self.over = 0;
            let fill = (target - empty).min(room);
            return if fill > 0 { Step::Fill(fill) } else { Step::Hold };
        }
        let slack = if self.idle() { 0 } else { slack(target) };
        if empty > target.saturating_add(slack) {
            self.over = self.over.saturating_add(1);
            if self.over >= HOLD_TICKS {
                // One block per tick: a burst that comes back finds the rest.
                return Step::Trim(1);
            }
            return Step::Hold;
        }
        self.over = 0;
        Step::Hold
    }
}

/// The empty blocks under which an allocation wakes the thread, after a tick
/// that saw `empty` blocks and does `step`: the target, or what the tick
/// leaves when that is less (no room in the budget). A pool that cannot be
/// filled now is not asked for again by every allocation in it, only when
/// one takes a block it had; the periodic tick sees the room come back.
pub fn wake_under(target: u32, empty: u32, step: Step) -> u32 {
    target.min(match step {
        Step::Fill(n) => empty.saturating_add(n),
        Step::Trim(n) => empty.saturating_sub(n),
        Step::Hold => empty,
    })
}

/// One pool's sample and block size, as [`plan`] reads it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PoolView {
    pub block_bytes: u64,
    pub sample: Sample,
}

/// The reserves are past the budget band: more than the allowance and a
/// quarter of it. The band keeps a fill and a trim from following each other
/// tick by tick (the reserve's own heaps move the gauge's `used`).
pub const fn over_band(total: u64, allowance: u64) -> bool {
    total > allowance.saturating_add(allowance / 4)
}

/// One tick over every pool: observes each sample, then answers each pool's
/// step in `out` (same order as `views`). Fills share what is left of the
/// allowance in pool order; past the band every pool over what it may still
/// hold gives one block back.
pub fn plan(states: &mut [PoolReserve], views: &[PoolView], allowance: u64, out: &mut Vec<Step>) {
    out.clear();
    let total: u64 = views.iter().map(|v| u64::from(v.sample.empty) * v.block_bytes).sum();
    let over = over_band(total, allowance);
    let mut left = allowance.saturating_sub(total);
    for (state, view) in states.iter_mut().zip(views) {
        state.observe(view.sample);
        let target = state.target(view.block_bytes);
        let room = (left / view.block_bytes).min(u64::from(u32::MAX)) as u32;
        let step = state.step(view.sample.empty, target, room, over);
        if let Step::Fill(n) = step {
            left -= u64::from(n) * view.block_bytes;
        }
        out.push(step);
    }
}
