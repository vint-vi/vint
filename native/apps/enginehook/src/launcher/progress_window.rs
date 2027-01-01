//! One UI thread for either the passive Play splash or standalone prewarm.
//! Only standalone prewarm has controls or can stop the preparation.

use std::cell::RefCell;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering::Relaxed};

use windows_sys::Win32::Foundation::{HWND, LPARAM, LRESULT, RECT, WPARAM};
use windows_sys::Win32::Graphics::Gdi as gdi;
use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
use windows_sys::Win32::UI::Controls::WM_MOUSELEAVE;
use windows_sys::Win32::UI::HiDpi::{AdjustWindowRectExForDpi, DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2, GetDpiForWindow, SetThreadDpiAwarenessContext};
use windows_sys::Win32::UI::Input::KeyboardAndMouse::{GetKeyState, VK_RETURN, VK_SHIFT, VK_SPACE, VK_TAB};
use windows_sys::Win32::UI::WindowsAndMessaging as wm;

use super::canvas::{Canvas, Rect, px, wide};
use super::page_prepare::{self, Preparing};
use super::scene::{Hot, Id, Scene};
use super::{splash, window};
use crate::progress::{self, Snapshot};

const TITLE: &str = "EngineHook: preparing the game";
const CLASS: &str = "EngineHookPreparation";
const STYLE: u32 = wm::WS_CAPTION | wm::WS_SYSMENU | wm::WS_MINIMIZEBOX;
const EDGE: i32 = 20;
const WIDTH: i32 = 640;
const HEIGHT: i32 = page_prepare::HEIGHT + 2 * EDGE;

/// The window's thread; dropping it takes the window away.
pub(crate) struct Shown {
    finish: Arc<AtomicBool>,
    thread: Option<std::thread::JoinHandle<()>>,
}

impl Drop for Shown {
    fn drop(&mut self) {
        self.finish.store(true, Relaxed);
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

/// Opens the window. Without one the preparation goes on: the console and
/// the log say how far it is.
pub(crate) fn open() -> Shown {
    start(None)
}

pub(crate) fn splash(feed: splash::Feed) -> Shown {
    start(Some(feed))
}

fn start(feed: Option<splash::Feed>) -> Shown {
    let finish = Arc::<AtomicBool>::default();
    let over = finish.clone();
    let thread = std::thread::Builder::new().name("preparation-window".into()).spawn(move || {
        let mut state = State::new(over);
        if let Some(feed) = feed {
            match splash::Panel::new(feed) {
                Ok(panel) => state.splash = Some(panel),
                Err(error) => {
                    tracing::warn!(%error, "could not initialise the startup splash");
                    return;
                }
            }
        }
        run(&RefCell::new(state));
    });
    if let Err(error) = &thread {
        tracing::warn!(%error, "the preparation's window could not be made");
    }
    Shown { finish, thread: thread.ok() }
}

struct State {
    hwnd: HWND,
    dpi: u32,
    canvas: Option<Canvas>,
    splash: Option<splash::Panel>,
    hot: Hot,
    skipped: bool,
    finish: Arc<AtomicBool>,
    now: fn() -> Option<Snapshot>,
    /// The animation's frame, and whether Windows lets things move.
    frame: u32,
    motion: fn() -> bool,
}

impl State {
    fn new(finish: Arc<AtomicBool>) -> State {
        State { hwnd: std::ptr::null_mut(), dpi: 96, canvas: None, splash: None, hot: Hot::default(), skipped: false, finish, now: progress::snapshot, frame: 0, motion: window::animations }
    }

    fn scene(&self) -> Scene {
        let at = (self.now)();
        let mut s = Scene::new(self.hot);
        // This window lives only while its process prepares.
        s.phase = (self.motion)().then_some(self.frame);
        let view = Preparing { at: at.as_ref(), stopping: false, skipped: self.skipped };
        page_prepare::build(&view, &mut s, Rect::new(EDGE, EDGE, WIDTH - 2 * EDGE, page_prepare::HEIGHT));
        s
    }

    fn under(&self, lparam: LPARAM) -> Option<Id> {
        let (x, y) = window::place(lparam, self.dpi);
        self.scene().at(x, y).filter(|t| t.enabled).map(|t| t.id)
    }

    fn act(&mut self, id: Id) {
        match id {
            Id::Skip => {
                self.skipped = true;
                progress::ask_skip();
            }
            Id::Stop => {
                // SAFETY: this thread's own window; closed once this returns.
                unsafe { wm::PostMessageW(self.hwnd, wm::WM_CLOSE, 0, 0) };
            }
            _ => {}
        }
    }

    fn scale(&mut self, dpi: u32, at: Option<(i32, i32)>) {
        self.dpi = dpi;
        // SAFETY: this thread's own window and structures of their size.
        unsafe {
            let mut info: gdi::MONITORINFO = std::mem::zeroed();
            info.cbSize = size_of::<gdi::MONITORINFO>() as u32;
            gdi::GetMonitorInfoW(gdi::MonitorFromWindow(self.hwnd, gdi::MONITOR_DEFAULTTOPRIMARY), &mut info);
            let work = info.rcWork;
            let (w, h) = if self.splash.is_some() {
                let w = px(splash::WIDTH, dpi).min(work.right - work.left).max(1);
                (w, (w * splash::HEIGHT + splash::WIDTH / 2) / splash::WIDTH)
            } else {
                let mut outer = RECT { left: 0, top: 0, right: px(WIDTH, dpi), bottom: px(HEIGHT, dpi) };
                AdjustWindowRectExForDpi(&mut outer, STYLE, 0, wm::WS_EX_APPWINDOW, dpi);
                (outer.right - outer.left, outer.bottom - outer.top)
            };
            let (x, y) = at.unwrap_or((work.left + (work.right - work.left - w) / 2, work.top + (work.bottom - work.top - h) / 2));
            wm::SetWindowPos(self.hwnd, std::ptr::null_mut(), x, y, w, h, wm::SWP_NOZORDER | wm::SWP_NOACTIVATE);
        }
    }

    fn handle(&mut self, msg: u32, wparam: WPARAM, lparam: LPARAM) -> Option<LRESULT> {
        if let Some(panel) = &mut self.splash {
            match msg {
                wm::WM_PAINT => {
                    panel.paint(self.hwnd);
                    return Some(0);
                }
                wm::WM_TIMER => {
                    if panel.changed() {
                        // SAFETY: our window, on its UI thread.
                        unsafe { gdi::InvalidateRect(self.hwnd, std::ptr::null(), 0) };
                    }
                    return Some(0);
                }
                wm::WM_DPICHANGED => {}
                _ => return None,
            }
        }
        match msg {
            wm::WM_PAINT => {
                let scene = self.scene();
                window::paint(self.hwnd, &mut self.canvas, self.dpi, std::ptr::null_mut(), &scene, (WIDTH, HEIGHT), None);
                return Some(0);
            }
            wm::WM_MOUSEMOVE => {
                window::tell_when_left(self.hwnd);
                let over = self.under(lparam);
                if std::mem::replace(&mut self.hot.hover, over) == over {
                    return Some(0);
                }
            }
            WM_MOUSELEAVE => self.hot.hover = None,
            wm::WM_LBUTTONDOWN | wm::WM_LBUTTONDBLCLK => {
                self.hot.focus = None;
                self.hot.pressed = self.under(lparam);
            }
            wm::WM_LBUTTONUP => {
                let hit = self.under(lparam);
                if let Some(id) = self.hot.pressed.take().filter(|id| hit == Some(*id)) {
                    self.act(id);
                }
            }
            wm::WM_KEYDOWN => match wparam as u16 {
                VK_TAB => {
                    // SAFETY: a plain query.
                    let shift = unsafe { GetKeyState(i32::from(VK_SHIFT)) } < 0;
                    self.hot.focus = self.scene().next_stop(self.hot.focus, !shift);
                }
                VK_RETURN | VK_SPACE => {
                    let pressed = self.hot.focus.filter(|id| self.scene().find(*id).is_some_and(|t| t.enabled));
                    if let Some(id) = pressed {
                        self.act(id);
                    }
                }
                _ => return None,
            },
            wm::WM_DPICHANGED => {
                // SAFETY: the suggested place, valid during this message.
                let at = unsafe { *(lparam as *const RECT) };
                self.scale((wparam & 0xFFFF) as u32, Some((at.left, at.top)));
            }
            wm::WM_TIMER => {
                self.frame = self.frame.wrapping_add(1);
                let moving = self.scene().moving;
                // The counts and the time: four times a second is enough.
                if !moving.is_empty() && !self.frame.is_multiple_of(4) {
                    window::invalidate(self.hwnd, &moving, self.dpi);
                    return Some(0);
                }
            }
            _ => return None,
        }
        // SAFETY: this thread's own window.
        unsafe { gdi::InvalidateRect(self.hwnd, std::ptr::null(), 0) };
        Some(0)
    }
}

/// Makes the window, hidden.
fn make(cell: &RefCell<State>, dpi: Option<u32>) -> bool {
    // SAFETY: plain window creation on this thread; the state outlives the
    // window (the callers end their message loop before they drop it).
    unsafe {
        SetThreadDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
        let passive = cell.borrow().splash.is_some();
        let (class, title, style, extended) = if passive {
            ("VintBootSplash", "VINT", splash::STYLE, splash::EXTENDED)
        } else {
            (CLASS, TITLE, STYLE, wm::WS_EX_APPWINDOW)
        };
        window::register(class, proc);
        let instance = GetModuleHandleW(std::ptr::null());
        let (class, title) = (wide(class), wide(title));
        let hwnd = wm::CreateWindowExW(extended, class.as_ptr(), title.as_ptr(), style, wm::CW_USEDEFAULT, wm::CW_USEDEFAULT, WIDTH, HEIGHT, std::ptr::null_mut(), std::ptr::null_mut(), instance, std::ptr::null());
        if hwnd.is_null() {
            return false;
        }
        if !passive {
            window::dark_title(hwnd);
        }
        cell.borrow_mut().hwnd = hwnd;
        cell.borrow_mut().scale(dpi.unwrap_or_else(|| GetDpiForWindow(hwnd)), None);
        wm::SetWindowLongPtrW(hwnd, wm::GWLP_USERDATA, std::ptr::from_ref(cell) as isize);
        true
    }
}

fn run(cell: &RefCell<State>) {
    if !make(cell, None) {
        tracing::warn!(error = %std::io::Error::last_os_error(), "the preparation's window could not be made");
        return;
    }
    let hwnd = cell.borrow().hwnd;
    // SAFETY: this thread's own window and messages.
    unsafe {
        let period = if cell.borrow().splash.is_some() { 32 } else if (cell.borrow().motion)() { window::FRAME_MS } else { 250 };
        if cell.borrow().finish.load(Relaxed) || wm::SetTimer(hwnd, 1, period, None) == 0 {
            wm::DestroyWindow(hwnd);
            return;
        }
        wm::ShowWindow(hwnd, wm::SW_SHOWNOACTIVATE);
        // Topmost and back: raises the window over the active one, whose
        // focus it leaves alone.
        for order in [wm::HWND_TOPMOST, wm::HWND_NOTOPMOST] {
            wm::SetWindowPos(hwnd, order, 0, 0, 0, 0, wm::SWP_NOMOVE | wm::SWP_NOSIZE | wm::SWP_NOACTIVATE);
        }
        let mut msg: wm::MSG = std::mem::zeroed();
        while wm::GetMessageW(&mut msg, std::ptr::null_mut(), 0, 0) > 0 {
            if cell.borrow().finish.load(Relaxed) && msg.message == wm::WM_TIMER {
                wm::DestroyWindow(hwnd);
                continue;
            }
            wm::DispatchMessageW(&msg);
        }
    }
}

unsafe extern "system" fn proc(hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    // SAFETY: the pointer is the state `make` stored, alive while the window
    // is; all of it is on this thread.
    unsafe {
        match msg {
            wm::WM_CLOSE => {
                if wm::GetWindowLongW(hwnd, wm::GWL_EXSTYLE) as u32 & wm::WS_EX_NOACTIVATE == 0 {
                    progress::ask_stop();
                }
                wm::DestroyWindow(hwnd);
                return 0;
            }
            wm::WM_DESTROY => {
                wm::SetWindowLongPtrW(hwnd, wm::GWLP_USERDATA, 0);
                wm::PostQuitMessage(0);
                return 0;
            }
            // The picture covers all: erasing before it would only flicker.
            // Asked from inside `BeginPaint` too, when the state is in use.
            wm::WM_ERASEBKGND => return 1,
            _ => {}
        }
        let state = wm::GetWindowLongPtrW(hwnd, wm::GWLP_USERDATA) as *const RefCell<State>;
        // A message from inside our own calls: Windows' answer is right.
        let handled = state.as_ref().and_then(|cell| cell.try_borrow_mut().ok()).and_then(|mut state| state.handle(msg, wparam, lparam));
        handled.unwrap_or_else(|| wm::DefWindowProcW(hwnd, msg, wparam, lparam))
    }
}

#[cfg(test)]
#[path = "progress_window_tests.rs"]
mod tests;
