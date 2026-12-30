//! What the sessions on this PC leave for the next ones, and what the earlier
//! ones left for this one ([`History`]).
//!
//! Each process has the pipeline store's logs ([`enginehook_cache::pipeline_logs`])
//! open once. The pre-create list lives in them ([`super::precreate`]). The game
//! adds each pipeline the title asked for with the record of the list that makes
//! it (`recipes.log`), and each it drew with (`used.log`): the title's own under
//! its key, a host variant under its recipe. A create and a first bind tell the
//! writer's thread and wait for nothing. So does a create the driver had to
//! compile, for the log of what the driver has (`prepared.*.log`).
//!
//! The next session reads them once, at the start. A pipeline counts as prepared
//! when an earlier session asked for it and the finished walk made its record
//! on this driver ([`super::super::variant::variants::prepared`]); nothing new is trusted, so
//! after a driver or a translator update the walk decides again.
//!
//! A session counts as history once it drew in play and ended ([`end`]): one that
//! was closed in the title's menu asked for every pipeline and drew with a handful,
//! so after it all the others would be left for the draws of the next one.
//!
//! Without the logs (the disk refused, another process has them) there is no
//! history: every create is made at once, and it is logged.

use std::collections::HashSet;
use std::path::Path;
use std::sync::OnceLock;
use std::sync::atomic::{AtomicBool, Ordering::Relaxed};
use std::time::{Duration, Instant};

use enginehook_cache::pipeline_logs::{Answer, Driver, Opened, Writer};
use enginehook_core::pipelines::{Form, PipelineKey};

use super::deferred::{self, History};
use super::super::make::driver_key::DriverKey;
use super::super::stage::stage_store;

/// A session that drew in play ended and wrote down what it drew with.
const ENDED: &str = "session-ended";
/// The end of the title waits this long for the disk.
const LAST: Duration = Duration::from_secs(2);

type Keys = HashSet<u128, foldhash::fast::RandomState>;

/// The pipeline logs of this process.
static LOGS: OnceLock<Writer> = OnceLock::new();
/// Set in a process that plays: whether the logs said [`ENDED`] at its start.
static PLAYS: OnceLock<bool> = OnceLock::new();
/// Set at the first bind of a pipeline in play ([`super::burst::in_play`]).
static DREW_IN_PLAY: AtomicBool = AtomicBool::new(false);

/// The logs, in a process that plays.
fn played() -> Option<&'static Writer> {
    PLAYS.get().and(LOGS.get())
}

/// What the logs said at the start.
struct Earlier {
    ended: bool,
    prepared: Keys,
    drawn: Keys,
}

impl Earlier {
    /// `prepared` answers for a record of the pre-create list.
    fn of(opened: &Opened, prepared: impl Fn(u128) -> bool) -> Self {
        Self {
            ended: opened.recipes.marked(ENDED),
            prepared: opened.recipes.listed().filter(|(_, record)| prepared(*record)).map(|(key, _)| key).collect(),
            drawn: opened.used.wanted().into_iter().filter(|(_, forms)| forms & 1 << Form::Base as u8 != 0).map(|(key, _)| key).collect(),
        }
    }
}

impl History for Earlier {
    fn any(&self) -> bool {
        self.ended && !self.drawn.is_empty()
    }

    fn prepared(&self, key: u128) -> bool {
        self.prepared.contains(&key)
    }

    fn drawn(&self, key: u128) -> bool {
        self.drawn.contains(&key)
    }
}

/// Opens the logs under the cache folder `root` for this process, and answers
/// what they say, and what `driver` has compiled.
/// `None`, logged, when they cannot be opened: then nothing is listed either.
pub(in crate::pipeline) fn open(root: &Path, driver: &Driver) -> Option<(&'static Writer, Opened)> {
    match Writer::open(&stage_store::folder(root), Some(driver)) {
        Ok((writer, opened)) => {
            LOGS.set(writer).ok()?;
            let writer = LOGS.get()?;
            writer.flush_at_stop("pipeline-logs");
            Some((writer, opened))
        }
        Err(refusal) => {
            tracing::warn!(refusal = refusal.name(), "pipeline: logs of the pipelines not opened; every pipeline is made when the title asks, and none is listed");
            None
        }
    }
}

/// This process plays: its creates get the history `opened` tells. After the list
/// is open, before the title starts. `unmade`: the records the last walk had no
/// room for.
pub(in crate::pipeline) fn play(opened: &Opened, unmade: &HashSet<u128>) {
    static EARLIER: OnceLock<Earlier> = OnceLock::new();
    let earlier = EARLIER.get_or_init(|| Earlier::of(opened, |record| super::super::variant::variants::prepared(record) && !unmade.contains(&record)));
    tracing::info!(
        asked = opened.recipes.listed().len(),
        prepared = earlier.prepared.len(),
        drawn = earlier.drawn.len(),
        any = earlier.any(),
        "pipeline: earlier sessions"
    );
    if PLAYS.set(earlier.ended).is_ok() {
        deferred::join(earlier);
    }
}

/// The title's create of the pipeline `key` was answered; `record` makes it.
pub(in crate::pipeline) fn asked(key: PipelineKey, record: u128) {
    if let Some(writer) = played() {
        writer.listed(key.0, record);
    }
}

/// The driver compiled the pipeline `key` while the title played: the next
/// preparation knows of it. It asks for it once more all the same, for this process is ended
/// without a word to the driver ([`Answer::MadeInPlay`]).
#[cold]
pub(in crate::pipeline) fn compiled(key: &DriverKey) {
    if let Some(writer) = played() {
        writer.prepared(key.0, Answer::MadeInPlay);
    }
}

/// The driver had the pipeline `key` when this process asked for it ahead of the
/// title ([`super::remainder`]).
pub(in crate::pipeline) fn found(key: &DriverKey) {
    if let Some(writer) = played() {
        writer.prepared(key.0, Answer::Found);
    }
}

/// The listed `record` is the driver key `key` in this build.
pub(in crate::pipeline) fn linked(record: u128, key: &DriverKey) {
    if let Some(writer) = played() {
        writer.linked(record, key.0, super::disk::walk_tag());
    }
}

/// The title bound the pipeline `key` for the first time.
#[cold]
pub(in crate::pipeline) fn drawn(key: u128) {
    if let Some(writer) = played() {
        if super::burst::in_play() {
            DREW_IN_PLAY.store(true, Relaxed);
        }
        writer.used(key, Form::Base as u8);
    }
}

/// A draw asked for the variant whose recipe has the key `recipe` in the list, for
/// the first time.
#[cold]
pub(in crate::pipeline) fn variant_drawn(recipe: u128, form: Form) {
    if let Some(writer) = played() {
        writer.used(recipe, form as u8);
    }
}

/// Whether the end of this process makes a history: the logs said of none at its start
/// (`ended`; `None`: it does not play) and it drew in play.
fn makes_history(ended: Option<bool>, drew_in_play: bool) -> bool {
    ended == Some(false) && drew_in_play
}

/// The process ends: all it told is on the disk, and when it drew in play, what the
/// title drew with is a history from now on.
pub(in crate::pipeline) fn end() {
    let Some(writer) = LOGS.get() else { return };
    if makes_history(PLAYS.get().copied(), DREW_IN_PLAY.load(Relaxed)) {
        writer.mark(ENDED);
    }
    if let Err(refusal) = writer.flush_until(Instant::now() + LAST) {
        tracing::warn!(refusal = refusal.name(), "pipeline: what this session listed and drew with not saved whole");
    }
}

#[cfg(test)]
#[path = "tests/sessions.rs"]
mod tests;
