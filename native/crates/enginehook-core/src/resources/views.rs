//! Views: an entry whose host object reads the memory of another entry (a
//! buffer placed over a range of a streamed chunk's buffer).
//!
//! A view is booked like any entry (its own key, host object, release and
//! retirement), but it owns no memory: the source entry does. The tie is one
//! reference: the view's entry shares the source's host, exactly as an upload
//! in flight does, until `collect` destroyed the view.
//!
//! - Created only from a live source whose content was submitted (a
//!   producer's fence is booked: `Allocated` with something `pending` or `Ready`);
//!   the view starts in the source's content state, so its readiness is the
//!   source's fence. A source without content is [`VIEW_SOURCE_EMPTY`].
//! - The source may be released before its views (the engine gives a chunk
//!   back while its own per-frame deferred list still holds a buffer over it).
//!   The release is booked with its queue values and the key is stale for
//!   everyone: no lookup, no upload, no new view. The memory stays until the
//!   source's own clocks passed **and** every view was destroyed, which
//!   happens behind each view's own release values: `collect` never frees an
//!   entry whose host is shared (`Verdict::Shared`). No count, no second
//!   list, no wait; views and source may be released in any order and on any
//!   thread.
//! - A view that never goes keeps its source's memory: the book's summary
//!   counts the held entries ([`super::Summary::held`]) and `collect` logs
//!   each one once, at its [`HELD_BOUND`]th try.
//! - A view is not indexed by GPU address: its range lies inside the
//!   source's, which is.

use std::sync::Arc;

use enginehook_telemetry::count;

use super::book::{Entry, home_shard};
use super::{Backend, Key, Origin, Plan, PlanSummary, Published, Refusal, ResourceBook, State};

/// Collects (one per frame) that may find a released entry past every clock
/// and still shared before it is logged. The engine's deferred list holds a
/// record 4 of its frames; this is 5 seconds at 240 fps.
pub const HELD_BOUND: u32 = 1200;
/// A view asked of a source with no content submitted.
pub const VIEW_SOURCE_EMPTY: Refusal = Refusal::new("book-view-source-empty");
/// A view asked of an entry that is itself a view.
pub const VIEW_OF_VIEW: Refusal = Refusal::new("book-view-of-view");

impl<B: Backend> ResourceBook<B> {
    /// Books a view of `source`'s memory at byte `offset` for `plan`
    /// ([`Backend::create_view`], called outside every lock). The view starts
    /// in the source's content state. Refuses a stale or retiring source,
    /// a source that is a view or holds no content, and the backend's
    /// refusals; nothing is booked then. A release of the source during the
    /// call is ordered after it: the source's host is shared from the first
    /// lock on, so the view's memory is there.
    #[track_caller]
    pub fn create_view(&self, source: Key, plan: Plan, offset: u64) -> Result<(Key, Published), Refusal> {
        let origin = Origin::here("");
        let (from, state) = {
            let slab = self.read(source);
            let e = slab.live_entry(source)?;
            if e.view_of.is_some() {
                return Err(VIEW_OF_VIEW);
            }
            (Arc::clone(&e.host), e.state)
        };
        let state = match state {
            State::Allocated { pending } if !pending.is_none() => State::Allocated { pending },
            State::Ready => State::Ready,
            _ => return Err(VIEW_SOURCE_EMPTY),
        };
        let (host, published) = self.backend.create_view(&from, &plan, offset)?;
        let host = Arc::new(host);
        let entry = Entry {
            plan,
            host: Arc::clone(&host),
            state,
            published,
            origin,
            created: 0,
            copy_read: super::Proof::NONE,
            gpu: super::gva::Range::default(),
            view_of: Some(from),
            held: 0,
        };
        let booked = self.write_shard(home_shard()).insert(entry);
        match booked {
            Ok(key) => {
                count!(super::book::BOOK_VIEW);
                Ok((key, published))
            }
            Err(r) => {
                // `insert` dropped the entry: this is the only reference.
                if let Ok(h) = Arc::try_unwrap(host) {
                    self.backend.destroy(vec![h]);
                }
                Err(r)
            }
        }
    }

    /// What keeps the booked entry `key` (live or retiring) besides the book:
    /// its views not destroyed yet, and any call holding its host right now.
    /// For tests and reports.
    pub fn holders_of(&self, key: Key) -> Result<u32, Refusal> {
        Ok(self.read(key).entry(key)?.holders())
    }

    /// Logs a released entry that is still held after [`HELD_BOUND`] collects,
    /// and up to three of the views that hold it. Once per entry.
    #[cold]
    #[inline(never)]
    pub(super) fn report_held(&self, key: Key) {
        let Some((host, plan, origin)) = self.read(key).entry(key).ok().map(|e| (Arc::clone(&e.host), e.plan, e.origin)) else {
            return;
        };
        let (mut views, mut released, mut named) = (0u32, 0u32, String::new());
        for shard in 0..super::book::SHARDS {
            let slab = self.read_shard(shard);
            for e in slab.slots.iter().filter_map(|slot| slot.entry.as_ref()) {
                if !e.view_of.as_ref().is_some_and(|of| Arc::ptr_eq(of, &host)) {
                    continue;
                }
                views += 1;
                released += u32::from(matches!(e.state, State::Retiring { .. }));
                if views <= 3 {
                    use std::fmt::Write as _;
                    let _ = write!(named, " [{} resource={:#x} by {}]", PlanSummary::of(&e.plan), e.published.resource, e.origin);
                }
            }
        }
        enginehook_contract::elog!(
            book,
            warn,
            "book: released entry #{}.{} ({} by {origin}) still in memory after {HELD_BOUND} collects: views={views} of which released={released}{named}",
            key.index,
            key.generation,
            PlanSummary::of(&plan),
        );
    }
}

impl<H> Entry<H> {
    /// References to the host besides this entry's.
    pub(super) fn holders(&self) -> u32 {
        (Arc::strong_count(&self.host) - 1) as u32
    }
}
