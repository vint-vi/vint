//! The line format and the per-category filter.
//!
//! Every line: `<uptime s> #<sequence> <LEVEL> [<category>] <module>: <text>`,
//! e.g. `   12.345 #000123  INFO [texture] enginehook_d3d12::texture: ...`.
//! The sequence number is global and taken when the line is formatted, so
//! lines that reach the log out of order (the writer thread against a stop's
//! synchronous write) still sort. The category is
//! `enginehook_contract::category::of_target`, asked once per call site by
//! the filter and once per line by the format (a short prefix scan).
//!
//! The filter reads `ENGINEHOOK_LOG` (`warn,texture=debug,pso=info`). It
//! decides per call site (`register_callsite`), so a filtered-out line costs
//! one cached check, not a format.

use std::fmt;
use std::sync::OnceLock;
use std::sync::atomic::{AtomicU64, Ordering};

use enginehook_contract::category::{self, Category, Levels};
use tracing::subscriber::Interest;
use tracing::{Event, Level, Metadata, Subscriber};
use tracing_subscriber::filter::LevelFilter;
use tracing_subscriber::fmt::format::Writer;
use tracing_subscriber::fmt::{FmtContext, FormatEvent, FormatFields};
use tracing_subscriber::layer::{Context, Layer};
use tracing_subscriber::registry::LookupSpan;

static SEQUENCE: AtomicU64 = AtomicU64::new(0);
static START: OnceLock<std::time::Instant> = OnceLock::new();

/// Marks the log's time zero (the first call wins).
pub fn start_clock() {
    let _ = START.get_or_init(std::time::Instant::now);
}

/// `<uptime> #<sequence>`: the stamp of one line, taking the next number.
pub fn stamp() -> String {
    let seq = SEQUENCE.fetch_add(1, Ordering::Relaxed);
    let secs = START.get_or_init(std::time::Instant::now).elapsed().as_secs_f64();
    format!("{secs:>9.3} #{seq:06}")
}

/// Prefixes each line of `text` with its own [`stamp`] (a stop's text).
pub fn stamp_lines(text: &str) -> String {
    let mut out = String::with_capacity(text.len() + text.len() / 4);
    for line in text.lines() {
        out.push_str(&stamp());
        out.push(' ');
        out.push_str(line);
        out.push('\n');
    }
    out
}

fn ordinal(level: &Level) -> category::Level {
    match *level {
        Level::ERROR => category::ERROR,
        Level::WARN => category::WARN,
        Level::INFO => category::INFO,
        Level::DEBUG => category::DEBUG,
        Level::TRACE => category::TRACE,
    }
}

/// The line format (see the module text).
pub struct Tagged;

impl<S, N> FormatEvent<S, N> for Tagged
where
    S: Subscriber + for<'a> LookupSpan<'a>,
    N: for<'a> FormatFields<'a> + 'static,
{
    fn format_event(&self, ctx: &FmtContext<'_, S, N>, mut writer: Writer<'_>, event: &Event<'_>) -> fmt::Result {
        let meta = event.metadata();
        let (cat, module) = of_host_target(meta.target());
        write!(writer, "{} {:>5} {} {module}: ", stamp(), meta.level(), cat.tag())?;
        ctx.field_format().format_fields(writer.by_ref(), event)?;
        writeln!(writer)
    }
}

/// The host crates' own module categories (outside the EngineHook scope,
/// so their table lives here); every other target goes through
/// [`category::of_target`].
const HOST_MODULES: &[(&str, Category)] = &[
    ("enginehook_hle::modules::files", Category::Io),
    ("enginehook_hle::modules::storage", Category::Io),
    ("enginehook_hle", Category::Hle),
];

fn of_host_target(target: &str) -> (Category, &str) {
    let host = HOST_MODULES
        .iter()
        .filter(|(prefix, _)| target == *prefix || target.strip_prefix(prefix).is_some_and(|r| r.starts_with("::")))
        .max_by_key(|(prefix, _)| prefix.len());
    match host {
        Some((_, category)) => (*category, target),
        None => category::of_target(target),
    }
}

/// The per-category level filter.
pub struct ByCategory {
    levels: Levels,
}

impl ByCategory {
    /// From `ENGINEHOOK_LOG`, with `default` for the categories it does not
    /// name. The items it could not read are returned (to be logged once).
    pub fn from_spec(spec: &str, default: category::Level) -> (Self, Vec<String>) {
        let (levels, bad) = Levels::parse(spec, default);
        (Self { levels }, bad)
    }

    pub fn allows(&self, meta: &Metadata<'_>) -> bool {
        // The category the line is written with ([`Tagged`]): the level set
        // for `io` or `hle` is the level of the lines that carry that tag.
        let (cat, _) = of_host_target(meta.target());
        ordinal(meta.level()) <= self.levels.of(cat)
    }

    fn most(&self) -> LevelFilter {
        let top = category::CATEGORIES.iter().map(|c| self.levels.of(*c)).max().unwrap_or(0);
        match top {
            0 => LevelFilter::OFF,
            1 => LevelFilter::ERROR,
            2 => LevelFilter::WARN,
            3 => LevelFilter::INFO,
            4 => LevelFilter::DEBUG,
            _ => LevelFilter::TRACE,
        }
    }

    /// The category a target maps to (re-exported for tools).
    pub fn category(target: &str) -> Category {
        category::of_target(target).0
    }
}

impl<S: Subscriber> Layer<S> for ByCategory {
    fn register_callsite(&self, meta: &'static Metadata<'static>) -> Interest {
        if self.allows(meta) { Interest::always() } else { Interest::never() }
    }

    fn enabled(&self, meta: &Metadata<'_>, _ctx: Context<'_, S>) -> bool {
        self.allows(meta)
    }

    fn max_level_hint(&self) -> Option<LevelFilter> {
        Some(self.most())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stamped_lines_keep_their_text_and_number_in_order() {
        let text = stamp_lines("[stop] STRICT STOP seam=s refusal=r\n[stop] STRICT STOP book x\n");
        let lines: Vec<&str> = text.lines().collect();
        assert_eq!(lines.len(), 2);
        assert!(lines[0].ends_with(" [stop] STRICT STOP seam=s refusal=r"), "{text}");
        let seq = |l: &str| l.split('#').nth(1).unwrap()[..6].parse::<u64>().unwrap();
        assert!(seq(lines[1]) > seq(lines[0]));
    }

    #[test]
    fn the_filter_reads_levels_per_category() {
        let (filter, bad) = ByCategory::from_spec("warn,texture=debug", category::INFO);
        assert!(bad.is_empty());
        assert_eq!(filter.most(), LevelFilter::DEBUG);
        assert_eq!(ByCategory::category("enginehook_d3d12::texture::cpu"), Category::Texture);
        assert_eq!(ByCategory::category("pso|enginehook_d3d12::x"), Category::Pso);
    }
}
