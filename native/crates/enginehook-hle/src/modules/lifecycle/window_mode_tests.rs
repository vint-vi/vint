use super::*;

fn rect(left: i32, top: i32, right: i32, bottom: i32) -> Rect {
    (left, top, right, bottom)
}

fn windowed(window: usize, maximized: bool) -> Windowed {
    let style = wm::WS_OVERLAPPEDWINDOW | wm::WS_VISIBLE | if maximized { wm::WS_MAXIMIZE } else { 0 };
    Windowed { window, style, ex: wm::WS_EX_WINDOWEDGE, rect: rect(100, 50, 2676, 1539), maximized }
}

#[test]
fn toggle_enters_over_the_monitor_then_gives_the_saved_shape_back() {
    let mut modes = Modes::new();
    let monitor = rect(0, 0, 3840, 2160);
    let before = windowed(7, false);
    assert!(!modes.is_fullscreen(7));
    let Step::Enter { style, ex, area } = modes.toggle(before, monitor) else { panic!("expected enter") };
    assert_eq!(area, monitor);
    assert_eq!(style, wm::WS_POPUP | wm::WS_VISIBLE);
    assert_eq!(ex, 0);
    assert!(modes.is_fullscreen(7));
    // The live shape while fullscreen (popup at the monitor) is not what comes back.
    let during = Windowed { style, ex, rect: monitor, ..before };
    assert_eq!(modes.toggle(during, monitor), Step::Leave(before));
    assert!(!modes.is_fullscreen(7));
}

#[test]
fn a_second_monitor_rect_is_used_as_given() {
    let mut modes = Modes::new();
    let right = rect(3840, -200, 6400, 1240);
    let Step::Enter { area, .. } = modes.toggle(windowed(7, false), right) else { panic!("expected enter") };
    assert_eq!(area, right);
}

#[test]
fn maximised_window_comes_back_maximised() {
    let mut modes = Modes::new();
    let before = windowed(9, true);
    let Step::Enter { style, .. } = modes.toggle(before, rect(0, 0, 2560, 1440)) else { panic!("expected enter") };
    assert_eq!(style & wm::WS_MAXIMIZE, 0);
    let Step::Leave(saved) = modes.toggle(before, rect(0, 0, 2560, 1440)) else { panic!("expected leave") };
    assert!(saved.maximized);
    assert_eq!(saved.rect, before.rect);
}

#[test]
fn a_window_that_entered_before_its_first_show_leaves_visible() {
    let mut modes = Modes::new();
    let monitor = rect(0, 0, 1920, 1080);
    let shown = windowed(7, false);
    let hidden = Windowed { style: shown.style & !wm::WS_VISIBLE, ..shown };
    let Step::Enter { style, ex, .. } = modes.toggle(hidden, monitor) else { panic!("expected enter") };
    let during = Windowed { style: style | wm::WS_VISIBLE, ex, rect: monitor, ..hidden };
    assert_eq!(modes.toggle(during, monitor), Step::Leave(shown));
}

#[test]
fn another_window_does_not_leave_the_saved_one() {
    let mut modes = Modes::new();
    modes.toggle(windowed(1, false), rect(0, 0, 1920, 1080));
    assert!(!modes.is_fullscreen(2));
    assert!(matches!(modes.toggle(windowed(2, false), rect(0, 0, 1920, 1080)), Step::Enter { .. }));
    assert!(modes.is_fullscreen(2) && !modes.is_fullscreen(1));
}

#[test]
fn borderless_style_drops_the_frame_and_keeps_the_rest() {
    let style = wm::WS_OVERLAPPEDWINDOW | wm::WS_VISIBLE | wm::WS_MAXIMIZE;
    let ex = wm::WS_EX_WINDOWEDGE | wm::WS_EX_CLIENTEDGE | wm::WS_EX_TOPMOST;
    let (s, e) = borderless_style(style, ex);
    assert_eq!(s, wm::WS_POPUP | wm::WS_VISIBLE);
    assert_eq!(e, wm::WS_EX_TOPMOST);
    assert_eq!(borderless_style(s, e), (s, e));
}

#[test]
fn f11_is_told_from_other_keys() {
    assert!(is_f11(wm::WM_KEYDOWN, VK_F11));
    assert!(is_f11(wm::WM_KEYUP, VK_F11));
    assert!(is_f11(wm::WM_SYSKEYDOWN, VK_F11));
    assert!(!is_f11(wm::WM_KEYDOWN, 0x79));
    assert!(!is_f11(wm::WM_CHAR, VK_F11));
}

/// A real window, far off the screen, that enters before its first show.
#[test]
fn a_real_window_stays_visible_after_it_leaves() {
    let null = std::ptr::null_mut();
    unsafe {
        let hwnd = wm::CreateWindowExW(
            wm::WS_EX_TOOLWINDOW | wm::WS_EX_NOACTIVATE, windows_sys::w!("STATIC"), windows_sys::w!("mode"),
            wm::WS_OVERLAPPEDWINDOW, -32000, -32000, 320, 180, null, null, null, std::ptr::null(),
        );
        assert!(!hwnd.is_null());
        // As the launcher's start does it, but nothing of it may be seen.
        let Step::Enter { style, ex, .. } = modes().toggle(current(hwnd).unwrap(), rect(0, 0, 0, 0)) else { panic!("expected enter") };
        apply(hwnd, Step::Enter { style, ex, area: rect(-32000, -32000, -31360, -31640) });
        wm::ShowWindow(hwnd, wm::SW_SHOWNOACTIVATE);
        assert_ne!(wm::IsWindowVisible(hwnd), 0);
        toggle(hwnd);
        assert!(!modes().is_fullscreen(hwnd as usize));
        let visible = wm::IsWindowVisible(hwnd);
        wm::DestroyWindow(hwnd);
        assert_ne!(visible, 0);
    }
}
