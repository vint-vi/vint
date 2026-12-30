//! Work in flight the stall watchdog ([`crate::watchdog`]) asks about once
//! the load signals were idle for its limit after boot: a source counts what
//! it holds that has not landed (a DirectStorage request enqueued and not
//! landed, a status not complete, a texture upload whose copy fence is
//! behind), and renders those items for the `load-stalled` report.
//!
//! Sources register once at install. Neither function may block on a lock a
//! title thread holds (`try_lock` and name what could not be read): the
//! watchdog thread calls them while the title may be stuck holding it. Both
//! run on background threads only (the watchdog's; the memory reader asks one
//! source's count once a minute), never on the frame path.

use std::sync::Mutex;

/// One source of pending work.
#[derive(Clone, Copy)]
pub struct Source {
    /// The report name (`dstorage`).
    pub name: &'static str,
    /// Items pending now.
    pub count: fn() -> u64,
    /// Appends the pending items, oldest first, one per line, each prefixed
    /// with the lead, newline-terminated, bounded.
    pub render: fn(&str, &mut String),
}

static SOURCES: Mutex<Vec<Source>> = Mutex::new(Vec::new());

/// Registers `source`. The same name again replaces nothing (first wins).
pub fn register(source: Source) {
    let mut sources = SOURCES.lock().unwrap_or_else(|e| e.into_inner());
    if !sources.iter().any(|s| s.name == source.name) {
        sources.push(source);
    }
}

fn sources() -> Vec<Source> {
    SOURCES.lock().unwrap_or_else(|e| e.into_inner()).clone()
}

/// Items pending over every source.
#[cold]
pub fn total() -> u64 {
    sources().iter().map(|s| (s.count)()).sum()
}

/// Items pending in the source `name`; 0 when it is not registered.
#[cold]
pub fn count_of(name: &str) -> u64 {
    sources().iter().find(|s| s.name == name).map_or(0, |s| (s.count)())
}

/// Each source's count, then its items, each line prefixed with `lead`.
#[cold]
pub fn render(lead: &str, out: &mut String) {
    use std::fmt::Write;
    let sources = sources();
    if sources.is_empty() {
        let _ = writeln!(out, "{lead}no pending-work source registered");
    }
    for source in sources {
        let _ = writeln!(out, "{lead}{}: {} pending", source.name, (source.count)());
        (source.render)(&format!("{lead}{}: ", source.name), out);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn two() -> u64 {
        2
    }

    fn items(lead: &str, out: &mut String) {
        out.push_str(lead);
        out.push_str("request a\n");
    }

    #[test]
    fn a_source_counts_and_renders_once() {
        register(Source { name: "test-source", count: two, render: items });
        register(Source { name: "test-source", count: two, render: items });
        assert!(total() >= 2);
        assert_eq!((count_of("test-source"), count_of("nobody")), (2, 0));
        let mut out = String::new();
        render("  ", &mut out);
        assert_eq!(out.matches("test-source: 2 pending").count(), 1, "{out}");
        assert!(out.contains("  test-source: request a\n"), "{out}");
    }
}
