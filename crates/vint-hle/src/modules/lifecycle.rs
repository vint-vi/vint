//! The title's life cycle. A console title is never told it is closing:
//! quitting it or launching a new game first suspends it (its suspend
//! routines run, and it has a second to save) and then ends the process.
//! Closing the title's window does the same here; a new launch then starts
//! `vint` again, which waits for this process to be gone.
#![allow(non_snake_case)]
#![allow(clippy::not_unsafe_ptr_arg_deref)]
#![allow(clippy::too_many_arguments)]

use std::ffi::c_void;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Mutex, MutexGuard};
use std::time::Duration;

use windows_sys::Win32::Foundation::{HINSTANCE, HWND, LPARAM, LRESULT, POINT, RECT, WPARAM};
use windows_sys::Win32::Graphics::Gdi::ScreenToClient;
use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
use windows_sys::Win32::System::Threading::{GetCurrentProcess, TerminateProcess};
use windows_sys::Win32::UI::Input::KeyboardAndMouse::{GetCapture, ReleaseCapture, SetCapture};
use windows_sys::Win32::UI::WindowsAndMessaging::{self as wm, HMENU};
use windows_sys::core::{PCSTR, PCWSTR, w};

use crate::{HleModule, hle_export};

type Routine = extern "system" fn(quiesced: u8, context: *mut c_void);

/// Registration id, routine and context of each suspend routine.
static ROUTINES: Mutex<Vec<(usize, Routine, usize)>> = Mutex::new(Vec::new());

fn routines() -> MutexGuard<'static, Vec<(usize, Routine, usize)>> {
    ROUTINES.lock().unwrap_or_else(|e| e.into_inner())
}

/// How long the console lets suspend routines run before it ends the title.
const SUSPEND_DEADLINE: Duration = Duration::from_secs(1);

const ERROR_INVALID_PARAMETER: u32 = 87;

pub extern "system" fn RegisterAppStateChangeNotification(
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
    let mut registered = routines();
    registered.push((id, routine, context as usize));
    // SAFETY: checked non-null; the title passes room for its registration.
    unsafe { registration.write(id) };
    0
}

pub extern "system" fn UnregisterAppStateChangeNotification(registration: usize) {
    routines().retain(|&(id, ..)| id != registration);
}

/// The window procedure a title window had before ours.
const TITLE_PROC: PCWSTR = w!("vint.wndproc");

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
    let (x, y, width, height) = fit(parent, x, y, width, height);
    // SAFETY: the title's own arguments, forwarded (the size fitted).
    let hwnd = unsafe {
        wm::CreateWindowExW(
            ex_style, class, name, style, x, y, width, height, parent, menu, instance, param,
        )
    };
    hook(hwnd);
    hwnd
}

/// See [`CreateWindowExW`].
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
    let (x, y, width, height) = fit(parent, x, y, width, height);
    // SAFETY: the title's own arguments, forwarded (the size fitted).
    let hwnd = unsafe {
        wm::CreateWindowExA(
            ex_style, class, name, style, x, y, width, height, parent, menu, instance, param,
        )
    };
    hook(hwnd);
    hwnd
}

/// A console title sizes its window to its render target (
/// the title: 3840x2160 on a Series X), which can exceed the host's screen.
/// A top-level window larger than the work area is shrunk to fit, keeping
/// its proportions, and centred; what it shows is scaled to it (the swap
/// chain stretches).
fn fit(parent: HWND, x: i32, y: i32, width: i32, height: i32) -> (i32, i32, i32, i32) {
    let mut area = RECT::default();
    // SAFETY: `area` receives the primary monitor's work area.
    let known =
        unsafe { wm::SystemParametersInfoW(wm::SPI_GETWORKAREA, 0, (&raw mut area).cast(), 0) };
    if !parent.is_null() || known == 0 || width <= 0 || height <= 0 {
        return (x, y, width, height);
    }
    // Use the same logical coordinate system as SPI_GETWORKAREA.
    // SAFETY: plain queries of the primary screen dimensions.
    let screen = unsafe {
        (
            wm::GetSystemMetrics(wm::SM_CXSCREEN),
            wm::GetSystemMetrics(wm::SM_CYSCREEN),
        )
    };
    let area = startup_area(area, screen, vint_gpu::borderless_launch_mode().is_some());
    let fitted = fit_into(&area, width, height);
    if fitted == (width, height) {
        return (x, y, width, height);
    }
    tracing::debug!(width, height, to = ?fitted, "title window: fitted to the screen");
    let (w, h) = fitted;
    let left = area.left + (area.right - area.left - w) / 2;
    let top = area.top + (area.bottom - area.top - h) / 2;
    (left, top, w, h)
}

/// On a screen with a full-size work area, the framed title window can
/// already cover the monitor before DXGI attaches. On Radeon that kept
/// FreeSync at maximum refresh even after we removed the frame. Start
/// slightly inside the monitor so the subsequent borderless transition
/// actually expands the window. Its final client area is still full-size.
fn startup_area(mut work: RECT, screen: (i32, i32), borderless: bool) -> RECT {
    if borderless
        && work.left == 0
        && work.top == 0
        && (work.right, work.bottom) == screen
        && screen.0 > 4
        && screen.1 > 4
    {
        work.left += 2;
        work.top += 2;
        work.right -= 2;
        work.bottom -= 2;
    }
    work
}

/// `width` x `height` scaled down to fit `area`, or unchanged if it fits
/// (or is `CW_USEDEFAULT`).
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

/// True while the user is moving or resizing the window via its frame.
static MOUSE_DRAGGING: AtomicBool = AtomicBool::new(false);

pub(crate) fn mouse_dragging() -> bool {
    MOUSE_DRAGGING.load(Ordering::Relaxed)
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
    // SAFETY: `hwnd` is the title window inside `window_proc`.
    if unsafe { wm::GetClientRect(hwnd, &mut rect) } == 0 {
        return None;
    }
    let w = rect.right - rect.left;
    let h = rect.bottom - rect.top;
    (w > 0 && h > 0).then_some((w, h))
}

fn wheel_client_xy(hwnd: HWND) -> Option<(i32, i32)> {
    if hwnd.is_null() {
        return None;
    }
    let mut pt = POINT::default();
    // SAFETY: queries live cursor screen position and converts it to `hwnd` client space.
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
    // SAFETY: releases window capture only when this window currently holds it.
    unsafe {
        if GetCapture() == hwnd {
            let _ = ReleaseCapture();
        }
    }
}

fn top_level(hwnd: HWND) -> bool {
    // SAFETY: a window on this thread. An owned dialog or a child must
    // be able to close without suspending the entire title.
    unsafe {
        wm::GetParent(hwnd).is_null()
            && (wm::GetWindowLongPtrW(hwnd, wm::GWL_STYLE) as u32) & wm::WS_CHILD == 0
    }
}

/// Puts our procedure in front of the title's.
fn hook(hwnd: HWND) {
    if hwnd.is_null() {
        return;
    }
    // SAFETY: a window this thread just created. The title's procedure is
    // stored before ours can run.
    unsafe {
        let title = wm::GetWindowLongPtrW(hwnd, wm::GWLP_WNDPROC);
        if title == 0 || wm::SetPropW(hwnd, TITLE_PROC, title as *mut c_void) == 0 {
            tracing::warn!(error = %std::io::Error::last_os_error(), "title window: could not save window procedure");
            return;
        }
        if wm::SetWindowLongPtrW(hwnd, wm::GWLP_WNDPROC, window_proc as *const () as isize) == 0 {
            let error = std::io::Error::last_os_error();
            wm::RemovePropW(hwnd, TITLE_PROC);
            tracing::warn!(%error, "title window: could not install window procedure");
            return;
        }
    }
    super::theme::apply(hwnd);
    // Windows keeps one raw device target per process. A later child
    // must not steal the mouse from the window showing the map and menus.
    if top_level(hwnd) {
        set_icon(hwnd);
        vint_gpu::note_title_window(hwnd);
        super::gameinput::register_raw_mouse(hwnd);
    }
}

/// Shows `vint.exe`'s icon in the title bar, the taskbar and Alt+Tab. A
/// console title names none. Set on the class, so that the title's window
/// procedure gets no message a console never sends.
fn set_icon(hwnd: HWND) {
    // SAFETY: a window this thread just created, and a resource of our own
    // executable. The class keeps the icons until the process ends.
    unsafe {
        let program = GetModuleHandleW(std::ptr::null());
        for (slot, width, height) in [
            (wm::GCLP_HICON, wm::SM_CXICON, wm::SM_CYICON),
            (wm::GCLP_HICONSM, wm::SM_CXSMICON, wm::SM_CYSMICON),
        ] {
            let icon = wm::LoadImageW(
                program,
                usize::from(vint_gpu::WINDOW_ICON) as PCWSTR,
                wm::IMAGE_ICON,
                wm::GetSystemMetrics(width),
                wm::GetSystemMetrics(height),
                wm::LR_DEFAULTCOLOR,
            );
            if !icon.is_null() {
                wm::SetClassLongPtrW(hwnd, slot, icon as isize);
            }
        }
    }
}

extern "system" fn window_proc(
    hwnd: HWND,
    message: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    // A user close (close button, Alt+F4, window or taskbar menu); a
    // console title never sees one, nor a WM_CLOSE from it.
    let closing = (message == wm::WM_SYSCOMMAND && wparam & 0xFFF0 == wm::SC_CLOSE as usize)
        || message == wm::WM_CLOSE
        || message == wm::WM_DESTROY;
    if closing && top_level(hwnd) {
        super::gameinput::mouse::set_capture(hwnd, false);
        super::gameinput::on_window_unfocused(hwnd);
        // Gone from the screen at once; the process ends a moment later, once compiled pipelines are on disk.
        // SAFETY: our own window, on its thread.
        unsafe { wm::ShowWindow(hwnd, wm::SW_HIDE) };
        closed_by_user();
        return 0;
    }
    // Alt or F10 puts a window into menu mode: the system runs a modal menu
    // loop on the thread that owns the window, which is the title's. The
    // title then stops (no frames, no input) until a key ends the loop, and
    // nothing shows it, since the window has no menu bar;
    // the title aborts itself about half a minute later. A console has no window
    // menu. The mouse still opens it from the title bar.
    if message == wm::WM_SYSCOMMAND && wparam & 0xFFF0 == wm::SC_KEYMENU as usize {
        return 0;
    }
    // Alt+Enter is the layer's (a console title has no such key): the
    // window the picture is shown in becomes a borderless one over its
    // monitor, or goes back.
    if message == wm::WM_SETTINGCHANGE {
        super::theme::apply_for_setting(hwnd, lparam);
    }
    if vint_gpu::alt_enter(hwnd, message, wparam, lparam) {
        return 0;
    }
    // Fast path for high-polling-rate raw mouse packets (1000-8000 Hz) during
    // captured gameplay: skip all non-raw-input checks and Win32 queries.
    if message == wm::WM_INPUT && super::gameinput::mouse_captured() {
        super::gameinput::on_raw_input(hwnd, lparam);
        // Foreground WM_INPUT still needs DefWindowProc's packet cleanup.
        // SAFETY: the unmodified input message on this window's thread.
        return unsafe { wm::DefWindowProcW(hwnd, message, wparam, lparam) };
    }
    if message == wm::WM_MOUSEWHEEL {
        super::gameinput::mnk::wheel_scroll(hwnd, ((wparam >> 16) as u16 as i16).into());
    }
    let _ = super::gameinput::mnk::note_button(message, wparam);
    if super::gameinput::mnk::capturing_rebind()
        && matches!(
            message,
            wm::WM_LBUTTONDOWN
                | wm::WM_RBUTTONDOWN
                | wm::WM_MBUTTONDOWN
                | wm::WM_XBUTTONDOWN
                | wm::WM_MOUSEWHEEL
        )
    {
        return 0;
    }
    if !super::gameinput::native_mouse_enabled()
        && super::gameinput::mouse::handle_window_message(hwnd, message, wparam, lparam)
    {
        return 0;
    }
    let menu_open = crate::settings::menu_open();
    match message {
        wm::WM_SETCURSOR => {
            if (lparam & 0xffff) == wm::HTCLIENT as isize {
                // The pointer over the picture: hidden while playing (mouse aiming or a controller), the four-way
                // arrow while dragging the map, the arrow only where it is used (F10, pause and shop menus, map).
                let in_menu = menu_open
                    || (super::gameinput::native_mouse_enabled()
                        && crate::mousehook::is_menu_or_paused());
                // SAFETY: plain cursor calls on the window's thread.
                unsafe {
                    if super::gameinput::mouse_captured() || !in_menu {
                        wm::SetCursor(std::ptr::null_mut());
                    } else if super::gameinput::is_map_dragging() {
                        wm::SetCursor(wm::LoadCursorW(std::ptr::null_mut(), wm::IDC_SIZEALL));
                    } else {
                        wm::SetCursor(wm::LoadCursorW(std::ptr::null_mut(), wm::IDC_ARROW));
                    }
                }
                return 1;
            }
        }
        wm::WM_KILLFOCUS | wm::WM_NCDESTROY | wm::WM_ACTIVATEAPP
            if message != wm::WM_ACTIVATEAPP || wparam == 0 =>
        {
            MOUSE_DRAGGING.store(false, Ordering::Relaxed);
            super::gameinput::mnk::forget_buttons();
            release_drag_capture(hwnd);
            super::gameinput::on_window_unfocused(if message == wm::WM_NCDESTROY {
                hwnd
            } else {
                std::ptr::null_mut()
            });
        }
        wm::WM_ENTERSIZEMOVE | wm::WM_NCLBUTTONDOWN => {
            MOUSE_DRAGGING.store(true, Ordering::Relaxed);
        }
        wm::WM_EXITSIZEMOVE => {
            MOUSE_DRAGGING.store(false, Ordering::Relaxed);
        }
        wm::WM_MOUSEMOVE if !menu_open && !super::gameinput::mouse_captured() => {
            let (x, y) = client_xy(lparam);
            super::gameinput::on_ui_mouse_move(hwnd, x, y, client_size(hwnd));
        }
        wm::WM_LBUTTONDOWN => {
            MOUSE_DRAGGING.store(false, Ordering::Relaxed);
            if !menu_open {
                let (x, y) = client_xy(lparam);
                let size = client_size(hwnd);
                if super::gameinput::on_client_lbutton_down(hwnd, x, y, size) {
                    return 0;
                }
                if crate::mousehook::is_map_active() && super::gameinput::menu_mouse_enabled() {
                    // SAFETY: holds drag mouse events if the cursor leaves client bounds.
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
        wm::WM_RBUTTONDOWN if !menu_open => {
            let (x, y) = client_xy(lparam);
            super::gameinput::on_ui_rbutton_down(hwnd, x, y, client_size(hwnd));
        }
        wm::WM_RBUTTONUP => {
            super::gameinput::on_rbutton_up();
        }
        wm::WM_MBUTTONDOWN if !menu_open => {
            let (x, y) = client_xy(lparam);
            super::gameinput::on_ui_mbutton_down(hwnd, x, y, client_size(hwnd));
            if crate::mousehook::is_map_active() && super::gameinput::menu_mouse_enabled() {
                // SAFETY: holds drag mouse events if the cursor leaves client bounds.
                unsafe { SetCapture(hwnd) };
            }
        }
        wm::WM_MBUTTONUP => {
            super::gameinput::on_mbutton_up(hwnd);
            if !super::gameinput::is_ui_map_button_held() {
                release_drag_capture(hwnd);
            }
        }
        wm::WM_XBUTTONDOWN if !menu_open => {
            let button = ((wparam >> 16) & 0xffff) as u16;
            super::gameinput::on_ui_xbutton_down(button);
        }
        wm::WM_XBUTTONUP => {
            let button = ((wparam >> 16) & 0xffff) as u16;
            super::gameinput::on_ui_xbutton_up(button);
        }
        wm::WM_MOUSEWHEEL => {
            let delta = ((wparam >> 16) as u16) as i16;
            if !menu_open && super::gameinput::mouse_captured() {
                super::gameinput::on_mouse_wheel(delta);
                return 0;
            } else if !menu_open
                && crate::mousehook::is_menu_or_paused()
                && super::gameinput::menu_mouse_enabled()
            {
                if let Some((x, y)) = wheel_client_xy(hwnd) {
                    super::gameinput::refresh_ui_cursor(x, y, client_size(hwnd));
                }
                super::gameinput::on_ui_mouse_wheel(delta);
                return 0;
            }
        }
        wm::WM_KEYDOWN if (lparam & (1 << 30)) == 0 && !menu_open => match wparam as u32 {
            0x77 if super::gameinput::native_mouse_enabled() => {
                // VK_F8 toggles vehicle camera auto-center bypass.
                crate::mousehook::toggle_vehicle_auto_center();
                return 0;
            }
            0x7A if super::gameinput::native_mouse_enabled() => {
                // VK_F11 toggles manual mouse capture override (F9/F10 stay as they are).
                super::gameinput::toggle_user_mouse_capture(hwnd);
                return 0;
            }
            0xDB if super::gameinput::native_mouse_enabled() => {
                // '[' decreases sensitivity.
                super::gameinput::adjust_mouse_sensitivity(1.0 / 1.15);
                return 0;
            }
            0xDD if super::gameinput::native_mouse_enabled() => {
                // ']' increases sensitivity.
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
        }
        wm::WM_MOVE | wm::WM_SIZE => {
            super::gameinput::refresh_cursor_clip(hwnd);
        }
        _ => {}
    }
    // SAFETY: the procedure `hook` stored, called the way the system would.
    unsafe {
        let title = wm::GetPropW(hwnd, TITLE_PROC);
        if title.is_null() {
            // A nested message during the title's WM_NCDESTROY can
            // arrive after we have detached the procedure.
            return wm::DefWindowProcW(hwnd, message, wparam, lparam);
        }
        if message == wm::WM_NCDESTROY {
            wm::RemovePropW(hwnd, TITLE_PROC);
        }
        let title = std::mem::transmute::<*mut c_void, wm::WNDPROC>(title);
        wm::CallWindowProcW(title, hwnd, message, wparam, lparam)
    }
}

/// Whether the pointer shows over the picture: only in menus (F10, pause, shop, map) and not while the mouse aims.
pub fn cursor_wanted() -> bool {
    let in_menu = crate::settings::menu_open()
        || (super::gameinput::native_mouse_enabled() && crate::mousehook::is_menu_or_paused());
    in_menu && !super::gameinput::mouse_captured()
}

/// A user close of the layer's own presenting window ends the title as a close of its window does.
pub fn closed_by_user() {
    end_title("window closed", || {});
}

/// Either the suspend worker or its timer owns *all* of shutdown,
/// including profile flush, pending saves and pipeline persistence. The
/// loser never runs cleanup, even if process termination returns.
fn finish_once(action: impl FnOnce(&'static str)) -> impl Fn(&'static str) + Clone {
    let action = std::sync::Arc::new(Mutex::new(Some(action)));
    move |why| {
        let action = action.lock().unwrap_or_else(|e| e.into_inner()).take();
        if let Some(action) = action {
            action(why);
        }
    }
}

/// Suspend callbacks may unregister themselves or other callbacks. Take
/// only the IDs at close and resolve each one without holding a lock
/// across title code that may hand work back to the window thread.
fn suspend_registered(ids: Vec<usize>) {
    for id in ids {
        let registered = routines().iter().find(|r| r.0 == id).copied();
        if let Some((_, routine, context)) = registered {
            routine(1, context as *mut c_void);
        }
    }
}

/// Suspends the title as the console does when it ends it, runs `then`
/// once, then ends the process. Returns at once and ignores later calls.
pub(crate) fn end_title(why: &'static str, then: impl FnOnce() + Send + 'static) {
    finish_title(why, then, 0);
}

/// The desktop parent waits for this exit code before syncing F10 and replaying Play.
pub(crate) fn restart_desktop() -> bool {
    use windows_sys::Win32::Foundation::{CloseHandle, WAIT_TIMEOUT};
    use windows_sys::Win32::System::Threading::{
        OpenProcess, PROCESS_SYNCHRONIZE, WaitForSingleObject,
    };

    let Some(pid) = std::env::var("VINT_DESKTOP_RESTART")
        .ok()
        .and_then(|s| s.parse().ok())
    else {
        return false;
    };
    // The launcher may have closed during play. Don't quit if nobody can
    // handle the restart. SAFETY: a wait-only process handle, closed once.
    unsafe {
        let parent = OpenProcess(PROCESS_SYNCHRONIZE, 0, pid);
        if parent.is_null() {
            return false;
        }
        let alive = WaitForSingleObject(parent, 0) == WAIT_TIMEOUT;
        CloseHandle(parent);
        if !alive {
            return false;
        }
    }
    finish_title("restart from the menu", || {}, 0x56494E54);
    true
}

fn finish_title(why: &'static str, then: impl FnOnce() + Send + 'static, exit_code: u32) {
    static ENDING: AtomicBool = AtomicBool::new(false);
    if ENDING.swap(true, Ordering::SeqCst) {
        return;
    }
    let suspend: Vec<_> = routines().iter().map(|r| r.0).collect();
    tracing::info!(routines = suspend.len(), "title: suspending ({why})");
    let finish = finish_once(move |how| {
        tracing::info!("title: ending ({how})");
        then();
        end(exit_code);
    });
    let late = finish.clone();
    // Not on the calling thread: titles hand the suspend to their window
    // thread and wait for it inside the routine.
    std::thread::spawn(move || {
        vint_tracy::thread_name("vint: title suspend routines");
        super::placement::title_thread();
        suspend_registered(suspend);
        finish("suspended");
    });
    std::thread::spawn(move || {
        std::thread::sleep(SUSPEND_DEADLINE);
        late("did not finish suspending in time");
    });
}

/// Set in the environment of a relaunched `vint`: an inherited handle
/// of the process it replaces.
const RELAUNCHED_FROM: &str = "VINT_RELAUNCHED_FROM";

/// Starts `vint` again with `args` (after the title has suspended); the
/// new process waits until this one has ended.
pub(crate) fn relaunch(args: Vec<std::ffi::OsString>) {
    use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};
    use windows_sys::Win32::Foundation::{DUPLICATE_SAME_ACCESS, DuplicateHandle, HANDLE};
    let mut me: HANDLE = std::ptr::null_mut();
    // SAFETY: an inheritable duplicate of our own process handle.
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
    // The child inherits its own reference. Drop our duplicate after
    // spawn, including both current_exe and spawn failure paths.
    // SAFETY: successful DuplicateHandle gave us ownership of `me`.
    let previous = duplicated.then(|| unsafe { OwnedHandle::from_raw_handle(me) });
    let spawned = std::env::current_exe().and_then(|exe| {
        let mut command = std::process::Command::new(exe);
        command.args(&args);
        if let Some(previous) = previous.as_ref() {
            command.env(
                RELAUNCHED_FROM,
                (previous.as_raw_handle() as usize).to_string(),
            );
        }
        command.spawn()
    });
    match spawned {
        Ok(child) => tracing::info!(pid = child.id(), ?args, "relaunch: started"),
        Err(e) => tracing::warn!(%e, "relaunch: failed, the title just ends"),
    }
}

/// In a relaunched `vint`: waits (30 s at most) for the process it
/// replaces to be gone, so the two never share the title's files.
pub fn wait_for_previous() {
    use windows_sys::Win32::Foundation::{CloseHandle, HANDLE};
    use windows_sys::Win32::System::Threading::WaitForSingleObject;
    let Some(handle) = std::env::var(RELAUNCHED_FROM)
        .ok()
        .and_then(|h| h.parse::<usize>().ok())
    else {
        return;
    };
    // SAFETY: removing our own variable before any other thread reads it.
    unsafe { std::env::remove_var(RELAUNCHED_FROM) };
    let handle = handle as HANDLE;
    // SAFETY: the inherited process handle the previous process gave us.
    unsafe {
        WaitForSingleObject(handle, 30_000);
        CloseHandle(handle);
    }
}

fn end(exit_code: u32) {
    super::gameinput::shutdown();
    super::xgamesave::written();
    // Compiled host pipelines kept for the next run.
    vint_gpu::pipeline::save_pipeline_cache();
    // SAFETY: ends this process, as the console ends a suspended title.
    unsafe { TerminateProcess(GetCurrentProcess(), exit_code) };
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
            hle_export!(CreateWindowExW),
            hle_export!(CreateWindowExA),
        ],
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn borderless_start_has_a_real_window_to_expand() {
        let full = RECT {
            left: 0,
            top: 0,
            right: 2048,
            bottom: 1152,
        };
        let first = startup_area(full, (2048, 1152), true);
        let (w, h) = fit_into(&first, 3840, 2160);
        assert!(w < 2048 && h < 1152);
        assert!((w * 9 - h * 16).abs() < 16);
        assert_eq!(fit_into(&first, 1280, 720), (1280, 720));
        assert_eq!(
            fit_into(&first, wm::CW_USEDEFAULT, 0),
            (wm::CW_USEDEFAULT, 0)
        );
        let ordinary = startup_area(full, (2048, 1152), false);
        assert_eq!(fit_into(&ordinary, 3840, 2160), (2048, 1152));
        let work = RECT {
            bottom: 1104,
            ..full
        };
        assert_eq!(
            fit_into(&startup_area(work, (2048, 1152), true), 3840, 2160),
            fit_into(&work, 3840, 2160)
        );
    }

    #[test]
    fn suspend_and_deadline_share_one_cleanup() {
        assert_eq!(SUSPEND_DEADLINE, Duration::from_secs(1));
        let calls = AtomicUsize::new(0);
        let finish = finish_once(|_| {
            calls.fetch_add(1, Ordering::Relaxed);
        });
        std::thread::scope(|scope| {
            let late = finish.clone();
            scope.spawn(move || late("deadline"));
            finish("suspended");
        });
        finish("duplicate");
        assert_eq!(calls.load(Ordering::Relaxed), 1);
    }

    #[test]
    fn suspend_can_unregister_later_callbacks_before_their_context_is_used() {
        extern "system" fn remove_next(_: u8, context: *mut c_void) {
            // SAFETY: the second registration lives throughout this test.
            let next = unsafe { *context.cast::<usize>() };
            UnregisterAppStateChangeNotification(next);
        }
        extern "system" fn count(_: u8, context: *mut c_void) {
            // SAFETY: calls is live until both registrations are gone.
            unsafe { *context.cast::<usize>() += 1 };
        }
        let (mut first, mut second, mut calls) = (0usize, 0usize, 0usize);
        assert_eq!(
            RegisterAppStateChangeNotification(
                Some(remove_next),
                (&raw mut second).cast(),
                &mut first
            ),
            0
        );
        assert_eq!(
            RegisterAppStateChangeNotification(Some(count), (&raw mut calls).cast(), &mut second),
            0
        );
        suspend_registered(vec![first, second]);
        UnregisterAppStateChangeNotification(first);
        assert_eq!(calls, 0);
        assert!(!routines().iter().any(|r| r.0 == first || r.0 == second));
    }
}
