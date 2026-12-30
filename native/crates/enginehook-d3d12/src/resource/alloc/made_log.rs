//! The memory build's list of the heaps a request had to make itself, one row
//! each in `heaps-made.tsv` beside `alloc-trace.bin`: a heap of its own for
//! one resource, or a pool block the reserve did not have ready. The frame,
//! the thread and the time tell whether a frame can have waited for it; the
//! title's calls tell what asked. About ten rows a minute in play.

use std::io::Write as _;
use std::path::Path;
use std::sync::{Mutex, OnceLock, PoisonError};
use std::time::Instant;

use super::HeapKind;
use super::heaps::HeapCategory;

const HEADER: &str = "ms\tframe\tthread\tus\tmade\tclass\tcategory\tasked\theap\ttitle\n";
/// Title calls named in a row.
const CALLS: usize = 6;

/// Why the request made it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Made {
    /// Past the pools' largest request.
    Own,
    /// No block had room and the reserve was empty.
    Pool,
}

struct Log {
    file: std::fs::File,
    start: Instant,
}

static LOG: OnceLock<Mutex<Log>> = OnceLock::new();

/// Names the file; once, before the device is made.
pub(super) fn set_file(path: &Path) {
    let Ok(mut file) = std::fs::File::create(path) else { return };
    let _ = file.write_all(HEADER.as_bytes());
    let _ = LOG.set(Mutex::new(Log { file, start: Instant::now() }));
}

/// Runs `make`, which makes a heap of `heap` bytes for a request of `asked`,
/// and writes its row when the file is named and the heap was made.
#[inline]
pub(super) fn timed<T, E>(what: (Made, HeapKind, HeapCategory), asked: u64, heap: u64, make: impl FnOnce() -> Result<T, E>) -> Result<T, E> {
    if !enginehook_telemetry::enabled() || LOG.get().is_none() {
        return make();
    }
    let from = Instant::now();
    let made = make();
    let took = from.elapsed();
    if made.is_ok()
        && let Some(log) = LOG.get()
    {
        let title = enginehook_seam::stack::title_chain_here(CALLS);
        let (frame, thread) = here();
        let mut log = log.lock().unwrap_or_else(PoisonError::into_inner);
        let ms = log.start.elapsed().as_millis();
        let line = row(what, (ms, frame, thread, took.as_micros()), (asked, heap), &title);
        let _ = log.file.write_all(line.as_bytes());
    }
    made
}

/// The frame and the calling thread's role.
#[cfg(feature = "telemetry")]
fn here() -> (u64, &'static str) {
    (enginehook_telemetry::frame_times::frame_index(), enginehook_telemetry::roles::current().name())
}

#[cfg(not(feature = "telemetry"))]
fn here() -> (u64, &'static str) {
    (0, "-")
}

fn row(
    (made, class, category): (Made, HeapKind, HeapCategory),
    (ms, frame, thread, us): (u128, u64, &str, u128),
    (asked, heap): (u64, u64),
    title: &str,
) -> String {
    let title = if title.is_empty() { "-" } else { title };
    format!("{ms}\t{frame}\t{thread}\t{us}\t{made:?}\t{class:?}\t{category:?}\t{asked}\t{heap}\t{title}\n")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_row_has_every_column_of_the_header() {
        let line = row((Made::Own, HeapKind::Default, HeapCategory::Buffers), (12, 7, "placement", 1500), (4_325_376, 4_325_376), "0x1>0x2");
        assert_eq!(line, "12\t7\tplacement\t1500\tOwn\tDefault\tBuffers\t4325376\t4325376\t0x1>0x2\n");
        assert_eq!(line.matches('\t').count(), HEADER.matches('\t').count());
        assert!(row((Made::Pool, HeapKind::Default, HeapCategory::Written), (0, 0, "-", 0), (1, 2), "").ends_with("\t2\t-\n"));
    }

    #[test]
    fn without_a_file_the_heap_is_made_and_its_refusal_kept() {
        let what = (Made::Own, HeapKind::Default, HeapCategory::Buffers);
        assert_eq!(timed(what, 1, 1, || Ok::<_, ()>(5)), Ok(5));
        assert_eq!(timed(what, 1, 1, || Err::<(), _>(3)), Err(3));
    }
}
