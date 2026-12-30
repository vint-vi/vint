//! The game, or its preparation alone, started as a process of its own:
//! `enginehook.exe play` or `prewarm`. Once the game starts the launcher has no
//! window and does nothing but wait for it to end.

use std::io::{Read, Seek, SeekFrom};
use std::os::windows::io::{AsHandle, OwnedHandle};
use std::os::windows::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};

use super::last_error::{code_text, last_error};
use super::session::Kind;

/// The program's console, when it is a console program: none to see.
const CREATE_NO_WINDOW: u32 = 0x0800_0000;
/// The end of a log that is searched: a stop's report is far smaller.
const LOG_TAIL: u64 = 8 << 20;

/// A game that runs, and where it writes its log.
pub(crate) struct Running {
    child: Child,
    logs: PathBuf,
    /// What it was started for.
    pub kind: Kind,
}

/// How it ended.
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Ended {
    /// The player left the game, or stopped its preparation.
    Normal,
    Failed(Failure),
}

/// What the child was doing when it failed.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum During {
    Start,
    Preparation,
    Game,
}

/// What the window says about a child that failed.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Failure {
    pub during: During,
    /// Empty when the code says nothing.
    pub code: String,
    /// The log's line about the end.
    pub line: Option<String>,
    pub log: Option<PathBuf>,
}

impl Failure {
    /// A failure the child itself knows nothing of.
    pub fn without_log() -> Failure {
        Failure { during: During::Start, code: String::new(), line: None, log: None }
    }

    pub fn title(&self) -> String {
        let what = match self.during {
            During::Start => "the game was not started",
            During::Preparation => "the preparation failed",
            During::Game => "the game stopped",
        };
        if self.code.is_empty() { format!("Error: {what}") } else { format!("Error: {what} (code {})", self.code) }
    }

    /// The preparation is not over but has to go on in another process.
    pub fn starts_again(&self) -> bool {
        self.line.as_ref().is_some_and(|line| line.contains(crate::prewarm::NEW_DRIVER_CACHE))
    }

    /// Something ended the child from outside its own rules: a Windows status
    /// and no stop, panic or error of its own in the log.
    pub fn crashed(&self) -> bool {
        let own = |line: &String| ["STRICT STOP seam=", "enginehook PANIC", "Error", crate::convert::NO_ROOM].iter().any(|name| line.starts_with(name));
        self.code.starts_with("0x") && !self.line.as_ref().is_some_and(own)
    }
}

/// The child's command: the game, the benchmark, or the preparation alone for
/// the game's executable `game` ([`Kind::Clean`]: with an empty driver cache
/// first). No standard streams: the log has everything, and a question at a
/// console nobody sees would wait for ever.
pub(super) fn command(program: &Path, kind: Kind, game: &Path, options: &[(String, String)]) -> Command {
    let mut command = Command::new(program);
    match kind {
        Kind::Play => command.arg("play"),
        Kind::Benchmark => command.arg("benchmark"),
        Kind::Prepare => command.arg("prewarm").arg(game),
        Kind::Pipelines => command.arg("prewarm").arg(game).arg("--pipelines-only"),
        Kind::Clean => command.arg("prewarm").arg(game).arg("--fresh-driver-cache"),
    };
    command.envs(options.iter().map(|(k, v)| (k, v)));
    if let Some(folder) = program.parent() {
        command.current_dir(folder);
    }
    command
}

/// The child that prepares for a game that is starting: it works under that
/// game's lock ([`crate::play::with_the_game`]), and in its folder and
/// environment.
pub(crate) fn for_the_game(program: &Path, game: &Path) -> Command {
    let mut command = Command::new(program);
    command.arg("prewarm").arg(game).arg("--for-game");
    command
}

pub(super) fn start(command: &mut Command, logs: PathBuf, kind: Kind) -> std::io::Result<Running> {
    let child = command
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .creation_flags(CREATE_NO_WINDOW)
        .spawn()?;
    Ok(Running { child, logs, kind })
}

impl Running {
    pub fn pid(&self) -> u32 {
        self.child.id()
    }

    /// The process itself, to end it.
    pub(super) fn process(&self) -> std::io::Result<OwnedHandle> {
        self.child.as_handle().try_clone_to_owned()
    }

    /// Sleeps until the game has ended.
    pub fn wait(mut self) -> Ended {
        let pid = self.child.id();
        match self.child.wait() {
            Ok(status) if status.success() => Ended::Normal,
            status => {
                let log = crate::play::log_of(&self.logs, pid);
                let line = log.as_deref().and_then(tail).as_deref().and_then(last_error);
                Ended::Failed(Failure { during: During::Game, code: code_text(status.ok().and_then(|s| s.code())), line, log })
            }
        }
    }
}

fn tail(log: &Path) -> Option<String> {
    let mut file = std::fs::File::open(log).ok()?;
    let len = file.metadata().ok()?.len();
    file.seek(SeekFrom::Start(len.saturating_sub(LOG_TAIL))).ok()?;
    let mut bytes = Vec::new();
    file.read_to_end(&mut bytes).ok()?;
    Some(String::from_utf8_lossy(&bytes).into_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A stand-in for the game: the command interpreter running `script`.
    fn stub(script: &str, logs: &Path) -> Running {
        let mut command = Command::new("cmd.exe");
        command.args(["/d", "/c"]).raw_arg(script);
        start(&mut command, logs.to_path_buf(), Kind::Play).unwrap()
    }

    #[test]
    fn the_command_is_this_program_playing_with_the_options() {
        let program = Path::new(r"D:\EngineHook\enginehook.exe");
        let options = [("ENGINEHOOK_DUALSENSE".into(), "0".into())];
        let game = Path::new(r"D:\My game\game.exe");
        let command = super::command(program, Kind::Play, game, &options);
        assert_eq!(command.get_program(), r"D:\EngineHook\enginehook.exe");
        assert_eq!(command.get_args().collect::<Vec<_>>(), ["play"]);
        assert_eq!(command.get_current_dir(), Some(Path::new(r"D:\EngineHook")));
        let env: Vec<_> = command.get_envs().collect();
        assert_eq!(env, [("ENGINEHOOK_DUALSENSE".as_ref(), Some("0".as_ref()))]);
        let alone = |kind| super::command(program, kind, game, &options);
        assert_eq!(alone(Kind::Benchmark).get_args().collect::<Vec<_>>(), ["benchmark"]);
        assert_eq!(alone(Kind::Prepare).get_args().collect::<Vec<_>>(), ["prewarm", r"D:\My game\game.exe"]);
        assert_eq!(alone(Kind::Pipelines).get_args().collect::<Vec<_>>(), ["prewarm", r"D:\My game\game.exe", "--pipelines-only"]);
        assert_eq!(alone(Kind::Clean).get_args().collect::<Vec<_>>(), ["prewarm", r"D:\My game\game.exe", "--fresh-driver-cache"]);
    }

    #[test]
    fn the_games_own_child_says_whose_it_is_and_changes_nothing_else() {
        let command = for_the_game(Path::new("enginehook.exe"), Path::new(r"D:\My game\game.exe"));
        assert_eq!(command.get_args().collect::<Vec<_>>(), ["prewarm", r"D:\My game\game.exe", "--for-game"]);
        assert_eq!((command.get_current_dir(), command.get_envs().count()), (None, 0));
    }

    #[test]
    fn only_an_end_without_words_of_its_own_is_a_crash() {
        let ended = |code: &str, line: Option<&str>| Failure { code: code.into(), line: line.map(str::to_owned), ..Failure::without_log() }.crashed();
        assert!(ended("0xC0000005", None) && ended("0xC0000409", Some("exception 0xC0000409 at driver+0x10")));
        assert!(!ended("0xC0000409", Some("STRICT STOP seam=a refusal=b")));
        assert!(!ended("0xC0000409", Some("enginehook PANIC thread=main")));
        assert!(!ended("1", Some("Error: no game")) && !ended("1", None) && !ended("", None));
    }

    #[test]
    fn a_clean_end_closes_the_launcher() {
        let logs = tempfile::tempdir().unwrap();
        assert_eq!(stub("exit 0", logs.path()).wait(), Ended::Normal);
    }

    #[test]
    fn a_child_that_asks_something_gets_no_answer_and_ends() {
        let logs = tempfile::tempdir().unwrap();
        // `pause` reads the console or the closed input; neither may hang.
        assert_eq!(stub("set /p x= & exit 0", logs.path()).wait(), Ended::Normal);
    }

    #[test]
    fn a_failed_end_gives_the_line_of_its_own_log() {
        let logs = tempfile::tempdir().unwrap();
        let running = stub("exit 7", logs.path());
        let log = logs.path().join(format!("enginehook-play-20261222-120000-{}.log", running.child.id()));
        std::fs::write(&log, "    1.0 #000001 [stop] STRICT STOP seam=a refusal=b\n").unwrap();
        std::fs::write(logs.path().join("enginehook-play-20261222-130000-1.log"), "Error: another run\n").unwrap();
        let failure = Failure { during: During::Game, code: "7".into(), line: Some("STRICT STOP seam=a refusal=b".into()), log: Some(log) };
        assert_eq!(running.wait(), Ended::Failed(failure));
    }

    #[test]
    fn an_end_without_a_log_still_says_the_code() {
        let logs = tempfile::tempdir().unwrap();
        let ended = stub("exit 3", logs.path()).wait();
        assert_eq!(ended, Ended::Failed(Failure { during: During::Game, code: "3".into(), line: None, log: None }));
    }
}
