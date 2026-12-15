//! Optional breakdown of long reset-to-close windows. Save cumulative per-thread
//! counters so nested lists do not reset their parents' measurements. No lock,
//! allocation or channel operation inside a bind.
use std::cell::{Cell, RefCell};
use std::sync::atomic::{AtomicBool, Ordering::Relaxed};

static ENABLED: AtomicBool = AtomicBool::new(false);
const LIMIT: usize = 64;
const MIN_US: u64 = 500;

#[repr(usize)]
#[derive(Clone, Copy)]
pub(crate) enum Part {
    Calls,
    Lock,
    Binds,
    Bind,
    Header,
    Roots,
    Stages,
    Tables,
    Build,
    Work,
}

const PARTS: usize = Part::Work as usize + 1;

thread_local! {
    static COUNTERS: [Cell<u64>; PARTS] = const { [const { Cell::new(0) }; PARTS] };
    static OPEN: RefCell<Pending> = const { RefCell::new(Pending(Vec::new())) };
}

pub(super) fn enabled() -> bool {
    ENABLED.load(Relaxed)
}

pub(super) fn init() {
    if std::env::var_os("VINT_RECORD_DETAIL").is_some_and(|v| v == "1")
        && std::env::var_os("VINT_CPU_PROFILE").is_some_and(|v| v == "1")
    {
        ENABLED.store(true, Relaxed);
        tracing::info!("Vint recording breakdown enabled with CPU counters");
    }
}

#[inline]
fn add_local(part: Part, value: u64) {
    COUNTERS.with(|slots| {
        let c = &slots[part as usize];
        c.set(c.get().wrapping_add(value));
    });
}

#[inline(always)]
pub(crate) fn add(part: Part, value: u64) {
    if value != 0 && ENABLED.load(Relaxed) {
        add_local(part, value);
    }
}

#[inline]
fn totals() -> [u64; PARTS] {
    COUNTERS.with(|slots| std::array::from_fn(|i| slots[i].get()))
}

struct Window {
    start: u64,
    ticks: [u64; PARTS],
}

impl Window {
    fn rows(&self, phase: u64) -> [(&'static str, u64, u64); 6] {
        let [
            calls,
            lock,
            binds,
            bind,
            header,
            roots,
            stages,
            tables,
            build,
            work,
        ] = self.ticks;
        [
            ("D0", self.start, phase),
            ("D1", calls, lock),
            ("D2", binds, bind),
            ("D3", header, roots),
            ("D4", stages, tables),
            ("D5", build, work),
        ]
    }
}

#[derive(Default)]
struct Pending(Vec<(u64, Window)>);

impl Pending {
    fn take(&mut self, key: u64) -> Option<Window> {
        let i = self.0.iter().position(|(tag, _)| *tag == key)?;
        Some(self.0.remove(i).1)
    }

    fn begin(&mut self, key: u64, start: u64, ticks: [u64; PARTS]) {
        let _ = self.take(key);
        if self.0.len() == LIMIT {
            self.0.remove(0);
        }
        self.0.push((key, Window { start, ticks }));
    }

    fn finish(&mut self, key: u64, at: u64, total: [u64; PARTS]) -> Option<Window> {
        let Window { start, ticks } = self.take(key)?;
        if at.checked_sub(start)? < MIN_US {
            return None;
        }
        let ticks = std::array::from_fn(|i| total[i].wrapping_sub(ticks[i]));
        (ticks[Part::Calls as usize] > 0).then_some(Window { start, ticks })
    }
}

/// 256 means no named phase, 257 means multiple named phases.
pub(crate) fn phase<'a>(scopes: impl IntoIterator<Item = Option<&'a str>>) -> u64 {
    let mut id = None;
    for name in scopes.into_iter().flatten() {
        let Some(n) = name
            .strip_prefix("phase ")
            .and_then(|s| s.split(':').next()?.parse::<u8>().ok())
        else {
            continue;
        };
        if id.replace(n).is_some_and(|old| old != n) {
            return 257;
        }
    }
    id.map_or(256, u64::from)
}

pub(super) fn list(
    c: &super::Capture,
    key: u64,
    at: u64,
    close: bool,
    phase: impl FnOnce() -> u64,
) {
    if !ENABLED.load(Relaxed) {
        return;
    }
    if !close {
        OPEN.with_borrow_mut(|open| open.begin(key, at, totals()));
    } else if let Some(window) = OPEN.with_borrow_mut(|open| open.finish(key, at, totals())) {
        for (name, value, detail) in window.rows(phase()) {
            c.emit_at(at, name, key, value, detail);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn record_nested_work_is_per_thread_and_reset_replaces_old_generation() {
        std::thread::spawn(|| {
            let mut open = Pending::default();
            open.begin(5, 20, totals());
            add_local(Part::Lock, 42);
            open.begin(5, 30, totals());
            add_local(Part::Lock, 13);
            open.begin(8, 40, totals());
            add_local(Part::Tables, 700);
            add_local(Part::Calls, 3);
            let inner = open.finish(8, 2400, totals()).unwrap();
            assert_eq!(inner.start, 40);
            assert_eq!(inner.ticks[Part::Lock as usize], 0);
            assert_eq!(inner.ticks[Part::Tables as usize], 700);
            let outer = open.finish(5, 3000, totals()).unwrap();
            assert_eq!(outer.start, 30);
            assert_eq!(outer.rows(62)[0], ("D0", 30, 62));
            assert_eq!(outer.rows(62)[1], ("D1", 3, 13));
            assert_eq!(outer.rows(62)[4], ("D4", 0, 700));
            assert!(open.finish(5, 3001, totals()).is_none());
            std::thread::spawn(|| assert_eq!(totals(), [0; PARTS]))
                .join()
                .unwrap();
        })
        .join()
        .unwrap();
    }

    #[test]
    fn record_cutoff_and_abandoned_lists_are_bounded() {
        let mut open = Pending::default();
        for tag in 0..=LIMIT {
            open.begin(tag as u64, 100, [0; PARTS]);
        }
        assert!(open.finish(0, 1000, [3; PARTS]).is_none());
        assert!(open.finish(1, 99, [3; PARTS]).is_none());
        assert!(open.finish(2, 599, [3; PARTS]).is_none());
        assert!(open.finish(3, 600, [3; PARTS]).is_some());
        assert!(open.finish(4, 600, [0; PARTS]).is_none());
    }

    #[test]
    fn record_phase_accepts_named_and_unnamed_and_reports_mixed() {
        assert_eq!(phase([None, Some("phase 62: begin"), Some("phase 62")]), 62);
        assert_eq!(phase([None, Some("unscoped")]), 256);
        assert_eq!(phase([Some("phase 256")]), 256);
        assert_eq!(phase([Some("phase 1"), Some("phase 2")]), 257);
        assert_eq!(phase([Some("phase 0")]), 0);
    }
}
