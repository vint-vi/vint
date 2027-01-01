// VINT, 2026-12-30. Exercise the renamed binary.
//! Every place text leaves the process, sent known fake personal values.
//!
//! The values are made up, and each test runs a child process whose
//! environment has them as the user, the computer and the folders. Nothing
//! here opens a device or a title.
#![cfg(windows)]

use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

use enginehook_contract::privacy;

const CHILD: &str = "ENGINEHOOK_PRIVACY_CHILD";
const NAME: &str = "Zelmira Quintavalle";
const COMPUTER: &str = "TORRE-ZQ81";
/// A folder outside every known one.
const ELSEWHERE: &str = r"Q:\Famiglia Quaranta\vecchi\nota.txt";

/// What a line is made of: every fake value, in several spellings.
fn everything(home: &Path) -> String {
    let home = home.display().to_string();
    let mac = ["0a", "1b", "2c", "3d", "4e", "5f"].join(":");
    let sid = ["S-1-5", "21-1111111111-222222222-333333333-1001"].join("-");
    format!(
        "KEPT-1 {home}\\AppData\\a.txt {} {:?} \\\\?\\{home}\\AppData\\b ZELMIR~1 zelmira on {COMPUTER} at {ELSEWHERE} \
         {} from 203.0.113.77 2001:db8::4d2 {mac} {sid} zq@mail.example.com hid#vid_054c&pid_0ce6#8&77aa55cc&0#x KEPT-2",
        home.replace('\\', "/"),
        home,
        home.replace(' ', "%20").replace('\\', "%5C"),
    )
}

fn assert_clean(what: &str, text: &[u8]) {
    let lower = String::from_utf8_lossy(text).to_lowercase();
    for secret in [
        "zelmir", "quintavalle", "torre-zq81", "zq81", "quaranta", "vecchi", "203.0.113", "2001:db8", "0a:1b", "1111111111", "zq@",
        "77aa55cc",
    ] {
        assert!(!lower.contains(secret), "{what}: `{secret}` is in\n{lower}");
    }
    let wide: Vec<u8> = "elmira".encode_utf16().flat_map(u16::to_le_bytes).collect();
    assert!(!text.windows(wide.len()).any(|w| w == wide), "{what}: the name is in it as UTF-16");
}

struct Place {
    _tmp: tempfile::TempDir,
    home: PathBuf,
    logs: PathBuf,
}

fn place() -> Place {
    let tmp = tempfile::tempdir().unwrap();
    let home = tmp.path().join("Users").join(NAME);
    let logs = tmp.path().join("logs");
    std::fs::create_dir_all(home.join("AppData").join("Local")).unwrap();
    std::fs::create_dir_all(&logs).unwrap();
    Place { _tmp: tmp, home, logs }
}

fn with_fake_machine(mut command: Command, place: &Place) -> Command {
    for (name, _) in std::env::vars_os().filter(|(n, _)| n.to_string_lossy().starts_with("ENGINEHOOK_")) {
        command.env_remove(name);
    }
    command
        // An inherited filter can suppress the info events this fixture checks.
        .env_remove("RUST_LOG")
        .current_dir(&place.logs)
        .env("USERPROFILE", &place.home)
        .env("LOCALAPPDATA", place.home.join("AppData").join("Local"));
    command
}

/// Runs `test` of this file again as a child, with its log in `logs/run.log`.
fn child(test: &str, place: &Place) -> Output {
    let mut command = Command::new(std::env::current_exe().unwrap());
    command.args(["--exact", test, "--nocapture"]);
    let mut command = with_fake_machine(command, place);
    command.env(CHILD, "1").env("ENGINEHOOK_LOG_FILE", place.logs.join("run.log"));
    command.output().unwrap()
}

fn in_child() -> bool {
    std::env::var_os(CHILD).is_some()
}

/// Checks everything the child left: both streams and every file in `logs`.
/// Each name in `expected` must be a file in it that says `KEPT-1`.
fn check(place: &Place, out: &Output, expected: &[&str]) {
    assert_clean("stdout", &out.stdout);
    assert_clean("stderr", &out.stderr);
    for entry in std::fs::read_dir(&place.logs).unwrap().flatten() {
        assert_clean(&entry.file_name().to_string_lossy(), &std::fs::read(entry.path()).unwrap());
    }
    for name in expected {
        let text = String::from_utf8_lossy(&std::fs::read(place.logs.join(name)).unwrap()).into_owned();
        assert!(text.contains("KEPT-1") && text.contains("KEPT-2") && text.contains("<user>"), "{name}:\n{text}");
    }
}

/// The setup `main` does, and the fake home. The computer's name comes from
/// the system, so a fake one is told to the filter the way the host tells the
/// real one; `the_names_the_system_tells` checks that the host does.
fn start() -> PathBuf {
    enginehook_host::privacy::start();
    privacy::learn(|known| known.computer(COMPUTER));
    enginehook_host::privacy::panics();
    enginehook_host::logging::init("info");
    enginehook_contract::sink::set_urgent(enginehook_host::logging::write_now);
    PathBuf::from(std::env::var_os("USERPROFILE").unwrap())
}

#[test]
fn lines_and_reports() {
    if !in_child() {
        let place = place();
        let out = child("lines_and_reports", &place);
        assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
        check(&place, &out, &["run.log", "crashes.log", "report.txt", "lines.txt"]);
        let log = std::fs::read_to_string(place.logs.join("run.log")).unwrap();
        for sink in ["by tracing", "by elog", "by the title", "by write_now", "detail by the backend", "by the book"] {
            assert!(log.contains(sink), "{sink} is not in the log:\n{log}");
        }
        for (stream, sink) in [(&out.stdout, "by println"), (&out.stdout, "by print "), (&out.stderr, "by eprintln"), (&out.stderr, "by log_crash")] {
            assert!(String::from_utf8_lossy(stream).contains(sink), "{sink}");
        }
        for line in ["path=\"<user>/gone.rpf\" error=2", "path=\"<path>/nota.txt\" error=2"] {
            assert!(log.contains(line), "{line} is not in the log:\n{log}");
        }
        // The same line reads the same in every sink.
        assert!(log.contains("KEPT-1 <user>/AppData/a.txt "), "{log}");
        return;
    }
    let home = start();
    let text = everything(&home);
    tracing::info!(path = %home.display(), "by tracing {text}");
    use enginehook_contract::open_failures::{Asked, Code, failed};
    for path in [home.join("gone.rpf").display().to_string(), ELSEWHERE.to_owned()] {
        failed("CreateFileW", Asked::Open, &path, Code::Win32(2));
    }
    enginehook_contract::elog!(boot, warn, items = ?[&text], "by elog {text}");
    enginehook_loader::note_title_output(&text);
    tracing::info!(target: "title", "by the title {text}");
    let wide: Vec<u8> = text.encode_utf16().flat_map(u16::to_le_bytes).collect();
    tracing::info!(target: "title", "by the title, wide {}", String::from_utf8_lossy(&wide));
    enginehook_contract::println!("by println {text}");
    enginehook_contract::print!("by print {text}\n");
    enginehook_contract::eprintln!("by eprintln {text}");
    enginehook_contract::eprint!("by eprint {text}\n");
    enginehook_host::logging::write_now(&format!("by write_now {text}\nand {text}\n"));
    enginehook_contract::sink::set_host_detail(|out| {
        out.push_str("detail by the backend ");
        out.push_str(&everything(&PathBuf::from(std::env::var_os("USERPROFILE").unwrap())));
        out.push('\n');
    });
    enginehook_contract::sink::set_memory_report(|_, out| {
        out.push_str("by the book ");
        out.push_str(&everything(&PathBuf::from(std::env::var_os("USERPROFILE").unwrap())));
        out.push('\n');
    });
    enginehook_contract::sink::urgent_stop(&format!("STRICT STOP seam=test refusal=test path={text}"));
    enginehook_loader::log_crashes_to("crashes.log".into(), "play");
    enginehook_loader::log_crash(&format!("by log_crash {text}"));
    privacy::write_file("report.txt", &text).unwrap();
    let mut lines = privacy::Lines::new(std::fs::File::create("lines.txt").unwrap());
    for piece in text.as_bytes().chunks(5) {
        lines.write_all(piece).unwrap();
        lines.flush().unwrap();
    }
    drop(lines);
    enginehook_host::logging::flush(std::time::Duration::from_secs(5));
}

#[test]
fn a_panic_of_several_lines() {
    if !in_child() {
        let place = place();
        let out = child("a_panic_of_several_lines", &place);
        assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
        check(&place, &out, &["run.log", "crashes.log"]);
        let err = String::from_utf8_lossy(&out.stderr).into_owned();
        assert!(err.contains("before the run") && err.contains("second line") && err.contains("enginehook PANIC"), "{err}");
        return;
    }
    let home = start();
    let raise = |lead: &str| {
        let message = format!("{lead}\nsecond line {}\nthird", everything(&home));
        let thread = std::thread::Builder::new().name(format!("{NAME} worker"));
        let _ = thread.spawn(move || std::panic::panic_any(message)).unwrap().join();
    };
    // The hook of a command that runs no title, then the one of a run.
    let message = format!("before the run\n{}", everything(&home));
    let _ = std::panic::catch_unwind(move || panic!("{message}"));
    enginehook_seam::panic::install();
    enginehook_loader::log_crashes_to("crashes.log".into(), "play");
    raise("in the run");
}

#[test]
fn a_strict_stop() {
    if !in_child() {
        let place = place();
        let out = child("a_strict_stop", &place);
        assert!(!out.status.success());
        check(&place, &out, &["run.log"]);
        let log = std::fs::read_to_string(place.logs.join("run.log")).unwrap();
        assert!(log.contains("STRICT STOP seam=test/privacy refusal=test-privacy") && log.contains("STRICT STOP backtrace"), "{log}");
        return;
    }
    let home = start();
    enginehook_seam::panic::install();
    use enginehook_contract::refusal::{Refusal, Value, stop_with};
    let text: &'static str = Box::leak(everything(&home).into_boxed_str());
    stop_with("test/privacy", Refusal::new("test-privacy"), &[("path", Value::Name(text))]);
}

#[test]
fn a_crash() {
    if !in_child() {
        let place = place();
        let out = child("a_crash", &place);
        assert!(!out.status.success());
        check(&place, &out, &["run.log", "crashes.log"]);
        let log = std::fs::read_to_string(place.logs.join("crashes.log")).unwrap();
        assert!(log.contains("unhandled exception 0xc0000005") && log.contains("title said: "), "{log}");
        return;
    }
    let home = start();
    // SAFETY: only keeps Windows' own error dialog away from this child.
    unsafe { windows_sys::Win32::System::Diagnostics::Debug::SetErrorMode(3) };
    enginehook_loader::log_crashes_to("crashes.log".into(), "play");
    enginehook_loader::report_crashes();
    enginehook_loader::note_title_output(&everything(&home));
    // SAFETY: the crash is the test.
    unsafe { std::ptr::without_provenance_mut::<u32>(8).write_volatile(1) };
}

/// The real user and computer names, asked of the system by its own tools,
/// are taken out by the program with no help from this test. A failure does
/// not show them.
#[test]
fn the_names_the_system_tells() {
    let ask = |tool: &str| {
        let out = Command::new(tool).output().unwrap();
        String::from_utf8_lossy(&out.stdout).trim().to_owned()
    };
    let (user, computer) = (ask("whoami"), ask("hostname"));
    let user = user.rsplit('\\').next().unwrap();
    assert!(!user.is_empty() && !computer.is_empty());
    let place = place();
    // `user=` and `computer=`: replaced there even if it is an ordinary word.
    // The argument is one too many, so the program repeats it in its error.
    let extra = format!("user={user} computer={computer} end");
    let mut command = with_fake_machine(Command::new(env!("CARGO_BIN_EXE_vint-native")), &place);
    let out = command.args(["play", "a.exe", &extra]).stdin(std::process::Stdio::null()).output().unwrap();
    let text = String::from_utf8_lossy(&[out.stdout, out.stderr].concat()).into_owned();
    assert!(text.contains("user=<user> computer=<pc> end"), "a name the system tells is not replaced");
}

/// The program itself, where it fails before any device or title: a missing
/// title, a missing file, a wrong argument, its own settings.
#[test]
fn the_program() {
    let place = place();
    let missing = place.home.join("Giochi di Zelmira").join("gioco").join("game.exe");
    let missing = missing.to_str().unwrap();
    let runs: [(&[&str], &str); 6] = [
        (&["config"], "cache_dir   : <cache>"),
        (&["play", missing], "no <user>/game.exe"),
        (&["play", ELSEWHERE], "no <path>/nota.txt"),
        (&["inspect", missing], "<user>/game.exe"),
        (&["run", missing], "<user>/game.exe"),
        (&["play", "--da", ELSEWHERE], "--da"),
    ];
    // Where the test's program is, a cargo folder, it wants one named.
    let data = place.home.join("Giochi di Zelmira").join("data");
    for (args, says) in runs {
        let mut command = with_fake_machine(Command::new(env!("CARGO_BIN_EXE_vint-native")), &place);
        let out = command.env("ENGINEHOOK_HOME", &data).args(args).stdin(std::process::Stdio::null()).output().unwrap();
        assert_clean(says, &out.stdout);
        assert_clean(says, &out.stderr);
        let text = [out.stdout, out.stderr].concat();
        let text = String::from_utf8_lossy(&text);
        assert!(text.contains(says), "{says} is not in\n{text}");
    }
    let logs = data.join("logs");
    let mut seen = 0;
    for entry in std::fs::read_dir(&logs).unwrap().flatten() {
        let text = std::fs::read(entry.path()).unwrap();
        assert_clean("a play log", &text);
        seen += usize::from(String::from_utf8_lossy(&text).contains("Error preparing to play: no <"));
    }
    assert!(seen >= 2, "the failed starts left their logs");
}

/// Files that write past the filter, and why each may. A path here ends the
/// file's path; a folder ends with `/`.
const UNFILTERED: &[(&str, &str)] = &[
    // The filter and the writers it stands in front of.
    ("contract/src/privacy.rs", "the filter's own writers"),
    ("contract/src/sink.rs", "scrubs the text it writes"),
    ("host/src/logging.rs", "the log's two writers, both behind the filter"),
    ("host/src/privacy.rs", "the panic hook before a run; prints through the filter"),
    ("loader/src/report/crash.rs", "scrubs the record; the stack-overflow line is fixed text and an address"),
    ("seam/src/panic.rs", "writes through sink::urgent"),
    ("app/src/measure/counters_dump.rs", "counter names and numbers; chains the panic hook"),
    // Text of fixed names and numbers.
    ("app/src/measure/lock_report.rs", "static lock names and numbers"),
    ("app/src/measure/thread_profile/categories.rs", "fixed category names and numbers"),
    ("app/src/measure/thread_profile/commit_pass.rs", "fixed headers; the rows are scrubbed"),
    ("app/src/prewarm.rs", "only flushes stdout"),
    // VINT, 2026-12-30. Fixed event and stage IDs, counters and two filtered strings.
    ("app/src/supervision.rs", "message and log name go through privacy::scrub before JSON quoting"),
    ("app/src/measure/thread_profile/mem_pass.rs", "fixed names and numbers"),
    ("loader/src/report/sampler/roles.rs", "a fixed header; the rows are scrubbed"),
    ("d3d12/src/measure/gpu_time/", "pass and shader ids and numbers"),
    ("d3d12/src/present/screen_watch.rs", "sizes, counts and process numbers, no names of programs"),
    ("d3d12/src/present/frame_log.rs", "scrubbed header followed by frame counters"),
    ("adapter/src/descriptors/arena_census.rs", "fixed names and numbers"),
    ("d3d12/src/machine/memory/memory_detail.rs", "a fixed header; the rows are scrubbed"),
    ("d3d12/src/resource/alloc/trace.rs", "binary records of numbers"),
    ("d3d12/src/resource/alloc/made_log.rs", "fixed names, numbers and addresses of the title's calls"),
    ("d3d12/src/machine/memory/target_log.rs", "a fixed header; the rows go through memory_detail.rs"),
    ("telemetry/src/stall/watch.rs", "the file is behind privacy::Lines"),
    ("app/src/measure/thread_profile/system.rs", "the file is behind privacy::Lines"),
    ("telemetry/src/frame_cpu.rs", "numbers"),
    ("test-card/src/barrier.rs", "test programs only, never in the product; a fixed text and the test's name"),
    ("telemetry/src/frame_times.rs", "numbers"),
    ("telemetry/src/reload.rs", "numbers"),
    ("telemetry/src/ab.rs", "the trial's fixed name and numbers"),
    ("adapter/src/title_counts/budgets.rs", "numbers"),
    ("adapter/src/record_phases/", "fixed names and numbers"),
    ("adapter/src/rt_gather/measure/mod.rs", "fixed names, counts and addresses of the title's records"),
    ("adapter/src/first_list/inputs.rs", "fixed names, counts and numbers"),
    ("d3d12/src/machine/memory/target_use.rs", "numbers"),
    ("d3d12/src/measure/buffer_readers.rs", "fixed names and numbers"),
    ("d3d12/src/descriptor/shared_census.rs", "fixed names and numbers"),
    ("telemetry/src/report.rs", "static counter names and numbers"),
    // The program's own stores, read back by it.
    ("adapter/src/dstorage/", "converted assets and their stamps: hashes and paths below the game's folder"),
    ("cache/src/", "the binary stores"),
    ("contract/src/durable.rs", "the one writer of state files: each caller is listed"),
    ("d3d12/src/driver_cache.rs", "the program's own cache names"),
    ("d3d12/src/measure/sync_trace.rs", "queues, labels and call names with numbers, on request in a telemetry build"),
    ("d3d12/src/pipeline.rs", "a binary root signature, named by its hash"),
    ("d3d12/src/pipeline/", "pipeline lists, markers and the first-use tables: hashes, times and counts"),
    ("d3d12/src/console/device/pipeline_probe.rs", "shader bytes, named by hash"),
    ("d3d12/src/present/probe.rs", "shader bytes, named by hash"),
    ("d3d12/src/measure/capture/file.rs", "a shader's inputs; its summary has ids and sizes"),
    ("app/src/shader.rs", "shader bytes, named by hash, into the folder asked for"),
    ("loader/src/load/publish.rs", "the title image's own file"),
    ("loader/src/save_capture.rs", "diagnostics build: the save itself, on request"),
    // Settings and saves: they hold the real values because they are read back.
    ("host/src/data_folder.rs", "an empty file that tests the folder"),
    ("app/src/saves.rs", "exclusive handle on vint-saves.lock during shared Play, no data written"),
    ("settings/src/file.rs", "the settings, read back"),
    ("host/src/config_file.rs", "enginehook.toml: the folders the player chose, read back"),
    ("app/src/launcher/pads.rs", "the controller options, read back"),
    ("keys/src/bindings.rs", "the keys file: action and key names, read back"),
    ("app/src/launcher/window.rs", "the folder shown in the launcher's own field"),
    ("app/src/launcher/mod.rs", "an error shown to the player on the screen"),
    ("app/src/processor.rs", "a fixed sentence"),
    ("saves/src/store.rs", "saves"),
    ("saves/src/copies.rs", "copies of saves; this program's version, read back"),
    ("mods/src/held.rs", "the ids of the mods of the last start, read back"),
    ("mods/src/order.rs", "the player's order of the mods, read back"),
    // Not text.
    ("contract/src/screen.rs", "the stall picture"),
    ("saves/src/photos.rs", "the phone's pictures"),
    ("mods/src/zip.rs", "a mod's own files, unpacked"),
    ("hle/src/modules/audio/", "sound"),
    ("hle/src/modules/gameinput/padtape.rs", "recorded pad input"),
    // Windows, not files.
    ("hle/src/modules/kernel/process.rs", "receives the title's debug text and logs it"),
    ("hle/src/modules/xgameui.rs", "the title's own error dialog"),
];

/// A writer of text that does not go through the filter needs a line in
/// [`UNFILTERED`]; a line without a writer goes.
#[test]
fn every_other_writer_is_listed_with_its_reason() {
    const RAW: [&str; 17] = [
        "File::create_new(",
        "fs::write(", "File::create(", "OpenOptions::new(", "io::stderr(", "io::stdout(", "std::print", "std::eprint", "set_hook(",
        "MessageBoxW(", "MessageBoxA(", "SetWindowTextW(", "OutputDebugStringW(", "MiniDumpWriteDump(", "dbg!(",
        "durable::save(", "durable::replace(",
    ];
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let crates = std::fs::read_dir(root.join("crates")).unwrap().flatten().map(|e| e.path());
    let mut used = vec![false; UNFILTERED.len()];
    let mut bad = Vec::new();
    for dir in crates.chain([root.join("apps/enginehook")]) {
        let name = dir.file_name().unwrap().to_string_lossy().into_owned();
        let name = if name == "enginehook" { "app" } else { name.trim_start_matches("enginehook-") }.to_owned();
        // The crate's `println!` and `eprintln!` are the filtered ones.
        let filtered = ["lib.rs", "main.rs"].iter().any(|file| {
            std::fs::read_to_string(dir.join("src").join(file)).is_ok_and(|text| text.contains("#[macro_use(print"))
        });
        for entry in walkdir::WalkDir::new(dir.join("src")).into_iter().flatten() {
            let path = entry.path().strip_prefix(&dir).unwrap().to_string_lossy().replace('\\', "/");
            let file = entry.file_name().to_string_lossy();
            let test = path.contains("/tests/") || path.contains("_tests/") || file.contains("tests") || file.starts_with("test_");
            if !file.ends_with(".rs") || test {
                continue;
            }
            let text = std::fs::read_to_string(entry.path()).unwrap().replace("\r\n", "\n");
            // Without its test modules: one in its own file is a single line,
            // one written here goes to the closing brace at the margin.
            let mut parts = text.split("#[cfg(test)]\nmod ");
            let mut text = parts.next().unwrap_or_default().to_owned();
            for part in parts {
                let end = if part.lines().next().is_some_and(|l| l.ends_with(';')) { "\n" } else { "\n}\n" };
                text.push_str(part.split_once(end).map_or("", |(_, rest)| rest));
            }
            let code = text.lines().filter(|l| !l.trim_start().starts_with("//"));
            let hits: Vec<&str> = code
                .filter(|l| {
                    let print = !filtered && ["println!(", "print!("].iter().any(|p| l.contains(p));
                    (print && !l.contains("enginehook_contract::")) || (RAW.iter().any(|raw| l.contains(raw)) && !l.contains("privacy::"))
                })
                .collect();
            if hits.is_empty() {
                continue;
            }
            let full = format!("{name}/{path}");
            match UNFILTERED.iter().position(|(at, _)| full == *at || (at.ends_with('/') && full.starts_with(at))) {
                Some(at) => used[at] = true,
                None => bad.push(format!("{full}: {}", hits[0].trim())),
            }
        }
    }
    assert!(bad.is_empty(), "writers past the privacy filter (docs/debugging.md, \"Tokens in the logs\"):\n{}", bad.join("\n"));
    let unused: Vec<&str> = UNFILTERED.iter().zip(&used).filter(|(_, used)| !**used).map(|((at, _), _)| *at).collect();
    assert!(unused.is_empty(), "listed, but they write nothing: {unused:?}");
}
