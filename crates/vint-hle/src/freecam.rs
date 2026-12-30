//! EngineHook's benchmark camera, ported by VINT on 2026-12-30: the title starts straight into the city as a new
//! game without a save, a free camera flies one route at fixed times (15:00, clear), the player follows unseen.
//! `camera.rs`, `route.rs`, `flight.rs` and `title.rs` are EngineHook 3.2.0's (GPL-3.0-or-later), without its A/B
//! trial. Off unless `VINT_FREECAM=<folder>`; the times of the parts go to `freecam.txt` there, then `done.txt`.

mod camera;
mod flight;
mod route;
#[cfg(test)]
mod tests;
mod title;

const IMAGE: &str = "b99f876b74d4a77f03af5f878223b27bd647b5c35a79d5decd9f716504239e93";

use std::io::Write as _;
use std::path::PathBuf;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Mutex, OnceLock, PoisonError};
use std::time::{Instant, SystemTime};

pub(super) type Refusal = &'static str;

/// The title's hash of a name.
pub(super) fn joaat(name: &str) -> u32 {
    let mut hash: u32 = 0;
    for byte in name.bytes() {
        hash = hash.wrapping_add(u32::from(byte));
        hash = hash.wrapping_add(hash << 10);
        hash ^= hash >> 6;
    }
    hash = hash.wrapping_add(hash << 3);
    hash ^= hash >> 11;
    hash.wrapping_add(hash << 15)
}

struct Row {
    name: &'static str,
    rva: usize,
    bytes: &'static [u8],
    form: &'static str,
    global: usize,
}

#[rustfmt::skip]
const ROWS: &[Row] = &[
    Row { name: "first_wait", rva: 0x21b7097, bytes: &[0x84, 0xc0, 0x75, 0x18, 0xb9, 0x21, 0x00, 0x00, 0x00], form: "always-jump", global: 0x0 },
    Row { name: "second_wait", rva: 0x21b75bd, bytes: &[0x84, 0xc0, 0x75, 0x22, 0x48, 0x8b, 0x0d, 0xf0, 0x30, 0x7f, 0x07], form: "always-jump", global: 0x0 },
    Row { name: "front_end", rva: 0x21b8e70, bytes: &[0xe8, 0x2b, 0x0a, 0x15, 0x00], form: "call-redirect", global: 0x0 },
    Row { name: "start_script", rva: 0x29de990, bytes: &[0x56, 0x48, 0x83, 0xec, 0x20], form: "detour", global: 0x0 },
    Row { name: "fade_out", rva: 0x3ce15f0, bytes: &[0x56, 0x57, 0x53, 0x48, 0x83, 0xec, 0x70], form: "replace", global: 0x0 },
    Row { name: "hud", rva: 0xfdad31, bytes: &[0xe8, 0x5a, 0xac, 0x2d, 0x02], form: "call-redirect", global: 0x0 },
    Row { name: "script_update", rva: 0x3dec110, bytes: &[0x41, 0x57, 0x41, 0x56, 0x56, 0x57], form: "detour", global: 0x0 },
    Row { name: "camera_commit", rva: 0xf51cb0, bytes: &[0x56, 0x57, 0x48, 0x81, 0xec, 0xf8, 0x00, 0x00, 0x00], form: "detour", global: 0x0 },
    Row { name: "faded_out", rva: 0x208db70, bytes: &[0xe9, 0x7b, 0x87, 0xef, 0x02], form: "callee", global: 0x0 },
    Row { name: "script_cameras", rva: 0x5b7eb50, bytes: &[0x41, 0x56, 0x56, 0x57, 0x55, 0x53, 0x48, 0x83, 0xec, 0x40, 0x44, 0x89, 0xc0, 0x40, 0x8a, 0xac, 0x24, 0x90, 0x00, 0x00, 0x00, 0x44, 0x8b, 0xb4, 0x24, 0x98, 0x00, 0x00, 0x00], form: "callee", global: 0x0 },
    Row { name: "set_collision", rva: 0x20833e0, bytes: &[0x56, 0x57, 0x55, 0x53, 0x48, 0x83, 0xec, 0x28, 0x48, 0x85, 0xc9, 0x0f, 0x84, 0xe6, 0x00, 0x00, 0x00, 0x48, 0x8b, 0x01, 0x44, 0x89, 0xce, 0x44, 0x89, 0xc5, 0x89, 0xd3, 0x48, 0x89, 0xcf], form: "callee", global: 0x0 },
    Row { name: "teleport", rva: 0x59bf440, bytes: &[0x41, 0x57, 0x41, 0x56, 0x41, 0x55, 0x41, 0x54, 0x56, 0x57, 0x55, 0x53, 0x48, 0x81, 0xec, 0xe8, 0x00, 0x00, 0x00, 0xc5, 0x78, 0x29, 0x9c, 0x24, 0xd0, 0x00, 0x00, 0x00], form: "callee", global: 0x0 },
    Row { name: "set_time", rva: 0x1ab9b20, bytes: &[0x56, 0x57, 0x53, 0x48, 0x83, 0xec, 0x50, 0xc5, 0xfc, 0x10, 0x05, 0x91, 0x32, 0x0a, 0x09, 0x45, 0x89, 0xc1, 0x41, 0x89, 0xd0, 0x89, 0xca, 0x48, 0x8d, 0x74, 0x24, 0x30, 0x48, 0x8d, 0x0d, 0x8d, 0x32, 0x0a, 0x09], form: "callee", global: 0x0 },
    Row { name: "weather_index", rva: 0x1cd5210, bytes: &[0x8b, 0x05, 0xbe, 0x0c, 0xe7, 0x08, 0x48, 0x85, 0xc0, 0x74, 0x1d, 0x48, 0x8b, 0x15, 0xb6, 0x0c, 0xe7, 0x08], form: "callee", global: 0x0 },
    Row { name: "set_weather", rva: 0x3e950f0, bytes: &[0x56, 0x57, 0x55, 0x53, 0x48, 0x83, 0xec, 0x28, 0x89, 0xcd, 0xb1, 0x01, 0x44, 0x89, 0xcf, 0x44, 0x89, 0xc3, 0x89, 0xd6, 0xe8, 0x17, 0xbd, 0x4d, 0xfe], form: "callee", global: 0x0 },
    Row { name: "player", rva: 0x3ce9c, bytes: &[0x48, 0x8b, 0x3d, 0x95, 0x9f, 0xb1, 0x0a], form: "global", global: 0xab56e38 },
    Row { name: "scripts", rva: 0x3dec174, bytes: &[0x48, 0x8b, 0x05, 0xdd, 0xb6, 0x00, 0x06], form: "global", global: 0x9df7858 },
    Row { name: "script_count", rva: 0x3dec159, bytes: &[0x66, 0x83, 0x3d, 0xff, 0xb6, 0x00, 0x06, 0x00], form: "global", global: 0x9df7860 },
    Row { name: "clock_held", rva: 0x3ce13c0, bytes: &[0x8a, 0x05, 0x6b, 0xec, 0x5f, 0x05, 0xc3], form: "global", global: 0x92e0031 },
    Row { name: "system_pause", rva: 0x48ebc0, bytes: &[0x8a, 0x05, 0xb2, 0x76, 0xfb, 0x06, 0xc3], form: "global", global: 0x7446278 },
    Row { name: "user_pause", rva: 0x54573, bytes: &[0x80, 0x3d, 0x66, 0x9d, 0xb6, 0x0a, 0x00], form: "global", global: 0xabbe2e0 },
    Row { name: "menu_pause", rva: 0x54585, bytes: &[0x80, 0x3d, 0x55, 0x9d, 0xb6, 0x0a, 0x01], form: "global", global: 0xabbe2e1 },
    Row { name: "front_end_open", rva: 0x1af4c2, bytes: &[0x38, 0x05, 0x39, 0x97, 0x69, 0x09], form: "global", global: 0x9848c01 },
    Row { name: "camera_director", rva: 0x4ee7630, bytes: &[0x48, 0x8b, 0x05, 0xb9, 0x76, 0xb1, 0x04, 0xc3], form: "global", global: 0x99fecf0 },
];

struct Run {
    since: Instant,
    flight: flight::Flight,
    world: title::Title,
    measured: bool,
    spoiled: Option<&'static str>,
    file_waits: u32,
    last_present: u64,
    over: bool,
}

static FOLDER: OnceLock<PathBuf> = OnceLock::new();
static RUN: Mutex<Option<Run>> = Mutex::new(None);
static UPDATE: AtomicUsize = AtomicUsize::new(0);
static COMMIT: AtomicUsize = AtomicUsize::new(0);
static START: AtomicUsize = AtomicUsize::new(0);

pub(super) fn note(line: &str) {
    let unix = SystemTime::now()
        .duration_since(SystemTime::UNIX_EPOCH)
        .map_or(0.0, |d| d.as_secs_f64());
    tracing::info!("freecam: {line} unix={unix:.3}");
    if let Some(folder) = FOLDER.get()
        && let Ok(mut f) = std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(folder.join("freecam.txt"))
    {
        let _ = writeln!(f, "{line} unix={unix:.3}");
    }
}

fn end(why: &str) {
    note(why);
    if let Some(folder) = FOLDER.get() {
        let _ = std::fs::write(folder.join("done.txt"), why);
    }
}

fn update() {
    let mut held = RUN.lock().unwrap_or_else(PoisonError::into_inner);
    let Some(run) = held.as_mut().filter(|run| !run.over) else {
        return;
    };
    let now = vint_gpu::queue::benchmark_presents();
    let presented = now.saturating_sub(run.last_present);
    run.last_present = now;
    match run
        .flight
        .tick(run.since.elapsed(), presented as usize, &mut run.world)
    {
        Ok(tick) => {
            if tick.measured && !run.measured {
                run.measured = true;
                note("measured started");
            }
            run.file_waits += u32::from(tick.waits_for_files);
            run.spoiled = run.spoiled.or(tick.spoiled);
            if let Some(view) = tick.view {
                camera::show(view);
            }
            if tick.over {
                run.over = true;
                end(&format!(
                    "measured ended, spoiled {:?}, waited for files {}",
                    run.spoiled, run.file_waits
                ));
            }
        }
        Err(refusal) => {
            run.over = true;
            end(&format!("failed: {refusal}"));
        }
    }
}

extern "system" fn script_update(time: u32) -> usize {
    update();
    // SAFETY: the function as the title wrote it, one argument and one result.
    let original: extern "system" fn(u32) -> usize =
        unsafe { std::mem::transmute(UPDATE.load(Ordering::Acquire)) };
    original(time)
}

extern "system" fn camera_commit(frame: *mut camera::Frame) -> usize {
    // SAFETY: the title's own frame, which it lets nobody else write now.
    if let Some(frame) = unsafe { frame.as_mut() } {
        camera::place(frame);
    }
    // SAFETY: the function as the title wrote it, one argument and one result.
    let original: extern "system" fn(*mut camera::Frame) -> usize =
        unsafe { std::mem::transmute(COMMIT.load(Ordering::Acquire)) };
    original(frame)
}

extern "system" fn start_script(name: u32, arguments: usize) -> u32 {
    if title::of_the_prologue(name) {
        return 0;
    }
    // SAFETY: the function as the title wrote it, two arguments, a thread id.
    let original: extern "system" fn(u32, usize) -> u32 =
        unsafe { std::mem::transmute(START.load(Ordering::Acquire)) };
    original(name, arguments)
}

extern "system" fn nothing() -> usize {
    0
}

/// Every place is compared with the image before the first write.
///
/// # Safety
/// The title's image is mapped at `base` and none of its code runs yet.
pub unsafe fn install(hash: &str, base: usize) -> Result<(), String> {
    let Some(folder) = std::env::var_os("VINT_FREECAM").filter(|v| !v.is_empty()) else {
        return Ok(());
    };
    if hash != IMAGE {
        return Err("freecam: unsupported title image".into());
    }
    if crate::benchfly::on() {
        return Err("freecam: disable VINT_DRIVE_BENCH before flying".into());
    }
    let folder = PathBuf::from(folder);
    vint_core::policy::ensure_outside_repo(&folder).map_err(|e| e.to_string())?;
    std::fs::create_dir_all(&folder).map_err(|e| format!("freecam: {e}"))?;
    if folder.join("done.txt").exists() || folder.join("freecam.txt").exists() {
        return Err("freecam: use a fresh output folder for each flight".into());
    }
    for row in ROWS {
        // SAFETY: inside the mapped image, by the caller's word.
        if unsafe { std::slice::from_raw_parts((base + row.rva) as *const u8, row.bytes.len()) }
            != row.bytes
        {
            return Err(format!("freecam: other code at {}", row.name));
        }
    }
    let at = |name: &str| {
        let row = ROWS
            .iter()
            .find(|row| row.name == name)
            .expect("a row of the table");
        base + if row.global != 0 { row.global } else { row.rva }
    };
    let engine = title::Engine {
        faded_out: at("faded_out"),
        script_cameras: at("script_cameras"),
        set_collision: at("set_collision"),
        teleport: at("teleport"),
        set_time: at("set_time"),
        weather_index: at("weather_index"),
        set_weather: at("set_weather"),
        player: at("player"),
        scripts: at("scripts"),
        script_count: at("script_count"),
        clock_held: at("clock_held"),
        system_pause: at("system_pause"),
        user_pause: at("user_pause"),
        menu_pause: at("menu_pause"),
        front_end_open: at("front_end_open"),
        camera_director: at("camera_director"),
    };
    FOLDER
        .set(folder)
        .map_err(|_| "freecam: already installed")?;
    *RUN.lock().unwrap_or_else(PoisonError::into_inner) = Some(Run {
        since: Instant::now(),
        flight: flight::Flight::new(),
        world: title::Title::new(engine),
        measured: false,
        spoiled: None,
        file_waits: 0,
        last_present: 0,
        over: false,
    });
    let nothing = nothing as *const () as usize;
    for row in ROWS {
        let to = base + row.rva;
        // SAFETY: whole instructions just compared; the hooks have the functions' signatures; the title has not
        // started.
        let done = unsafe {
            match row.form {
                "always-jump" => {
                    let mut always = row.bytes.to_vec();
                    always[2] = 0xEB;
                    vint_loader::patch(to, row.bytes, &always)
                }
                "call-redirect" => {
                    vint_loader::call_site(to, row.bytes.try_into().expect("a call"), nothing)
                }
                "replace" => vint_loader::replace(to, row.bytes, nothing),
                "detour" => {
                    let (hook, original) = match row.name {
                        "start_script" => (start_script as *const () as usize, &START),
                        "script_update" => (script_update as *const () as usize, &UPDATE),
                        "camera_commit" => (camera_commit as *const () as usize, &COMMIT),
                        _ => unreachable!("unknown freecam detour"),
                    };
                    vint_loader::detour(to, row.bytes, &[], hook, original)
                }
                "callee" | "global" => Ok(()),
                _ => unreachable!("unknown freecam site"),
            }
        };
        done.map_err(|e| format!("freecam: {}: {e}", row.name))?;
    }
    note("installed");
    Ok(())
}
