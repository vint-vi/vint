//! Who may open the card: one test, named by the user, in a process that runs
//! that test and nothing else.

use std::path::Path;
use std::sync::OnceLock;

/// The variable that allows one test (its path as `cargo test` prints it) or
/// one example (its name) to open the card.
pub const PERMISSION: &str = "ENGINEHOOK_CARD_TEST";

/// What kind of program this is, from how cargo names it.
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Program {
    /// A test or bench executable: `<name>-<16 hex digits>`.
    Test,
    Example(String),
    /// Anything else built for tests, the product's own exe among them.
    Other(String),
}

pub(crate) fn program(exe: &Path) -> Program {
    let name = exe.file_stem().unwrap_or_default().to_string_lossy().into_owned();
    let hashed = name.rsplit_once('-').is_some_and(|(_, hash)| hash.len() == 16 && hash.bytes().all(|b| b.is_ascii_hexdigit()));
    if hashed {
        Program::Test
    } else if exe.parent().and_then(Path::file_name).is_some_and(|d| d == "examples") {
        Program::Example(name)
    } else {
        Program::Other(name)
    }
}

/// The options of the test harness that take their value as the next word.
const WITH_VALUE: [&str; 7] = ["--test-threads", "--skip", "--logfile", "--format", "--color", "--shuffle-seed", "-Z"];

/// What the harness was told: the tests asked for, and whether exactly and
/// with the ignored ones.
fn harness(args: &[String]) -> (Vec<&str>, bool, bool) {
    let mut words = args.iter().map(String::as_str);
    let (mut filters, mut exact, mut ignored) = (Vec::new(), false, false);
    while let Some(word) = words.next() {
        match word {
            "--exact" => exact = true,
            "--ignored" | "--include-ignored" => ignored = true,
            w if WITH_VALUE.contains(&w) => drop(words.next()),
            w if w.starts_with('-') => {}
            w => filters.push(w),
        }
    }
    (filters, exact, ignored)
}

/// The name the permission holds for this process, or why it holds none.
pub(crate) fn decide(program: &Program, args: &[String], named: Option<&str>) -> Result<String, String> {
    if let Program::Other(name) = program {
        return Err(format!("{name}.exe was built by `cargo test` and never opens the card; `cargo build` makes the real one"));
    }
    let named = named.map(str::trim).filter(|n| !n.is_empty()).ok_or_else(|| format!("{PERMISSION} is not set"))?;
    match program {
        Program::Example(name) if name == named => Ok(name.clone()),
        Program::Example(name) => Err(format!("{PERMISSION} names {named}, and this is the example {name}")),
        Program::Other(_) => unreachable!("refused above"),
        // One exact name: the harness runs that test alone, on one thread.
        Program::Test if harness(args) == (vec![named], true, true) => Ok(named.to_owned()),
        Program::Test => Err(format!("{PERMISSION} names {named}, and this process was not started for that test alone")),
    }
}

fn words() -> Vec<String> {
    std::env::args_os().skip(1).map(|a| a.to_string_lossy().into_owned()).collect()
}

/// This process's answer, read once.
fn of_process() -> &'static Result<String, String> {
    static ANSWER: OnceLock<Result<String, String>> = OnceLock::new();
    ANSWER.get_or_init(|| {
        let exe = std::env::current_exe().map_err(|e| format!("this program's path is not known: {e}"))?;
        let named = std::env::var(PERMISSION).ok(); // legacy-check: allow(test programs only, never in the product)
        decide(&program(&exe), &words(), named.as_deref())
    })
}

/// Whether the user allowed this process to open the card.
pub fn granted() -> bool {
    of_process().is_ok()
}

/// The refusal's text: what was asked, why not, and how one test is allowed.
pub(crate) fn refusal(what: &str, why: &str) -> String {
    // The harness names a test's thread after it, but runs a lone one on `main`.
    let test = match std::thread::current().name() {
        Some(name) if name != "main" => name.to_owned(),
        _ => harness(&words()).0.first().map_or("<test>", |only| only).to_owned(),
    };
    let not = match of_process() {
        Ok(name) => format!("{PERMISSION} allows {name} only"),
        Err(why) => why.clone(),
    };
    format!(
        "needs the card: {what}: {why}.\n  Refused: {not}. Tests run on the software adapter (enginehook-test-card).\n  \
         With the user's yes, one test at a time: {PERMISSION}={test} cargo test -p <crate> -- --exact --ignored {test}\n  \
         An example: {PERMISSION}=<its name>"
    )
}

/// Our own device opening calls this before it makes a hardware device:
/// panics in a test program without the permission.
pub fn before_hardware(what: &str) {
    if !granted() {
        panic!("{}", refusal(what, "it asked for a hardware device"));
    }
    if let Err(e) = crate::barrier::alone() {
        panic!("needs the card: {what}: {e}");
    }
}

/// The first line of a [`crate::card_test!`]. `path` starts with the crate's
/// name, which the harness leaves out.
pub fn require(path: &str, why: &str) {
    let test = path.split_once("::").map_or(path, |(_, test)| test);
    if of_process().as_deref() != Ok(test) {
        panic!("{}", refusal(test, why));
    }
    before_hardware(test);
}
