//! The one order of what the game asks the driver for ahead of the title, at
//! its start.
//!
//! 1. **What earlier sessions drew with** (`used.log`), the one used last first:
//!    made and kept in the book, so that the title's create of it, and the
//!    variant a draw asks for, find the object and call no driver. At most
//!    [`MOST`]; the rest is made when asked, as before.
//! 2. **The listed records no preparation made** ([`super::super::variant::variants::due`]):
//!    asked for and dropped, so that they are prepared at the next start
//!    ([`super::remainder`]).
//!
//! Both go to the one scheduler of the pipeline work ([`super::scheduler`]), on
//! the worker pool, each record once: a used one the log calls made as short
//! work, the others as compiles, which run behind the short work, yield their
//! place to a create that waits and leave one of the pool's threads free. The
//! used ones are posted first, so they go first in either class. Nothing else
//! walks the list in a process that plays.
//!
//! **Giving way to the game.** Of the second part one record at a time is in
//! the scheduler: the next is posted when it ends. Before a record is rebuilt
//! it is asked whether it yields ([`yields`]): a create of the title compiles in
//! the driver now, or the game is in play and a frame was late in the last
//! second ([`crate::present::late::late_lately`]). The first part asks the same
//! once the game is in play; while the title loads it runs as posted. A record
//! that yields goes to the end of its part and nothing is posted for it: it
//! waits for the reading of the frames, once a second on a thread that is there
//! anyway ([`second_read`]), which posts the work again when neither holds any
//! more. So nothing turns in a loop, and no thread or timer is added.
//!
//! **The main menu waits.** VINT, 2027-01-01. While the title's main menu takes
//! no input for this work ([`enginehook_contract::menu_hold`]) nobody plays:
//! nothing gives way and [`AT_ONCE`] records of the second part are posted.
//!
//! What a record is asked with rests on `used.log` and the record alone: one
//! that is used is made and kept whether or not a walk made it.

use std::collections::{BTreeMap, HashMap, HashSet, VecDeque};
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering::Relaxed};
use std::sync::{Arc, Mutex, OnceLock, PoisonError};
use std::time::Instant;

use enginehook_cache::pipeline_logs::{Prepared, Recipes, Used};
use enginehook_contract::menu_hold;
use enginehook_core::pipelines::Form;
use windows::Win32::Graphics::Direct3D12::ID3D12Device;

use super::precreate::list::{Id, List};
use super::remainder::Asking;
use super::scheduler::{self, Class};
use super::super::variant::variants::{self, Listed};

/// What one kept pipeline costs the process: 3,603 MiB of heap for 109,530
/// pipelines, measured when the unused variants were left out.
const EACH_KIB: usize = 34;
/// The pipelines made and kept first, at most: 150 MiB at [`EACH_KIB`]. A bound
/// on what is kept beyond a session that makes each when asked; that session
/// makes most of them itself.
pub(in crate::pipeline) const MOST: usize = 150 * 1024 / EACH_KIB;

/// The records made and kept first, in order, and what was left out.
#[derive(Debug, Default, PartialEq, Eq)]
pub(in crate::pipeline) struct Order {
    first: Vec<Listed>,
    /// Uses whose record the list does not have under this build's names.
    unlisted: usize,
    /// Records beyond [`MOST`].
    beyond: usize,
}

/// The order of `newest` (key and forms, the one used last first): a title
/// pipeline by the record `base` names for its key, a variant by the record
/// `variant` names for its recipe; each once, at most `most`.
fn order_of(newest: &[(u128, u8)], base: impl Fn(u128) -> Option<Listed>, variant: impl Fn(u128) -> Option<Listed>, most: usize) -> Order {
    let title = 1 << Form::Base as u8;
    let mut order = Order::default();
    let mut seen = HashSet::new();
    for (key, forms) in newest {
        let records = [(forms & title != 0).then(|| base(*key)), (forms & !title != 0).then(|| variant(*key))];
        for record in records.into_iter().flatten() {
            match record {
                None => order.unlisted += 1,
                Some(id) if !seen.insert(id) => {}
                Some(_) if order.first.len() == most => order.beyond += 1,
                Some(id) => order.first.push(id),
            }
        }
    }
    order
}

static PLAN: OnceLock<Order> = OnceLock::new();

/// Settles the order from what earlier sessions `used`, the title's pipelines
/// in `recipes` and the `list` as this process reads it. Once, when the list is
/// opened in a process that plays.
pub(in crate::pipeline) fn plan(used: &Used, recipes: &Recipes, list: &List) {
    let bases: HashMap<u128, Listed> = recipes.listed().collect();
    let listed = list.keys.iter().zip(&list.ids).filter_map(|(key, id)| if let Id::Pso(id) = id { Some((*key, *id)) } else { None });
    let variants: HashMap<u128, Listed> = listed.chain(list.again.iter().copied()).collect();
    let _ = PLAN.set(order_of(&used.newest(), |key| bases.get(&key).copied(), |key| variants.get(&key).copied(), MOST));
}

/// Whether a record gives way now. `kept`: one of the first part, which runs as
/// posted while the title loads. `play`: frames of the game are shown;
/// `title_compiles`: a create of the title compiles in the driver; `late`: a
/// frame in play was late in the last second.
const fn yields(kept: bool, play: bool, title_compiles: bool, late: bool) -> bool {
    if kept && !play { false } else { title_compiles || (play && late) }
}

/// Records of the second part in the scheduler while the main menu waits for
/// them: more than any pool has threads, so none of those runs dry.
const AT_ONCE: usize = 64;

fn busy(kept: bool) -> bool {
    !menu_hold::held() && yields(kept, super::super::in_play(), super::compiling::title_compiling(), crate::present::late::late_lately())
}

/// What waits outside the scheduler.
#[derive(Default)]
struct Waiting {
    /// The second part, in order.
    rest: VecDeque<Listed>,
    /// So many of the second part are in the scheduler.
    rest_posted: usize,
    /// The second part gave way and waits for [`Waiting::back`].
    rest_gave_way: bool,
    /// Records of the first part that gave way, with their class.
    kept: Vec<(Listed, Class)>,
    gave_way: u64,
}

impl Waiting {
    /// The next record of the second part to post, when fewer than `most` are
    /// posted and it has not given way.
    fn next(&mut self, most: usize) -> Option<Listed> {
        if self.rest_posted >= most || self.rest_gave_way {
            return None;
        }
        let next = self.rest.pop_front();
        self.rest_posted += usize::from(next.is_some());
        next
    }

    /// The posted record of the second part ended, or (`gave_way`) goes to the
    /// end and waits.
    fn rest_ended(&mut self, gave_way: Option<Listed>) {
        self.rest_posted -= 1;
        if let Some(record) = gave_way {
            self.rest.push_back(record);
            self.rest_gave_way = true;
            self.gave_way += 1;
        }
    }

    /// A record of the first part gave way.
    fn kept_gave_way(&mut self, record: Listed, class: Class) {
        self.kept.push((record, class));
        self.gave_way += 1;
    }

    /// The game has room again: the records of the first part to post, and the
    /// second part goes on ([`Waiting::next`]).
    fn back(&mut self) -> Vec<(Listed, Class)> {
        self.rest_gave_way = false;
        std::mem::take(&mut self.kept)
    }

    fn idle(&self) -> bool {
        self.kept.is_empty() && !self.rest_gave_way
    }
}

/// The run of this process, for [`second_read`].
static RUN: OnceLock<Arc<Run>> = OnceLock::new();

/// The frames were read, as every second: work that gave way is posted again
/// when the game has room for it.
pub(crate) fn second_read() {
    if let Some(run) = RUN.get() {
        run.back();
    }
}

/// One start's work and its counts.
struct Run {
    waiting: Mutex<Waiting>,
    device: ID3D12Device,
    asking: Asking,
    begun: Instant,
    /// Records still to do: of the first part, and in all.
    first_left: AtomicUsize,
    left: AtomicUsize,
    linked: AtomicU64,
    /// Records left as they are, by reason.
    not_made: Mutex<BTreeMap<&'static str, u64>>,
}

impl Run {
    fn waiting(&self) -> std::sync::MutexGuard<'_, Waiting> {
        self.waiting.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Posts what is next of the second part, when it is its turn.
    fn post_rest(self: &Arc<Self>) {
        let most = if menu_hold::held() { AT_ONCE } else { 1 };
        loop {
            // Its own statement: the lock is not held while posting.
            let next = self.waiting().next(most);
            let Some(record) = next else { return };
            let run = Arc::clone(self);
            scheduler::shared().post(record, Class::Soon { compiles: true }, move || {
                let gave_way = busy(false).then_some(record);
                if gave_way.is_none() {
                    run.one(record, false);
                }
                run.waiting().rest_ended(gave_way);
                run.post_rest();
            });
        }
    }

    fn post_kept(self: &Arc<Self>, record: Listed, class: Class) {
        let run = Arc::clone(self);
        scheduler::shared().post(record, class, move || {
            if busy(true) {
                run.waiting().kept_gave_way(record, class);
            } else {
                run.one(record, true);
            }
        });
    }

    /// See [`second_read`].
    fn back(self: &Arc<Self>) {
        if self.waiting().idle() || busy(false) {
            return;
        }
        let kept = self.waiting().back();
        for (record, class) in kept {
            self.post_kept(record, class);
        }
        self.post_rest();
    }

    fn one(&self, record: Listed, hold: bool) {
        // SAFETY: a live device; the call only answers its state.
        let lost = unsafe { self.device.GetDeviceRemovedReason() }.is_err();
        let done = if lost { Err(super::prewarm::PREWARM_DEVICE_LOST) } else { variants::ask(record, &self.asking, hold) };
        match done {
            Ok(Some(key)) => {
                if self.asking.link(record, &key) {
                    self.linked.fetch_add(1, Relaxed);
                }
            }
            Ok(None) => {}
            Err(why) => *self.not_made.lock().unwrap_or_else(PoisonError::into_inner).entry(why).or_default() += 1,
        }
        menu_hold::settled();
        if hold && self.first_left.fetch_sub(1, Relaxed) == 1 {
            let counts = self.asking.counts();
            tracing::info!(ms = self.begun.elapsed().as_millis() as u64, kept = counts.kept, held = counts.held, "pipeline: what earlier sessions drew with is made and kept");
        }
        if self.left.fetch_sub(1, Relaxed) == 1 {
            let counts = self.asking.counts();
            let not_made = self.not_made.lock().unwrap_or_else(PoisonError::into_inner);
            tracing::info!(
                ms = self.begun.elapsed().as_millis() as u64,
                kept = counts.kept,
                held = counts.held,
                driver_had = counts.driver_had,
                found = counts.found,
                compiled = counts.compiled,
                linked = self.linked.load(Relaxed),
                not_made = ?*not_made,
                longest_create_ms = counts.longest_ms,
                longest_at_s = format_args!("{:.1}", counts.longest_at_ms as f64 / 1000.0),
                gave_way = self.waiting().gave_way,
                "pipeline: asked ahead of the title; found ones are prepared from the next start, compiled ones are asked for once more"
            );
        }
    }
}

/// Posts the start's work for the game on `device`, which opened the prepared
/// log as `prepared`. After the variant store and the session's history are
/// there, before the title starts.
pub(in crate::pipeline) fn start(device: &ID3D12Device, prepared: Prepared) {
    let none = Order::default();
    let order = PLAN.get().unwrap_or(&none);
    let asking = Asking::of(prepared, super::disk::walk_tag());
    let first: HashSet<Listed> = order.first.iter().copied().collect();
    let rest: Vec<Listed> = variants::due().into_iter().filter(|record| !first.contains(record)).collect();
    tracing::info!(
        used_first = order.first.len(),
        at_most_mib = order.first.len() * EACH_KIB / 1024,
        beyond = order.beyond,
        unlisted = order.unlisted,
        not_made = rest.len(),
        "pipeline: asked ahead of the title: what earlier sessions drew with is kept, the listed records no preparation made are only made"
    );
    // The main menu waits for both parts, and for what the title compiles.
    menu_hold::queue((order.first.len() + rest.len()) as u64);
    menu_hold::watch(|| menu_hold::Work { shown: super::burst::load_burst_over(), compiling: super::compiling::title_compiling() });
    if order.first.is_empty() && rest.is_empty() {
        return;
    }
    // The driver has it: short work. Else a compile, behind all short work.
    let kept: Vec<(Listed, Class)> = order.first.iter().map(|record| (*record, Class::Soon { compiles: !asking.made(*record) })).collect();
    let run = Arc::new(Run {
        waiting: Mutex::new(Waiting { rest: rest.iter().copied().collect(), ..Waiting::default() }),
        device: device.clone(),
        asking,
        begun: Instant::now(),
        first_left: AtomicUsize::new(order.first.len()),
        left: AtomicUsize::new(kept.len() + rest.len()),
        linked: AtomicU64::new(0),
        not_made: Mutex::default(),
    });
    if RUN.set(Arc::clone(&run)).is_err() {
        return;
    }
    for (record, class) in kept {
        run.post_kept(record, class);
    }
    run.post_rest();
}

#[cfg(test)]
#[path = "tests/used_first.rs"]
mod tests;
