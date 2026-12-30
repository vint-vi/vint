//! What a row is, and how the rows of a program run. The lists are elsewhere
//! ([`TUNINGS`], [`CORRECTIONS`]).

use enginehook_decompiler::clean::Clean;
use enginehook_decompiler::engine::Stopped;
use enginehook_decompiler::read::container;

use crate::TUNINGS;
use crate::containers::CONTAINERS;
use crate::corrections::CORRECTIONS;

/// A change of single programs, made by [`row!`].
pub(crate) struct Row {
    pub(crate) name: &'static str,
    /// Whether the program had the form, in as many places as it has to, and
    /// was changed.
    pub(crate) run: fn(&mut Clean) -> bool,
    /// Other lanes store the same words, or they are the same only for what the
    /// title's buffers hold: the tool holds the DXIL against the program as it is
    /// with the row, and only the row's own tests hold that against the title's.
    pub(crate) held_by_tests: bool,
    /// Whether it runs where nothing is asked of it by name ([`Asked`]). A
    /// correction always runs.
    pub(crate) on: bool,
    /// The containers' own digests.
    pub(crate) programs: &'static [[u8; 16]],
    /// Its name, the function it runs and the digest of its file's code.
    pub(crate) code: &'static str,
}

/// A line of a list: `run` is a function of the row's own file, `file::name` or
/// `file::name::<number>`.
macro_rules! row {
    (name: $name:literal, run: $file:ident::$run:ident $(::<$n:literal>)?, $(held_by_tests: $held:literal,)? $(on: $on:literal,)? programs: $programs:expr $(,)?) => {
        Row {
            name: $name,
            run: $file::$run$(::<$n>)?,
            held_by_tests: false $(|| $held)?,
            on: true $(&& $on)?,
            programs: $programs,
            code: concat!($name, " ", stringify!($run) $(, " ", stringify!($n))?, " ", env!(concat!("ROW_", stringify!($file)))),
        }
    };
}
pub(crate) use row;

/// What the settings say of a tuning by its name; `None`: nothing, and the row
/// is as its line has it. A tuning that is off is no row of its programs: they
/// are made, and kept by the host, as if the line were not there.
pub type Asked<'a> = &'a dyn Fn(&str) -> Option<bool>;

/// Every tuning's name with whether it runs where nothing is asked: the names a
/// setting may use.
pub fn choices() -> impl Iterator<Item = (&'static str, bool)> {
    TUNINGS.iter().map(|row| (row.name, row.on))
}

/// The rows by name that had something to do for a program, corrections too.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct Tuned {
    pub done: Vec<&'static str>,
    /// These did not find their form and left the program as it was.
    pub missed: Vec<&'static str>,
}

/// Every row's name with the digest of each container it is for.
pub fn programs() -> impl Iterator<Item = (&'static str, [u8; 16])> {
    let named = |row: &'static Row| row.programs.iter().map(move |digest| (row.name, *digest));
    CORRECTIONS.iter().chain(TUNINGS).flat_map(named)
}

/// What the rows of the program with this digest are made of, in the order they run:
/// this file's code, then each row's. Nothing for a program without a row that runs,
/// which [`tune`] leaves alone.
pub fn code<'a>(digest: &'a [u8; 16], asked: Asked<'a>) -> impl Iterator<Item = &'static str> + 'a {
    let mut rows = corrections(digest).chain(tunings(digest, asked)).map(|row| row.code).peekable();
    let flow = rows.peek().map(|_| env!("ROW_rows"));
    flow.into_iter().chain(rows)
}

/// Each program with a row: its container's digest and the container's BLAKE3.
pub fn containers() -> &'static [([u8; 16], [u8; 32])] {
    CONTAINERS
}

fn digest(container: &[u8]) -> Result<[u8; 16], Stopped> {
    container::digest(container).map_err(|e| Stopped { name: "shader-read-container", why: e.to_string() })
}

fn corrections(digest: &[u8; 16]) -> impl Iterator<Item = &'static Row> + '_ {
    CORRECTIONS.iter().filter(move |row| row.programs.contains(digest))
}

fn tunings<'a>(digest: &'a [u8; 16], asked: Asked<'a>) -> impl Iterator<Item = &'static Row> + 'a {
    TUNINGS.iter().filter(move |row| row.programs.contains(digest) && asked(row.name).unwrap_or(row.on))
}

/// The correction that the program of `container` has on a PC, the first of
/// several: what it stores is then not what the title's stores.
pub fn corrected(container: &[u8]) -> Option<&'static str> {
    corrections(&digest(container).ok()?).next().map(|row| row.name)
}

/// The tuning of the program of `container` that only its own tests hold against
/// the title's ([`Row::held_by_tests`]).
pub fn held_by_tests(container: &[u8], asked: Asked<'_>) -> Option<&'static str> {
    let digest = digest(container).ok()?;
    tunings(&digest, asked).find(|row| row.held_by_tests).map(|row| row.name)
}

/// [`tune`] without the tunings, to compare: the program is as right.
pub fn correct(container: &[u8], p: &mut Clean) -> Result<(), Stopped> {
    run_corrections(&digest(container)?, p).map(|_| ())
}

/// Changes the finished program of `container` where a row is for it: what every
/// shader of the game goes through.
pub fn tune(container: &[u8], p: &mut Clean, asked: Asked<'_>) -> Result<Tuned, Stopped> {
    let digest = digest(container)?;
    let mut all = Tuned { done: run_corrections(&digest, p)?, missed: vec![] };
    for row in tunings(&digest, asked) {
        if (row.run)(p) { all.done.push(row.name) } else { all.missed.push(row.name) }
    }
    Ok(all)
}

/// Changes `p` where the program with this digest has corrections, and names
/// them.
pub(crate) fn run_corrections(digest: &[u8; 16], p: &mut Clean) -> Result<Vec<&'static str>, Stopped> {
    let run = |row: &'static Row| {
        let why = || Stopped { name: "shader-repair", why: format!("{}: the program has another form", row.name) };
        (row.run)(p).then_some(row.name).ok_or_else(why)
    };
    corrections(digest).map(run).collect()
}
