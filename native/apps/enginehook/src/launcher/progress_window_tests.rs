use super::super::window::tests::capture;
use super::*;
use crate::progress::{PIPELINES, TEXTURES};

fn textures() -> Option<Snapshot> {
    Some(Snapshot { stage: TEXTURES, step: 1, name: "x64/levels/gta6/city_01/streamed_textures.rpf".into(), index: 2, count: 7, done: 41_250, total: 155_714, seconds: 754 })
}

fn pipelines() -> Option<Snapshot> {
    Some(Snapshot { stage: PIPELINES, step: 3, name: "precreate.list".into(), index: 0, count: 1, done: 9_310, total: 14_022, seconds: 5_025 })
}

fn state(now: fn() -> Option<Snapshot>) -> RefCell<State> {
    RefCell::new(State { now, ..State::new(Arc::default()) })
}

#[test]
fn the_keyboard_reaches_stop_and_skip() {
    let cell = state(pipelines);
    assert!(make(&cell, Some(144)));
    let hwnd = cell.borrow().hwnd;
    // SAFETY: a hidden window of this thread, made and destroyed here.
    unsafe {
        let mut seen = Vec::new();
        for _ in 0..2 {
            wm::SendMessageW(hwnd, wm::WM_KEYDOWN, usize::from(VK_TAB), 0);
            seen.push(cell.borrow().hot.focus.unwrap());
        }
        assert!(seen.contains(&Id::Stop) && seen.contains(&Id::Skip), "{seen:?}");
        wm::DestroyWindow(hwnd);
    }
}

/// `BeginPaint` asks for it while the picture is being drawn: Windows' own
/// answer would show an empty window until the picture is there.
#[test]
fn nothing_is_erased_while_the_picture_is_drawn() {
    let cell = state(textures);
    assert!(make(&cell, Some(144)));
    let hwnd = cell.borrow().hwnd;
    // SAFETY: a hidden window of this thread; its own context is given back.
    unsafe {
        let dc = gdi::GetDC(hwnd);
        let in_use = cell.borrow_mut();
        assert_eq!(wm::SendMessageW(hwnd, wm::WM_ERASEBKGND, dc as usize, 0), 1);
        drop(in_use);
        gdi::ReleaseDC(hwnd, dc);
        wm::DestroyWindow(hwnd);
    }
}

#[test]
fn the_small_window_animates_only_when_windows_does() {
    let cell = state(|| None);
    cell.borrow_mut().motion = || true;
    let first = cell.borrow().scene().moving;
    assert_eq!(first.len(), 1, "the spinner before the first step");
    cell.borrow_mut().motion = || false;
    assert!(cell.borrow().scene().moving.is_empty());
}

/// Pictures beside the test program, for a look at them. The window stays
/// behind the others and never takes the focus.
#[test]
#[ignore = "opens windows"]
fn picture_the_small_window() {
    let folder = std::env::current_exe().unwrap().with_file_name("launcher-pictures");
    std::fs::create_dir_all(&folder).unwrap();
    for (name, now) in [("direct-start", textures as fn() -> Option<Snapshot>), ("direct-start-pipelines", pipelines)] {
        let cell = state(now);
        assert!(make(&cell, Some(144)));
        let hwnd = cell.borrow().hwnd;
        // SAFETY: a window of this thread, made and destroyed here.
        unsafe {
            wm::SetWindowPos(hwnd, wm::HWND_BOTTOM, 0, 0, 0, 0, wm::SWP_NOMOVE | wm::SWP_NOSIZE | wm::SWP_NOACTIVATE | wm::SWP_SHOWWINDOW);
            gdi::UpdateWindow(hwnd);
            let mut msg: wm::MSG = std::mem::zeroed();
            while wm::PeekMessageW(&mut msg, std::ptr::null_mut(), 0, 0, wm::PM_REMOVE) != 0 {
                wm::DispatchMessageW(&msg);
            }
            capture(hwnd, &folder.join(format!("{name}-150.bmp")));
            wm::DestroyWindow(hwnd);
            while wm::PeekMessageW(&mut msg, std::ptr::null_mut(), 0, 0, wm::PM_REMOVE) != 0 {}
        }
    }
}
