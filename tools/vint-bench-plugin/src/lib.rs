//! The menyoo-dx12 plugin `menyooStuff\plugins\vint_bench.dll` runs scripts
//! for VINT's `bench\run_bench.py` without requiring focus, a menu or keys.
//!
//! Every quarter second (on menyoo's main-thread tick) it looks for
//! `logs\bench-go.txt` under the working folder (VINT's install folder).
//! The first line names a menyoo script (`.ms`). While a script runs, the
//! next request stays on disk. The plugin publishes `logs\bench-started.txt`
//! before dispatch and `logs\bench-done.txt` after the final step, including
//! a trailing wait. Both contain Unix milliseconds. Failures and cancellation
//! write `error <reason>` to the done file. See `logs\bench-plugin.log`.
//!
//! The script language is menyoo's own (its Scripts & Macros runner, 3.1.0),
//! for the commands its plugin interface offers: `notify`, `wait`/`sleep`
//! (real time, 10 to 60000 ms), `teleport`/`tp x y z`, `set_weather id
//! [on|lock_on]`, `set_time h m [s]` (or `h:m[:s]`), `set_time_scale`,
//! `repeat N` .. `end` (100 repeats per block, 8 levels, 4096 expanded steps).
//! The bench sets `god_mode` and `never_wanted` with menyoo's startup preset.
//! The plugin skips unsupported commands and logs each distinct line once.
//!
//! The interface (menyoo-plugin-sdk, API version 2) is written out below from
//! its published layout; nothing of menyoo's is linked.

use std::collections::HashSet;
use std::ffi::{c_char, CStr, CString};
use std::fs;
use std::io::{self, Write};
use std::panic::{catch_unwind, AssertUnwindSafe};
use std::path::Path;
use std::sync::atomic::{AtomicPtr, Ordering};
use std::sync::{Arc, LazyLock, Mutex};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

/// menyoo-plugin-sdk `MenyooPluginInfo`.
#[repr(C)]
pub struct Info {
    api_version: u32,
    name: *const c_char,
    version: *const c_char,
    author: *const c_char,
    description: *const c_char,
}

type Unused = usize;

/// menyoo-plugin-sdk `MenyooPluginApi` (v1 fields, then the v2 ones). Only
/// the entries used are typed; the rest keep their places as pointers.
#[repr(C)]
pub struct Api {
    api_version: u32,
    struct_size: u32,
    log: extern "C" fn(level: u32, msg: *const c_char),
    notify: extern "C" fn(title: *const c_char, subtitle: *const c_char, body: *const c_char),
    game_base: Unused,
    lookup_rva: Unused,
    safe_read: Unused,
    safe_write: Unused,
    local_ped: Unused,
    current_vehicle: Unused,
    get_player_pos: Unused,
    teleport_player: extern "C" fn(x: f32, y: f32, z: f32) -> bool,
    register_submenu: Unused,
    add_action: Unused,
    add_toggle: Unused,
    add_slider: Unused,
    // v2
    register_child_submenu: Unused,
    spawn_vehicle: Unused,
    spawn_ped: Unused,
    give_item: Unused,
    equip_wardrobe_item: Unused,
    set_weather: extern "C" fn(weather_id: i32, lock: bool) -> bool,
    set_time: extern "C" fn(hour: i32, minute: i32, second: i32) -> bool,
    set_time_scale: extern "C" fn(scale: f32) -> bool,
    draw_overlay_rect: Unused,
    draw_overlay_text: Unused,
}

static API: AtomicPtr<Api> = AtomicPtr::new(std::ptr::null_mut());

fn api() -> Option<&'static Api> {
    // SAFETY: menyoo's table is a static that outlives the plugin.
    unsafe { API.load(Ordering::Acquire).as_ref() }
}

#[derive(Clone, Debug, PartialEq)]
enum Step {
    Notify(Arc<CStr>, Arc<CStr>),
    Wait(u64),
    Teleport([f32; 3]),
    Weather(i32, bool),
    Time(i32, i32, i32),
    TimeScale(f32),
    Skip(Arc<str>),
}

const LOGS: &str = "logs";
const STARTED: &str = "bench-started.txt";
const DONE: &str = "bench-done.txt";

fn unix_ms() -> u128 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_millis())
}

struct Logs<'a>(&'a Path);

impl Logs<'_> {
    fn say(&self, msg: &str) {
        self.say_to(api(), msg);
    }

    fn say_to(&self, table: Option<&Api>, msg: &str) {
        if let Ok(mut file) = fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(self.0.join("bench-plugin.log"))
        {
            let _ = writeln!(file, "{} {msg}", unix_ms());
        }
        if let Some(api) = table {
            if let Ok(c) = CString::new(format!("vint bench: {msg}")) {
                (api.log)(0, c.as_ptr());
            }
        }
    }

    /// Publish whole markers so the driver never sees a partial timestamp.
    fn publish(&self, name: &str, text: &str) -> io::Result<()> {
        let path = self.0.join(name);
        let tmp = path.with_extension("tmp");
        fs::write(&tmp, text)?;
        if let Err(error) = fs::rename(&tmp, &path) {
            let _ = fs::remove_file(&tmp);
            return Err(error);
        }
        Ok(())
    }

    fn finish(&self, result: &str) {
        if let Err(error) = self.publish(DONE, result) {
            self.say(&format!("could not write {DONE}: {error}"));
        }
    }

    fn poll(&self) -> Option<Run> {
        // Claim this request before reading. A new request published while
        // we read the first one must survive for the next idle poll.
        let request = self.0.join("bench-go.txt");
        if !request.is_file() {
            return None;
        }
        let claimed = self.0.join("bench-go.claimed");
        if let Err(error) = fs::rename(request, &claimed) {
            if error.kind() != io::ErrorKind::NotFound {
                self.say(&format!("could not claim bench-go.txt: {error}"));
            }
            return None;
        }
        match self.start(&claimed) {
            Ok(run) => Some(run),
            Err(error) => {
                self.say(&format!("not run: {error}"));
                self.finish(&format!("error {error}"));
                None
            }
        }
    }

    fn start(&self, claimed: &Path) -> Result<Run, String> {
        let request = fs::read_to_string(claimed);
        fs::remove_file(claimed).map_err(|e| format!("removing request: {e}"))?;
        for name in [DONE, STARTED] {
            if let Err(error) = fs::remove_file(self.0.join(name)) {
                if error.kind() != io::ErrorKind::NotFound {
                    return Err(format!("clearing {name}: {error}"));
                }
            }
        }
        let request = request.map_err(|e| format!("reading request: {e}"))?;
        let script = request
            .trim_start_matches('\u{feff}')
            .lines()
            .next()
            .unwrap_or_default()
            .trim();
        let source = fs::read_to_string(script).map_err(|e| format!("{script}: {e}"))?;
        let steps = parse(&source).map_err(|e| format!("{script}: {e}"))?;
        self.say(&format!("running {script}: {} steps", steps.len()));
        self.publish(STARTED, &unix_ms().to_string())
            .map_err(|e| format!("writing {STARTED}: {e}"))?;
        Ok(Run {
            steps: steps.into_iter(),
            resume: None,
        })
    }
}

const MAX_STEPS: usize = 4096;

fn parse(text: &str) -> Result<Vec<Step>, String> {
    let mut out = Vec::new();
    let mut repeats = Vec::new();
    for line in text.trim_start_matches('\u{feff}').lines().map(str::trim) {
        if line.is_empty() || line.starts_with('#') || line.starts_with("//") {
            continue;
        }
        let (cmd, rest) = line.split_once(char::is_whitespace).unwrap_or((line, ""));
        let rest = rest.trim();
        let skipping = matches!(repeats.last(), Some((0, _, _)));
        match cmd.to_ascii_lowercase().as_str() {
            "repeat" => {
                if repeats.len() == 8 {
                    return Err("repeat blocks nested more than 8 deep".into());
                }
                let count = if skipping {
                    0
                } else {
                    rest.parse::<usize>()
                        .map_err(|_| format!("`{line}`: no count"))?
                        .min(100)
                };
                repeats.push((count, out.len(), line));
            }
            "end" if rest.is_empty() => {
                let Some((count, start, _)) = repeats.pop() else {
                    return Err("`end` without `repeat`".into());
                };
                // Parse each body once. Even eight nested, empty repeat-100
                // blocks must finish on the main thread without 100^8 visits.
                let end = out.len();
                if start + (end - start) * count > MAX_STEPS {
                    return Err(format!("more than {MAX_STEPS} steps"));
                }
                if start != end {
                    for _ in 1..count {
                        out.extend_from_within(start..end);
                    }
                }
            }
            _ if skipping => continue,
            "end" => return Err(format!("`{line}`: unexpected arguments")),
            _ if out.len() == MAX_STEPS => return Err(format!("more than {MAX_STEPS} steps")),
            cmd => out.push(parse_step(cmd, rest, line)?),
        }
    }
    if let Some((_, _, line)) = repeats.last() {
        return Err(format!("`{line}`: no `end`"));
    }
    Ok(out)
}

fn parse_step(cmd: &str, rest: &str, line: &str) -> Result<Step, String> {
    let mut fields = rest
        .split(|c: char| c.is_whitespace() || c == ',' || c == ':')
        .filter(|w| !w.is_empty());
    let mut number = || {
        fields
            .next()
            .map(|word| {
                word.parse::<f32>()
                    .ok()
                    .filter(|v| v.is_finite())
                    .ok_or_else(|| format!("`{line}`: `{word}` is not a finite number"))
            })
            .transpose()
    };
    Ok(match cmd {
        "notify" => {
            let (title, body) = rest.split_once('|').unwrap_or(("vint bench", rest));
            Step::Notify(cstr(title.trim()), cstr(body.trim()))
        }
        "wait" | "sleep" => {
            let ms = number()?.ok_or_else(|| format!("`{line}`: no time"))?;
            Step::Wait((ms as u64).clamp(10, 60_000))
        }
        "teleport" | "tp" => {
            let mut xyz = [0.0; 3];
            for axis in &mut xyz {
                *axis = number()?
                    .filter(|v| v.abs() < 100_000.0)
                    .ok_or_else(|| format!("`{line}`: teleport needs x y z"))?;
            }
            Step::Teleport(xyz)
        }
        "set_weather" => {
            let mut words = rest.split_whitespace();
            let id = words
                .next()
                .and_then(|w| w.parse().ok())
                .ok_or_else(|| format!("`{line}`: no weather id"))?;
            let lock = words.next().is_some_and(|w| {
                matches!(
                    w.to_ascii_lowercase().as_str(),
                    "on" | "lock" | "lock_on" | "true" | "1"
                )
            });
            Step::Weather(id, lock)
        }
        "set_time" => {
            let (Some(hour), Some(minute)) = (number()?, number()?) else {
                return Err(format!("`{line}`: set_time needs hour and minute"));
            };
            Step::Time(
                hour as i32,
                minute as i32,
                number()?.unwrap_or_default() as i32,
            )
        }
        "set_time_scale" => Step::TimeScale(number()?.unwrap_or(1.0).clamp(0.1, 2.0)),
        _ => Step::Skip(line.into()),
    })
}

struct Run {
    steps: std::vec::IntoIter<Step>,
    resume: Option<Instant>,
}

#[derive(Default)]
struct State {
    looked: Option<Instant>,
    run: Option<Run>,
    said_skips: HashSet<Arc<str>>,
}

static STATE: LazyLock<Mutex<State>> = LazyLock::new(Mutex::default);
const LOOK_EVERY: Duration = Duration::from_millis(250);

impl State {
    fn cancel(&mut self, logs: &Logs<'_>) {
        if self.run.is_some() {
            logs.finish("error cancelled");
        }
        *self = Self::default();
    }

    fn tick(&mut self, logs: &Logs<'_>, clock: impl Fn() -> Instant) {
        let now = clock();
        if self.run.is_none() {
            if self
                .looked
                .is_some_and(|at| now.duration_since(at) < LOOK_EVERY)
            {
                return;
            }
            self.looked = Some(now);
            self.run = logs.poll();
        }
        let Some(run) = self.run.as_mut() else { return };
        if run.resume.is_some_and(|at| now < at) {
            return;
        }
        // Host callbacks can shut down the plugin. Recheck before each
        // dispatch, including completion after the last callback.
        while let Some(api) = api() {
            let Some(step) = run.steps.next() else {
                self.run = None;
                logs.finish(&unix_ms().to_string());
                logs.say("done");
                return;
            };
            let report = |action: std::fmt::Arguments<'_>, ok| {
                logs.say(&format!(
                    "{action}: {}",
                    if ok { "sent" } else { "REFUSED" }
                ));
            };
            match step {
                Step::Wait(ms) => {
                    // Script I/O and earlier callbacks do not count towards a wait.
                    run.resume = Some(clock() + Duration::from_millis(ms));
                    return;
                }
                Step::Notify(title, body) => {
                    (api.notify)(title.as_ptr(), c"".as_ptr(), body.as_ptr());
                }
                Step::Teleport([x, y, z]) => {
                    report(
                        format_args!("teleport {x} {y} {z}"),
                        (api.teleport_player)(x, y, z),
                    );
                }
                Step::Weather(id, lock) => {
                    report(
                        format_args!("weather {id} lock {lock}"),
                        (api.set_weather)(id, lock),
                    );
                }
                Step::Time(h, m, s) => {
                    report(
                        format_args!("time {h}:{m:02}:{s:02}"),
                        (api.set_time)(h, m, s),
                    );
                }
                Step::TimeScale(v) => {
                    report(format_args!("time scale {v}"), (api.set_time_scale)(v));
                }
                Step::Skip(line) => {
                    if self.said_skips.insert(Arc::clone(&line)) {
                        logs.say(&format!(
                            "skipped (not in menyoo's plugin interface): {line}"
                        ));
                    }
                }
            }
        }
        self.cancel(logs);
    }
}

fn cstr(s: &str) -> Arc<CStr> {
    CString::new(s.replace('\0', " "))
        .unwrap_or_default()
        .into()
}

/// # Safety
/// A non-null `api` must have a readable SDK header. A compatible table must
/// be static and contain valid callbacks. Non-null `info` must be writable.
#[no_mangle]
pub unsafe extern "C" fn menyoo_plugin_init(api: *const Api, info: *mut Info) -> i32 {
    catch_unwind(AssertUnwindSafe(|| {
        if api.is_null() {
            return 1;
        }
        // SAFETY: Only the header is guaranteed until we check the size.
        // Forming a reference to all of Api here would require a v2 table.
        let [version, size] = unsafe { api.cast::<[u32; 2]>().read() };
        if version < 2 || size < std::mem::size_of::<Api>() as u32 {
            return 2;
        }
        let logs = Logs(Path::new(LOGS));
        let Ok(mut state) = STATE.try_lock() else { return 3 };
        state.cancel(&logs);
        if !info.is_null() {
            // SAFETY: The caller provides space for one SDK info block.
            unsafe {
                info.write(Info {
                    api_version: 2,
                    name: c"vint bench".as_ptr(),
                    version: c"0.1.0".as_ptr(),
                    author: c"vint local".as_ptr(),
                    description: c"Runs vint's bench script when bench\\run_bench.py asks (logs\\bench-go.txt)".as_ptr(),
                });
            }
        }
        let _ = fs::create_dir_all(LOGS);
        API.store(api.cast_mut(), Ordering::Release);
        logs.say("loaded; waiting for logs\\bench-go.txt");
        0
    }))
    .unwrap_or(3)
}

#[no_mangle]
pub extern "C" fn menyoo_plugin_tick() {
    let _ = catch_unwind(|| {
        let Ok(mut state) = STATE.try_lock() else {
            return;
        };
        if api().is_some() {
            state.tick(&Logs(Path::new(LOGS)), Instant::now);
        }
    });
}

#[no_mangle]
pub extern "C" fn menyoo_plugin_shutdown() {
    let _ = catch_unwind(|| {
        let table = API.swap(std::ptr::null_mut(), Ordering::AcqRel);
        // SAFETY: Only a validated static SDK table can be published.
        let Some(table) = (unsafe { table.as_ref() }) else {
            return;
        };
        let logs = Logs(Path::new(LOGS));
        // A shutdown from inside a callback leaves cancellation to the tick
        // that owns the lock. Never wait for that same callback to return.
        if let Ok(mut state) = STATE.try_lock() {
            state.cancel(&logs);
        }
        logs.say_to(Some(table), "unloaded");
    });
}

#[cfg(test)]
mod runner_tests;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_the_bench_script() {
        let text = "notify vint bench | starting\ngod_mode on\nset_time 12 0\nset_weather 1 on\nwait 3000\n\
                    # segment: a\nteleport -799.0 -419.0 161.0\n# spin: 0.5\nwait 30000\nrepeat 2\n  tp 1,2,3\n  sleep 5\nend\n";
        let steps = parse(text).unwrap();
        assert_eq!(
            steps,
            vec![
                Step::Notify(cstr("vint bench"), cstr("starting")),
                Step::Skip("god_mode on".into()),
                Step::Time(12, 0, 0),
                Step::Weather(1, true),
                Step::Wait(3000),
                Step::Teleport([-799.0, -419.0, 161.0]),
                Step::Wait(30000),
                Step::Teleport([1.0, 2.0, 3.0]),
                Step::Wait(10),
                Step::Teleport([1.0, 2.0, 3.0]),
                Step::Wait(10),
            ]
        );
        assert!(parse("teleport 1 2").is_err());
        assert!(parse("repeat 2\nwait 10\n").is_err());
    }

    #[test]
    fn repeat_blocks_share_command_tokenization_and_preserve_order() {
        let steps = parse(
            "\u{feff}RePeAt 2\r\n sleep 11\nREPEAT\t2\n wait 12\n end\n\
             repeat 0\n tp invalid\n end\nsleep 13\nEND",
        )
        .unwrap();
        assert_eq!(steps, [11, 12, 12, 13, 11, 12, 12, 13].map(Step::Wait));
        assert!(parse("end").is_err());
        assert!(parse("repeat 0\nwait 10").is_err());
        assert!(parse("repeat 2\nend extra").is_err());
    }

    #[test]
    fn repeat_limits_apply_to_the_expanded_script() {
        assert_eq!(parse("repeat 200\nwait 20\nend").unwrap().len(), 100);
        let full = "repeat 16\nrepeat 16\nrepeat 16\nwait 10\nend\nend\nend";
        assert_eq!(parse(full).unwrap().len(), 4096);
        assert!(parse(&format!("wait 20\n{full}")).is_err());
        assert!(parse("repeat 100\nrepeat 100\nwait 10\nend\nend").is_err());
        let empty = format!(
            "{}# no steps\n{}",
            "repeat 100\n".repeat(8),
            "end\n".repeat(8)
        );
        assert!(parse(&empty).unwrap().is_empty());
        assert!(parse(&format!("repeat 1\n{empty}end")).is_err());
    }

    #[test]
    fn finite_numbers_keep_the_existing_units_and_bounds() {
        let script = "wait 10.9\nsleep 70000\nset_time 7:08:09\n\
                      set_time_scale\nset_time_scale -2\nset_time_scale 3";
        assert_eq!(
            parse(script).unwrap(),
            [
                Step::Wait(10),
                Step::Wait(60000),
                Step::Time(7, 8, 9),
                Step::TimeScale(1.0),
                Step::TimeScale(0.1),
                Step::TimeScale(2.0),
            ]
        );
        for invalid in [
            "wait NaN",
            "sleep inf",
            "set_time 8:-inf",
            "set_time_scale NaN",
            "tp NaN,0,0",
            "tp 1 2 100000",
        ] {
            assert!(parse(invalid).is_err(), "{invalid}");
        }
    }

    #[test]
    fn rejects_short_tables_before_reading_any_callbacks() {
        for header in [[1u32, 8], [2, 8]] {
            // SAFETY: This is a readable SDK header with no callback slots.
            let status =
                unsafe { menyoo_plugin_init(header.as_ptr().cast(), std::ptr::null_mut()) };
            assert_eq!(status, 2);
        }
    }

    #[test]
    fn api_layout_matches_the_sdk() {
        // 2 u32 + 24 pointers, as menyoo-plugin-sdk's MenyooPluginApi (v1: 14 pointers).
        assert_eq!(std::mem::size_of::<Api>(), 8 + 24 * 8);
        assert_eq!(std::mem::offset_of!(Api, teleport_player), 8 + 9 * 8);
        assert_eq!(std::mem::offset_of!(Api, set_weather), 8 + 19 * 8);
    }
}
