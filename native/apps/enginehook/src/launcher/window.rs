//! The launcher's window: a dark client area drawn whole off screen, one
//! edit field of Windows for the game's path (it brings the clipboard and
//! input methods), and the messages between them and [`Ui`].
//!
//! The window can be resized, maximised and put over the whole screen (F11,
//! or a pad's View button); the page's units follow its size
//! ([`super::pages::fitted`]). A pad is read on a timer only while the window
//! is in front and a pad is connected; a change of the page fades in over
//! [`FADE_MS`]. No timer runs while nothing moves.

use std::cell::RefCell;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, PoisonError};

use anyhow::{Context, Result, ensure};
use enginehook_host::{config::file::Folder, data_folder};
use windows_sys::Win32::Foundation::{HWND, LPARAM, LRESULT, RECT, WPARAM};
use windows_sys::Win32::Graphics::Dwm::{DWMWA_USE_IMMERSIVE_DARK_MODE, DwmSetWindowAttribute};
use windows_sys::Win32::Graphics::Gdi as gdi;
use windows_sys::Win32::System::Com::{COINIT_APARTMENTTHREADED, CoInitializeEx};
use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
use windows_sys::Win32::UI::Controls::{EM_SETREADONLY, WM_MOUSELEAVE};
use windows_sys::Win32::UI::HiDpi::{AdjustWindowRectExForDpi, DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2, GetDpiForWindow, SetThreadDpiAwarenessContext};
use windows_sys::Win32::UI::Input::KeyboardAndMouse::{GetKeyState, ReleaseCapture, SetCapture, SetFocus, TME_LEAVE, TRACKMOUSEEVENT, TrackMouseEvent, VK_SHIFT};
use windows_sys::Win32::UI::Shell::{DragAcceptFiles, DragFinish, DragQueryFileW, HDROP};
use windows_sys::Win32::UI::WindowsAndMessaging as wm;

use super::app::{App, Look};
use super::canvas::{Canvas, Rect, bgr, font, px, wide};
use super::child::Running;
use super::dialogs;
use super::pad::{Desk, Pads, Reader};
use super::pages::{Frame, fitted};
use super::palette as p;
use super::scene::{BODY, Family, Id, Scene};
use super::ui::{Do, Place, Ui, Wanted};
use super::words;

const TITLE: &str = "EngineHook";
const CLASS: &str = "EngineHookLauncher";
const STYLE: u32 = wm::WS_CAPTION | wm::WS_SYSMENU | wm::WS_MINIMIZEBOX | wm::WS_MAXIMIZEBOX | wm::WS_THICKFRAME | wm::WS_CLIPCHILDREN;
/// The window over the whole screen: no frame.
const FULL_STYLE: u32 = wm::WS_POPUP | wm::WS_CLIPCHILDREN;
/// The frame the window opens with where the screen has the room.
const OPENS: Frame = Frame { w: 1120, h: 720 };
/// The disks were looked at; the path field lost the focus; the window came
/// to the front.
const LOOKED: u32 = wm::WM_APP + 1;
const TAKE_PATH: u32 = wm::WM_APP + 2;
const RELOAD: u32 = wm::WM_APP + 3;
/// The child that prepares said something or ended; the old shaders are
/// deleted.
const PROGRESS: u32 = wm::WM_APP + 4;
const DELETED: u32 = wm::WM_APP + 5;
/// The driver's cache is counted: what a clean one frees, in MB.
const COUNTED: u32 = wm::WM_APP + 6;
/// The timer of a wait's animation, and the time of its frame: about 30 a
/// second.
const ANIMATION: usize = 1;
pub(super) const FRAME_MS: u32 = 33;
/// The timer that reads the pads, and the one of a fade with its length.
const PAD: usize = 2;
const FADE: usize = 3;
const FADE_MS: u32 = 140;
const FADE_FRAME_MS: u32 = 16;
/// Windows says that a device came or went (`WM_DEVICECHANGE`, any of its events).
const WM_DEVICECHANGE: u32 = 0x0219;

/// The picture a fade starts from, and when it started.
struct Fade {
    old: Vec<u32>,
    start: u32,
}

/// The window's place before it went over the whole screen.
struct Windowed {
    place: RECT,
    maximised: bool,
}

/// How the window ended.
pub(super) enum End {
    Closed,
    Started(Running),
}

struct Window {
    ui: Ui,
    hwnd: HWND,
    edit: HWND,
    edit_font: gdi::HFONT,
    /// The path the field was last filled with.
    shown_path: String,
    /// The scale drawn at: the monitor's, less in a small window, more in a large one.
    dpi: u32,
    /// The monitor's own scale. `fixed`: a test drew at a scale of its own.
    monitor_dpi: u32,
    fixed: bool,
    /// The screen is too low for the window: it opens maximised.
    opens_maximised: bool,
    full: Option<Windowed>,
    fade: Option<Fade>,
    /// Where the player was at the last drawing.
    shown_place: Option<Place>,
    pads: Box<dyn Pads>,
    reader: Reader,
    /// The pace the pads' timer runs at; `None`: no timer.
    pad_pace: Option<u32>,
    /// A clock in milliseconds for the pads' repeat.
    clock: fn() -> u64,
    canvas: Option<Canvas>,
    icon: wm::HICON,
    look: Arc<Mutex<Option<Look>>>,
    looking: bool,
    /// Something changed during a look: its answer is old.
    again: bool,
    /// The answer to "Delete old shaders".
    deleted: Arc<Mutex<Option<Result<String, String>>>>,
    /// The player closed the window: it goes when the child has ended.
    closing: bool,
    end: Option<End>,
    /// The animation's frame; its timer runs; Windows lets things move.
    frame: u32,
    animating: bool,
    motion: fn() -> bool,
}

/// Shows the launcher until it is closed or the game was started.
pub(super) fn show(app: App) -> Result<End> {
    // SAFETY: the window's thread: its awareness and COM for the picker.
    unsafe {
        SetThreadDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
        CoInitializeEx(std::ptr::null(), COINIT_APARTMENTTHREADED as u32);
    }
    let cell = Window::around(app);
    let hwnd = open(&cell, None)?;
    let how = if cell.borrow().opens_maximised { wm::SW_SHOWMAXIMIZED } else { wm::SW_SHOWNORMAL };
    // SAFETY: this thread's own window and messages.
    unsafe {
        wm::ShowWindow(hwnd, how);
        gdi::UpdateWindow(hwnd);
        let mut msg: wm::MSG = std::mem::zeroed();
        while wm::GetMessageW(&mut msg, std::ptr::null_mut(), 0, 0) > 0 {
            if !takes(&cell, &msg) {
                wm::TranslateMessage(&msg);
                wm::DispatchMessageW(&msg);
            }
        }
    }
    Ok(cell.into_inner().end.unwrap_or(End::Closed))
}

/// Makes the window, hidden. `dpi`: a scale to draw at, not the monitor's.
fn open(cell: &RefCell<Window>, dpi: Option<u32>) -> Result<HWND> {
    // SAFETY: plain window creation; the state outlives the window (the
    // callers end their message loop before they drop it).
    unsafe {
        let instance = GetModuleHandleW(std::ptr::null());
        let icon = |size: i32| wm::LoadImageW(instance, 1 as _, wm::IMAGE_ICON, wm::GetSystemMetrics(size), wm::GetSystemMetrics(size), wm::LR_SHARED);
        register(CLASS, proc);
        let class = wide(CLASS);
        let hwnd = wm::CreateWindowExW(
            wm::WS_EX_APPWINDOW,
            class.as_ptr(),
            wide(TITLE).as_ptr(),
            STYLE,
            wm::CW_USEDEFAULT,
            wm::CW_USEDEFAULT,
            OPENS.w,
            OPENS.h,
            std::ptr::null_mut(),
            std::ptr::null_mut(),
            instance,
            std::ptr::null(),
        );
        ensure!(!hwnd.is_null(), "the launcher's window could not be made: {}", std::io::Error::last_os_error());
        wm::SendMessageW(hwnd, wm::WM_SETICON, wm::ICON_SMALL as WPARAM, icon(wm::SM_CXSMICON) as LPARAM);
        dark_title(hwnd);
        let edit = wm::CreateWindowExW(
            0,
            wide("EDIT").as_ptr(),
            std::ptr::null(),
            wm::WS_CHILD | wm::ES_AUTOHSCROLL as u32,
            0,
            0,
            10,
            10,
            hwnd,
            std::ptr::null_mut(),
            instance,
            std::ptr::null(),
        );
        {
            let mut w = cell.borrow_mut();
            (w.hwnd, w.edit) = (hwnd, edit);
            w.icon = wm::LoadImageW(instance, 1 as _, wm::IMAGE_ICON, 64, 64, wm::LR_SHARED);
            w.fixed = dpi.is_some();
            w.monitor_dpi = dpi.unwrap_or_else(|| GetDpiForWindow(hwnd));
            w.place_first();
            w.resized();
            w.fill_path();
            w.place_edit();
            w.start_look();
            w.animate();
        }
        wm::SetWindowLongPtrW(hwnd, wm::GWLP_USERDATA, std::ptr::from_ref(cell) as isize);
        DragAcceptFiles(hwnd, 1);
        Ok(hwnd)
    }
}

/// A class of dark windows with the program's icon.
pub(super) fn register(class: &str, proc: unsafe extern "system" fn(HWND, u32, WPARAM, LPARAM) -> LRESULT) {
    let class = wide(class);
    // SAFETY: a structure of live texts; a second registration only fails.
    unsafe {
        let instance = GetModuleHandleW(std::ptr::null());
        let size = wm::GetSystemMetrics(wm::SM_CXICON);
        let wc = wm::WNDCLASSW {
            style: 0,
            lpfnWndProc: Some(proc),
            cbClsExtra: 0,
            cbWndExtra: 0,
            hInstance: instance,
            hIcon: wm::LoadImageW(instance, 1 as _, wm::IMAGE_ICON, size, size, wm::LR_SHARED),
            hCursor: wm::LoadCursorW(std::ptr::null_mut(), wm::IDC_ARROW),
            // Dark before the first drawing: no white flash.
            hbrBackground: ground_brush(),
            lpszMenuName: std::ptr::null(),
            lpszClassName: class.as_ptr(),
        };
        wm::RegisterClassW(&wc);
    }
}

/// Wine and older Windows may refuse it: the bar then keeps their look.
pub(super) fn dark_title(hwnd: HWND) {
    let dark = 1i32;
    // SAFETY: the size of the value is given.
    unsafe { DwmSetWindowAttribute(hwnd, DWMWA_USE_IMMERSIVE_DARK_MODE as u32, std::ptr::addr_of!(dark).cast(), 4) };
}

/// Asks for [`WM_MOUSELEAVE`].
pub(super) fn tell_when_left(hwnd: HWND) {
    let mut track = TRACKMOUSEEVENT { cbSize: size_of::<TRACKMOUSEEVENT>() as u32, dwFlags: TME_LEAVE, hwndTrack: hwnd, dwHoverTime: 0 };
    // SAFETY: a structure of the size it states.
    unsafe { TrackMouseEvent(&mut track) };
}

/// A message's place in the pages' units.
pub(super) fn place(lparam: LPARAM, dpi: u32) -> (i32, i32) {
    let part = |v: isize| i64::from(v as u16 as i16);
    let unit = |v: i64| (v * 96 / i64::from(dpi)) as i32;
    (unit(part(lparam)), unit(part(lparam >> 16)))
}

/// Whether Windows animates what is in windows ("Animation effects").
pub(super) fn animations() -> bool {
    let mut on = 1i32;
    // SAFETY: the query writes one BOOL.
    let asked = unsafe { wm::SystemParametersInfoW(wm::SPI_GETCLIENTAREAANIMATION, 0, std::ptr::addr_of_mut!(on).cast(), 0) };
    asked == 0 || on != 0
}

/// Asks for these places of a page to be drawn again.
pub(super) fn invalidate(hwnd: HWND, areas: &[Rect], dpi: u32) {
    for r in areas {
        // A pixel more: rounding must leave nothing of the last frame.
        let pixels = RECT { left: px(r.x, dpi) - 1, top: px(r.y, dpi) - 1, right: px(r.right(), dpi) + 1, bottom: px(r.bottom(), dpi) + 1 };
        // SAFETY: the caller's own window.
        unsafe { gdi::InvalidateRect(hwnd, &pixels, 0) };
    }
}

/// The rectangles of the window that wait to be drawn, when they are few;
/// asked before `BeginPaint`, which forgets them.
fn changed_rects(hwnd: HWND) -> Option<Vec<RECT>> {
    const MOST: usize = 8;
    #[repr(C)]
    struct Data {
        header: gdi::RGNDATAHEADER,
        rects: [RECT; MOST],
    }
    // SAFETY: a region of its own, released here; the size of the buffer is
    // given, and no more rectangles than it holds are read.
    unsafe {
        let region = gdi::CreateRectRgn(0, 0, 0, 0);
        gdi::GetUpdateRgn(hwnd, region, 0);
        let mut data: Data = std::mem::zeroed();
        let got = gdi::GetRegionData(region, size_of::<Data>() as u32, std::ptr::addr_of_mut!(data).cast());
        gdi::DeleteObject(region);
        let count = data.header.nCount as usize;
        (got != 0 && (1..=MOST).contains(&count)).then(|| data.rects[..count].to_vec())
    }
}

/// Answers `WM_PAINT` with a page of `size` units.
/// `fade`: the picture to lay over the new one, and how much of it (of 256).
pub(super) fn paint(hwnd: HWND, canvas: &mut Option<Canvas>, dpi: u32, icon: wm::HICON, scene: &Scene, size: (i32, i32), fade: Option<(&[u32], u32)>) {
    // SAFETY: draws the caller's client area inside Begin/EndPaint.
    unsafe {
        let changed = changed_rects(hwnd);
        let mut ps: gdi::PAINTSTRUCT = std::mem::zeroed();
        let dc = gdi::BeginPaint(hwnd, &mut ps);
        let mut area: RECT = std::mem::zeroed();
        wm::GetClientRect(hwnd, &mut area);
        let pixels = (area.right, area.bottom);
        if pixels.0 > 0 && pixels.1 > 0 {
            let fresh = !canvas.as_ref().is_some_and(|c| c.is_for(pixels, dpi));
            if fresh {
                *canvas = Canvas::new(pixels, dpi);
            }
            if let Some(canvas) = canvas {
                // A new picture is drawn whole; else what Windows asks for,
                // each place on its own: one box round two is far more.
                let places = match &changed {
                    // A fade mixes whole pictures.
                    _ if fresh || fade.is_some() => vec![None],
                    Some(rects) => rects.iter().copied().map(Some).collect(),
                    None => vec![Some(ps.rcPaint)],
                };
                for place in places {
                    canvas.limit(place);
                    // A unit more: rounding must leave no line undrawn.
                    scene.draw(canvas, Rect::new(0, 0, size.0 + 1, size.1 + 1), icon);
                }
                if let Some((old, keep)) = fade.filter(|_| !fresh) {
                    canvas.blend(old, keep);
                }
                canvas.show(dc);
            }
        }
        gdi::EndPaint(hwnd, &ps);
    }
}

/// The window's own ground, for Windows' erasing; one for the process.
fn ground_brush() -> gdi::HBRUSH {
    brush(p::GROUND, &GROUND_BRUSH)
}

static GROUND_BRUSH: std::sync::OnceLock<usize> = std::sync::OnceLock::new();
static FIELD_BRUSH: std::sync::OnceLock<usize> = std::sync::OnceLock::new();

fn brush(colour: p::Colour, once: &std::sync::OnceLock<usize>) -> gdi::HBRUSH {
    // SAFETY: a plain colour; the brush is kept for the process's life.
    *once.get_or_init(|| unsafe { gdi::CreateSolidBrush(bgr(colour)) } as usize) as gdi::HBRUSH
}

fn tick_count() -> u64 {
    // SAFETY: a plain query.
    unsafe { windows_sys::Win32::System::SystemInformation::GetTickCount64() }
}

/// How much of the old picture a fade still shows after `elapsed` ms, of 256;
/// `None`: it is over.
fn kept(elapsed: u32) -> Option<u32> {
    (elapsed < FADE_MS).then(|| 256 - 256 * elapsed / FADE_MS)
}

impl Window {
    /// The state of a window that is not made yet.
    fn around(app: App) -> RefCell<Self> {
        RefCell::new(Window {
            ui: Ui::new(app),
            hwnd: std::ptr::null_mut(),
            edit: std::ptr::null_mut(),
            edit_font: std::ptr::null_mut(),
            shown_path: String::new(),
            dpi: 96,
            monitor_dpi: 96,
            fixed: false,
            opens_maximised: false,
            full: None,
            fade: None,
            shown_place: None,
            pads: Box::new(Desk::default()),
            reader: Reader::default(),
            pad_pace: None,
            clock: tick_count,
            canvas: None,
            icon: std::ptr::null_mut(),
            look: Arc::default(),
            looking: false,
            again: false,
            deleted: Arc::default(),
            closing: false,
            end: None,
            frame: 0,
            animating: false,
            motion: animations,
        })
    }

    /// The monitor's work area and its whole area, in pixels.
    fn monitor(&self) -> (RECT, RECT) {
        // SAFETY: this thread's own window and a structure of the size it states.
        unsafe {
            let mut info: gdi::MONITORINFO = std::mem::zeroed();
            info.cbSize = size_of::<gdi::MONITORINFO>() as u32;
            gdi::GetMonitorInfoW(gdi::MonitorFromWindow(self.hwnd, gdi::MONITOR_DEFAULTTONEAREST), &mut info);
            (info.rcWork, info.rcMonitor)
        }
    }

    /// The window's outer size for a client area of `frame` at the monitor's scale.
    fn outer(&self, frame: Frame) -> (i32, i32) {
        let mut outer = RECT { left: 0, top: 0, right: px(frame.w, self.monitor_dpi), bottom: px(frame.h, self.monitor_dpi) };
        // SAFETY: this thread's own window.
        unsafe { AdjustWindowRectExForDpi(&mut outer, STYLE, 0, wm::WS_EX_APPWINDOW, GetDpiForWindow(self.hwnd)) };
        (outer.right - outer.left, outer.bottom - outer.top)
    }

    /// The first place: the middle of the monitor, at the size the window
    /// opens with, or the smallest one on a small screen. A screen too low
    /// even for that (a handheld, a high scale) gets the window maximised.
    fn place_first(&mut self) {
        let (work, _) = self.monitor();
        let room = (work.right - work.left, work.bottom - work.top);
        let fits = |size: (i32, i32)| room.0 <= 0 || (size.0 <= room.0 && size.1 <= room.1);
        let (mut w, mut h) = self.outer(OPENS);
        if !fits((w, h)) && !self.fixed {
            (w, h) = self.outer(Frame::SMALLEST);
            self.opens_maximised = !fits((w, h));
            (w, h) = (w.min(room.0), h.min(room.1));
        }
        let (x, y) = (work.left + (room.0 - w) / 2, work.top + (room.1 - h) / 2);
        // SAFETY: this thread's own window.
        unsafe { wm::SetWindowPos(self.hwnd, std::ptr::null_mut(), x, y, w, h, wm::SWP_NOZORDER | wm::SWP_NOACTIVATE) };
    }

    /// Takes the client area's size: the scale to draw at, the frame, the
    /// field's font.
    fn resized(&mut self) {
        // SAFETY: this thread's own windows; the old font goes after the new
        // one is in use.
        unsafe {
            let mut client: RECT = std::mem::zeroed();
            wm::GetClientRect(self.hwnd, &mut client);
            if client.right <= 0 || client.bottom <= 0 {
                // Minimised: nothing to lay out.
                return;
            }
            let (dpi, frame) = fitted(self.monitor_dpi, (client.right, client.bottom));
            let rescaled = dpi != self.dpi || self.edit_font.is_null();
            (self.dpi, self.ui.frame) = (dpi, frame);
            if rescaled {
                let old = std::mem::replace(&mut self.edit_font, font(BODY, self.dpi));
                wm::SendMessageW(self.edit, wm::WM_SETFONT, self.edit_font as WPARAM, 1);
                if !old.is_null() {
                    gdi::DeleteObject(old);
                }
            }
        }
        // A picture of another size cannot fade into this one.
        self.fade = None;
    }

    /// Over the whole screen and back. The window's place is kept for the way back.
    fn full_screen(&mut self) {
        // SAFETY: this thread's own window.
        unsafe {
            match self.full.take() {
                None => {
                    let mut place: RECT = std::mem::zeroed();
                    let maximised = wm::IsZoomed(self.hwnd) != 0;
                    if maximised {
                        // Its place as a plain window, not the maximised one.
                        let mut kept: wm::WINDOWPLACEMENT = std::mem::zeroed();
                        kept.length = size_of::<wm::WINDOWPLACEMENT>() as u32;
                        wm::GetWindowPlacement(self.hwnd, &mut kept);
                        place = kept.rcNormalPosition;
                    } else {
                        wm::GetWindowRect(self.hwnd, &mut place);
                    }
                    self.full = Some(Windowed { place, maximised });
                    let (_, all) = self.monitor();
                    wm::SetWindowLongPtrW(self.hwnd, wm::GWL_STYLE, (FULL_STYLE | wm::WS_VISIBLE) as isize);
                    wm::SetWindowPos(self.hwnd, std::ptr::null_mut(), all.left, all.top, all.right - all.left, all.bottom - all.top, wm::SWP_NOZORDER | wm::SWP_FRAMECHANGED);
                }
                Some(before) => {
                    wm::SetWindowLongPtrW(self.hwnd, wm::GWL_STYLE, (STYLE | wm::WS_VISIBLE) as isize);
                    let r = before.place;
                    wm::SetWindowPos(self.hwnd, std::ptr::null_mut(), r.left, r.top, r.right - r.left, r.bottom - r.top, wm::SWP_NOZORDER | wm::SWP_FRAMECHANGED);
                    if before.maximised {
                        wm::ShowWindow(self.hwnd, wm::SW_SHOWMAXIMIZED);
                    }
                }
            }
        }
        self.resized();
    }

    /// Reads the pads and gives what was pressed to the page. The timer goes
    /// on at the pace the reading asks for, and ends when no pad is there or
    /// the window is not in front.
    fn read_pads(&mut self) -> Vec<Do> {
        // SAFETY: plain queries of this thread's own window.
        let in_front = unsafe { wm::GetForegroundWindow() == self.hwnd && wm::IsIconic(self.hwnd) == 0 };
        self.pads_step(in_front)
    }

    fn pads_step(&mut self, in_front: bool) -> Vec<Do> {
        let mut out = Vec::new();
        let now = (self.clock)();
        let pace = if in_front {
            // The player's settings of the game say which pads are read.
            let choice = |key: &str| self.ui.app.pads.get(key).as_deref() != Some("0");
            let pads = self.pads.read(choice("ENGINEHOOK_DUALSENSE"), choice("ENGINEHOOK_GENERIC_PADS"));
            let (presses, family) = self.reader.step(now, &pads);
            // A pad another program translates looks like any other: the
            // player's choice of button pictures says what it is.
            let shapes = self.ui.app.pads.get("ENGINEHOOK_PROMPTS").as_deref() == Some("playstation");
            let family = if shapes { Family::Shapes } else { family.unwrap_or(Family::Letters) };
            out.extend(presses.into_iter().map(|press| self.ui.pad(press, family)));
            self.reader.pace(now)
        } else {
            self.reader.forget();
            self.pads.rest();
            None
        };
        if pace != self.pad_pace {
            // SAFETY: this thread's own window.
            unsafe {
                match pace {
                    Some(ms) => self.pad_pace = (wm::SetTimer(self.hwnd, PAD, ms, None) != 0).then_some(ms),
                    None => {
                        wm::KillTimer(self.hwnd, PAD);
                        self.pad_pace = None;
                    }
                }
            }
        }
        out
    }

    /// A step of the fade; `false`: it is over, and its timer gone.
    fn fade_on(&mut self) -> bool {
        let over = self.fade.as_ref().is_none_or(|fade| kept(((self.clock)() as u32).wrapping_sub(fade.start)).is_none());
        if over && self.fade.take().is_some() {
            // SAFETY: this thread's own window.
            unsafe { wm::KillTimer(self.hwnd, FADE) };
        }
        // SAFETY: as above.
        unsafe { gdi::InvalidateRect(self.hwnd, std::ptr::null(), 0) };
        !over
    }

    /// Writes the folder in force into the path field, when it changed.
    fn fill_path(&mut self) {
        let folder = self.ui.app.config.as_ref().ok().filter(|c| c.game_dir.is_some() || c.game().is_dir());
        let path = folder.map(|c| c.game().display().to_string()).unwrap_or_default();
        if path != self.shown_path {
            // SAFETY: a terminated text to this thread's own control.
            unsafe { wm::SetWindowTextW(self.edit, wide(&path).as_ptr()) };
            self.shown_path = path;
        }
        let locked = self.ui.app.folder_locked(Folder::Game).is_some();
        // SAFETY: as above.
        unsafe { wm::SendMessageW(self.edit, EM_SETREADONLY, WPARAM::from(locked), 0) };
    }

    /// Puts the path field where the page has it, or away.
    fn place_edit(&self) {
        // SAFETY: this thread's own control.
        unsafe {
            match self.ui.scene().edit {
                Some(r) => {
                    let p = |v| px(v, self.dpi);
                    wm::SetWindowPos(self.edit, std::ptr::null_mut(), p(r.x), p(r.y), p(r.w), p(r.h), wm::SWP_NOZORDER | wm::SWP_NOACTIVATE | wm::SWP_SHOWWINDOW);
                }
                None => {
                    wm::ShowWindow(self.edit, wm::SW_HIDE);
                }
            }
        }
    }

    /// Starts the timer while something on the page waits for work that is
    /// alive (the child that prepares, the look at the disks), stops it when
    /// nothing does. The places that move come back.
    fn animate(&mut self) -> Vec<Rect> {
        let alive = self.ui.app.preparing.as_ref().map_or(self.looking, |s| s.working());
        self.ui.phase = (alive && (self.motion)()).then_some(self.frame);
        let moving = if self.ui.phase.is_some() { self.ui.scene().moving } else { Vec::new() };
        let moves = !moving.is_empty();
        if moves != self.animating {
            // SAFETY: this thread's own window.
            unsafe {
                if moves {
                    self.animating = wm::SetTimer(self.hwnd, ANIMATION, FRAME_MS, None) != 0;
                } else {
                    wm::KillTimer(self.hwnd, ANIMATION);
                    self.animating = false;
                }
            }
        }
        moving
    }

    /// The next frame: only what moves is drawn again.
    fn tick(&mut self) {
        self.frame = self.frame.wrapping_add(1);
        let moving = self.animate();
        if !moving.is_empty() && self.fade.is_none() {
            invalidate(self.hwnd, &moving, self.dpi);
        } else {
            // SAFETY: this thread's own window.
            unsafe { gdi::InvalidateRect(self.hwnd, std::ptr::null(), 0) };
        }
    }

    /// Shows the state as it is now. Another place (a page, a step, a list)
    /// fades in from the picture that shows, where Windows lets things move;
    /// everything else is drawn at once.
    fn draw(&mut self) {
        let quick = std::mem::take(&mut self.ui.quick);
        let place = Some(self.ui.place());
        let moved = std::mem::replace(&mut self.shown_place, place) != place;
        if moved && !quick && (self.motion)() {
            if let Some(canvas) = &self.canvas {
                let start = (self.clock)() as u32;
                // SAFETY: this thread's own window.
                if unsafe { wm::SetTimer(self.hwnd, FADE, FADE_FRAME_MS, None) } != 0 {
                    self.fade = Some(Fade { old: canvas.pixels_now(), start });
                }
            }
        }
        self.animate();
        self.place_edit();
        let field = self.ui.focus == Some(Id::GamePath) && self.ui.scene().edit.is_some();
        // SAFETY: this thread's own windows.
        unsafe {
            if wm::GetForegroundWindow() == self.hwnd {
                SetFocus(if field { self.edit } else { self.hwnd });
            }
            gdi::InvalidateRect(self.hwnd, std::ptr::null(), 0);
        }
    }

    /// Looks at the disks on a thread of its own.
    fn start_look(&mut self) {
        if self.looking {
            self.again = true;
            return;
        }
        let Some(question) = self.ui.app.question() else { return };
        let (slot, hwnd) = (self.look.clone(), self.hwnd as usize);
        let spawned = std::thread::Builder::new().name("launcher-look".into()).spawn(move || {
            let answer = question.answer();
            *slot.lock().unwrap_or_else(PoisonError::into_inner) = Some(answer);
            // SAFETY: a message to a window that may be gone: then it fails.
            unsafe { wm::PostMessageW(hwnd as HWND, LOOKED, 0, 0) };
        });
        self.looking = spawned.is_ok();
    }

    /// Counts the driver's cache on a thread of its own: Play does not wait
    /// for it, and a start ends it.
    fn count_driver_cache(&self) {
        let Ok(config) = &self.ui.app.config else { return };
        let (cache, hwnd) = (config.cache_dir.clone(), self.hwnd as usize);
        super::driver_cache::allow();
        // Without the thread nothing is offered.
        let _ = std::thread::Builder::new().name("launcher-count".into()).spawn(move || {
            let frees = super::driver_cache::look(&cache) >> 20;
            // SAFETY: a message to a window that may be gone: then it fails.
            unsafe { wm::PostMessageW(hwnd as HWND, COUNTED, frees as WPARAM, 0) };
        });
    }

    /// Deletes the old shader sets on a thread of its own.
    fn delete_old_shaders(&mut self) {
        let Some((data, cache)) = self.ui.app.delete_old_shaders() else { return };
        let (slot, hwnd) = (self.deleted.clone(), self.hwnd as usize);
        let spawned = std::thread::Builder::new().name("launcher-delete".into()).spawn(move || {
            let answer = super::old_shaders::delete(&data, &cache);
            *slot.lock().unwrap_or_else(PoisonError::into_inner) = Some(answer);
            // SAFETY: a message to a window that may be gone: then it fails.
            unsafe { wm::PostMessageW(hwnd as HWND, DELETED, 0, 0) };
        });
        if let Err(e) = spawned {
            self.ui.app.old_shaders_deleted(Err(format!("Nothing was deleted: {e}")));
        }
    }

    fn looked(&mut self) {
        self.looking = false;
        let answer = self.look.lock().unwrap_or_else(PoisonError::into_inner).take();
        if std::mem::take(&mut self.again) {
            self.start_look();
        } else if let Some(answer) = answer {
            self.ui.app.looked(answer);
            self.ui.settle();
            if self.ui.app.preparing.is_none() {
                self.count_driver_cache();
            }
        }
        self.draw();
    }

    /// Takes a path written in the field or dropped on the window.
    fn take_path(&mut self, path: Option<PathBuf>) {
        let written = path.is_none();
        let path = path.unwrap_or_else(|| PathBuf::from(text_of(self.edit).trim().trim_matches('"')));
        if path.as_os_str().is_empty() || written && path == Path::new(&self.shown_path) {
            return;
        }
        self.ui.app.set_folder(Folder::Game, Some(&path));
        self.fill_path();
        self.start_look();
        self.draw();
    }

    fn paint(&mut self) {
        let scene = self.ui.scene();
        let now = (self.clock)() as u32;
        let fade = self.fade.as_ref().and_then(|fade| Some((fade.old.as_slice(), kept(now.wrapping_sub(fade.start))?)));
        let frame = self.ui.frame;
        paint(self.hwnd, &mut self.canvas, self.dpi, self.icon, &scene, (frame.w, frame.h), fade);
    }

    fn place(&self, lparam: LPARAM) -> (i32, i32) {
        place(lparam, self.dpi)
    }
}

fn text_of(edit: HWND) -> String {
    // SAFETY: the buffer is as long as it says.
    unsafe {
        let mut text = vec![0u16; wm::GetWindowTextLengthW(edit).max(0) as usize + 1];
        let len = wm::GetWindowTextW(edit, text.as_mut_ptr(), text.len() as i32).max(0) as usize;
        String::from_utf16_lossy(&text[..len])
    }
}

/// The guide on upscalers of this very build, as a file a text editor can open.
fn write_guide(folder: &Path) -> Result<PathBuf> {
    let file = folder.join("upscaler.md");
    let text = include_str!("../../../../docs/upscaler.md");
    enginehook_contract::durable::save(&file, text).with_context(|| format!("writing {}", file.display()))?;
    Ok(file)
}

/// Does what an input asked for. The state is not borrowed while Windows
/// shows something of its own: its messages come back to [`proc`].
fn perform(cell: &RefCell<Window>, what: Do) {
    let hwnd = cell.borrow().hwnd;
    match what {
        Do::Nothing => return,
        Do::Draw => {}
        Do::Look => {
            let mut w = cell.borrow_mut();
            w.fill_path();
            w.start_look();
        }
        Do::TakePath => cell.borrow_mut().take_path(None),
        Do::Pick(folder) => {
            let from = cell.borrow().ui.app.config.as_ref().map(|c| c.folder(folder)).unwrap_or_default();
            let title = match folder {
                Folder::Game => words::browse_title_game(),
                Folder::Data => words::browse_title_data(),
                Folder::Cache => words::browse_title_cache(),
            };
            if let Some(picked) = dialogs::pick_folder(hwnd, title, &from) {
                let mut w = cell.borrow_mut();
                w.ui.app.set_folder(folder, Some(&picked));
                w.fill_path();
                w.start_look();
            }
        }
        Do::OpenFolder(wanted) => {
            let opened = data_folder::open().and_then(|c| if wanted == Wanted::Logs { c.logs() } else { Ok(c.data_dir) });
            match opened {
                Ok(folder) => dialogs::open_folder(hwnd, &folder),
                Err(e) => cell.borrow_mut().ui.app.notice = Some(super::app::Notice::new(true, format!("{e:#}"))),
            }
        }
        Do::OpenText(file) => dialogs::open_text(hwnd, &file),
        Do::OpenGuide => match data_folder::open().and_then(|c| write_guide(&c.data_dir)) {
            Ok(file) => {
                dialogs::open_text(hwnd, &file);
                cell.borrow_mut().ui.app.say(false, words::upscaler_guide_open().to_owned());
            }
            Err(e) => cell.borrow_mut().ui.app.say(true, format!("{e:#}")),
        },
        Do::Copy(text) => {
            if let Err(e) = dialogs::copy(hwnd, &text) {
                cell.borrow_mut().ui.app.say(true, format!("Not copied: {e}"));
            }
        }
        Do::Start(kind) => {
            if let Ok(program) = std::env::current_exe() {
                let window = hwnd as usize;
                // SAFETY: a message to a window that may be gone: then it fails.
                let news = move || unsafe {
                    wm::PostMessageW(window as HWND, PROGRESS, 0, 0);
                };
                let mut w = cell.borrow_mut();
                w.ui.app.start(&program, kind, news);
                w.ui.focus = None;
            }
        }
        Do::DeleteOldShaders => cell.borrow_mut().delete_old_shaders(),
        Do::FullScreen => cell.borrow_mut().full_screen(),
        Do::Close => {
            // SAFETY: as above.
            unsafe { wm::DestroyWindow(hwnd) };
            return;
        }
    }
    cell.borrow_mut().draw();
}

/// Looks at what the preparing child left; `true`: the window is gone.
fn follow(cell: &RefCell<Window>) -> bool {
    let mut w = cell.borrow_mut();
    let running = w.ui.app.follow();
    w.ui.settle();
    if !w.closing && w.ui.app.goes_on() {
        drop(w);
        perform(cell, Do::Start(super::session::Kind::Prepare));
        return false;
    }
    let over = w.ui.app.preparing.is_none();
    if over && running.is_none() && !w.closing {
        // The converted files and the shader sets have changed.
        w.fill_path();
        w.start_look();
        return false;
    }
    if !over {
        return false;
    }
    if let Some(running) = running {
        // The game was started long ago: Windows would leave its window
        // behind the others.
        // SAFETY: a plain call.
        unsafe { wm::AllowSetForegroundWindow(running.pid()) };
        w.end = Some(End::Started(running));
    }
    // The game reads the pads from here on.
    w.pads.rest();
    let hwnd = w.hwnd;
    drop(w);
    // SAFETY: this thread's own window; the state is free.
    unsafe { wm::DestroyWindow(hwnd) };
    true
}

/// The keys of the window, before the path field sees them.
fn takes(cell: &RefCell<Window>, msg: &wm::MSG) -> bool {
    let edit = cell.borrow().edit;
    // The field's own menu is light and says nothing the keys do not do.
    if msg.message == wm::WM_RBUTTONUP && msg.hwnd == edit {
        return true;
    }
    let waits = cell.borrow().ui.waits_for_key();
    // Alt and F10 come as system keys.
    if waits && matches!(msg.message, wm::WM_KEYDOWN | wm::WM_SYSKEYDOWN) {
        let what = cell.borrow_mut().ui.take_key(super::keys::of_message(msg.wParam as u16, msg.lParam));
        perform(cell, what);
        return true;
    }
    if msg.message == wm::WM_CHAR && msg.hwnd != edit {
        let what = char::from_u32(msg.wParam as u32).and_then(|letter| cell.borrow_mut().ui.letter(letter));
        return what.map(|what| perform(cell, what)).is_some();
    }
    if msg.message != wm::WM_KEYDOWN {
        return false;
    }
    // SAFETY: a plain query.
    let shift = unsafe { GetKeyState(i32::from(VK_SHIFT)) } < 0;
    let mut w = cell.borrow_mut();
    if msg.hwnd == edit {
        w.ui.focus = Some(Id::GamePath);
    }
    let done = w.ui.key(msg.wParam as u16, shift);
    drop(w);
    done.map(|what| perform(cell, what)).is_some()
}

unsafe extern "system" fn proc(hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    // SAFETY: the pointer is the state `open` stored, alive while the window
    // is; all of it is on this thread.
    unsafe {
        match msg {
            wm::WM_DESTROY => {
                wm::SetWindowLongPtrW(hwnd, wm::GWLP_USERDATA, 0);
                wm::PostQuitMessage(0);
                return 0;
            }
            // The picture covers all: erasing before it would only flicker.
            // Asked from inside `BeginPaint` too, when the state is in use.
            wm::WM_ERASEBKGND => return 1,
            wm::WM_CTLCOLOREDIT | wm::WM_CTLCOLORSTATIC => {
                gdi::SetTextColor(wparam as gdi::HDC, bgr(p::TEXT));
                gdi::SetBkColor(wparam as gdi::HDC, bgr(p::RAISED));
                return brush(p::RAISED, &FIELD_BRUSH) as LRESULT;
            }
            // It comes from inside our own calls too, when the state is in use:
            // a typed path is taken once they are done.
            wm::WM_COMMAND if lparam != 0 && (wparam >> 16) as u32 == wm::EN_KILLFOCUS => {
                wm::PostMessageW(hwnd, TAKE_PATH, 0, 0);
                return 0;
            }
            _ => {}
        }
        let state = wm::GetWindowLongPtrW(hwnd, wm::GWLP_USERDATA) as *const RefCell<Window>;
        // A message from inside our own calls: Windows' answer is right.
        let handled = state.as_ref().filter(|cell| cell.try_borrow_mut().is_ok()).and_then(|cell| handle(cell, msg, wparam, lparam));
        handled.unwrap_or_else(|| wm::DefWindowProcW(hwnd, msg, wparam, lparam))
    }
}

/// The window's messages; the state is free when this is called.
fn handle(cell: &RefCell<Window>, msg: u32, wparam: WPARAM, lparam: LPARAM) -> Option<LRESULT> {
    let hwnd = cell.borrow().hwnd;
    let preparing = cell.borrow().ui.app.preparing.is_some();
    if cell.borrow().ui.waits_for_key()
        && let Some(key) = mouse_key(msg, wparam)
    {
        let what = cell.borrow_mut().ui.take_key(Some(key));
        perform(cell, what);
        return Some(0);
    }
    let what = match msg {
        wm::WM_PAINT => {
            cell.borrow_mut().paint();
            return Some(0);
        }
        wm::WM_MOUSEMOVE => {
            tell_when_left(hwnd);
            let mut w = cell.borrow_mut();
            let at = w.place(lparam);
            w.ui.pointer(Some(at))
        }
        WM_MOUSELEAVE => cell.borrow_mut().ui.pointer(None),
        wm::WM_LBUTTONDOWN | wm::WM_LBUTTONDBLCLK => {
            // SAFETY: this thread's own window.
            unsafe { SetCapture(hwnd) };
            let mut w = cell.borrow_mut();
            let (x, y) = w.place(lparam);
            w.ui.press(x, y)
        }
        wm::WM_LBUTTONUP => {
            // SAFETY: gives back what the press took.
            unsafe { ReleaseCapture() };
            let mut w = cell.borrow_mut();
            let (x, y) = w.place(lparam);
            w.ui.release(x, y)
        }
        wm::WM_MOUSEWHEEL => cell.borrow_mut().ui.wheel(-i32::from((wparam >> 16) as u16 as i16) * 90 / 120),
        wm::WM_COMMAND if lparam != 0 => {
            // A click in the path field.
            if (wparam >> 16) as u32 == wm::EN_SETFOCUS {
                cell.borrow_mut().ui.focus = Some(Id::GamePath);
            }
            return Some(0);
        }
        // Nothing is read or changed under a preparation.
        TAKE_PATH | RELOAD | wm::WM_DISPLAYCHANGE if preparing => return Some(0),
        wm::WM_DROPFILES if preparing => {
            dropped(wparam as HDROP);
            return Some(0);
        }
        wm::WM_CLOSE if preparing && !cell.borrow().closing => {
            // The item in hand is finished first; a second close does not
            // wait for it, and the child ends by itself.
            let mut w = cell.borrow_mut();
            w.closing = true;
            if let Some(session) = &w.ui.app.preparing {
                session.stop();
            }
            Do::Draw
        }
        wm::WM_TIMER if wparam == ANIMATION => {
            cell.borrow_mut().tick();
            return Some(0);
        }
        wm::WM_TIMER if wparam == FADE => {
            cell.borrow_mut().fade_on();
            return Some(0);
        }
        wm::WM_TIMER if wparam == PAD => return Some(pads(cell)),
        WM_DEVICECHANGE => {
            let mut w = cell.borrow_mut();
            let now = (w.clock)();
            w.reader.look(now);
            drop(w);
            return Some(pads(cell));
        }
        wm::WM_SIZE => {
            let mut w = cell.borrow_mut();
            w.resized();
            w.ui.quick = true;
            Do::Draw
        }
        wm::WM_GETMINMAXINFO => {
            // Never so small that the page's words cannot be read.
            let w = cell.borrow();
            let (width, height) = w.outer(Frame { w: Frame::SMALLEST.w * 6 / 10, h: Frame::SMALLEST.h * 6 / 10 });
            // SAFETY: the message's own structure, valid during it.
            unsafe { (*(lparam as *mut wm::MINMAXINFO)).ptMinTrackSize = windows_sys::Win32::Foundation::POINT { x: width, y: height } };
            return Some(0);
        }
        PROGRESS => {
            if follow(cell) {
                return Some(0);
            }
            // The counts change many times a second: no fade for them.
            cell.borrow_mut().ui.quick = true;
            Do::Draw
        }
        DELETED => {
            let mut w = cell.borrow_mut();
            let answer = w.deleted.lock().unwrap_or_else(PoisonError::into_inner).take();
            if let Some(answer) = answer {
                w.ui.app.old_shaders_deleted(answer);
            }
            Do::Look
        }
        COUNTED => {
            cell.borrow_mut().ui.app.driver_cache.frees = (wparam as u64) << 20;
            Do::Draw
        }
        TAKE_PATH => {
            cell.borrow_mut().take_path(None);
            return Some(0);
        }
        LOOKED => {
            cell.borrow_mut().looked();
            return Some(0);
        }
        // The player comes back, perhaps from an editor or the file manager.
        wm::WM_ACTIVATE if wparam & 0xFFFF != 0 => {
            // SAFETY: as above.
            unsafe { wm::PostMessageW(hwnd, RELOAD, 0, 0) };
            // What a pad holds as the window comes to the front is not for it.
            let mut w = cell.borrow_mut();
            w.reader.forget();
            let now = (w.clock)();
            w.reader.look(now);
            // The window is in front only after this message: read then.
            // SAFETY: this thread's own window.
            w.pad_pace = (unsafe { wm::SetTimer(hwnd, PAD, super::pad::QUICK_MS, None) } != 0).then_some(super::pad::QUICK_MS);
            return None;
        }
        RELOAD | wm::WM_DISPLAYCHANGE => {
            cell.borrow_mut().ui.app.reload();
            Do::Look
        }
        wm::WM_DPICHANGED => {
            // SAFETY: the suggested place, valid during this message.
            let at = unsafe { *(lparam as *const RECT) };
            let mut w = cell.borrow_mut();
            if !w.fixed {
                w.monitor_dpi = (wparam & 0xFFFF) as u32;
            }
            if w.full.is_none() {
                // SAFETY: this thread's own window.
                unsafe { wm::SetWindowPos(hwnd, std::ptr::null_mut(), at.left, at.top, at.right - at.left, at.bottom - at.top, wm::SWP_NOZORDER | wm::SWP_NOACTIVATE) };
            }
            w.resized();
            w.ui.quick = true;
            Do::Draw
        }
        wm::WM_DROPFILES => {
            let path = dropped(wparam as HDROP);
            if path.is_some() {
                cell.borrow_mut().take_path(path);
            }
            return Some(0);
        }
        _ => return None,
    };
    perform(cell, what);
    Some(0)
}

/// Reads the pads and does what they ask.
fn pads(cell: &RefCell<Window>) -> LRESULT {
    let asked = cell.borrow_mut().read_pads();
    for what in asked {
        perform(cell, what);
    }
    0
}

/// The binding a mouse message stands for.
fn mouse_key(msg: u32, wparam: WPARAM) -> Option<u8> {
    use enginehook_keys::bindings::{WHEEL_DOWN, WHEEL_UP};
    let high = (wparam >> 16) as u16 as i16;
    Some(match msg {
        wm::WM_LBUTTONDOWN => 1,
        wm::WM_RBUTTONDOWN => 2,
        wm::WM_MBUTTONDOWN => 4,
        wm::WM_XBUTTONDOWN => if high == 2 { 6 } else { 5 },
        wm::WM_MOUSEWHEEL => if high > 0 { WHEEL_UP } else { WHEEL_DOWN },
        _ => return None,
    })
}

/// The first file or folder of a drop.
fn dropped(drop: HDROP) -> Option<PathBuf> {
    use std::os::windows::ffi::OsStringExt;
    let mut name = vec![0u16; 32_768];
    // SAFETY: the message's own handle, freed once; the buffer's length is given.
    let len = unsafe {
        let len = DragQueryFileW(drop, 0, name.as_mut_ptr(), name.len() as u32);
        DragFinish(drop);
        len as usize
    };
    (len > 0).then(|| std::ffi::OsString::from_wide(&name[..len]).into())
}

#[cfg(test)]
#[path = "window_tests.rs"]
pub(super) mod tests;
