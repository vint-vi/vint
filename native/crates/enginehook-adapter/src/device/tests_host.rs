//! The one way a test builds a whole device owner: on the software adapter,
//! one test at a time, with the console device given back at the end.
//!
//! The console device's one reference belongs to the engine, so dropping the
//! owner does not end it. In a test there is no engine: a console left behind
//! keeps its device, queues and allocators, about 0.7 GiB for each owner. After some
//! twenty of them the software adapter removed its device, the process's only
//! one, and every later test failed to open it (`DXGI_ERROR_DEVICE_RESET`).
//! Taking turns keeps the memory of a run at one owner's whatever the number
//! of test threads; an owner takes a tenth of a second.

use std::ffi::c_void;
use std::sync::{Mutex, MutexGuard};

use windows::Win32::Foundation::HWND;
use windows::Win32::UI::WindowsAndMessaging::{CreateWindowExW, DestroyWindow, WINDOW_EX_STYLE, WS_OVERLAPPEDWINDOW};
use windows::core::w;

use super::{DeviceOwner, build};

/// A never-shown top-level window.
pub(crate) struct TestWindow(pub(crate) HWND);

impl TestWindow {
    pub(crate) fn new() -> Self {
        // SAFETY: the system `STATIC` class needs no procedure of ours; the
        // window is destroyed by `Drop` on this thread.
        let hwnd = unsafe {
            CreateWindowExW(WINDOW_EX_STYLE(0), w!("STATIC"), w!("enginehook test"), WS_OVERLAPPEDWINDOW, 0, 0, 336, 239, None, None, None, None)
        }
        .expect("a hidden test window");
        TestWindow(hwnd)
    }
}

impl Drop for TestWindow {
    fn drop(&mut self) {
        // SAFETY: the window this value created, destroyed once.
        let _ = unsafe { DestroyWindow(self.0) };
    }
}

/// A device owner on a window of its own. The fields drop in their order:
/// the owner, its window, then the turn.
pub(crate) struct TestHost {
    pub(crate) owner: DeviceOwner,
    pub(crate) window: TestWindow,
    _turn: MutexGuard<'static, ()>,
}

impl TestHost {
    pub(crate) fn new() -> Self {
        static TURN: Mutex<()> = Mutex::new(());
        // A test that failed with the owner gave it back all the same.
        let turn = TURN.lock().unwrap_or_else(|p| p.into_inner());
        let window = TestWindow::new();
        let owner = build(window.0.0 as usize).expect("the real owner");
        TestHost { owner, window, _turn: turn }
    }
}

impl Drop for TestHost {
    fn drop(&mut self) {
        let console = self.owner.console_device() as *const c_void;
        // SAFETY: the console box `build` made, whose one reference goes to
        // the engine: here nobody else gives it back. Slot 2 of its table is
        // the boxed `Release` (offset 0x10).
        let left = unsafe {
            let table = *(console as *const *const usize);
            let release: extern "system" fn(*const c_void) -> u32 = std::mem::transmute(table.add(2).read());
            release(console)
        };
        if !std::thread::panicking() {
            assert_eq!(left, 0, "the engine's one reference was the last");
        }
    }
}
