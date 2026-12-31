// VINT, 2026-12-30. Keep VISE separate from data mods and benchmarks.
use std::path::{Path, PathBuf};

use anyhow::{Context, Result};
use enginehook_host::Config;

/// The launcher's options: which title to start (default: the one in the game
/// folder, `Config::game`). The
/// graphics settings of the old launcher (picture size, upscaler, frame
/// generation, shader and pipeline caches) are not here: EngineHook owns the
/// graphics path and reads nothing from the launcher.
#[derive(clap::Args, Clone, Debug)]
pub(crate) struct Play {
    pub(crate) exe: Option<PathBuf>,
    /// Starts this once with every mod off; the mods folder is not changed.
    #[arg(long)]
    pub(crate) no_mods: bool,
    #[cfg(windows)]
    /// Only the VINT desktop launcher supplies an explicit plugin selection.
    #[arg(long, hide = true, conflicts_with = "no_mods")]
    pub(crate) vint_vise: Option<crate::vise::Mode>,
    /// VINT, 2026-12-31. Data files only. VISE coexistence needs separate live verification.
    #[cfg(windows)]
    #[arg(long, hide = true, conflicts_with_all = ["no_mods", "vint_vise"])]
    pub(crate) vint_data_mods: bool,
    /// VINT Play only. Connected storage, never the native data or cache folder.
    #[cfg(windows)]
    #[arg(long, hide = true)]
    pub(crate) vint_saves: Option<PathBuf>,
    /// The title's own arguments, after `--`.
    #[arg(last = true)]
    pub(crate) title_args: Vec<String>,
    #[command(flatten)]
    #[cfg(windows)]
    pub(crate) launcher: Launcher,
}

/// How the launcher reaches the process it starts. Not for a player.
#[cfg(windows)]
#[derive(clap::Args, Clone, Debug)]
pub(crate) struct Launcher {
    #[arg(long = enginehook_hle::modules::xgame::LAUNCHER_CHANNEL, hide = true, require_equals = true)]
    pub(crate) channel: Option<String>,
    /// VINT, 2026-12-30. Report preparation on stdout and accept stop on stdin.
    #[arg(long, conflicts_with = "channel")]
    pub(crate) progress_json: bool,
    /// Retained across title restarts, unlike the per-process pipe handles.
    #[arg(long, hide = true)]
    pub(crate) vint_launcher: bool,
}

fn without_verbatim_prefix(path: &Path) -> PathBuf {
    let Some(text) = path.to_str() else {
        return path.to_path_buf();
    };
    match text.strip_prefix(r"\\?\UNC\") {
        Some(rest) => PathBuf::from(format!(r"\\{rest}")),
        None => PathBuf::from(text.strip_prefix(r"\\?\").unwrap_or(text)),
    }
}

#[cfg(windows)]
pub(crate) fn one_at_a_time() -> Result<()> {
    let restart = std::env::var_os("ENGINEHOOK_MENU_PLAY").is_some() || std::env::var_os("ENGINEHOOK_RELAUNCHED_FROM").is_some();
    let held = one_at_a_time_in(&Config::load()?.data_dir, restart)?;
    std::mem::forget(held);
    Ok(())
}

/// The child a starting game prepares in ([`crate::prepare`]) works under that
/// game's lock instead of asking for it: the game waits for it and does
/// nothing meanwhile. It holds the lock's name too, so that no other game
/// starts beside it should its own one be gone.
#[cfg(windows)]
pub(crate) fn with_the_game() -> Result<()> {
    std::mem::forget(lock_of(&Config::load()?.data_dir)?);
    Ok(())
}

/// The lock of [`one_at_a_time`], for a piece of work of this thread: free
/// again when the answer is dropped.
#[cfg(windows)]
pub(crate) fn hold(data_dir: &Path) -> Result<impl Sized + use<>> {
    one_at_a_time_in(data_dir, false)
}

/// Refuses the program `cargo test` makes. It is the same file as `cargo
/// build`'s, but built with the tests' features: its shader sets are others,
/// so it would translate every shader again beside the real ones. Asked
/// before anything is written to the cache.
pub(crate) fn check_build() -> Result<()> {
    let ours = !enginehook_d3d12::TEST_BUILD;
    anyhow::ensure!(ours, "test-build: this is the program that `cargo test` made, not one to play with. Run `cargo build`, then start it again");
    Ok(())
}

/// The folder `home` names, however it is written: with or without a last
/// separator, with either slash, through a link or a short name. The part that
/// exists is the one the system finds; a part not made yet is taken as written.
#[cfg(windows)]
fn same_folder(home: &Path) -> PathBuf {
    let written = std::path::absolute(home).unwrap_or_else(|_| home.to_path_buf());
    let mut missing = Vec::new();
    let mut there = written.as_path();
    loop {
        if let Ok(real) = std::fs::canonicalize(there) {
            return missing.iter().rev().fold(real, |folder, name| folder.join(name));
        }
        let (Some(parent), Some(name)) = (there.parent(), there.file_name()) else {
            return written.components().collect();
        };
        missing.push(name.to_owned());
        there = parent;
    }
}

/// The name of the lock of the data folder `home`: one for the whole PC. The
/// folder is shared by everybody who starts this program, and each Windows
/// user has a session, with names of its own, when users are switched. One
/// folder has one name, whatever path the settings or the command line spell.
#[cfg(windows)]
fn lock_name(home: &Path) -> Vec<u16> {
    let folder = same_folder(home).to_string_lossy().to_lowercase();
    let hash = blake3::hash(folder.as_bytes()).to_hex();
    format!("Global\\enginehook-play-{}", &hash[..16]).encode_utf16().chain([0]).collect()
}

/// The lock of the data folder `home`, held when nobody else has it, and
/// whether somebody does. Windows lets the user who made it open it, and
/// answers "access denied" to every other one and to a program without the
/// administrator's rights its maker had: somebody has it then too.
#[cfg(windows)]
fn lock_of(home: &Path) -> Result<(OwnedMutex, bool)> {
    use windows_sys::Win32::Foundation::{ERROR_ACCESS_DENIED, ERROR_ALREADY_EXISTS, GetLastError};
    use windows_sys::Win32::System::Threading::CreateMutexW;
    let name = lock_name(home);
    // SAFETY: a NUL-terminated name; the last error is read before anything else runs.
    let (mutex, error) = unsafe { (CreateMutexW(std::ptr::null(), 1, name.as_ptr()), GetLastError()) };
    if mutex.is_null() {
        anyhow::ensure!(
            error != ERROR_ACCESS_DENIED,
            "the game or its preparation is already running from this data folder ({}), started by another Windows user or as administrator. Close it there first; a second one would share its saves and shader cache",
            home.display()
        );
        anyhow::bail!(
            "cannot create the one-run lock for this data folder ({}): {}",
            home.display(),
            std::io::Error::from_raw_os_error(error.cast_signed())
        );
    }
    Ok((OwnedMutex(mutex), error == ERROR_ALREADY_EXISTS))
}

#[cfg(windows)]
fn one_at_a_time_in(home: &Path, restart: bool) -> Result<OwnedMutex> {
    use windows_sys::Win32::Foundation::{WAIT_ABANDONED, WAIT_OBJECT_0};
    use windows_sys::Win32::System::Threading::WaitForSingleObject;
    let (mutex, existed) = lock_of(home)?;
    if !existed {
        return Ok(mutex);
    }
    if !restart {
        anyhow::bail!(
            "the game or its preparation is already running from this data folder ({}). Close it first; a second one would share its saves and shader cache",
            home.display()
        );
    }
    let waited = unsafe { WaitForSingleObject(mutex.0, 60_000) };
    if waited != WAIT_OBJECT_0 && waited != WAIT_ABANDONED {
        anyhow::bail!(
            "the run before this restart has not ended after a minute ({}). Close it first; a second one would share its saves and shader cache",
            home.display()
        );
    }
    Ok(mutex)
}

#[cfg(windows)]
struct OwnedMutex(windows_sys::Win32::Foundation::HANDLE);

#[cfg(windows)]
impl Drop for OwnedMutex {
    fn drop(&mut self) {
        unsafe {
            windows_sys::Win32::System::Threading::ReleaseMutex(self.0);
            windows_sys::Win32::Foundation::CloseHandle(self.0);
        }
    }
}

#[cfg(not(windows))]
pub(crate) fn one_at_a_time() -> Result<()> {
    Ok(())
}

pub fn pad_settings() {
    let Ok(config) = Config::load() else { return };
    let text = std::fs::read_to_string(config.data_dir.join(enginehook_host::layout::LAUNCHER_SETTINGS)).unwrap_or_default();
    for (k, v) in parse_menu(&text).into_iter().rev() {
        if is_pad_setting(&k) && set_outside(&k).is_none() {
            unsafe { std::env::set_var(k, v) };
        }
    }
}

pub(crate) fn is_pad_setting(k: &str) -> bool {
    k.starts_with("ENGINEHOOK_PAD_") || k == "ENGINEHOOK_GENERIC_PADS" || k == "ENGINEHOOK_DUALSENSE"
}

/// A setting the environment holds already: it wins over the file.
pub(crate) fn set_outside(k: &str) -> Option<String> {
    std::env::var_os(k).map(|v| v.to_string_lossy().into_owned())
}

pub(crate) fn parse_menu(text: &str) -> Vec<(String, String)> {
    text.lines()
        .filter_map(|l| l.split_once('='))
        .map(|(k, v)| (k.trim().to_owned(), v.trim().to_owned()))
        .filter(|(k, _)| {
            k.starts_with("ENGINEHOOK_") && k.bytes().all(|b| b.is_ascii_uppercase() || b.is_ascii_digit() || b == b'_')
        })
        .collect()
}

/// A UTC time as part of a file name.
pub(crate) fn stamp(seconds: u64) -> String {
    let (days, rest) = (seconds / 86_400, seconds % 86_400);
    let z = days as i64 + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let (day, month) = (doy - (153 * mp + 2) / 5 + 1, if mp < 10 { mp + 3 } else { mp - 9 });
    let year = yoe + era * 400 + i64::from(month <= 2);
    format!("{year:04}{month:02}{day:02}-{:02}{:02}{:02}", rest / 3600, rest % 3600 / 60, rest % 60)
}

/// Whose log a file is. Each kind keeps its nine newest and leaves the other's
/// alone: a game can start many children that prepare for it, and the one log
/// that says how that ended is its own.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Log {
    Game,
    Preparation,
}

impl Log {
    /// The names it has had; the first is today's.
    const fn prefixes(self) -> &'static [&'static str] {
        match self {
            Log::Game => &["enginehook-play-", "play-"],
            Log::Preparation => &["enginehook-prepare-"],
        }
    }

    /// The time, process and extension in `name`, when it is a log of this kind.
    fn stamp(self, name: &str) -> Option<&str> {
        self.prefixes().iter().find_map(|prefix| name.strip_prefix(prefix))
    }
}

/// The path of a new log of `kind`; the oldest of its kind go.
fn log_file(logs: &Path, kind: Log) -> Result<PathBuf> {
    std::fs::create_dir_all(logs).with_context(|| format!("creating {}", logs.display()))?;
    let mut old: Vec<(String, PathBuf)> = std::fs::read_dir(logs)
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|e| Some((kind.stamp(&e.file_name().to_string_lossy())?.to_owned(), e.path())))
        .collect();
    old.sort();
    for (_, gone) in old.iter().rev().skip(9) {
        let _ = std::fs::remove_file(gone);
    }
    let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs());
    Ok(logs.join(format!("{}{}-{}.log", kind.prefixes()[0], stamp(now), std::process::id())))
}

/// The log a game or a preparation wrote, by its process id.
pub(crate) fn log_of(logs: &Path, pid: u32) -> Option<PathBuf> {
    let end = format!("-{pid}.log");
    std::fs::read_dir(logs)
        .ok()?
        .flatten()
        .filter_map(|e| {
            let name = e.file_name();
            let name = name.to_string_lossy();
            let name = name.strip_suffix(&end)?;
            Some((Log::Game.stamp(name).or_else(|| Log::Preparation.stamp(name))?.to_owned(), e.path()))
        })
        .max()
        .map(|(_, path)| path)
}

pub(crate) fn record_startup_error(config: &Config, kind: Log, error: &anyhow::Error) {
    let write = || -> Result<PathBuf> {
        let log = log_file(&config.logs()?, kind)?;
        let version = env!("CARGO_PKG_VERSION");
        enginehook_contract::privacy::write_file(&log, format!("# version={version}\nError preparing to play: {error:#}\n"))
            .with_context(|| format!("writing {}", log.display()))?;
        Ok(log)
    };
    match write() {
        Ok(log) => eprintln!("Log: {}", log.display()),
        Err(log_error) => eprintln!("Could not save the play log: {log_error:#}"),
    }
}

pub(crate) struct Ready {
    pub(crate) exe: PathBuf,
}

/// `run`: what this run is (`run::PLAY`, `run::BENCHMARK`), for the log's first line.
pub(crate) fn prepare(o: &Play, config: &Config, run: &str) -> Result<Ready> {
    let exe = match &o.exe {
        Some(exe) => exe.clone(),
        None => config.game_exe()?,
    };
    anyhow::ensure!(exe.is_file(), "no {}", exe.display());
    let exe =
        std::fs::canonicalize(&exe).map_or(exe, |canonical| without_verbatim_prefix(&canonical));
    if let Some(dir) = exe.parent() {
        enginehook_host::privacy::game(dir);
    }

    open_log(config, Log::Game, run)?;
    check_build()?;
    keep_ram();
    Ok(Ready { exe })
}

/// Starts this run's log file, which the logging then writes to. Its first
/// line says which build wrote it and what the `run` is.
pub(crate) fn open_log(config: &Config, kind: Log, run: &str) -> Result<()> {
    let log = log_file(&config.logs()?, kind)?;
    let first = format!("# run={run} build={} options={} version={} commit={}\n", env!("ENGINEHOOK_BUILD"), env!("ENGINEHOOK_OPTIONS"), env!("CARGO_PKG_VERSION"), env!("ENGINEHOOK_COMMIT"));
    enginehook_contract::privacy::write_file(&log, first).with_context(|| format!("writing {}", log.display()))?;
    println!("Log: {}", log.display());
    // SAFETY: the start of the program, before its threads.
    unsafe {
        std::env::set_var("ENGINEHOOK_LOG_FILE", &log);
    }
    Ok(())
}

fn keep_ram() {
    let Some(gb) = std::env::var("ENGINEHOOK_KEEP_RAM_GB")
        .ok()
        .and_then(|v| v.trim().parse::<usize>().ok())
        .filter(|gb| *gb > 0)
    else {
        return;
    };
    if std::env::var("ENGINEHOOK_RAM_TRIM").is_ok_and(|v| matches!(v.trim().to_ascii_lowercase().as_str(), "whole" | "soft")) {
        println!("Memory: ENGINEHOOK_KEEP_RAM_GB={gb} left off, ENGINEHOOK_RAM_TRIM hands memory back instead.");
        return;
    }
    unsafe extern "system" {
        fn GetCurrentProcess() -> isize;
        fn SetProcessWorkingSetSizeEx(process: isize, min: usize, max: usize, flags: u32) -> i32;
        fn GetLastError() -> u32;
    }
    const FLAGS: u32 = 0x1 | 0x8;
    let min = gb << 30;
    let (ok, error) = unsafe {
        let ok = SetProcessWorkingSetSizeEx(GetCurrentProcess(), min, min.saturating_mul(2), FLAGS) != 0;
        (ok, if ok { 0 } else { GetLastError() })
    };
    if ok {
        println!("Memory: at least {gb} GB of the game's memory is kept in RAM (ENGINEHOOK_KEEP_RAM_GB).");
    } else {
        println!("Memory: Windows refused to keep {gb} GB in RAM (error {error}); running without it.");
    }
}

pub(crate) fn console_is_ours() -> bool {
    use windows_sys::Win32::System::Console::GetConsoleProcessList;
    let mut ids = [0u32; 4];
    let count = unsafe { GetConsoleProcessList(ids.as_mut_ptr(), ids.len() as u32) };
    count == 1 || std::env::var_os("ENGINEHOOK_MENU_PLAY").is_some()
}

fn console_window() -> Option<windows_sys::Win32::Foundation::HWND> {
    use windows_sys::Win32::System::Console::GetConsoleWindow;
    use windows_sys::Win32::UI::WindowsAndMessaging::{GA_ROOTOWNER, GetAncestor};
    unsafe {
        let console = GetConsoleWindow();
        if console.is_null() {
            return None;
        }
        let top = GetAncestor(console, GA_ROOTOWNER);
        Some(if top.is_null() { console } else { top })
    }
}

pub(crate) fn minimise_console(ours: bool) {
    use windows_sys::Win32::UI::WindowsAndMessaging::{SW_SHOWMINNOACTIVE, ShowWindow};
    if !ours || std::env::var_os("ENGINEHOOK_SHOW_CONSOLE").is_some_and(|v| v == "1") {
        return;
    }
    if let Some(window) = console_window() {
        unsafe { ShowWindow(window, SW_SHOWMINNOACTIVE) };
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_newest_logs_are_kept_under_any_of_their_names() {
        let dir = tempfile::tempdir().unwrap();
        let mut names = Vec::new();
        for day in 10..20 {
            names.push(format!("play-202611{day}-120000-1.log"));
        }
        for day in 27..30 {
            names.push(format!("play-202611{day}-120000-1.log"));
        }
        for hour in 10..13 {
            names.push(format!("enginehook-play-20261202-{hour}0000-1.log"));
        }
        names.push("notes.txt".into());
        for name in &names {
            std::fs::write(dir.path().join(name), "").unwrap();
        }
        let new = log_file(dir.path(), Log::Game).unwrap();
        assert!(new.file_name().unwrap().to_string_lossy().starts_with("enginehook-play-"));
        let mut left: Vec<String> =
            std::fs::read_dir(dir.path()).unwrap().flatten().map(|e| e.file_name().to_string_lossy().into_owned()).collect();
        left.sort();
        let mut kept: Vec<String> = names[7..].to_vec();
        kept.sort();
        assert_eq!(left, kept, "the nine newest and the other file; the new log makes ten");
    }

    #[test]
    fn the_children_of_a_game_leave_its_log_alone() {
        let dir = tempfile::tempdir().unwrap();
        let game = dir.path().join("enginehook-play-20261227-120000-1.log");
        std::fs::write(&game, "").unwrap();
        // As many as a game starts, and more.
        for child in 10..30 {
            let new = log_file(dir.path(), Log::Preparation).unwrap();
            assert!(new.file_name().unwrap().to_string_lossy().starts_with("enginehook-prepare-"));
            std::fs::write(dir.path().join(format!("enginehook-prepare-20261227-1201{child}-{child}.log")), "").unwrap();
        }
        assert_eq!(log_of(dir.path(), 1), Some(game));
        assert_eq!(log_of(dir.path(), 10), None, "the oldest children's are gone");
        assert_eq!(log_of(dir.path(), 29), Some(dir.path().join("enginehook-prepare-20261227-120129-29.log")));
        assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 11, "the game's, nine and the new one");
    }

    #[test]
    fn the_verbatim_prefix_goes_and_a_share_keeps_its_server() {
        let plain = |p: &str| without_verbatim_prefix(Path::new(p));
        assert_eq!(
            plain(r"\\?\C:\Games\NVIDIA\game_scarlett_master.exe"),
            Path::new(r"C:\Games\NVIDIA\game_scarlett_master.exe")
        );
        assert_eq!(
            plain(r"\\?\UNC\nas\games\NVIDIA\game_scarlett_master.exe"),
            Path::new(r"\\nas\games\NVIDIA\game_scarlett_master.exe")
        );
        assert_eq!(
            plain(r"D:\dump\game_scarlett_master.exe"),
            Path::new(r"D:\dump\game_scarlett_master.exe")
        );
    }

    #[cfg(windows)]
    #[test]
    fn one_game_runs_per_home_folder() {
        let tmp = tempfile::tempdir().unwrap();
        let first = one_at_a_time_in(tmp.path(), false).unwrap();
        let second = std::thread::scope(|s| s.spawn(|| one_at_a_time_in(tmp.path(), false).map(drop)).join().unwrap());
        assert!(second.unwrap_err().to_string().contains("already running"));
        let other = tmp.path().join("other");
        assert!(one_at_a_time_in(&other, false).is_ok());
        drop(first);
        let again = std::thread::scope(|s| s.spawn(|| one_at_a_time_in(tmp.path(), false).map(drop)).join().unwrap());
        assert!(again.is_ok(), "free once the first has ended");
    }

    /// One folder is one lock, however its path is written.
    #[cfg(windows)]
    #[test]
    fn the_lock_names_the_folder_not_its_spelling() {
        let tmp = tempfile::tempdir().unwrap();
        let name = |path: &str| String::from_utf16_lossy(&lock_name(Path::new(path)));
        let plain = tmp.path().to_str().unwrap().to_owned();
        let here = name(&plain);
        assert_eq!(name(&format!(r"{plain}\")), here, "a last separator");
        assert_eq!(name(&plain.replace('\\', "/")), here, "the other slash");
        assert_eq!(name(&plain.to_uppercase()), here, "capitals");
        assert_eq!(name(&format!(r"{plain}\.")), here, "a dot");
        std::fs::create_dir(tmp.path().join("inner")).unwrap();
        assert_eq!(name(&format!(r"{plain}\inner\..")), here, "there and back");
        // A folder not made yet: the same name before and after it is made.
        let later = name(&format!(r"{plain}\Later\"));
        assert_eq!(name(&format!("{plain}/later")), later);
        assert_ne!(later, here);
        std::fs::create_dir(tmp.path().join("Later")).unwrap();
        assert_eq!(name(&format!(r"{plain}\later")), later, "made meanwhile");
        let first = one_at_a_time_in(tmp.path(), false).unwrap();
        assert!(one_at_a_time_in(Path::new(&format!(r"{plain}\")), false).is_err(), "a second game in the same folder");
        drop(first);
    }

    /// The lock as another user's looks from here: there, and closed to us.
    #[cfg(windows)]
    #[test]
    fn a_lock_that_does_not_open_is_somebody_elses_game() {
        use windows_sys::Win32::Security::{ACL, ACL_REVISION, InitializeAcl, InitializeSecurityDescriptor, SECURITY_ATTRIBUTES, SECURITY_DESCRIPTOR, SetSecurityDescriptorDacl};
        use windows_sys::Win32::System::Threading::CreateMutexW;
        let tmp = tempfile::tempdir().unwrap();
        let name = lock_name(tmp.path());
        assert!(String::from_utf16_lossy(&name).starts_with(r"Global\"), "one name for every session");
        // SAFETY: zeroed structures the calls below fill; an empty list lets nobody in.
        let held = unsafe {
            let (mut acl, mut descriptor): (ACL, SECURITY_DESCRIPTOR) = (std::mem::zeroed(), std::mem::zeroed());
            assert_ne!(InitializeAcl(&raw mut acl, size_of::<ACL>() as u32, ACL_REVISION), 0);
            assert_ne!(InitializeSecurityDescriptor((&raw mut descriptor).cast(), 1), 0);
            assert_ne!(SetSecurityDescriptorDacl((&raw mut descriptor).cast(), 1, &raw const acl, 0), 0);
            let closed = SECURITY_ATTRIBUTES { nLength: size_of::<SECURITY_ATTRIBUTES>() as u32, lpSecurityDescriptor: (&raw mut descriptor).cast(), bInheritHandle: 0 };
            OwnedMutex(CreateMutexW(&raw const closed, 1, name.as_ptr()))
        };
        assert!(!held.0.is_null(), "made without any privilege");
        let refused = one_at_a_time_in(tmp.path(), false).map(drop).unwrap_err().to_string();
        assert!(refused.contains("already running") && refused.contains("another Windows user"), "{refused}");
        drop(held);
        assert!(one_at_a_time_in(tmp.path(), false).is_ok());
    }

    #[cfg(windows)]
    #[test]
    fn a_child_works_under_its_games_lock_and_keeps_others_out() {
        let tmp = tempfile::tempdir().unwrap();
        let elsewhere = || std::thread::scope(|s| s.spawn(|| one_at_a_time_in(tmp.path(), false).map(drop)).join().unwrap());
        let game = one_at_a_time_in(tmp.path(), false).unwrap();
        let (child, held) = lock_of(tmp.path()).unwrap();
        assert!(held, "the game has it, and the child is not refused");
        drop(game);
        assert!(elsewhere().unwrap_err().to_string().contains("already running"), "the child still works");
        drop(child);
        assert!(elsewhere().is_ok());
        // A game that took no lock: the child's own keeps others out.
        let (_child, held) = lock_of(tmp.path()).unwrap();
        assert!(!held && elsewhere().is_err());
    }

    #[test]
    fn stamps_are_dates() {
        assert_eq!(stamp(0), "19700101-000000");
        assert_eq!(stamp(1_795_753_200), "20261127-042000");
        assert_eq!(stamp(951_782_400), "20000229-000000");
    }
}
