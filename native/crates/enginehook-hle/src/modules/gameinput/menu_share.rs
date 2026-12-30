use super::{A, B, DOWN, LEFT, LEFT_SHOULDER, RIGHT, RIGHT_SHOULDER, UP};
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{LazyLock, Mutex};
use std::time::{Duration, Instant};

pub const ADDRESS: usize = 0x5A52_4F58_0000;
const MAGIC: u32 = 0x5A52_4F58;
const MENU_BUTTONS: u32 = UP | DOWN | LEFT | RIGHT | A | B | LEFT_SHOULDER | RIGHT_SHOULDER;

#[repr(C)]
struct Page {
    magic: AtomicU32,
    version: AtomicU32,
    buttons: AtomicU32,
    menu_open: AtomicU32,
    heartbeat: AtomicU32,
}

static PAGE: LazyLock<Option<&'static Page>> =
    LazyLock::new(|| if super::super::trainer() { map() } else { None });
static BEAT: Mutex<(u32, Option<Instant>)> = Mutex::new((0, None));

#[cfg(windows)]
fn map() -> Option<&'static Page> {
    use windows_sys::Win32::System::Memory::{
        MEM_COMMIT, MEM_RESERVE, PAGE_READWRITE, VirtualAlloc,
    };
    let at = unsafe {
        VirtualAlloc(
            ADDRESS as *const _,
            4096,
            MEM_RESERVE | MEM_COMMIT,
            PAGE_READWRITE,
        )
    };
    if at as usize != ADDRESS {
        tracing::info!("trainer menu page not mapped (address taken)");
        return None;
    }
    let page = unsafe { &*(at as *const Page) };
    page.version.store(1, Ordering::Relaxed);
    page.magic.store(MAGIC, Ordering::Release);
    tracing::info!("trainer menu page mapped (ENGINEHOOK_TRAINER=1)");
    Some(page)
}

#[cfg(not(windows))]
fn map() -> Option<&'static Page> {
    None
}

pub fn exchange(buttons: u32) -> u32 {
    let Some(page) = *PAGE else { return 0 };
    page.buttons.store(buttons, Ordering::Release);
    if page.menu_open.load(Ordering::Acquire) != 1 {
        return 0;
    }
    let beat = page.heartbeat.load(Ordering::Acquire);
    let mut last = BEAT.lock().unwrap_or_else(crate::modules::gameinput::kept);
    let now = Instant::now();
    if last.0 != beat || last.1.is_none() {
        *last = (beat, Some(now));
    }
    if last
        .1
        .is_some_and(|t| now.duration_since(t) > Duration::from_secs(1))
    {
        return 0;
    }
    MENU_BUTTONS
}
