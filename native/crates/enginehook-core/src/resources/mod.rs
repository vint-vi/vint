//! The one owner of every host graphics resource: the [`ResourceBook`].
//!
//! A PC title's resource manager, nothing more: create from a plan, hand back
//! what the engine needs ([`Published`]), take content, know when it is ready,
//! destroy after the GPU is done with it. Keyed by [`Key`] (slot + generation);
//! no window, no section, no history. The one lookup by address is the
//! slab's GPU range index ([`ResourceBook::gpu_hits`], module `gva`), kept
//! at create and collect under the same shard lock. The slab is sharded
//! (module `book`): a key names its shard, lookups share it.
//!
//! Invariants:
//! - [`ResourceBook::create`] is the only constructor; nothing is created on
//!   lookup. A stale or unknown key is the named refusal `stale-key`.
//! - The backend is called **outside** the book lock. A create is booked
//!   before its [`Published`] value is returned (book before publish).
//! - States: `Allocated` (no valid content yet) → `Ready` (content fence
//!   reached) → `Retiring { copy, queue }` (released; destroyed by
//!   [`collect`] once the upload queue and each DirectStorage queue proved its
//!   value of `copy` and every engine queue's clock reaches its entry of `queue`; an entry with views ([`create_view`])
//!   after the last of them was destroyed). Allocation is not
//!   content, and content is not readiness.
//! - Uploads are asynchronous: [`upload`] returns once the copy is submitted;
//!   readiness is the backend's fence, never a wait or a timeout here.
//! - Releasing twice, uploading to a retiring entry, or any use of a stale key
//!   is a named refusal, never ignored.
//!
//! [`collect`]: ResourceBook::collect
//! [`create_view`]: ResourceBook::create_view
//! [`upload`]: ResourceBook::upload

pub use enginehook_contract::plan::{Dst, Load, Plan, Published, Purpose, StoredCodec};
pub use enginehook_contract::proof::Proof;
pub use enginehook_contract::refusal::Refusal;

mod book;
mod freed;
mod given_up;
mod gva;
mod inspect;
mod readback;
mod recent;
mod retained;
mod retire;
mod views;
#[cfg(test)]
mod tests;
#[cfg(test)]
mod tests_inspect;
#[cfg(test)]
mod tests_freed;
#[cfg(test)]
mod tests_gva;
#[cfg(test)]
mod tests_readback;
#[cfg(test)]
mod tests_shards;
#[cfg(test)]
mod tests_given_up;
#[cfg(test)]
mod tests_retained;
#[cfg(test)]
mod tests_retire;
#[cfg(test)]
mod tests_views;
#[cfg(test)]
mod tests_views_release;

pub use book::{COUNTERS as BOOK_COUNTERS, RETIRING, ResourceBook, STALE_KEY, ZERO_FENCE};
pub use freed::{Freed, RECENT_FREES, RecentFrees};
pub use readback::{ReadbackChild, ReadbackChildren};
pub use given_up::{COUNTERS as GIVEN_UP_COUNTERS, GivenUp, Replacement, Shrink, Taken};
pub use retained::{COUNTERS as RETAINED_COUNTERS, Content};
pub use views::{HELD_BOUND, VIEW_OF_VIEW, VIEW_SOURCE_EMPTY};
pub use inspect::{Busy, Creator, EntryView, Hit, Measure, PURPOSES, Summary, Tally};
pub use recent::{
    Origin, Outcome, PlanSummary, RECENT_CREATES, RecentCreate, RecentCreates, purpose_name,
};

/// A booked resource: slot index and the generation the slot had when booked.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Key {
    pub index: u32,
    pub generation: u32,
}

/// Where an entry is in its life.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum State {
    /// Created; content not (yet) valid. `pending` proves what was submitted
    /// into it: the last upload and the last load of each DirectStorage queue
    /// ([`Proof::NONE`]: nothing submitted).
    Allocated { pending: Proof },
    /// Content valid and complete on the GPU.
    Ready,
    /// Released by the engine; destroyed once the backend proved `copy` (the
    /// last upload into it or copy out of it and the last load of each
    /// DirectStorage queue) and every engine queue's clock reached its entry of `queue` (each queue's retirement
    /// value at release, [`Backend::queue_issued`]). Separate clocks,
    /// separate timelines: no value is compared with another clock's.
    Retiring { copy: Proof, queue: QueueUse },
}

/// The most engine queues a backend reports a retirement clock for. The
/// D3D12 backend uses five: the direct queue and the four async compute
/// queues the console device makes.
pub const QUEUE_CLOCKS: usize = 5;

/// One value per engine queue, each on that queue's own fence timeline.
///
/// At release it is each queue's next value ([`Backend::queue_issued`]: a
/// list that may read the resource executes at or below it); from
/// [`Backend::queue_completed`] it is each queue's completed value. Index 0 is
/// the direct queue; a queue the backend does not have stays 0, which every
/// clock has passed. A fixed array: no allocation per release.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct QueueUse(pub [u64; QUEUE_CLOCKS]);

impl QueueUse {
    /// No queue used the resource (a create rolled back before publication).
    pub const NONE: QueueUse = QueueUse([0; QUEUE_CLOCKS]);

    /// Only the direct queue (index 0), at `value`.
    pub const fn direct(value: u64) -> Self {
        let mut clocks = [0; QUEUE_CLOCKS];
        clocks[0] = value;
        QueueUse(clocks)
    }

    /// Whether every queue's `completed` value reached this use. Each index
    /// is compared only with the same queue's clock.
    pub fn passed(&self, completed: &QueueUse) -> bool {
        self.0.iter().zip(completed.0.iter()).all(|(used, done)| used <= done)
    }
}

/// A bare value is a direct-queue use (index 0); the other queues stay 0.
impl From<u64> for QueueUse {
    fn from(value: u64) -> Self {
        QueueUse::direct(value)
    }
}

/// The host operations a backend performs. No default bodies: a backend that
/// cannot do something refuses by name.
pub trait Backend: Send + Sync + 'static {
    /// The host object (e.g. a COM pointer to `ID3D12Resource`, or host RAM
    /// for `CpuOnly`). Dropping it must not destroy: [`Backend::destroy`] does.
    type Host: Send + Sync;

    /// Creates the host object for `plan`.
    fn create(&self, plan: &Plan) -> Result<(Self::Host, Published), Refusal>;

    /// Creates a host object for `plan` over `source`'s memory at byte
    /// `offset` (a view: it owns no memory; [`ResourceBook::create_view`]).
    /// Dropping or destroying it never frees `source`'s memory. A backend
    /// or a shape that cannot alias refuses by name.
    fn create_view(&self, source: &Self::Host, plan: &Plan, offset: u64) -> Result<(Self::Host, Published), Refusal>;

    /// Submits a copy of `bytes` into `host` at `dst` (applying the plan's
    /// decode once) and returns the fence value that proves it complete.
    /// Must not wait for the GPU.
    fn upload(&self, host: &Self::Host, plan: &Plan, bytes: &[u8], dst: Dst)
        -> Result<u64, Refusal>;

    /// Submits a stored-content [`Load`] into `host` (DirectStorage with GPU
    /// decompression: the CPU never touches the bytes) and returns its proof:
    /// the value of the DirectStorage queue it went to. Must not wait for the
    /// GPU.
    fn load(&self, host: &Self::Host, plan: &Plan, load: &Load) -> Result<Proof, Refusal>;

    /// How far each producer of content has come: the highest upload value
    /// ([`Backend::upload`]'s clock) whose copies, and those of every value
    /// below it, ran, and the highest value each DirectStorage queue proved.
    fn completed(&self) -> Proof;

    /// [`Self::completed`] as last observed, for a failure report: never submits,
    /// never takes a lock and never waits (a stop or a crash may run on a
    /// thread that holds the uploader's locks). May lag [`Self::completed`].
    /// A backend whose `completed` can block must override it.
    fn completed_seen(&self) -> Proof {
        self.completed()
    }

    /// Each engine queue's retirement value for a release now, one entry per
    /// queue in the order of [`QueueUse`]: the value of the queue's **next**
    /// submission (newest allocated + 1) while a list recorded before the
    /// release may still be executed on it, else its newest value. Read by
    /// [`ResourceBook::release`]: every list that may use a released
    /// resource, already submitted or only recorded, executes at or below
    /// these values (no engine frame-latency delay before release is proven). A value too high only delays a free.
    fn queue_issued(&self) -> QueueUse;

    /// The highest value each engine queue (the queues that execute the
    /// engine's own command lists: direct and async compute) has completed,
    /// one entry per queue in the order of [`QueueUse`]: the clocks the
    /// `last_use` of [`ResourceBook::release`] is read on. Never advances for
    /// work that did not finish, and never answers a value for a lost device.
    fn queue_completed(&self) -> QueueUse;

    /// The clocks [`ResourceBook::collect`] compares a retirement with: at
    /// most [`Backend::queue_completed`], and lower while a list recorded
    /// before a release may still run above the value that release booked
    /// (a list the engine has open, or submitted and not complete). A
    /// backend with no such list answers `queue_completed`. Too low only
    /// delays a free.
    fn queue_retired(&self) -> QueueUse;

    /// The host object's memory (bytes, CPU mapping and GPU range lengths),
    /// from its fields only: read when `collect` records a destroy, so a
    /// failure report can name a freed address.
    fn measure(&self, host: &Self::Host, plan: &Plan) -> inspect::Measure;

    /// Destroys the host objects, in order. Called only after `completed()`
    /// passed each entry's retirement fence; `collect` hands over everything
    /// one collect retired in one call. A backend may hand the objects to its
    /// own release thread and return (the D3D12 backend does, in one message:
    /// the frame thread never runs the free); its memory accounting then
    /// moves when an object is actually dropped, never at the hand-off.
    fn destroy(&self, hosts: Vec<Self::Host>);
}

