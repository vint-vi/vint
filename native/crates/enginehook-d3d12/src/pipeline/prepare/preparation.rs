//! Whether the pipelines are prepared, answered from files and DXGI before any
//! device is made.
//!
//! The preparation ([`super::precreate`]'s walk) runs in a process that ends:
//! what the driver touched while compiling goes with it. The game asks here
//! first and only starts that process when the answer names something missing
//! ([`Unprepared`]).
//!
//! The answer is the mark of the last finished walk ([`super::marks`]): it names
//! the adapter the device will be made on and its driver, the walk key (stages,
//! single programs, root derivation), the derivation code and the screen effects
//! left out. Another generation of the driver's cache takes the marks away
//! first ([`super::super::prepare_driver_cache`]).
//!
//! A first run may have no pipeline recipes. Its explicit empty mark
//! remains valid when play later records recipes in intact logs. A walk
//! over a nonempty list must still link a record to this build. A missing
//! link asks for one more walk ([`Unprepared::Unlinked`]). It rebuilds every
//! record for its driver key and asks the driver only for what the log does not
//! say it made, so it is short. Records listed in play after a walk ask for no
//! preparation.
//!
//! A mark stands for what the driver has in its own cache. When that was emptied
//! ([`super::driver_held`]) the mark goes, and the preparation is done as for a new
//! build.

use std::path::{Path, PathBuf};

use enginehook_cache::pipeline_logs::{self, Answer};
use enginehook_cache::sets;

use super::disk::{AdapterId, driver_of, library_dir, stage_set, walk_key};
use super::precompile::missing;
use super::driver_held::{Files, Held};
use super::super::make::driver_key::DriverKey;
use super::precreate::refused::Refused;
use super::precreate::{attempts, derive, unmade};
use super::marks::{Mark, State};
use super::super::{Effects, stage::stage_store};
use crate::device::AdapterRequest;
use crate::error::{Error, Result, Step};

/// What is missing.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Unprepared {
    /// The mark is another driver's.
    OtherDriver,
    /// No walk of this build over the whole list has finished here, or the last
    /// one that began did not end: a first start, another shader set, a new or
    /// emptied driver cache, a preparation that was stopped.
    NotWalked,
    /// Walked by other derivation code, or for other screen effects.
    OtherInputs,
    /// The translated shaders are gone.
    NoShaders,
    /// The last walk met listed pipelines without a stage, and nobody has
    /// looked for it since.
    StagesMissing,
    /// The driver's own cache was emptied since the last one.
    DriverEmptied,
    /// The driver had no room for some of the pipelines in the last walk.
    Unmade,
    /// The last walk did not write down which listed pipelines it made: an earlier
    /// version's did not.
    Unlinked,
    /// VINT, 2027-01-01. This version brings pipelines that were not prepared
    /// here yet ([`super::precreate::shipped::ShippedList::waits`]).
    NewList,
}

impl Unprepared {
    /// The reason in a line of the log.
    pub const fn text(self) -> &'static str {
        match self {
            Unprepared::OtherDriver => "the last preparation was under another driver",
            Unprepared::NotWalked => "none has ended yet for this build, driver and card",
            Unprepared::OtherInputs => "the pipeline derivation or preparation format changed",
            Unprepared::NoShaders => "the shaders are not translated",
            Unprepared::StagesMissing => "listed pipelines lacked a shader",
            Unprepared::DriverEmptied => "the driver's shader cache was emptied since the last one",
            Unprepared::Unmade => "the driver had no memory left for some pipelines",
            Unprepared::Unlinked => "pipeline history is missing for this build. Resume preparation to check the saved recipes",
            Unprepared::NewList => "this version brings new pipelines to prepare",
        }
    }
}

fn io<E>(_: E) -> Error {
    Error::Unsupported { step: Step::Pipeline, shape: "pipeline-cache-io" }
}

/// An empty walk is ready to play, but no PSOs were compiled in advance.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Inspection {
    Missing(Unprepared),
    Empty,
    /// Play will compile new pipelines on demand. A manual walk may help.
    Optional,
    Ready,
}

impl Inspection {
    fn missing(self) -> Option<Unprepared> {
        match self {
            Self::Missing(why) => Some(why),
            Self::Empty | Self::Optional | Self::Ready => None,
        }
    }
}

/// The preparation of one cache folder for the adapter the game will use.
pub struct Preparation {
    root: PathBuf,
    dir: PathBuf,
    adapter: AdapterId,
    /// The driver's cache was emptied: found at the start.
    emptied: bool,
}

impl Preparation {
    /// VINT, 2026-12-30. Verify this image, translator, device, driver and
    /// effects without opening a writer, adopting a cache or deleting a note.
    pub fn inspect(root: &Path, request: AdapterRequest, left_out: Effects, stamp: &str) -> Result<Inspection> {
        let stages = stage_store::folder(root);
        let Some(set) = sets::read(&stages, stage_set()).map_err(io)? else {
            return Ok(Inspection::Missing(Unprepared::NoShaders));
        };
        if !set.finished(&super::precompile::marker(stamp))
            || set.blobs.is_empty()
            || !enginehook_cache::blobs::covers(&stages, set.blobs.values().copied()).map_err(io)?
        {
            return Ok(Inspection::Missing(Unprepared::NoShaders));
        }
        let Some(dir) = super::old_sets::libraries(root).map_err(io)? else {
            return Ok(Inspection::Missing(Unprepared::NotWalked));
        };
        let adapter = AdapterId::chosen(request)?;
        let mark = mark(&dir, &adapter, left_out);
        let state = mark.state_with(enginehook_cache::inspect_sealed).map_err(io)?;
        let lacking = set.note(missing::NOTE).is_some_and(missing::says_due);
        let linked = |state| covered(&stages, &driver_of(&adapter), state);
        Ok(verify_walk(state, Some(lacking), || unmade::pending_on_disk(mark.path()), linked))
    }

    /// Settles the folder and the driver cache's generation under `root`, as the
    /// device's opening does ([`super::super::prepare_driver_cache`]), and
    /// looks for the adapter of `request`. No device is made.
    ///
    /// Refusals: those of [`super::super::prepare_driver_cache`], and the DXGI steps.
    pub fn of(root: &Path, request: AdapterRequest) -> Result<Self> {
        super::super::prepare_driver_cache(root, false)?;
        let mut preparation = Self { root: root.to_owned(), dir: library_dir(root)?, adapter: AdapterId::chosen(request)?, emptied: false };
        preparation.emptied = preparation.driver_emptied()?;
        Ok(preparation)
    }

    /// Whether the driver no longer has what the last walk had it compile. Then
    /// that walk's mark goes, and with it what the prepared log says was made.
    fn driver_emptied(&self) -> Result<bool> {
        let mark = self.mark();
        // Without a mark the walk is asked for anyway.
        let Some(marked) = mark.written() else { return Ok(false) };
        let Some(files) = Files::now() else {
            tracing::info!("pipeline: whether the driver still has the prepared pipelines is not known here: only the AMD build knows the name of its cache files");
            return Ok(false);
        };
        let held = files.held(&self.dir, marked);
        match held {
            Held::There => files.note(&self.dir),
            Held::Unknown(why) => tracing::info!(why, "pipeline: whether the driver still has the prepared pipelines is not known: nothing is prepared for it"),
            Held::Gone(why) => {
                tracing::warn!(reason = "pipeline-driver-emptied", why, "pipeline: the driver's shader cache was emptied; the pipelines are prepared again");
                // On a failure the walk still finds it out by itself, later.
                if let Err(refusal) = pipeline_logs::forget_made(&stage_store::folder(&self.root), &driver_of(&self.adapter)) {
                    tracing::warn!(refusal = refusal.name(), "pipeline: what the driver had is still on record");
                }
                // Last: a start that ends before this finds the cache emptied again.
                mark.begin().map_err(io)?;
                files.note(&self.dir);
            }
        }
        Ok(matches!(held, Held::Gone(_)))
    }

    /// What is missing for a game that leaves `left_out` out; `None`: nothing.
    pub fn unprepared(&self, left_out: Effects) -> Result<Option<Unprepared>> {
        // Without its lock: another process may have the store open.
        let set = sets::read(&stage_store::folder(&self.root), stage_set()).map_err(io)?;
        let lacking = set.map(|set| set.note(missing::NOTE).is_some_and(missing::says_due));
        let linked = |state| covered(&stage_store::folder(&self.root), &driver_of(&self.adapter), state);
        let missing = look(&mark(&self.dir, &self.adapter, left_out), lacking, linked).map_err(io)?;
        Ok(missing.map(|why| if self.emptied && why == Unprepared::NotWalked { Unprepared::DriverEmptied } else { why }))
    }

    /// The bytes the walk of a child has written about its attempts: they grow
    /// while it makes pipelines.
    pub fn attempts(&self) -> u64 {
        std::fs::metadata(attempts::path_of(self.mark().path())).map_or(0, |file| file.len())
    }

    /// The pipelines the walk of process `pid` began and did not end.
    pub fn unfinished(&self, pid: u32) -> Vec<u128> {
        attempts::unfinished(self.mark().path(), pid).iter().map(|open| open.recipe).collect()
    }

    /// Leaves out of every later walk what the walk of process `pid`, which is gone,
    /// `hung` or crashed in while it made `recipe`: the pipeline by its driver key,
    /// for this driver; one the driver was not asked for yet by its recipe, for this
    /// build, whose own code it was. The title's create of it is not changed.
    pub fn refuse(&self, pid: u32, recipe: u128, hung: bool) {
        let mark = self.mark();
        let Some(DriverKey(key)) = attempts::unfinished(mark.path(), pid).iter().find(|open| open.recipe == recipe).and_then(|open| open.key) else {
            tracing::warn!(recipe = %format_args!("{recipe:032x}"), hung, "pipeline: the walk ended before the driver was asked; this build leaves the pipeline out");
            Refused::open(mark.path(), mark.tag()).add(&[recipe]);
            return;
        };
        let answer = if hung { Answer::TimedOut } else { Answer::Crashed };
        if let Err(refusal) = pipeline_logs::answered(&stage_store::folder(&self.root), &driver_of(&self.adapter), key, &answer) {
            tracing::warn!(refusal = refusal.name(), key = %format_args!("{key:032x}"), ?answer, "pipeline: what the driver died in is not written down; the next preparation asks for it again");
        }
    }

    /// The mark of this build on this adapter, for the files beside it.
    fn mark(&self) -> Mark {
        mark(&self.dir, &self.adapter, Effects::NONE)
    }
}

/// What a walk covers beyond the walk key.
fn inputs(left_out: Effects) -> String {
    format!("derive = {}\nleft_out = {}\n", derive::identity(), left_out.bits())
}

/// The mark of this build in `dir` on `adapter`, for a game that leaves
/// `left_out` out.
pub(in crate::pipeline) fn mark(dir: &Path, adapter: &AdapterId, left_out: Effects) -> Mark {
    Mark::of(dir, &adapter.stem(), adapter.tag(), &walk_key(), &inputs(left_out))
}

/// Both the read-only setup check and game startup use the same evidence.
/// VINT, 2026-12-30. Play can append recipes before it has linked any
/// driver keys. Only an explicitly empty walk can lack those links.
fn covered(stages: &Path, driver: &pipeline_logs::Driver, state: State) -> Inspection {
    use super::precreate::stored::IMPORTED;
    let missing = Inspection::Missing(Unprepared::Unlinked);
    if state == State::FinishedEmpty {
        let Ok(Some(log)) = pipeline_logs::Prepared::read_intact(stages, driver) else { return missing };
        let Ok(recipes) = pipeline_logs::Recipes::read(stages) else { return missing };
        if recipes.empty_after_import(IMPORTED) {
            return Inspection::Empty;
        }
        if !recipes.intact_after_import(IMPORTED) {
            return missing;
        }
        return if log.walked(super::disk::walk_tag()) { Inspection::Ready } else { Inspection::Optional };
    }
    if pipeline_logs::Prepared::read(stages, driver).is_ok_and(|log| log.walked(super::disk::walk_tag())) {
        Inspection::Ready
    } else {
        missing
    }
}

/// Startup needs only the missing reason. Setup also distinguishes a completed
/// empty list from one with driver links, without rereading the logs.
fn look(
    mark: &Mark, lacking: Option<bool>, linked: impl FnOnce(State) -> Inspection,
) -> std::result::Result<Option<Unprepared>, enginehook_contract::refusal::Refusal> {
    Ok(verify_walk(mark.state()?, lacking, || unmade::due(mark.path()).is_some(), linked).missing())
}

fn verify_walk(state: State, lacking: Option<bool>, due: impl FnOnce() -> bool, linked: impl FnOnce(State) -> Inspection) -> Inspection {
    use Inspection::Missing;
    match state {
        State::None => Missing(Unprepared::NotWalked),
        State::OtherDriver => Missing(Unprepared::OtherDriver),
        State::OtherInputs => Missing(Unprepared::OtherInputs),
        State::OtherEffects { empty } => {
            // The ordinary shader stage handles changed effects before play.
            // Retain every other check, including empty vs nonempty history.
            let exact = if empty { State::FinishedEmpty } else { State::Finished };
            match verify_walk(exact, lacking, due, linked) {
                Inspection::Ready => Inspection::Optional,
                other => other,
            }
        }
        State::Finished | State::FinishedEmpty => match lacking {
            None => Missing(Unprepared::NoShaders),
            Some(true) => Missing(Unprepared::StagesMissing),
            Some(false) if due() => Missing(Unprepared::Unmade),
            Some(false) => linked(state),
        },
    }
}

#[cfg(test)]
#[path = "tests/preparation.rs"]
mod tests;
