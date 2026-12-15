//! One tracing setup for every binary.
//!
//! Filter with `VINT_LOG` (falls back to `RUST_LOG`), e.g.
//! `VINT_LOG=vint_loader=debug,info`. Plain builds default to info and
//! allow debug on request. A `diagnostics` build also permits trace and
//! enables debug by default for targets starting with `vint`.
//!
//! # Levels
//!
//! - `error`: something failed and has consequences the layer cannot
//!   cover (the device is removed, a call with no fallback fails).
//! - `warn`: something went wrong or is not supported and the layer fell
//!   back in a way that may show (a feature refused, a file missing, a view
//!   left null). Once per kind, with a count if it repeats; never for an
//!   expected event.
//! - `info`, what a release build shows: what is running (build, console,
//!   title, device, the settings and switches in effect, the upscaler),
//!   milestones (the world is running, the title exited), and the periodic
//!   frame line with the presents' timing. A few dozen lines at the start,
//!   then a few lines each report.
//! - `debug`, what a diagnostics build shows: the periodic reports of
//!   counters, once-per-kind notes, the debugging switches' states, and
//!   events that come at most a few hundred times a run.
//! - `trace`: one line per object, call or frame beyond that; shown only
//!   when `VINT_LOG` asks for it.
//!
//! # Form
//!
//! - A message starts with its subject and a colon (`copy queue: ...`,
//!   `pipelines: ...`): the thing it is about, in plain words, not the
//!   module, which the target already names.
//! - Then what happened, in plain words. A report says what it counts and
//!   over what (`per frame`, `since the last line`).
//! - Every number has a label and a unit (`sent 12.3 MB/frame`,
//!   `waited 0.4 ms`); identifiers are fields (`hash=...`).
//! - No history and no commentary: no "as before", run names, or why the
//!   code is as it is. That is for comments.
//! - A count that shows a wrong premise when it is not 0 says `expected 0`.
//! - A long report continues on lines indented two spaces; no line much
//!   past 200 characters.

use std::sync::atomic::{AtomicU64, Ordering::Relaxed};

use tracing_subscriber::EnvFilter;
use tracing_subscriber::filter::LevelFilter;
use tracing_subscriber::layer::SubscriberExt;
use tracing_subscriber::util::SubscriberInitExt;

/// Errors and warnings logged so far, counted by [`Counter`] for the performance panel.
static ERRORS: AtomicU64 = AtomicU64::new(0);
static WARNINGS: AtomicU64 = AtomicU64::new(0);

/// The errors and the warnings logged since the start (those the filter lets through).
pub fn counts() -> (u64, u64) {
    (ERRORS.load(Relaxed), WARNINGS.load(Relaxed))
}

/// Counts each error and warning event it is given; writes nothing.
struct Counter;

impl<S: tracing::Subscriber> tracing_subscriber::Layer<S> for Counter {
    fn on_event(
        &self,
        event: &tracing::Event<'_>,
        _ctx: tracing_subscriber::layer::Context<'_, S>,
    ) {
        match *event.metadata().level() {
            tracing::Level::ERROR => {
                ERRORS.fetch_add(1, Relaxed);
            }
            tracing::Level::WARN => {
                WARNINGS.fetch_add(1, Relaxed);
            }
            _ => {}
        }
    }
}

fn filters(asked: Option<&str>) -> (LevelFilter, EnvFilter) {
    let (cap, default) = if cfg!(feature = "diagnostics") {
        (LevelFilter::TRACE, "info,vint=debug")
    } else if asked.is_some() {
        // Pipeline and blob counters are available on request in release builds.
        (LevelFilter::DEBUG, "info")
    } else {
        (LevelFilter::INFO, "info")
    };
    let filter = asked
        .and_then(|v| EnvFilter::try_new(v).ok())
        .unwrap_or_else(|| EnvFilter::new(default));
    (cap, filter)
}

pub fn init() {
    let asked = std::env::var("VINT_LOG")
        .or_else(|_| std::env::var("RUST_LOG"))
        .ok();
    let (cap, filter) = filters(asked.as_deref());
    let _ = tracing_subscriber::registry()
        .with(cap)
        .with(filter)
        .with(Counter)
        .with(
            tracing_subscriber::fmt::layer()
                .with_target(true)
                .with_writer(std::io::stderr),
        )
        .try_init();
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn debug_can_be_requested_and_trace_requires_diagnostics() {
        let visible = |asked| {
            let (cap, filter) = filters(asked);
            let subscriber = tracing_subscriber::registry().with(cap).with(filter);
            tracing::subscriber::with_default(subscriber, || {
                [
                    tracing::enabled!(target: "vint_gpu", tracing::Level::DEBUG),
                    tracing::enabled!(target: "other", tracing::Level::DEBUG),
                    tracing::enabled!(target: "vint_gpu", tracing::Level::TRACE),
                ]
            })
        };
        let diagnostics = cfg!(feature = "diagnostics");
        assert_eq!(visible(None), [diagnostics, false, false]);
        assert_eq!(visible(Some("info,vint_gpu=debug")), [true, false, false]);
        assert_eq!(visible(Some("trace")), [true, true, diagnostics]);
    }

    #[test]
    fn panel_counts_only_errors_and_warnings_that_pass_the_filter() {
        let (errors, warnings) = counts();
        let (cap, filter) = filters(Some("info,quiet=error"));
        let subscriber = tracing_subscriber::registry()
            .with(cap)
            .with(filter)
            .with(Counter);
        tracing::subscriber::with_default(subscriber, || {
            tracing::error!("error");
            tracing::warn!("warning");
            tracing::warn!(target: "quiet", "filtered warning");
            tracing::info!("info");
        });
        assert_eq!(counts(), (errors + 1, warnings + 1));
    }
}
