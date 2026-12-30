//! A key held for 0.3 s reaches the title through the reading API: one press
//! of A on the one-pad device, then its release, with the poll on its own
//! thread and the title walking the readings it holds.

use std::io::Write;
use std::sync::atomic::AtomicBool;
use std::time::{Duration, Instant};

use super::*;

const HOLD: Duration = Duration::from_millis(300);

/// The title's pattern: every frame, the readings after the one it holds,
/// releasing each it is done with.
fn title_walk(hub: &Hub, held: &mut *const Reading, seen: &mut Vec<bool>) {
    type Walk = extern "system" fn(This, *const Reading, u32, *const Device, Out) -> HRESULT;
    let next = slot::<Walk, _>(&hub.object, 0x28);
    loop {
        let mut out = std::ptr::null();
        if next(&hub.object, *held, GAMEPAD_KIND, std::ptr::null(), &mut out) != S_OK {
            return;
        }
        let r: *const Reading = out.cast();
        seen.push(pad(r).buttons & A != 0);
        release(*held);
        *held = r;
    }
}

/// Polls `hub` on a thread while `press` starts the key, and returns what
/// the title saw of A over 1.2 s of frames.
fn run(hub: &Hub, press: impl FnOnce()) -> Vec<bool> {
    let mut held = current(hub, GAMEPAD_KIND, FALLBACK).unwrap();
    assert_eq!(pad(held).buttons & A, 0);
    let stop = AtomicBool::new(false);
    let mut seen = Vec::new();
    std::thread::scope(|scope| {
        scope.spawn(|| {
            while !stop.load(Ordering::Acquire) {
                std::thread::sleep(POLL);
                hub.poll();
            }
        });
        std::thread::sleep(Duration::from_millis(200));
        press();
        let end = Instant::now() + Duration::from_millis(1200);
        while Instant::now() < end {
            title_walk(hub, &mut held, &mut seen);
            std::thread::sleep(Duration::from_millis(16));
        }
        stop.store(true, Ordering::Release);
    });
    release(held);
    seen
}

fn one_press_then_release(seen: &[bool]) {
    let presses = seen.windows(2).filter(|w| !w[0] && w[1]).count()
        + usize::from(seen.first() == Some(&true));
    assert_eq!(presses, 1, "one press of A: {seen:?}");
    assert_eq!(seen.last(), Some(&false), "and its release: {seen:?}");
}

/// A source whose Enter is down for `HOLD` from the moment it is pressed.
struct Timed(Arc<Mutex<Option<Instant>>>);

impl Source for Timed {
    fn pad(&mut self, _: usize) -> Option<PadState> {
        None
    }
    fn keys(&mut self, out: &mut Vec<KeyState>) {
        if self.0.lock().unwrap().is_some_and(|at| at.elapsed() < HOLD) {
            out.push(key(0x0D));
        }
    }
    fn rumble(&mut self, _: usize, _: Motors) {}
}

#[test]
fn a_held_key_is_one_press_and_one_release_in_the_readings() {
    let pressed = Arc::new(Mutex::new(None));
    let hub = Hub::new(Box::new(Timed(Arc::clone(&pressed))), true);
    hub.poll();
    let seen = run(hub, || *pressed.lock().unwrap() = Some(Instant::now()));
    one_press_then_release(&seen);
}

/// The same through the real host source and the keys file. The file's
/// reader starts once per process on the first host poll, so this runs alone:
/// `cargo test -p enginehook-hle keys_file -- --ignored`.
#[cfg(windows)]
#[test]
#[ignore = "the keys-file reader starts once per process; run alone with --ignored"]
fn a_key_from_the_keys_file_is_pressed_and_released_in_the_readings() {
    let dir = std::env::temp_dir().join(format!("enginehook-keys-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let file = dir.join("keys.txt");
    std::fs::write(&file, "").unwrap();
    // SAFETY: set before the first host poll reads it; no other thread reads it.
    unsafe { std::env::set_var("ENGINEHOOK_KEYS_FILE", &file) };
    let hub = Hub::new(super::super::host(), true);
    hub.poll();
    let seen = run(hub, || {
        std::fs::OpenOptions::new()
            .append(true)
            .open(&file)
            .unwrap()
            .write_all(b"Enter 0.3\n")
            .unwrap();
    });
    let _ = std::fs::remove_dir_all(&dir);
    one_press_then_release(&seen);
}
