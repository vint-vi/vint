//! Instrumentation for the Tracy profiler, in one place.
//!
//! The `vint` binary's `tracy` feature enables a client on 127.0.0.1
//! (port 8086 by default, configurable with `TRACY_PORT`). Thread names can
//! be registered at startup. Recording starts when `tracy-profiler` or
//! `tracy-capture -a 127.0.0.1` connects. Without the feature the
//! instrumentation compiles away. Macro arguments are type-checked but never
//! evaluated. Guard expensive function arguments with [`ON`].
//!
//! - [`zone!`]: a timed zone until the value is dropped, with a static name
//!   and optionally a text (`zone!("translate", "{stage} {hash}")`), made
//!   only while a profiler is connected.
//! - [`zone_fine!`]: the same in paths that run thousands of times a frame
//!   (a list call, a draw's tables): recorded only with
//!   `VINT_TRACY_FINE=1`, read once.
//! - [`location!`] and [`Zone::at`]: a zone whose name is picked at run time
//!   from a fixed set (one `location!` per name, in a `match`);
//!   [`Zone::named`]: one whose name is made at run time.
//! - [`frame_mark`], [`frame_mark_named!`]: the end of a frame (the
//!   present) and of other periodic work.
//! - [`plot!`]: a value over time.
//! - [`message!`]: a line on the timeline.
//! - [`CardRow`]: zones timed by the graphics card's clock, a row per queue.
//! - [`thread_name`]: names this thread in the profiler;
//!   [`title_thread_name`] only if it has no name yet.

#[cfg(feature = "tracy")]
#[doc(hidden)]
pub use tracy_client as __client;

/// Whether this build is a Tracy client: code that gathers figures only for
/// a plot is put under `if vint_tracy::ON`.
pub const ON: bool = cfg!(feature = "tracy");

/// Whether a profiler is connected now (always false without the feature).
#[inline(always)]
pub fn connected() -> bool {
    #[cfg(feature = "tracy")]
    {
        tracy_client::Client::is_connected()
    }
    #[cfg(not(feature = "tracy"))]
    {
        false
    }
}

/// With `VINT_TRACY_WAIT=<seconds>`, waits until a profiler connects or
/// the timeout expires. This lets a profiler capture startup or a short
/// offline translation. Invalid durations, including infinity, are ignored.
/// Reports the result on stderr.
pub fn wait_for_profiler() {
    #[cfg(feature = "tracy")]
    {
        use std::time::{Duration, Instant};
        let Some(timeout) = std::env::var("VINT_TRACY_WAIT")
            .ok()
            .and_then(|v| wait_duration(&v))
        else {
            return;
        };
        let seconds = timeout.as_secs_f64();
        let started = Instant::now();
        eprintln!("tracy: waiting up to {seconds} s for a profiler on 127.0.0.1 (VINT_TRACY_WAIT)");
        let status = loop {
            if connected() {
                break "profiler connected";
            }
            let remaining = timeout.saturating_sub(started.elapsed());
            if remaining.is_zero() {
                break "no profiler";
            }
            std::thread::sleep(remaining.min(Duration::from_millis(10)));
        };
        eprintln!(
            "tracy: {status} after {:.1} s",
            started.elapsed().as_secs_f64()
        );
    }
}

#[cfg(feature = "tracy")]
fn wait_duration(seconds: &str) -> Option<std::time::Duration> {
    std::time::Duration::try_from_secs_f64(seconds.parse().ok()?).ok()
}

/// Whether the zones in the hottest paths are recorded
/// (`VINT_TRACY_FINE=1`, read once).
#[inline(always)]
pub fn fine() -> bool {
    #[cfg(feature = "tracy")]
    {
        use std::sync::LazyLock;
        static FINE: LazyLock<bool> =
            LazyLock::new(|| std::env::var_os("VINT_TRACY_FINE").is_some_and(|v| v == "1"));
        *FINE
    }
    #[cfg(not(feature = "tracy"))]
    {
        false
    }
}

/// A zone's name, file and line ([`location!`]).
#[cfg(feature = "tracy")]
pub type Location = tracy_client::SpanLocation;
/// A zone's name, file and line ([`location!`]).
#[cfg(not(feature = "tracy"))]
pub struct Location;

/// A timed zone: from its making to its drop, on the thread that made it.
#[must_use = "a zone ends when it is dropped"]
pub struct Zone {
    #[cfg(feature = "tracy")]
    span: Option<tracy_client::Span>,
}

impl Zone {
    /// A zone that records nothing.
    #[inline(always)]
    pub fn off() -> Zone {
        Zone {
            #[cfg(feature = "tracy")]
            span: None,
        }
    }

    /// A zone at `location` if a profiler is connected.
    #[inline(always)]
    pub fn at(location: &'static Location) -> Zone {
        if connected() {
            Self::__at_connected(location)
        } else {
            Self::off()
        }
    }

    // The macro checks before evaluating Tracy's lazy location. Share the
    // span creation without a second call through the native connection API.
    #[doc(hidden)]
    #[inline(always)]
    pub fn __at_connected(_location: &'static Location) -> Zone {
        Zone {
            #[cfg(feature = "tracy")]
            span: tracy_client::Client::running().map(|c| c.span(_location, 0)),
        }
    }

    /// A zone with a runtime name, if a profiler is connected. Tracy copies
    /// up to 65,523 bytes per zone. Prefer [`Zone::at`] for a fixed set.
    #[inline(always)]
    pub fn named(name: &str) -> Zone {
        #[cfg(feature = "tracy")]
        {
            if connected() {
                return Zone {
                    span: tracy_client::Client::running()
                        .map(|c| c.span_alloc(Some(zone_name(name)), "", "", 0, 0)),
                };
            }
        }
        let _ = name;
        Zone::off()
    }

    /// [`Zone::at`] if the fine zones are on ([`fine`]).
    #[inline(always)]
    pub fn fine_at(location: &'static Location) -> Zone {
        if fine() {
            Zone::at(location)
        } else {
            Zone::off()
        }
    }

    /// Whether the zone is being recorded (a text for it is worth making).
    #[inline(always)]
    pub fn on(&self) -> bool {
        #[cfg(feature = "tracy")]
        {
            self.span.is_some()
        }
        #[cfg(not(feature = "tracy"))]
        {
            false
        }
    }

    /// Adds `text` to the zone (formatted only if it is recorded; at most
    /// 255 bytes are kept).
    #[inline(always)]
    pub fn text(&self, text: std::fmt::Arguments<'_>) {
        #[cfg(feature = "tracy")]
        if let Some(span) = &self.span {
            if let Some(literal) = text.as_str() {
                span.emit_text(prefix(literal, TEXT_CAPACITY));
            } else {
                let mut buffer = Text::default();
                let _ = std::fmt::Write::write_fmt(&mut buffer, text);
                span.emit_text(buffer.as_str());
            }
        }
        #[cfg(not(feature = "tracy"))]
        let _ = text;
    }

    /// Adds a number to the zone.
    #[inline(always)]
    pub fn value(&self, value: u64) {
        #[cfg(feature = "tracy")]
        if let Some(span) = &self.span {
            span.emit_value(value);
        }
        #[cfg(not(feature = "tracy"))]
        let _ = value;
    }
}

/// Largest whole-character prefix that fits the byte budget.
#[cfg(feature = "tracy")]
fn prefix(text: &str, limit: usize) -> &str {
    let mut end = text.len().min(limit);
    while !text.is_char_boundary(end) {
        end -= 1;
    }
    &text[..end]
}

#[cfg(feature = "tracy")]
fn zone_name(name: &str) -> &str {
    // Tracy 0.14's AllocSourceLocation allocates with a 16-bit total
    // length but copies the full name. Empty function and file strings
    // still cost two terminators after the size, colour and line fields.
    prefix(name, u16::MAX as usize - (2 + 4 + 4 + 2))
}

#[cfg(feature = "tracy")]
const TEXT_CAPACITY: usize = 255;

/// A zone's text, formatted on the stack.
#[cfg(feature = "tracy")]
struct Text {
    bytes: [u8; TEXT_CAPACITY],
    len: usize,
}

#[cfg(feature = "tracy")]
impl Default for Text {
    fn default() -> Self {
        Text {
            bytes: [0; TEXT_CAPACITY],
            len: 0,
        }
    }
}

#[cfg(feature = "tracy")]
impl Text {
    fn as_str(&self) -> &str {
        // Only whole characters are put in (`write_str`).
        std::str::from_utf8(&self.bytes[..self.len]).unwrap_or("")
    }
}

#[cfg(feature = "tracy")]
impl std::fmt::Write for Text {
    fn write_str(&mut self, s: &str) -> std::fmt::Result {
        let part = prefix(s, self.bytes.len() - self.len);
        let end = self.len + part.len();
        self.bytes[self.len..end].copy_from_slice(part.as_bytes());
        self.len = end;
        // Stop formatting here. A later argument might fit in the bytes
        // left by a split character, breaking the prefix.
        if part.len() != s.len() {
            return Err(std::fmt::Error);
        }
        Ok(())
    }
}

/// Type-checks format arguments the build does not use.
#[doc(hidden)]
#[inline(always)]
pub fn __unused(_: std::fmt::Arguments<'_>) {}

/// A `&'static Location` for a zone named `$name` (a string literal).
#[cfg(feature = "tracy")]
#[macro_export]
macro_rules! location {
    ($name:literal) => {
        $crate::__client::span_location!($name)
    };
}
/// A `&'static Location` for a zone named `$name` (a string literal).
#[cfg(not(feature = "tracy"))]
#[macro_export]
macro_rules! location {
    ($name:literal) => {
        &$crate::Location
    };
}

/// A [`Zone`] named `$name`, with an optional text in `format!` form,
/// recorded while a profiler is connected.
#[macro_export]
macro_rules! zone {
    ($name:literal $(, $($text:tt)+)?) => {{
        if $crate::ON && $crate::connected() {
            let zone = $crate::Zone::__at_connected($crate::location!($name));
            $(zone.text(format_args!($($text)+));)?
            zone
        } else {
            $crate::Zone::off()
        }
    }};
}

/// [`zone!`] in a path that runs thousands of times a frame: recorded only
/// with `VINT_TRACY_FINE=1`.
#[macro_export]
macro_rules! zone_fine {
    ($($any:tt)+) => {
        if $crate::ON && $crate::fine() {
            $crate::zone!($($any)+)
        } else {
            $crate::Zone::off()
        }
    };
}

/// The end of a frame: the main frame mark (the present).
#[inline(always)]
pub fn frame_mark() {
    #[cfg(feature = "tracy")]
    if connected() {
        tracy_client::frame_mark();
    }
}

/// The end of one round of other periodic work, a frame set of its own
/// named `$name` (a string literal).
#[cfg(feature = "tracy")]
#[macro_export]
macro_rules! frame_mark_named {
    ($name:literal) => {
        if $crate::connected() {
            $crate::__client::secondary_frame_mark!($name);
        }
    };
}
/// The end of one round of other periodic work, a frame set of its own
/// named `$name` (a string literal).
#[cfg(not(feature = "tracy"))]
#[macro_export]
macro_rules! frame_mark_named {
    ($name:literal) => {{}};
}

/// Adds `$value` (any number, taken `as f64`) to the plot named `$name` (a
/// string literal); evaluated only while a profiler is connected.
#[cfg(feature = "tracy")]
#[macro_export]
macro_rules! plot {
    ($name:literal, $value:expr) => {
        if $crate::connected() {
            $crate::__client::plot!($name, ($value) as f64);
        }
    };
}
/// Adds `$value` (any number, taken `as f64`) to the plot named `$name` (a
/// string literal); evaluated only while a profiler is connected.
#[cfg(not(feature = "tracy"))]
#[macro_export]
macro_rules! plot {
    ($name:literal, $value:expr) => {
        if false {
            let _ = ($value) as f64;
        }
    };
}

/// A line on the profiler's timeline, in `format!` form; formatted only
/// while a profiler is connected.
#[cfg(feature = "tracy")]
#[macro_export]
macro_rules! message {
    ($($text:tt)+) => {
        if $crate::connected() {
            $crate::__message(&format!($($text)+));
        }
    };
}
/// A line on the profiler's timeline, in `format!` form; formatted only
/// while a profiler is connected.
#[cfg(not(feature = "tracy"))]
#[macro_export]
macro_rules! message {
    ($($text:tt)+) => {
        if false {
            $crate::__unused(format_args!($($text)+));
        }
    };
}

#[cfg(feature = "tracy")]
#[doc(hidden)]
pub fn __message(text: &str) {
    if let Some(client) = tracy_client::Client::running() {
        // Tracy's LogString requires a length strictly below u16::MAX.
        client.message(prefix(text, u16::MAX as usize - 1), 0);
    }
}

/// Names this thread in the profiler and in its Windows description.
/// Use once at worker startup. Tracy keeps a copy of each registration.
/// The name ends at the first NUL or 255 bytes, on a character boundary.
#[inline(always)]
pub fn thread_name(name: &str) {
    #[cfg(feature = "tracy")]
    if let Some(client) = tracy_client::Client::running() {
        client.set_thread_name(thread_label(name));
    }
    #[cfg(not(feature = "tracy"))]
    let _ = name;
}

#[cfg(feature = "tracy")]
fn thread_label(name: &str) -> &str {
    // Reserve a terminator in Tracy's 256-wide-character Windows buffer.
    // Its Rust wrapper also rejects interior NULs.
    let name = prefix(name, 255);
    name.split_once('\0').map_or(name, |(head, _)| head)
}

/// Names this thread in the profiler as [`thread_name`] does, but only the
/// first time it is asked on the thread and only if the thread has no
/// description yet: for the title's threads, which the layer's calls run
/// on, so a name the title gave its thread stays.
#[inline(always)]
pub fn title_thread_name(name: &str) {
    #[cfg(feature = "tracy")]
    {
        use std::cell::Cell;
        thread_local! {
            static ASKED: Cell<bool> = const { Cell::new(false) };
        }
        if ASKED.with(|a| a.replace(true)) {
            return;
        }
        if !described() {
            thread_name(name);
        }
    }
    #[cfg(not(feature = "tracy"))]
    let _ = name;
}

/// Whether this thread has a description (a name) already.
#[cfg(feature = "tracy")]
fn described() -> bool {
    use windows_sys::Win32::Foundation::LocalFree;
    use windows_sys::Win32::System::Threading::{GetCurrentThread, GetThreadDescription};
    let mut text = std::ptr::null_mut();
    // SAFETY: this thread; the system allocates the text, freed below.
    unsafe {
        if GetThreadDescription(GetCurrentThread(), &mut text) < 0 || text.is_null() {
            return false;
        }
        let named = *text != 0;
        LocalFree(text.cast());
        named
    }
}

/// A row of zones timed by a clock that is not this process's: a queue of
/// the graphics card. Zones are given whole, with their start and end by
/// that clock, once both are known; a zone begun inside another's begin
/// and end is drawn inside it.
///
/// The profiler keeps the open zones of the thread that gives them, so
/// one flight's zones are given by one thread without a break, in the
/// order the card ran them: it takes a time more than two seconds before
/// the last one given for a clock that wrapped.
pub struct CardRow {
    #[cfg(feature = "tracy")]
    context: tracy_client::GpuContext,
    #[cfg(feature = "tracy")]
    next: std::sync::atomic::AtomicU16,
}

impl CardRow {
    /// A row named `name` for a clock that reads `now` at this call and
    /// ticks every `tick_ns` nanoseconds. None without the feature or
    /// without a running client.
    pub fn new(name: &str, now: i64, tick_ns: f32) -> Option<CardRow> {
        #[cfg(feature = "tracy")]
        {
            let client = tracy_client::Client::running()?;
            let context = client
                .new_gpu_context(
                    Some(prefix(name, u16::MAX as usize)),
                    tracy_client::GpuContextType::Direct3D12,
                    now,
                    tick_ns,
                )
                .ok()?;
            Some(CardRow {
                context,
                next: std::sync::atomic::AtomicU16::new(0),
            })
        }
        #[cfg(not(feature = "tracy"))]
        {
            let _ = (name, now, tick_ns);
            None
        }
    }

    /// Tells the profiler the clock reads `now` at this call: the two
    /// clocks drift apart otherwise.
    #[inline(always)]
    pub fn sync(&self, now: i64) {
        #[cfg(feature = "tracy")]
        self.context.sync_gpu_time(now);
        #[cfg(not(feature = "tracy"))]
        let _ = now;
    }

    /// The profiler's name for one end of a zone: taken up by the time
    /// given right after it, so none is ever open.
    #[cfg(feature = "tracy")]
    fn id(&self) -> u16 {
        self.next.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
    }

    /// A zone named `name` that the card began at `at` by its clock.
    #[inline(always)]
    pub fn begin(&self, name: &str, at: i64) {
        #[cfg(feature = "tracy")]
        {
            let id = self.id();
            self.context
                .begin_span_alloc(zone_name(name), "", "", 0, id);
            self.context.upload_gpu_timestamp(id, at);
        }
        #[cfg(not(feature = "tracy"))]
        let _ = (name, at);
    }

    /// Ends the innermost open zone at the card timestamp `at`.
    #[inline(always)]
    pub fn end(&self, at: i64) {
        #[cfg(feature = "tracy")]
        {
            let id = self.id();
            self.context.end_span(id);
            self.context.upload_gpu_timestamp(id, at);
        }
        #[cfg(not(feature = "tracy"))]
        let _ = at;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn inactive_macros_skip_arguments() {
        assert!(!connected());
        let calls = std::cell::Cell::new(0);
        let argument = || calls.set(calls.get() + 1);
        assert!(!zone!("regular", "{:?}", argument()).on());
        assert!(!zone_fine!("fine", "{:?}", argument()).on());
        message!("{:?}", argument());
        plot!("sample", {
            argument();
            1
        });
        assert_eq!(calls.get(), 0);
        // A named mark is also usable as a unit-valued tail expression.
        frame_mark_named!("inactive")
    }

    #[cfg(not(feature = "tracy"))]
    #[test]
    fn disabled_instrumentation_has_no_state() {
        assert_eq!(size_of::<Zone>(), 0);
        assert_eq!(size_of::<Location>(), 0);
        assert_eq!(size_of::<CardRow>(), 0);
        assert!(!std::mem::needs_drop::<Zone>());
        assert!(!fine());
        assert!(!Zone::at(location!("disabled")).on());
        assert!(!Zone::named("dynamic").on());
        assert!(CardRow::new("queue", 0, 1.0).is_none());
    }

    #[cfg(feature = "tracy")]
    #[test]
    fn zone_text_stops_at_first_character_that_does_not_fit() {
        use std::fmt::Write;
        let mut text = Text::default();
        let prefix = "a".repeat(254);
        let suffix = String::from("1");
        assert!(write!(text, "{prefix}é{suffix}").is_err());
        assert_eq!(text.as_str(), prefix);
    }

    #[cfg(feature = "tracy")]
    #[test]
    fn native_string_limits_keep_whole_characters() {
        let full = "a".repeat(65_523);
        assert_eq!(zone_name(&format!("{full}extra")), full);
        let shorter = &full[..65_522];
        assert_eq!(zone_name(&format!("{shorter}🦀")), shorter);
        assert_eq!(thread_label("worker\0other"), "worker");
        assert_eq!(thread_label(&format!("{}é", &full[..253])).len(), 255);
        assert_eq!(thread_label(&format!("{}é", &full[..254])).len(), 254);
    }

    #[cfg(feature = "tracy")]
    #[test]
    fn startup_wait_requires_a_valid_duration() {
        use std::time::Duration;
        assert_eq!(wait_duration("0.005"), Some(Duration::from_millis(5)));
        assert_eq!(wait_duration("0"), Some(Duration::ZERO));
        for invalid in ["", "-1", "NaN", "inf", "1e999", "1e30"] {
            assert_eq!(wait_duration(invalid), None, "{invalid}");
        }
    }
}
