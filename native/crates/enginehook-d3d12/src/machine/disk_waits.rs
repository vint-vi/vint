//! The log line of a thread that stood still for a disk: every build says who
//! waited, where and how long, so that a long frame can be told from the log
//! alone. All the waits of the uploads for a load pass
//! [`UploadTimeline::wait_loads`](crate::resource::upload::UploadTimeline).

use std::panic::Location;
use std::sync::atomic::{AtomicU64, Ordering::Relaxed};
use std::time::Duration;

/// A wait the player sees: three frames at 60.
const LONG: Duration = Duration::from_millis(50);
/// The first ones are all said, then one in as many.
const SAID: u64 = 64;

/// The long waits of a run.
struct Waits {
    count: AtomicU64,
    total_ms: AtomicU64,
}

static WAITS: Waits = Waits { count: AtomicU64::new(0), total_ms: AtomicU64::new(0) };

impl Waits {
    /// Books a wait of `waited`: how many were long with this one and their
    /// sum in ms, when it is one to say.
    fn book(&self, waited: Duration) -> Option<(u64, u64)> {
        if waited < LONG {
            return None;
        }
        let ms = waited.as_millis() as u64;
        let total = self.total_ms.fetch_add(ms, Relaxed) + ms;
        let count = self.count.fetch_add(1, Relaxed) + 1;
        (count <= SAID || count.is_multiple_of(SAID)).then_some((count, total))
    }
}

/// The long waits of the run so far and their sum in ms (two relaxed loads).
pub(crate) fn so_far() -> (u64, u64) {
    (WAITS.count.load(Relaxed), WAITS.total_ms.load(Relaxed))
}

/// This thread waited `waited` for a load, for the work at `by`.
pub(crate) fn note(waited: Duration, by: &Location<'_>) {
    let Some((count, total_ms)) = WAITS.book(waited) else { return };
    let thread = crate::thread_name::current();
    tracing::warn!(ms = waited.as_millis() as u64, thread, by = %by, count, total_ms, "a thread waited for the disk");
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_long_waits_count_and_a_flood_is_thinned() {
        let waits = Waits { count: AtomicU64::new(0), total_ms: AtomicU64::new(0) };
        assert_eq!(waits.book(Duration::from_millis(49)), None);
        assert_eq!(waits.book(Duration::from_millis(50)), Some((1, 50)));
        assert_eq!(waits.book(Duration::from_millis(1_780)), Some((2, 1_830)));
        let said = (3..=640).filter(|_| waits.book(LONG).is_some()).count();
        assert_eq!(said, 62 + 9, "the first 64, then one in 64");
        assert_eq!(waits.count.load(Relaxed), 640, "all are counted");
    }
}
