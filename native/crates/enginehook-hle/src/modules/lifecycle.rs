// VINT, 2026-12-30. With controller-only input, leave system shortcuts and F10 usable but skip game mouse handling.
#![allow(non_snake_case)]
#![allow(clippy::not_unsafe_ptr_arg_deref)]
#![allow(clippy::too_many_arguments)]

use std::ffi::c_void;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Condvar, Mutex, MutexGuard};
use std::thread::ThreadId;
use std::time::Duration;

use windows_sys::Win32::Foundation::{HINSTANCE, HWND, LPARAM, LRESULT, POINT, RECT, WPARAM};
use windows_sys::Win32::Graphics::Gdi::{ClientToScreen, ScreenToClient};
use windows_sys::Win32::System::Threading::{GetCurrentProcess, TerminateProcess};
use windows_sys::Win32::UI::Input::KeyboardAndMouse::{GetCapture, ReleaseCapture, SetCapture};
use windows_sys::Win32::UI::WindowsAndMessaging::{self as wm, HMENU};
use windows_sys::core::{PCSTR, PCWSTR, w};

// VINT, 2026-12-30. The bundled Kerosene menu owns F7 for this play session.
static KEROSENE: AtomicBool = AtomicBool::new(false);

pub fn reserve_kerosene_key() {
    KEROSENE.store(true, Ordering::Release);
}

fn camera_key(mouse: bool, menu: bool) -> bool {
    mouse && !menu
}

#[test]
fn kerosene_excludes_camera_key() {
    assert!(camera_key(true, false));
    assert!(!camera_key(true, true));
    assert!(!camera_key(false, false));
}

use crate::{HleModule, hle_export};
use enginehook_contract::picture::picture;

mod menu_input;
mod window_mode;

type Routine = extern "system" fn(flag: u8, context: *mut c_void);

type Registration = (usize, Routine, usize);

struct NotificationState {
    entries: Vec<Registration>,
    running: Vec<(usize, ThreadId)>,
}

struct Notifications {
    state: Mutex<NotificationState>,
    done: Condvar,
}

impl Notifications {
    const fn new() -> Self {
        Self {
            state: Mutex::new(NotificationState {
                entries: Vec::new(),
                running: Vec::new(),
            }),
            done: Condvar::new(),
        }
    }

    fn lock(&self) -> MutexGuard<'_, NotificationState> {
        self.state.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn len(&self) -> usize {
        self.lock().entries.len()
    }

    fn register(
        &self,
        routine: Option<Routine>,
        context: *mut c_void,
        registration: *mut usize,
    ) -> u32 {
        let Some(routine) = routine else {
            return ERROR_INVALID_PARAMETER;
        };
        if registration.is_null() {
            return ERROR_INVALID_PARAMETER;
        }
        static NEXT: AtomicUsize = AtomicUsize::new(1);
        let id = NEXT.fetch_add(1, Ordering::Relaxed);
        let mut state = self.lock();
        unsafe { registration.write(id) };
        state.entries.push((id, routine, context as usize));
        0
    }

    fn unregister(&self, registration: usize) {
        let me = std::thread::current().id();
        let mut state = self.lock();
        state.entries.retain(|&(id, ..)| id != registration);
        while state
            .running
            .iter()
            .any(|&(id, thread)| id == registration && thread != me)
        {
            state = self.done.wait(state).unwrap_or_else(|e| e.into_inner());
        }
    }

    fn notify(&self, flag: u8) {
        let ids: Vec<usize> = self.lock().entries.iter().map(|&(id, ..)| id).collect();
        let me = std::thread::current().id();
        for id in ids {
            let target = {
                let mut state = self.lock();
                let found = state
                    .entries
                    .iter()
                    .find(|&&(entry_id, ..)| entry_id == id)
                    .map(|&(_, routine, context)| (routine, context));
                if found.is_some() {
                    state.running.push((id, me));
                }
                found
            };
            let Some((routine, context)) = target else {
                continue;
            };
            let _active = Active {
                notifications: self,
                id,
                thread: me,
            };
            routine(flag, context as *mut c_void);
        }
    }
}

struct Active<'a> {
    notifications: &'a Notifications,
    id: usize,
    thread: ThreadId,
}

impl Drop for Active<'_> {
    fn drop(&mut self) {
        let mut state = self.notifications.lock();
        if let Some(pos) = state
            .running
            .iter()
            .rposition(|&(id, thread)| id == self.id && thread == self.thread)
        {
            state.running.swap_remove(pos);
        }
        drop(state);
        self.notifications.done.notify_all();
    }
}

static ROUTINES: Notifications = Notifications::new();

static CONSTRAINED: Notifications = Notifications::new();

const SUSPEND_DEADLINE: Duration = Duration::from_secs(1);

const ERROR_INVALID_PARAMETER: u32 = 87;

pub extern "system" fn RegisterAppStateChangeNotification(
    routine: Option<Routine>,
    context: *mut c_void,
    registration: *mut usize,
) -> u32 {
    ROUTINES.register(routine, context, registration)
}

pub extern "system" fn UnregisterAppStateChangeNotification(registration: usize) {
    ROUTINES.unregister(registration);
}

pub extern "system" fn RegisterAppConstrainedChangeNotification(
    routine: Option<Routine>,
    context: *mut c_void,
    registration: *mut usize,
) -> u32 {
    CONSTRAINED.register(routine, context, registration)
}

pub extern "system" fn UnregisterAppConstrainedChangeNotification(registration: usize) {
    CONSTRAINED.unregister(registration);
}

const TITLE_PROC: PCWSTR = w!("enginehook.wndproc");

pub(super) fn enabled(name: &str) -> bool {
    std::env::var_os(name).is_some_and(|v| v == "1")
}

fn ensure_dpi_aware() {
    static ONCE: std::sync::Once = std::sync::Once::new();
    ONCE.call_once(|| {
        if std::env::var_os("ENGINEHOOK_DPI_AWARE").is_some_and(|v| v == "0") {
            return;
        }
        use windows_sys::Win32::System::LibraryLoader::{GetModuleHandleW, GetProcAddress};
        const PER_MONITOR_AWARE_V2: isize = -4;
        unsafe {
            let user32 = GetModuleHandleW(w!("user32.dll"));
            if !user32.is_null()
                && let Some(proc) = GetProcAddress(user32, c"SetProcessDpiAwarenessContext".as_ptr().cast())
            {
                let set_dpi: unsafe extern "system" fn(isize) -> i32 = std::mem::transmute(proc);
                let ok = set_dpi(PER_MONITOR_AWARE_V2);
                tracing::info!(ok = ok != 0, "per-monitor v2 DPI awareness requested");
            }
        }
    });
}

/// "Start in full screen" of the launcher: what F11 does, once, as the title
/// makes its window.
fn start_fullscreen(hwnd: HWND) {
    if enabled("ENGINEHOOK_FULLSCREEN") {
        ensure_dpi_aware();
        window_mode::toggle(hwnd);
    }
}

fn is_alt_enter(message: u32, wparam: WPARAM, lparam: LPARAM) -> bool {
    use windows_sys::Win32::UI::Input::KeyboardAndMouse::VK_RETURN;
    let alt = lparam & (1 << 29) != 0;
    match message {
        wm::WM_SYSKEYDOWN | wm::WM_SYSKEYUP => alt && wparam == VK_RETURN as usize,
        wm::WM_SYSCHAR => alt && wparam == 0x0d,
        _ => false,
    }
}

fn english_input() {
    use windows_sys::Win32::UI::Input::KeyboardAndMouse as kb;
    if !enabled("ENGINEHOOK_IME_ENGLISH") {
        return;
    }
    unsafe {
        static ENGLISH: std::sync::OnceLock<usize> = std::sync::OnceLock::new();
        let layout = *ENGLISH.get_or_init(|| {
            let mut layouts = vec![std::ptr::null_mut(); kb::GetKeyboardLayoutList(0, std::ptr::null_mut()).max(0) as usize];
            let count = kb::GetKeyboardLayoutList(layouts.len() as i32, layouts.as_mut_ptr()).max(0) as usize;
            let found = layouts.iter().take(count).find(|&&h| h as usize & 0xffff_ffff == 0x0409_0409).copied();
            if found.is_none() { tracing::warn!("en-US keyboard layout unavailable; keeping current input language"); }
            found.unwrap_or(std::ptr::null_mut()) as usize
        });
        if layout != 0 { kb::ActivateKeyboardLayout(layout as kb::HKL, 0); }
    }
}

#[derive(Default)]
struct MouseCapture {
    window: usize,
    center: (i32, i32),
    reference: Option<(i32, i32)>,
    hidden: i32,
}
static MOUSE_CAPTURE: std::sync::LazyLock<Mutex<MouseCapture>> =
    std::sync::LazyLock::new(|| Mutex::new(MouseCapture::default()));

fn mouse_capture_enabled() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| !super::gameinput::pads_only() && enabled("ENGINEHOOK_MOUSE_CAPTURE"))
}

static MOUSE_DRAGGING: AtomicBool = AtomicBool::new(false);

pub(crate) fn mouse_dragging() -> bool {
    MOUSE_DRAGGING.load(Ordering::Relaxed)
}

/// The window that has the mouse, if any.
fn captured_window() -> HWND {
    MOUSE_CAPTURE.lock().unwrap_or_else(|e| e.into_inner()).window as HWND
}

fn capture_mouse(hwnd: HWND, active: bool) {
    // The F10 menu has the pointer free and shown.
    let active = active && !enginehook_settings::hub::menu_open();
    if super::gameinput::native_mouse_enabled() || !mouse_capture_enabled() || offscreen() { return; }
    let mut state = MOUSE_CAPTURE.lock().unwrap_or_else(|e| e.into_inner());
    unsafe {
        if active && !wm::GetParent(hwnd).is_null() { return; }
        let active = active
            && !MOUSE_DRAGGING.load(Ordering::Relaxed)
            && wm::GetForegroundWindow() == hwnd
            && wm::IsIconic(hwnd) == 0;
        if !active {
            if state.window == hwnd as usize {
                wm::ClipCursor(std::ptr::null());
                for _ in 0..state.hidden { wm::ShowCursor(1); }
                *state = MouseCapture::default();
            }
            return;
        }
        if state.window != 0 && state.window != hwnd as usize { return; }
        let (mut area, mut origin) = (RECT::default(), POINT::default());
        if wm::GetClientRect(hwnd, &mut area) == 0 || ClientToScreen(hwnd, &mut origin) == 0
            || area.right <= 0 || area.bottom <= 0 { return; }
        let center = (origin.x + area.right / 2, origin.y + area.bottom / 2);
        area.left += origin.x; area.right += origin.x;
        area.top += origin.y; area.bottom += origin.y;
        if wm::ClipCursor(&area) == 0 { return; }
        if state.window == 0 {
            state.hidden = 1 + (wm::ShowCursor(0) + 1).max(0);
            for _ in 1..state.hidden { wm::ShowCursor(0); }
        }
        if state.center != center { state.reference = None; }
        state.window = hwnd as usize;
        state.center = center;
    }
}

pub(super) fn captured_mouse_delta(menu_open: bool) -> Option<(i64, i64)> {
    if super::gameinput::native_mouse_enabled() || !mouse_capture_enabled() { return None; }
    let mut state = MOUSE_CAPTURE.lock().unwrap_or_else(|e| e.into_inner());
    unsafe {
        if state.window == 0
            || MOUSE_DRAGGING.load(Ordering::Relaxed)
            || wm::GetForegroundWindow() as usize != state.window
        {
            return None;
        }
        if menu_open {
            state.reference = None;
            return Some((0, 0));
        }
        let mut point = POINT::default();
        if wm::GetCursorPos(&mut point) == 0 { state.reference = None; return None; }
        let point = (point.x, point.y);
        static WARP: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
        let warp = *WARP.get_or_init(|| std::env::var_os("ENGINEHOOK_MOUSE_WARP").is_some_and(|v| v == "1"));
        let warped = (warp && wm::SetCursorPos(state.center.0, state.center.1) != 0)
            .then_some(state.center);
        Some(mouse_motion(&mut state.reference, point, warped))
    }
}

fn mouse_motion(reference: &mut Option<(i32, i32)>, point: (i32, i32), warped: Option<(i32, i32)>) -> (i64, i64) {
    let delta = reference.map_or((0, 0), |(x, y)|
        (i64::from(point.0) - i64::from(x), i64::from(point.1) - i64::from(y)));
    *reference = Some(warped.unwrap_or(point));
    delta
}

pub extern "system" fn CreateWindowExW(
    ex_style: u32,
    class: PCWSTR,
    name: PCWSTR,
    style: u32,
    x: i32,
    y: i32,
    width: i32,
    height: i32,
    parent: HWND,
    menu: HMENU,
    instance: HINSTANCE,
    param: *const c_void,
) -> HWND {
    let title = parent.is_null() && is_title_class(class as usize, true);
    let (x, y, width, height) = place(title, style, ex_style, (x, y, width, height));
    let (ex_style, x, y) = offscreen_at_creation(parent, ex_style, x, y);
    let hwnd = unsafe {
        wm::CreateWindowExW(
            ex_style, class, name, style, x, y, width, height, parent, menu, instance, param,
        )
    };
    hook(hwnd);
    hwnd
}

pub extern "system" fn CreateWindowExA(
    ex_style: u32,
    class: PCSTR,
    name: PCSTR,
    style: u32,
    x: i32,
    y: i32,
    width: i32,
    height: i32,
    parent: HWND,
    menu: HMENU,
    instance: HINSTANCE,
    param: *const c_void,
) -> HWND {
    let title = parent.is_null() && is_title_class(class as usize, false);
    let (x, y, width, height) = place(title, style, ex_style, (x, y, width, height));
    let (ex_style, x, y) = offscreen_at_creation(parent, ex_style, x, y);
    let hwnd = unsafe {
        wm::CreateWindowExA(
            ex_style, class, name, style, x, y, width, height, parent, menu, instance, param,
        )
    };
    hook(hwnd);
    hwnd
}

fn offscreen() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| std::env::var_os("ENGINEHOOK_WINDOW_OFFSCREEN").is_some_and(|v| v == "1"))
}

const OFFSCREEN: i32 = -32000;

fn offscreen_at_creation(parent: HWND, ex_style: u32, x: i32, y: i32) -> (u32, i32, i32) {
    if !offscreen() || !parent.is_null() {
        return (ex_style, x, y);
    }
    tracing::info!("the title's window is kept off the screen (ENGINEHOOK_WINDOW_OFFSCREEN=1)");
    (ex_style | wm::WS_EX_TOOLWINDOW | wm::WS_EX_NOACTIVATE, OFFSCREEN, OFFSCREEN)
}

const TITLE_CLASS: &[u8] = b"sgaWindowClass";

fn is_title_class(class: usize, wide: bool) -> bool {
    // An atom (`MAKEINTATOM`) is not a name; a name is compared up to its terminator.
    class >= 0x10000
        && (0..=TITLE_CLASS.len()).all(|i| {
            let unit = unsafe {
                if wide { u32::from(*(class as *const u16).add(i)) } else { u32::from(*(class as *const u8).add(i)) }
            };
            unit == TITLE_CLASS.get(i).map_or(0, |&b| u32::from(b))
        })
}

/// The title's window gets the native client, framed for the monitor's DPI and centred in the
/// primary work area; shrunk (aspect kept) only when the work area is smaller. Other windows keep
/// their request.
fn place(title: bool, style: u32, ex_style: u32, at: (i32, i32, i32, i32)) -> (i32, i32, i32, i32) {
    use windows_sys::Win32::Graphics::Gdi as gdi;
    use windows_sys::Win32::UI::HiDpi;
    let (_, _, width, height) = at;
    if !title {
        return at;
    }
    ensure_dpi_aware();
    let mut info: gdi::MONITORINFO = unsafe { std::mem::zeroed() };
    info.cbSize = size_of::<gdi::MONITORINFO>() as u32;
    let (mut dpi, mut frame) = ((0u32, 0u32), RECT::default());
    let known = unsafe {
        let monitor = gdi::MonitorFromPoint(POINT { x: 0, y: 0 }, gdi::MONITOR_DEFAULTTOPRIMARY);
        !monitor.is_null()
            && gdi::GetMonitorInfoW(monitor, &mut info) != 0
            && HiDpi::GetDpiForMonitor(monitor, HiDpi::MDT_EFFECTIVE_DPI, &mut dpi.0, &mut dpi.1) >= 0
            && HiDpi::AdjustWindowRectExForDpi(&mut frame, style, 0, ex_style, dpi.0) != 0
    };
    if !known {
        tracing::warn!(width, height, "title window: the primary monitor could not be measured");
        return at;
    }
    let placed = title_rect(&info.rcWork, &frame, window_limit());
    tracing::info!(requested = ?(width, height), placed = ?placed, dpi = dpi.0, "title window at the native client");
    let (x, y, width, height, _) = placed;
    (x, y, width, height)
}

/// [`place`]'s arithmetic: `frame` is the DPI frame around a zero client (negative left/top).
fn title_rect(work: &RECT, frame: &RECT, limit: Option<(i32, i32)>) -> (i32, i32, i32, i32, (i32, i32)) {
    let (extra_w, extra_h) = (frame.right - frame.left, frame.bottom - frame.top);
    let (work_w, work_h) = (work.right - work.left, work.bottom - work.top);
    let (max_w, max_h) = limit.unwrap_or((i32::MAX, i32::MAX));
    // At least one pixel: a work area smaller than the frame would leave no
    // room, and `fit_into` keeps the native size for an empty area.
    let room = RECT {
        left: 0,
        top: 0,
        right: (work_w - extra_w).min(max_w).max(1),
        bottom: (work_h - extra_h).min(max_h).max(1),
    };
    let native = enginehook_contract::display::client();
    let (cw, ch) = fit_into(&room, native.0 as i32, native.1 as i32);
    let (w, h) = (cw + extra_w, ch + extra_h);
    (work.left + (work_w - w) / 2, work.top + (work_h - h) / 2, w, h, (cw, ch))
}

fn parse_window_limit(value: &str) -> Option<(i32, i32)> {
    let (width, height) = value.trim().split_once(['x', 'X'])?;
    let (width, height) = (width.trim().parse().ok()?, height.trim().parse().ok()?);
    (width > 0 && height > 0).then_some((width, height))
}

fn window_limit() -> Option<(i32, i32)> {
    static LIMIT: std::sync::OnceLock<Option<(i32, i32)>> = std::sync::OnceLock::new();
    *LIMIT.get_or_init(|| {
        let value = std::env::var_os("ENGINEHOOK_WINDOW_MAX")?;
        let parsed = value.to_str().and_then(parse_window_limit);
        if parsed.is_none() {
            tracing::warn!(
                ?value,
                "ignoring invalid ENGINEHOOK_WINDOW_MAX; expected positive WIDTHxHEIGHT"
            );
        }
        parsed
    })
}

fn fit_into(area: &RECT, width: i32, height: i32) -> (i32, i32) {
    let (aw, ah) = (area.right - area.left, area.bottom - area.top);
    if width <= 0 || height <= 0 || aw <= 0 || ah <= 0 || (width <= aw && height <= ah) {
        return (width, height);
    }
    let scale = f64::min(
        f64::from(aw) / f64::from(width),
        f64::from(ah) / f64::from(height),
    );
    (
        (f64::from(width) * scale) as i32,
        (f64::from(height) * scale) as i32,
    )
}

fn hook(hwnd: HWND) {
    if hwnd.is_null() {
        return;
    }
    unsafe {
        let title = wm::GetWindowLongPtrW(hwnd, wm::GWLP_WNDPROC);
        wm::SetPropW(hwnd, TITLE_PROC, title as *mut c_void);
        wm::SetWindowLongPtrW(hwnd, wm::GWLP_WNDPROC, window_proc as *const () as isize);
        if wm::GetParent(hwnd).is_null() && !offscreen() {
            start_fullscreen(hwnd);
            english_input();
            super::icon::start(hwnd);
            super::theme::apply(hwnd);
            capture_mouse(hwnd, true);
        }
    }
    super::gameinput::register_raw_mouse(hwnd);
}

fn client_xy(lparam: LPARAM) -> (i32, i32) {
    let bits = lparam as usize;
    let x = ((bits & 0xffff) as u16) as i16;
    let y = (((bits >> 16) & 0xffff) as u16) as i16;
    (i32::from(x), i32::from(y))
}

fn client_size(hwnd: HWND) -> Option<(i32, i32)> {
    if hwnd.is_null() {
        return None;
    }
    let mut rect = RECT::default();
    if unsafe { wm::GetClientRect(hwnd, &mut rect) } == 0 {
        return None;
    }
    let w = rect.right - rect.left;
    let h = rect.bottom - rect.top;
    (w > 0 && h > 0).then_some((w, h))
}

/// A place of the client as the title's menus count it: from the corner of
/// its picture, with the picture's size.
/// Beside the picture it is out of that size, and the pointer stays at the edge.
fn in_the_picture(hwnd: HWND, at: (i32, i32)) -> ((i32, i32), Option<(i32, i32)>) {
    let Some((w, h)) = client_size(hwnd) else { return (at, None) };
    let picture = picture((w as u32, h as u32), enginehook_contract::display::output());
    (picture.place(at), Some((picture.width as i32, picture.height as i32)))
}

fn wheel_client_xy(hwnd: HWND) -> Option<(i32, i32)> {
    if hwnd.is_null() {
        return None;
    }
    let mut pt = POINT::default();
    unsafe {
        if wm::GetCursorPos(&mut pt) == 0 || ScreenToClient(hwnd, &mut pt) == 0 {
            return None;
        }
    }
    Some((pt.x, pt.y))
}

fn release_drag_capture(hwnd: HWND) {
    if hwnd.is_null() {
        return;
    }
    unsafe {
        if GetCapture() == hwnd {
            let _ = ReleaseCapture();
        }
    }
}

extern "system" fn window_proc(
    hwnd: HWND,
    message: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    menu_input::follow(hwnd);
    if message == wm::WM_SETCURSOR
        && (lparam as u16) == wm::HTCLIENT as u16
        && (!super::gameinput::native_mouse_enabled() || enginehook_settings::hub::menu_open())
        && unsafe { wm::GetForegroundWindow() } == hwnd
    {
        let menu = enginehook_settings::hub::menu_open();
        unsafe {
            wm::SetCursor(if menu { wm::LoadCursorW(std::ptr::null_mut(), wm::IDC_ARROW) } else { std::ptr::null_mut() })
        };
        return 1;
    }
    if message == wm::WM_SETFOCUS {
        english_input();
    }
    if message == wm::WM_SETICON && !super::icon::is_ours(lparam) {
        tracing::debug!(big = wparam == wm::ICON_BIG as usize, "icon: the title set its own");
        if super::icon::has_ours() {
            return 0;
        }
    }
    if message == wm::WM_SETTINGCHANGE && unsafe { wm::GetParent(hwnd) }.is_null() {
        super::theme::apply_for_setting(hwnd, lparam);
    }
    let top_level = message == wm::WM_CLOSE && unsafe { wm::GetParent(hwnd) }.is_null();
    if let Some(why) = close_request(message, wparam, top_level) {
        super::gameinput::on_window_unfocused(hwnd);
        end_title(why, Box::new(|| {}));
        return 0;
    }
    if message == wm::WM_SYSCOMMAND && wparam & 0xFFF0 == wm::SC_KEYMENU as usize {
        return 0;
    }
    // F11: windowed <-> borderless fullscreen (first key-down acts; repeats and
    // the key-up are swallowed too, so the title never sees F11).
    if window_mode::is_f11(message, wparam) && unsafe { wm::GetParent(hwnd) }.is_null() {
        if matches!(message, wm::WM_KEYDOWN | wm::WM_SYSKEYDOWN) && lparam & (1 << 30) == 0 {
            window_mode::toggle(hwnd);
        }
        return 0;
    }
    // The port's F9 overlay and F10 menu (enginehook-settings): F10 arrives
    // as WM_SYSKEYDOWN. A key the menu takes never reaches the title.
    if (message == wm::WM_KEYDOWN || message == wm::WM_SYSKEYDOWN)
        && enginehook_settings::hub::key(
            wparam as u32,
            unsafe { windows_sys::Win32::UI::Input::KeyboardAndMouse::GetKeyState(0x10) } < 0,
            lparam & (1 << 30) != 0,
        )
    {
        menu_input::follow(hwnd);
        return 0;
    }
    // The click that brings the window to the front presses nothing.
    let to_front = super::gameinput::brought_to_front(message, lparam);
    // While the F10 menu is open the mouse is not the title's.
    let menu_open = enginehook_settings::hub::menu_open();
    if menu_open && let Some(answer) = menu_input::hand(hwnd, message, wparam, lparam, to_front) {
        return answer;
    }
    // VINT, 2027-01-01. Nor while the main menu waits for the pipelines.
    let held = !menu_open && enginehook_contract::menu_hold::held();
    if held && let Some(answer) = menu_input::keep(hwnd, message, wparam, lparam, to_front) {
        return answer;
    }
    if is_alt_enter(message, wparam, lparam) {
        if message == wm::WM_SYSKEYDOWN && lparam & (1 << 30) == 0 && unsafe { wm::GetParent(hwnd) }.is_null() {
            window_mode::toggle(hwnd);
        }
        return 0;
    }
    if super::gameinput::pads_only() && keys_or_mouse(message) {
        return unsafe { wm::DefWindowProcW(hwnd, message, wparam, lparam) };
    }
    let for_title = !menu_open && !held && !to_front;
    match message {
        wm::WM_SETCURSOR => {
            if super::gameinput::native_mouse_enabled()
                && (lparam & 0xffff) == wm::HTCLIENT as isize
            {
                unsafe {
                    if super::gameinput::mouse_captured() {
                        wm::SetCursor(std::ptr::null_mut());
                    } else if super::gameinput::pad_has_menus() {
                        wm::SetCursor(std::ptr::null_mut());
                    } else if !menu_open && super::gameinput::is_map_dragging() {
                        wm::SetCursor(wm::LoadCursorW(std::ptr::null_mut(), wm::IDC_SIZEALL));
                    } else {
                        wm::SetCursor(wm::LoadCursorW(std::ptr::null_mut(), wm::IDC_ARROW));
                    }
                }
                return 1;
            }
        }
        wm::WM_INPUT => {
            if super::gameinput::mouse_captured() {
                super::gameinput::on_raw_input(hwnd, lparam);
                return 0;
            }
        }
        wm::WM_KILLFOCUS => {
            MOUSE_DRAGGING.store(false, Ordering::Relaxed);
            release_drag_capture(hwnd);
            capture_mouse(hwnd, false);
            super::gameinput::on_window_unfocused(std::ptr::null_mut());
        }
        wm::WM_NCDESTROY => {
            MOUSE_DRAGGING.store(false, Ordering::Relaxed);
            release_drag_capture(hwnd);
            capture_mouse(hwnd, false);
            super::gameinput::on_window_unfocused(hwnd);
        }
        wm::WM_ENTERSIZEMOVE | wm::WM_NCLBUTTONDOWN => {
            MOUSE_DRAGGING.store(true, Ordering::Relaxed);
            capture_mouse(hwnd, false);
        }
        wm::WM_EXITSIZEMOVE => {
            if MOUSE_DRAGGING.swap(false, Ordering::Relaxed) {
                capture_mouse(hwnd, true);
            }
        }
        wm::WM_MOUSEMOVE if !menu_open => {
            let ((x, y), size) = in_the_picture(hwnd, client_xy(lparam));
            super::gameinput::on_ui_mouse_move(hwnd, wparam, x, y, size);
        }
        wm::WM_LBUTTONDOWN => {
            MOUSE_DRAGGING.store(false, Ordering::Relaxed);
            capture_mouse(hwnd, true);
            if for_title {
                let ((x, y), size) = in_the_picture(hwnd, client_xy(lparam));
                if super::gameinput::on_client_lbutton_down(hwnd, x, y, size) {
                    return 0;
                }
                let drags = crate::mousehook::is_map_active() || super::gameinput::goods_held();
                if drags && super::gameinput::menu_mouse_enabled() {
                    unsafe { SetCapture(hwnd) };
                }
            }
        }
        wm::WM_LBUTTONUP => {
            super::gameinput::on_lbutton_up(hwnd);
            if !super::gameinput::is_ui_map_button_held() {
                release_drag_capture(hwnd);
            }
        }
        wm::WM_RBUTTONDOWN if for_title => {
            let ((x, y), size) = in_the_picture(hwnd, client_xy(lparam));
            super::gameinput::on_ui_rbutton_down(hwnd, x, y, size);
        }
        wm::WM_RBUTTONUP => {
            super::gameinput::on_rbutton_up();
        }
        wm::WM_MBUTTONDOWN if for_title => {
            let ((x, y), size) = in_the_picture(hwnd, client_xy(lparam));
            super::gameinput::on_ui_mbutton_down(hwnd, x, y, size);
            if crate::mousehook::is_map_active() && super::gameinput::menu_mouse_enabled() {
                unsafe { SetCapture(hwnd) };
            }
        }
        wm::WM_MBUTTONUP => {
            super::gameinput::on_mbutton_up(hwnd);
            if !super::gameinput::is_ui_map_button_held() {
                release_drag_capture(hwnd);
            }
        }
        wm::WM_XBUTTONDOWN if for_title => {
            let button = ((wparam >> 16) & 0xffff) as u16;
            super::gameinput::on_ui_xbutton_down(button);
        }
        wm::WM_XBUTTONUP => {
            let button = ((wparam >> 16) & 0xffff) as u16;
            super::gameinput::on_ui_xbutton_up(button);
        }
        wm::WM_MOUSEWHEEL => {
            let delta = ((wparam >> 16) as u16) as i16;
            if super::gameinput::mouse_captured() {
                super::gameinput::on_mouse_wheel(delta);
                return 0;
            } else if crate::mousehook::is_menu_or_paused()
                && super::gameinput::menu_mouse_enabled()
            {
                if let Some(at) = wheel_client_xy(hwnd) {
                    let ((x, y), size) = in_the_picture(hwnd, at);
                    super::gameinput::refresh_ui_cursor(x, y, size);
                }
                super::gameinput::on_ui_mouse_wheel(delta);
                return 0;
            }
        }
        wm::WM_KEYDOWN if (lparam & (1 << 30)) == 0 && !menu_open => match wparam as u32 {
            0x76 if camera_key(super::gameinput::native_mouse_enabled(), KEROSENE.load(Ordering::Acquire)) => {
                crate::mousehook::next_vehicle_auto_center();
                return 0;
            }
            0x77 => {
                super::gameinput::toggle_user_mouse_capture(hwnd);
                return 0;
            }
            0xDB if super::gameinput::native_mouse_enabled() => {
                super::gameinput::adjust_mouse_sensitivity(1.0 / 1.15);
                return 0;
            }
            0xDD if super::gameinput::native_mouse_enabled() => {
                super::gameinput::adjust_mouse_sensitivity(1.15);
                return 0;
            }
            _ => {}
        },
        wm::WM_ACTIVATE => {
            let active = wparam & 0xffff != wm::WA_INACTIVE as usize;
            if !active {
                MOUSE_DRAGGING.store(false, Ordering::Relaxed);
            }
            capture_mouse(hwnd, active);
        }
        wm::WM_ACTIVATEAPP if wparam == 0 => {
            release_drag_capture(hwnd);
            super::gameinput::on_window_unfocused(std::ptr::null_mut());
        }
        wm::WM_SETFOCUS => capture_mouse(hwnd, true),
        wm::WM_DISPLAYCHANGE => window_mode::cover_again(hwnd),
        wm::WM_MOVE | wm::WM_SIZE => {
            if !MOUSE_DRAGGING.load(Ordering::Relaxed) {
                capture_mouse(hwnd, true);
            }
            super::gameinput::refresh_cursor_clip(hwnd);
        }
        _ => {}
    }
    if message == wm::WM_WINDOWPOSCHANGING
        && lparam != 0
        && offscreen()
        && unsafe { wm::GetParent(hwnd) }.is_null()
    {
        let pos = unsafe { &mut *(lparam as *mut wm::WINDOWPOS) };
        pos.x = OFFSCREEN;
        pos.y = OFFSCREEN;
        pos.flags = (pos.flags & !wm::SWP_NOMOVE) | wm::SWP_NOACTIVATE;
    }
    unsafe {
        let title = wm::GetPropW(hwnd, TITLE_PROC);
        if message == wm::WM_NCDESTROY {
            wm::RemovePropW(hwnd, TITLE_PROC);
        }
        let title = std::mem::transmute::<*mut c_void, wm::WNDPROC>(title);
        wm::CallWindowProcW(title, hwnd, message, wparam, lparam)
    }
}

fn close_request(message: u32, wparam: WPARAM, top_level: bool) -> Option<&'static str> {
    match message {
        wm::WM_SYSCOMMAND if wparam & 0xFFF0 == wm::SC_CLOSE as usize => Some("window closed"),
        wm::WM_CLOSE if top_level => Some("window closed (WM_CLOSE)"),
        _ => None,
    }
}

pub(crate) fn end_title(why: &'static str, then: Box<dyn FnOnce() + Send>) {
    static ENDING: AtomicBool = AtomicBool::new(false);
    if ENDING.swap(true, Ordering::SeqCst) {
        return;
    }
    tracing::info!(
        constrained = CONSTRAINED.len(),
        routines = ROUTINES.len(),
        "{why}: suspending the title"
    );
    let then = std::sync::Arc::new(Mutex::new(Some(then)));
    let finish = move |how: &str| {
        let mut then = then.lock().unwrap_or_else(|e| e.into_inner());
        tracing::info!("{how}; ending the title");
        if let Some(then) = then.take() {
            then();
        }
        end();
    };
    let late = finish.clone();
    std::thread::spawn(move || {
        constrain_then_suspend(&CONSTRAINED, &ROUTINES);
        finish("title suspended");
    });
    std::thread::spawn(move || {
        std::thread::sleep(SUSPEND_DEADLINE);
        late("title did not finish suspending in time");
    });
}

fn constrain_then_suspend(constrain: &Notifications, suspend: &Notifications) {
    constrain.notify(1);
    suspend.notify(1);
}

const RELAUNCHED_FROM: &str = "ENGINEHOOK_RELAUNCHED_FROM";

pub(crate) fn relaunch(args: Vec<std::ffi::OsString>) {
    use windows_sys::Win32::Foundation::{DUPLICATE_SAME_ACCESS, DuplicateHandle, HANDLE};
    let mut me: HANDLE = std::ptr::null_mut();
    let duplicated = unsafe {
        DuplicateHandle(
            GetCurrentProcess(),
            GetCurrentProcess(),
            GetCurrentProcess(),
            &mut me,
            0,
            1,
            DUPLICATE_SAME_ACCESS,
        )
    } != 0;
    let spawned = std::env::current_exe().and_then(|exe| {
        let mut command = std::process::Command::new(exe);
        command.args(&args);
        // VINT, 2026-12-30. Keep the supervised game's restart console-free.
        if super::xgame::vint_launcher(args.iter()) {
            use std::os::windows::process::CommandExt;
            command.creation_flags(0x0800_0000); // CREATE_NO_WINDOW
        }
        // The F7 auto-center choice lives in this process; the relaunched
        // title starts with the same choice.
        command.env("ENGINEHOOK_VEHICLE_AUTO_CENTER", crate::mousehook::vehicle_auto_center().name());
        if duplicated {
            command.env(RELAUNCHED_FROM, (me as usize).to_string());
        }
        command.spawn()
    });
    match spawned {
        Ok(child) => {
            let args: Vec<_> = args.iter().map(|arg| arg.to_string_lossy()).collect();
            tracing::info!(pid = child.id(), args = %enginehook_contract::privacy::arguments(&args), "relaunched");
        }
        Err(e) => tracing::warn!(%e, "relaunch failed; the title just ends"),
    }
}

pub fn wait_for_previous() {
    use windows_sys::Win32::Foundation::{CloseHandle, HANDLE};
    use windows_sys::Win32::System::Threading::WaitForSingleObject;
    let Some(handle) = std::env::var(RELAUNCHED_FROM)
        .ok()
        .and_then(|h| h.parse::<usize>().ok())
    else {
        return;
    };
    unsafe { std::env::remove_var(RELAUNCHED_FROM) };
    let handle = handle as HANDLE;
    unsafe {
        WaitForSingleObject(handle, 30_000);
        CloseHandle(handle);
    }
}

/// What the boot host runs before the process ends: the title never returns
/// on this path (it is ended with `TerminateProcess`), so the host's own
/// end-of-title work (saving caches, counter totals) runs here.
static BEFORE_END: std::sync::OnceLock<fn()> = std::sync::OnceLock::new();

/// Registers the host's end-of-title work; once per process.
pub fn before_end(hook: fn()) {
    let _ = BEFORE_END.set(hook);
}

/// Runs the registered end-of-title work, at most once.
pub fn run_before_end() {
    static RAN: AtomicBool = AtomicBool::new(false);
    if RAN.swap(true, Ordering::AcqRel) {
        return;
    }
    crate::modules::xgamesave::finish_pending();
    if let Some(hook) = BEFORE_END.get() {
        hook();
    }
}

fn end() {
    crate::modules::gameinput::stop_rumble();
    run_before_end();
    unsafe { TerminateProcess(GetCurrentProcess(), 0) };
}

/// Ends the title from our own side, as the player's close does.
pub fn end_run() -> ! {
    end();
    loop {
        std::thread::park();
    }
}

pub(crate) fn module() -> HleModule {
    HleModule {
        name: "lifecycle",
        dlls: &[
            "api-ms-win-core-psm-appnotify-*",
            "ext-ms-win-rtcore-ntuser-window-*",
        ],
        exports: vec![
            hle_export!(RegisterAppStateChangeNotification),
            hle_export!(UnregisterAppStateChangeNotification),
            hle_export!(RegisterAppConstrainedChangeNotification),
            hle_export!(UnregisterAppConstrainedChangeNotification),
            hle_export!(CreateWindowExW),
            hle_export!(CreateWindowExA),
        ],
    }
}

#[cfg(windows)]
fn keys_or_mouse(message: u32) -> bool {
    message == 0x00FF || (0x0100..=0x0109).contains(&message) || (0x0200..=0x020E).contains(&message)
}

#[cfg(test)]
#[path = "lifecycle/tests.rs"]
mod tests;
