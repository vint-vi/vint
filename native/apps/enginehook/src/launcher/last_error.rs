//! The line of a game's log that says why it ended, for the launcher's
//! window. A stop's own line first, then a panic, then a refused start; the
//! report lines around them (`STRICT STOP book`, backtraces) and errors that
//! were only logged do not count unless there is nothing else.

use enginehook_adapter::dstorage::piece_store::convert::DAMAGED;

/// The last such line, without its time, number and tag. A conversion without
/// room for its files, or with a damaged file of the game, says so in plain words
/// just before it stops.
pub(super) fn last_error(log: &str) -> Option<String> {
    if let Some(at) = [crate::convert::NO_ROOM, DAMAGED].iter().find_map(|plain| log.rfind(plain)) {
        return log[at..].lines().next().map(|l| l.trim_end().to_owned());
    }
    let ends: [fn(&str) -> bool; 5] = [
        |l| l.contains("STRICT STOP seam="),
        |l| l.contains("enginehook PANIC thread="),
        |l| l.starts_with("Error preparing to play:") || l.contains(" Error: ") || l.starts_with("Error: "),
        |l| l.contains(" [crash] "),
        |l| l.contains(" ERROR "),
    ];
    // A crash report starts with what happened; its last lines are a stack.
    let first = |is: fn(&str) -> bool| log.lines().find(|l| is(l));
    let last = |is: fn(&str) -> bool| log.lines().rev().find(|l| is(l));
    let line = ends.iter().enumerate().find_map(|(i, is)| if i == 3 { first(*is) } else { last(*is) })?;
    Some(without_stamp(line).to_owned())
}

/// `   23.134 #000157 [stop] text` is `text`.
fn without_stamp(line: &str) -> &str {
    let line = line.trim();
    let rest = match line.split_once(" #") {
        Some((time, rest)) if time.trim().parse::<f64>().is_ok() => rest.split_once(' ').map_or(rest, |(_, text)| text.trim_start()),
        _ => line,
    };
    ["[stop] ", "[crash] "].iter().find_map(|tag| rest.strip_prefix(tag)).unwrap_or(rest).trim()
}

const NO_RAY_TRACING: &str = "The graphics card or its driver does not do ray tracing, which the game needs. Update the driver; a card without ray tracing cannot run it.";
const NOT_AMD: &str = "This is the program for AMD cards and the graphics card in use is not one. On an NVIDIA card use the NVIDIA program.";

/// The stops that a PC's setup or its disk causes, by their refusal name, with
/// what to do in plain words. Every other stop is ours to fix and stays as its
/// line.
const SETUP: [(&str, &str); 12] = [
    ("gpu-upload-required", "Resizable BAR is off or missing: turn it on in the PC's firmware (with \"Above 4G decoding\") and update the graphics driver. Before Windows 11 24H2, also turn on Developer Mode in Windows."),
    ("standard-device-not-amd", NOT_AMD),
    ("ags-device-not-amd", NOT_AMD),
    ("nvidia-device-not-nvidia", "This is the program for NVIDIA cards and the graphics card in use is not one. On an AMD card use the AMD program."),
    ("no-adapter", "No graphics card that can run the game was found. Update the graphics driver."),
    ("feature-level-below", "The graphics card is too old for the game, or its driver is. Update the driver."),
    ("device-binding-tier", "The graphics card is too old for the game, or its driver is. Update the driver."),
    ("raytracing-device", NO_RAY_TRACING),
    ("raytracing-tier", NO_RAY_TRACING),
    ("xdxr-raytracing-tier", NO_RAY_TRACING),
    ("budget-below-margin", "The graphics card has too little video memory free for the game. Close the other programs that use it."),
    // Both files DirectStorage reads are converted ones. A store that is there
    // whole is not looked into again: preparing again repairs nothing, without
    // its folder it is converted anew. The stop's line names the file.
    ("storage-request-failed", "A converted game file could not be read or unpacked. Check the disk of the cache folder. If it is fine, delete the folder of the file the log names: the next start converts it again."),
];

/// What to do about the stop `line` names, when the PC's setup causes it. The
/// stop of a preparation that ended in its own process holds that process's
/// stop as its cause: both names count.
pub(super) fn setup_words(line: &str) -> Option<&'static str> {
    let names = line.strip_prefix("STRICT STOP seam=")?.split(" refusal=").skip(1);
    names
        .filter_map(|rest| rest.split([' ', '"']).next())
        .find_map(|name| SETUP.iter().find(|(stop, _)| *stop == name).map(|(_, words)| *words))
}

/// A process's end code as people look it up: small ones as numbers, a
/// Windows status in hexadecimal.
pub(super) fn code_text(code: Option<i32>) -> String {
    match code {
        Some(code) if code < 0 => format!("0x{:08X}", code as u32),
        Some(code) => code.to_string(),
        None => "unknown".to_owned(),
    }
}

#[cfg(test)]
mod tests {
    use super::{code_text, last_error, setup_words};

    const STOP: &str = "    1.000 #000001  WARN [boot] enginehook: slow\n   12.890 #000099 ERROR [boot] enginehook_d3d12: logged, not stopped\n   23.020 #000100 [stop] STRICT STOP seam=watchdog refusal=no-progress s=20 at=crates/a.rs:7\n   23.020 #000101 [stop] STRICT STOP start flavour=standard\n   23.020 #000149 [stop] STRICT STOP book summary: 0 live\n   23.134 #000157 [stop] STRICT STOP backtrace thread=enginehook-watchdog at=crates/a.rs:7\n   23.134 #000190 [stop] STRICT STOP stores shaders=done assets-list=done\n";

    #[test]
    fn a_stop_is_its_own_line_not_its_report() {
        assert_eq!(last_error(STOP).unwrap(), "STRICT STOP seam=watchdog refusal=no-progress s=20 at=crates/a.rs:7");
        let two = format!("{STOP}   24.000 #000191 [stop] STRICT STOP seam=second refusal=later\n");
        assert_eq!(last_error(&two).unwrap(), "STRICT STOP seam=second refusal=later");
    }

    #[test]
    fn a_panic_a_refused_start_and_a_crash_are_found() {
        let panic = "    2.0 #000003 [crash] enginehook PANIC thread=main at=a.rs:1 payload=boom\n    2.0 #000004 [crash]   0: frame\n";
        assert_eq!(last_error(panic).unwrap(), "enginehook PANIC thread=main at=a.rs:1 payload=boom");
        let start = "# version=2.0.0\nError preparing to play: no game_scarlett_master.exe in the game folder\n";
        assert_eq!(last_error(start).unwrap(), "Error preparing to play: no game_scarlett_master.exe in the game folder");
        let run = "    0.900 #000004  INFO [boot] a: b\n    1.000 #000005 Error: 2 of the game's archives are not there\n";
        assert_eq!(last_error(run).unwrap(), "Error: 2 of the game's archives are not there");
        let crash = "    2.0 #000003 [crash] exception 0xC0000005 at title+0x10\n    2.0 #000004 [crash]   #1 title+0x20\n";
        assert_eq!(last_error(crash).unwrap(), "exception 0xC0000005 at title+0x10");
    }

    #[test]
    fn a_logged_error_is_the_last_resort_and_a_clean_log_has_none() {
        assert_eq!(last_error("   12.890 #000099 ERROR [boot] enginehook_d3d12: lost\n").unwrap(), "ERROR [boot] enginehook_d3d12: lost");
        assert_eq!(last_error("    1.000 #000001  INFO [boot] a: fine\n"), None);
        assert_eq!(last_error(""), None);
        let full = format!("    9.000 #000050  INFO [boot] enginehook: preparation: pieces         {} it has 3.0 GB free.\n{STOP}", crate::convert::NO_ROOM);
        assert_eq!(last_error(&full).unwrap(), "Not enough disk space: it has 3.0 GB free.");
        let broken = format!("    1.600 #000014 ERROR [io] enginehook_adapter::dstorage: {} a.rpf. Copy it again.\n    1.609 #000015 Error: prewarm: pieces: dstorage-inflate-failed\n", super::DAMAGED);
        assert_eq!(last_error(&broken).unwrap(), "A file of the game is damaged: a.rpf. Copy it again.");
    }

    #[test]
    fn a_stop_of_the_pcs_setup_says_what_to_do() {
        let words = setup_words("STRICT STOP seam=device refusal=gpu-upload-required at=crates/a.rs:7").unwrap();
        assert!(words.starts_with("Resizable BAR is off"));
        assert!(setup_words("STRICT STOP seam=device refusal=nvidia-device-not-nvidia").unwrap().contains("AMD program"));
        assert_eq!(setup_words("STRICT STOP seam=watchdog refusal=no-progress s=20 at=crates/a.rs:7"), None, "ours to fix");
        assert_eq!(setup_words("STRICT STOP seam=a refusal=raytracing-tier-of-ours"), None, "the whole name");
        assert_eq!(setup_words("Error: refusal=gpu-upload-required"), None, "only a stop's own line");
        let child = "STRICT STOP seam=prepare/child refusal=prepare-child-failed cause=\"STRICT STOP seam=create/device refusal=gpu-upload-required at=crates/a.rs:7\" at=crates/a.rs:9";
        assert!(setup_words(child).unwrap().starts_with("Resizable BAR is off"), "the preparation's own stop");
    }

    #[test]
    fn a_converted_file_that_cannot_be_read_says_disk_first_and_what_repairs_it() {
        let name = enginehook_d3d12::storage::REQUEST_FAILED.name();
        let line = format!(r"STRICT STOP seam=d3d12/storage refusal={name} queue=buffers hresult=0x89240008 value=7 batch_loads=1 file=D:\cache\enginehook\pieces\store.data offset=0x0 at=crates/a.rs:7");
        let words = setup_words(&line).unwrap();
        assert!(words.contains("Check the disk") && words.contains("delete the folder"), "{words}");
    }

    #[test]
    fn end_codes_read_as_people_search_them() {
        assert_eq!(code_text(Some(1)), "1");
        assert_eq!(code_text(Some(0xC000_0409_u32 as i32)), "0xC0000409");
        assert_eq!(code_text(None), "unknown");
    }
}
