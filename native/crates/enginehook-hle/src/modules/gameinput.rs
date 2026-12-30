#![allow(non_snake_case)]
#![allow(clippy::not_unsafe_ptr_arg_deref)]

use std::collections::VecDeque;
use std::ffi::c_void;
use std::ops::Deref;
use std::ptr::NonNull;
use std::sync::atomic::{AtomicBool, AtomicI32, AtomicU32, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Condvar, LazyLock, Mutex, MutexGuard, OnceLock, PoisonError, RwLock, RwLockReadGuard};
use std::thread::ThreadId;
use std::time::{Duration, Instant};

use enginehook_keys::controls::{PadControl, fallback_key};

use super::xasync::{E_INVALIDARG, E_NOTIMPL};
use super::xgameruntime::{HRESULT, S_OK};
use crate::{HleExport, HleModule};

pub fn playstation_pad_present() -> bool {
    #[cfg(windows)]
    {
        enginehook_pads::playstation_present()
    }
    #[cfg(not(windows))]
    {
        false
    }
}

/// Stops every pad's motors as the game ends: a pad keeps the last thing it
/// was told, also after the program that told it is gone.
pub(crate) fn stop_rumble() {
    #[cfg(windows)]
    {
        if enginehook_pads::stop_motors(host::xinput_written()) {
            std::thread::sleep(std::time::Duration::from_millis(100));
        }
    }
}

enginehook_telemetry::counters! {
    pub(crate) INPUT_POLL = "input/poll";
    pub(crate) INPUT_READING = "input/reading";
    pub(crate) INPUT_RUMBLE = "input/rumble";
    // Keyboard reads key by key (the poll reuses the last one without input).
    pub(crate) INPUT_KEY_SCAN = "input/key-scan";
}

pub const DEVICE_DISCONNECTED: HRESULT = 0x838A_0001_u32 as i32;
pub const DEVICE_NOT_FOUND: HRESULT = 0x838A_0002_u32 as i32;
pub const READING_NOT_FOUND: HRESULT = 0x838A_0003_u32 as i32;
pub const REFERENCE_TOO_OLD: HRESULT = 0x838A_0004_u32 as i32;
const E_NOINTERFACE: HRESULT = 0x8000_4002_u32 as i32;

const KEYBOARD_KIND: u32 = 0x10;
const MOUSE_KIND: u32 = 0x20;
const GAMEPAD_KIND: u32 = 0x4_0000;
const STATUS_CONNECTED: u32 = 0x3;
const ASYNC_ENUMERATION: u32 = 1;

use enginehook_pads::{
    A, B, DOWN, LEFT, LEFT_SHOULDER, LEFT_STICK, MENU, PADS, PadState, RIGHT, RIGHT_SHOULDER,
    RIGHT_STICK, UP, VIEW, X, Y,
};
const FALLBACK: usize = PADS;
const KEYBOARD: usize = PADS + 1;
const MOUSE: usize = PADS + 2;
const DEVICES: usize = PADS + 3;

const HISTORY: usize = 256;
const POLL: Duration = Duration::from_millis(8);

const FALLBACK_BUTTONS: [(u8, u32); 20] = [
    (fallback_key(PadControl::Menu), MENU),
    (fallback_key(PadControl::View), VIEW),
    (fallback_key(PadControl::A), A),
    (fallback_key(PadControl::B), B),
    (fallback_key(PadControl::X), X),
    (fallback_key(PadControl::Y), Y),
    (fallback_key(PadControl::Up), UP),
    (fallback_key(PadControl::Down), DOWN),
    (fallback_key(PadControl::Left), LEFT),
    (fallback_key(PadControl::Right), RIGHT),
    (fallback_key(PadControl::LeftShoulder), LEFT_SHOULDER),
    (fallback_key(PadControl::RightShoulder), RIGHT_SHOULDER),
    (fallback_key(PadControl::LeftStick), LEFT_STICK),
    (fallback_key(PadControl::RightStick), RIGHT_STICK),
    (0x20, A),
    (b'R', B),
    (0xA0, LEFT_STICK),
    (0xA1, LEFT_STICK),
    (0xA2, RIGHT_STICK),
    (0xA3, RIGHT_STICK),
];

// Concern modules: each file holds one slice of the former monolith and
// reaches its siblings through the glob re-exports below.
mod state;
mod mapping;
mod typed;
mod choice;
mod offered;
mod prompt_keys;
mod presses;
mod scenes;
mod scene_hands;
mod last_used;
mod device;
mod hub;
mod controls;
mod iface_input;
mod iface_device;
mod iface_reading;
mod mouse_config;
mod ui_state;
mod goods;
mod mouse_cursor;
mod wheel;
mod capture;
mod padtape;
mod menu_share;
mod menu_pad;
#[cfg(windows)]
mod host;
mod battery;
mod touchpad;
#[cfg(test)]
mod abi;
#[cfg(test)]
mod raw;
#[cfg(test)]
mod tests;

use enginehook_pads::motors::Motors;
#[allow(unused_imports)]
pub use state::*;
#[allow(unused_imports)]
pub use mapping::*;
#[allow(unused_imports)]
pub use typed::*;
#[allow(unused_imports)]
pub use choice::*;

pub use offered::*;
#[allow(unused_imports)]
pub use prompt_keys::*;
#[allow(unused_imports)]
pub use presses::*;
#[allow(unused_imports)]
pub use scenes::*;
#[allow(unused_imports)]
pub use scene_hands::*;
#[allow(unused_imports)]
pub use last_used::*;
#[allow(unused_imports)]
pub use device::*;
#[allow(unused_imports)]
pub use hub::*;
#[allow(unused_imports)]
pub use controls::*;
#[allow(unused_imports)]
pub use iface_input::*;
#[allow(unused_imports)]
pub use iface_device::*;
#[allow(unused_imports)]
pub use iface_reading::*;
#[allow(unused_imports)]
pub use mouse_config::*;
#[allow(unused_imports)]
pub use ui_state::*;
#[allow(unused_imports)]
pub use goods::*;
#[allow(unused_imports)]
pub use mouse_cursor::*;
#[allow(unused_imports)]
pub use wheel::*;
#[allow(unused_imports)]
pub use capture::*;

pub(crate) fn module() -> HleModule {
    HleModule {
        name: "gameinput",
        dlls: &["gameinput.dll"],
        exports: vec![HleExport {
            name: "#1",
            address: GameInputCreate as *const () as usize,
        }],
    }
}
