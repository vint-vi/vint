use super::super::child::{During, Failure};
use super::super::disk::Room;
use super::super::game_folder::State;
use super::super::pad::Pads;
use super::super::scene::{Input, Page};
use super::super::session::{Outcome, Session};
use super::*;
use crate::progress::{PIPELINES, Snapshot, TEXTURES};
use enginehook_d3d12::pipeline::ShaderSets;
use enginehook_settings::profiles::Profile;
use windows_sys::Win32::UI::Input::KeyboardAndMouse::{VK_RETURN, VK_UP};

/// A clock the tests set.
static NOW: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

fn now() -> u64 {
    NOW.load(std::sync::atomic::Ordering::Relaxed)
}

/// Whether timer `id` is there: killing it says so.
unsafe fn has_timer(hwnd: HWND, id: usize) -> bool {
    // SAFETY: the caller's live window.
    unsafe { wm::KillTimer(hwnd, id) != 0 }
}

#[test]
fn another_place_fades_in_and_what_changes_in_a_place_is_drawn_at_once() {
    assert_eq!((kept(0), kept(FADE_MS / 2), kept(FADE_MS)), (Some(256), Some(128), None));
    let cell = Window::around(App::for_test());
    (cell.borrow_mut().looking, cell.borrow_mut().motion, cell.borrow_mut().clock) = (true, || true, now);
    cell.borrow_mut().ui.guide = None;
    let hwnd = open(&cell, Some(96)).unwrap();
    let mut w = cell.borrow_mut();
    // A hidden window is never painted: its picture is made here.
    w.canvas = Canvas::new((px(w.ui.frame.w, 96), px(w.ui.frame.h, 96)), 96);
    w.draw();
    w.fade = None;
    // The focus moves, a value changes, the list scrolls: no fade.
    w.ui.key(VK_UP, false);
    w.draw();
    assert!(w.fade.is_none(), "the focus");
    w.ui.show_page(Page::Settings, 0);
    w.ui.quick = true;
    w.draw();
    assert!(w.fade.is_none(), "a change under the hand");
    w.ui.show_page(Page::Settings, 1);
    NOW.store(1_000, std::sync::atomic::Ordering::Relaxed);
    w.draw();
    assert!(w.fade.is_some(), "another theme");
    NOW.store(1_000 + u64::from(FADE_MS) / 2, std::sync::atomic::Ordering::Relaxed);
    assert!(w.fade_on());
    NOW.store(1_000 + u64::from(FADE_MS), std::sync::atomic::Ordering::Relaxed);
    assert!(!w.fade_on() && w.fade.is_none());
    // SAFETY: a hidden window of this thread, made and destroyed here.
    unsafe {
        assert!(!has_timer(hwnd, FADE), "no timer after the fade");
        // Animations turned off in Windows: no fade at all.
        w.motion = || false;
        w.ui.show_page(Page::Play, 0);
        w.draw();
        assert!(w.fade.is_none() && !has_timer(hwnd, FADE));
        drop(w);
        wm::DestroyWindow(hwnd);
    }
}

/// A pad the test holds.
#[derive(Default)]
struct Script {
    /// What the next readings see; the last one stays.
    seen: Vec<Vec<super::super::pad::Seen>>,
    reads: usize,
    rests: usize,
    choices: Option<(bool, bool)>,
}

struct Scripted(std::rc::Rc<RefCell<Script>>);

impl Pads for Scripted {
    fn read(&mut self, sony: bool, others: bool) -> Vec<super::super::pad::Seen> {
        let mut script = self.0.borrow_mut();
        (script.reads, script.choices) = (script.reads + 1, Some((sony, others)));
        if script.seen.len() > 1 { script.seen.remove(0) } else { script.seen.first().cloned().unwrap_or_default() }
    }

    fn rest(&mut self) {
        self.0.borrow_mut().rests += 1;
    }
}

#[test]
fn a_pad_is_read_only_while_the_window_is_in_front_and_rests_otherwise() {
    use super::super::pad::{A, DOWN, QUICK_MS, SLOW_MS, Seen};
    let pad = |buttons: u32| vec![Seen { family: Family::Shapes, buttons, stick: (0.0, 0.0) }];
    let script = std::rc::Rc::new(RefCell::new(Script { seen: vec![pad(0), pad(DOWN), pad(0), pad(A), pad(0)], ..Script::default() }));
    let mut app = App::for_test();
    app.game = State::Found("1.0");
    app.room = Some(Room { converted: true, stored: 0, free: None });
    let cell = Window::around(app);
    (cell.borrow_mut().looking, cell.borrow_mut().clock) = (true, now);
    cell.borrow_mut().ui.guide = None;
    cell.borrow_mut().pads = Box::new(Scripted(script.clone()));
    let hwnd = open(&cell, Some(96)).unwrap();
    let mut w = cell.borrow_mut();
    // SAFETY: a hidden window of this thread, made and destroyed here.
    unsafe {
        // Behind another window: nothing is read and no timer runs.
        assert!(w.read_pads().is_empty(), "the tests' window is never in front");
        assert_eq!((script.borrow().reads, script.borrow().rests, w.pad_pace), (0, 1, None));
        assert!(!has_timer(hwnd, PAD));
        // In front: the first reading counts for nothing, then the presses do.
        assert!(w.pads_step(true).is_empty());
        assert_eq!(w.pad_pace, Some(SLOW_MS), "a pad that only lies there");
        assert_eq!(script.borrow().choices, Some((true, true)), "the player's settings of the game, at their defaults");
        assert_eq!(w.pads_step(true), [Do::Draw]);
        assert_eq!((w.ui.focus, w.ui.input, w.pad_pace), (Some(Id::Play), Input::Pad(Family::Shapes), Some(QUICK_MS)));
        w.pads_step(true);
        assert_eq!(w.pads_step(true), [Do::Start(super::super::session::Kind::Play)]);
        // The window goes behind: the reader rests and the timer ends.
        let rests = script.borrow().rests;
        assert!(w.pads_step(false).is_empty());
        assert_eq!((script.borrow().rests, w.pad_pace), (rests + 1, None));
        assert!(!has_timer(hwnd, PAD));
        // No pad at all: nothing to read again until Windows says one came.
        script.borrow_mut().seen = vec![vec![]];
        NOW.store(60_000, std::sync::atomic::Ordering::Relaxed);
        w.pads_step(true);
        assert_eq!(w.pad_pace, None);
        assert!(!has_timer(hwnd, PAD));
        drop(w);
        wm::SendMessageW(hwnd, WM_DEVICECHANGE, 7, 0);
        assert_eq!(script.borrow().rests, rests + 2, "asked again, and behind the others it rests");
        wm::DestroyWindow(hwnd);
    }
}

/// The window takes any size: the frame follows it, and full screen gives the place back.
#[test]
fn the_frame_follows_the_windows_size_and_full_screen_comes_back() {
    let cell = Window::around(App::for_test());
    cell.borrow_mut().looking = true;
    let hwnd = open(&cell, Some(96)).unwrap();
    // SAFETY: a hidden window of this thread, made and destroyed here.
    unsafe {
        let client = |hwnd| {
            let mut r: RECT = std::mem::zeroed();
            wm::GetClientRect(hwnd, &mut r);
            (r.right, r.bottom)
        };
        let frame = cell.borrow().ui.frame;
        assert_eq!((cell.borrow().dpi, frame), fitted(96, client(hwnd)));
        assert!(frame.w >= Frame::SMALLEST.w && frame.h >= Frame::SMALLEST.h);
        // As small as Windows lets it be: smaller units, never a smaller frame.
        wm::SetWindowPos(hwnd, std::ptr::null_mut(), 0, 0, 200, 150, wm::SWP_NOZORDER | wm::SWP_NOMOVE | wm::SWP_NOACTIVATE);
        let (dpi, small) = (cell.borrow().dpi, cell.borrow().ui.frame);
        assert_eq!((dpi, small), fitted(96, client(hwnd)));
        assert!((48..96).contains(&dpi) && small.w >= Frame::SMALLEST.w && small.h >= Frame::SMALLEST.h, "{dpi} {small:?}");
        assert!(client(hwnd).0 >= px(Frame::SMALLEST.w, 96) * 55 / 100, "the window has a least size");
        let mut before: RECT = std::mem::zeroed();
        wm::GetWindowRect(hwnd, &mut before);
        cell.borrow_mut().full_screen();
        let mut whole: RECT = std::mem::zeroed();
        wm::GetWindowRect(hwnd, &mut whole);
        let (_, monitor) = cell.borrow().monitor();
        assert_eq!((whole.left, whole.top, whole.right, whole.bottom), (monitor.left, monitor.top, monitor.right, monitor.bottom));
        assert_eq!((cell.borrow().dpi, cell.borrow().ui.frame), fitted(96, client(hwnd)));
        cell.borrow_mut().full_screen();
        let mut after: RECT = std::mem::zeroed();
        wm::GetWindowRect(hwnd, &mut after);
        assert_eq!((after.left, after.top, after.right, after.bottom), (before.left, before.top, before.right, before.bottom));
        wm::DestroyWindow(hwnd);
    }
}

#[test]
fn a_typed_path_is_taken_when_the_field_loses_the_focus() {
    let dir = tempfile::tempdir().unwrap();
    let mut app = App::for_test();
    let config = app.config.as_mut().unwrap();
    (config.file, config.program_dir) = (dir.path().join("enginehook.toml"), dir.path().to_path_buf());
    let cell = Window::around(app);
    cell.borrow_mut().looking = true;
    let hwnd = open(&cell, Some(96)).unwrap();
    // SAFETY: a hidden window of this thread, made and destroyed here.
    unsafe {
        let edit = cell.borrow().edit;
        wm::SetWindowTextW(edit, wide(r"C:\no such game").as_ptr());
        {
            // As in a click elsewhere: the message comes while the state is in use.
            let _in_use = cell.borrow_mut();
            wm::SendMessageW(hwnd, wm::WM_COMMAND, (wm::EN_KILLFOCUS as WPARAM) << 16, edit as LPARAM);
        }
        let mut msg: wm::MSG = std::mem::zeroed();
        while wm::PeekMessageW(&mut msg, hwnd, 0, 0, wm::PM_REMOVE) != 0 {
            wm::DispatchMessageW(&msg);
        }
        wm::DestroyWindow(hwnd);
    }
    let game = cell.borrow().ui.app.config.as_ref().unwrap().game();
    assert_eq!(game, Path::new(r"C:\no such game"));
    assert!(std::fs::read_to_string(dir.path().join("enginehook.toml")).unwrap().contains("no such game"));
}

fn textures() -> Snapshot {
    Snapshot { stage: TEXTURES, step: 1, name: "x64/levels/gta6/city_01/streamed_textures.rpf".into(), index: 2, count: 7, done: 41_250, total: 155_714, seconds: 754 }
}

fn pipelines() -> Snapshot {
    Snapshot { stage: PIPELINES, step: 3, name: "precreate.list".into(), index: 0, count: 1, done: 9_310, total: 14_022, seconds: 5_025 }
}

/// Closing the window while the child prepares asks it to stop and waits.
#[test]
fn a_close_during_a_preparation_stops_it_first() {
    let mut app = App::for_test();
    app.preparing = Some(Session::pretend(Some(textures()), None));
    let cell = Window::around(app);
    cell.borrow_mut().looking = true;
    let hwnd = open(&cell, Some(96)).unwrap();
    // SAFETY: a hidden window of this thread, made and destroyed here.
    unsafe {
        wm::SendMessageW(hwnd, wm::WM_CLOSE, 0, 0);
        assert_ne!(wm::IsWindow(hwnd), 0, "it waits for the item in hand");
        assert!(cell.borrow().ui.app.preparing.as_ref().unwrap().stopping());
        wm::SendMessageW(hwnd, PROGRESS, 0, 0);
        assert_ne!(wm::IsWindow(hwnd), 0, "still at work");
        cell.borrow_mut().ui.app.preparing = Some(Session::pretend(None, Some(Outcome::Stopped)));
        wm::SendMessageW(hwnd, PROGRESS, 0, 0);
        assert_eq!(wm::IsWindow(hwnd), 0, "gone with the child");
    }
}

/// Whether the window's timer is there: killing it says so.
unsafe fn timer(hwnd: HWND) -> bool {
    // SAFETY: the caller's live window.
    unsafe { wm::KillTimer(hwnd, ANIMATION) != 0 }
}

#[test]
fn the_timer_runs_only_while_something_alive_is_waited_for() {
    let mut app = App::for_test();
    app.preparing = Some(Session::pretend(None, None));
    let cell = Window::around(app);
    (cell.borrow_mut().looking, cell.borrow_mut().motion) = (true, || true);
    cell.borrow_mut().ui.guide = None;
    let hwnd = open(&cell, Some(96)).unwrap();
    // SAFETY: a hidden window of this thread, made and destroyed here.
    unsafe {
        assert!(cell.borrow().animating);
        wm::SendMessageW(hwnd, wm::WM_TIMER, ANIMATION, 0);
        assert_eq!((cell.borrow().frame, cell.borrow().ui.phase), (1, Some(1)));
        // The child has ended: the next frame is the last.
        cell.borrow_mut().ui.app.preparing = Some(Session::pretend(None, Some(Outcome::Stopped)));
        wm::SendMessageW(hwnd, wm::WM_TIMER, ANIMATION, 0);
        assert!(!cell.borrow().animating && cell.borrow().ui.phase.is_none());
        assert!(!timer(hwnd), "no timer left");
        // The Play page while it checks, then with the answer.
        cell.borrow_mut().ui.app.preparing = None;
        cell.borrow_mut().draw();
        assert!(cell.borrow().animating);
        assert_eq!(cell.borrow().ui.scene().moving.len(), 3, "the folder, the line under Play and the drive");
        cell.borrow_mut().looking = false;
        cell.borrow_mut().draw();
        assert!(!cell.borrow().animating && !timer(hwnd));
        // Animations turned off in Windows: a still sign.
        (cell.borrow_mut().looking, cell.borrow_mut().motion) = (true, || false);
        cell.borrow_mut().draw();
        assert!(!cell.borrow().animating && cell.borrow().ui.scene().moving.is_empty());
        wm::DestroyWindow(hwnd);
    }
}

/// A frame draws only what moves, and the picture is the same as drawn whole.
#[test]
fn a_part_drawn_again_is_the_whole_drawn_again() {
    let mut ui = Ui::new(App::for_test());
    ui.app.preparing = Some(Session::pretend(Some(Snapshot { done: 0, total: 0, ..textures() }), None));
    for dpi in [96, 144] {
        let frame = ui.frame;
        let size = (px(frame.w, dpi), px(frame.h, dpi));
        let whole = Rect::new(0, 0, frame.w + 1, frame.h + 1);
        let (mut part, mut all) = (Canvas::new(size, dpi).unwrap(), Canvas::new(size, dpi).unwrap());
        ui.phase = Some(3);
        ui.scene().draw(&mut part, whole, std::ptr::null_mut());
        ui.phase = Some(4);
        let next = ui.scene();
        for r in &next.moving {
            part.limit(Some(RECT { left: px(r.x, dpi) - 1, top: px(r.y, dpi) - 1, right: px(r.right(), dpi) + 1, bottom: px(r.bottom(), dpi) + 1 }));
            next.draw(&mut part, whole, std::ptr::null_mut());
        }
        next.draw(&mut all, whole, std::ptr::null_mut());
        assert!(part.pixels_now() == all.pixels_now(), "{dpi}");
    }
}

/// The window's own picture as a bitmap file, without the desktop.
pub(in crate::launcher) unsafe fn capture(hwnd: HWND, file: &Path) {
    // `PrintWindow` with the content the desktop composes.
    #[link(name = "user32")]
    unsafe extern "system" {
        fn PrintWindow(hwnd: HWND, dc: gdi::HDC, flags: u32) -> i32;
    }
    // SAFETY: the caller's live window; everything made here is released.
    unsafe {
        let mut r: RECT = std::mem::zeroed();
        wm::GetWindowRect(hwnd, &mut r);
        let (w, h) = (r.right - r.left, r.bottom - r.top);
        let screen = gdi::GetDC(std::ptr::null_mut());
        let dc = gdi::CreateCompatibleDC(screen);
        let bitmap = gdi::CreateCompatibleBitmap(screen, w, h);
        let old = gdi::SelectObject(dc, bitmap);
        // The frame and the title. The client area it gives may be of a
        // moment before the drawing: that part comes from the window itself.
        assert_ne!(PrintWindow(hwnd, dc, 2), 0);
        let mut client: RECT = std::mem::zeroed();
        wm::GetClientRect(hwnd, &mut client);
        let mut origin = windows_sys::Win32::Foundation::POINT { x: 0, y: 0 };
        gdi::ClientToScreen(hwnd, &mut origin);
        let own = gdi::GetDCEx(hwnd, std::ptr::null_mut(), gdi::DCX_CACHE);
        assert_ne!(gdi::BitBlt(dc, origin.x - r.left, origin.y - r.top, client.right, client.bottom, own, 0, 0, gdi::SRCCOPY), 0);
        gdi::ReleaseDC(hwnd, own);
        gdi::SelectObject(dc, old);
        let mut info: gdi::BITMAPINFO = std::mem::zeroed();
        info.bmiHeader.biSize = 40;
        (info.bmiHeader.biWidth, info.bmiHeader.biHeight) = (w, h);
        (info.bmiHeader.biPlanes, info.bmiHeader.biBitCount) = (1, 32);
        let mut pixels = vec![0u8; (w * h * 4) as usize];
        gdi::GetDIBits(dc, bitmap, 0, h as u32, pixels.as_mut_ptr().cast(), &mut info, gdi::DIB_RGB_COLORS);
        gdi::DeleteObject(bitmap);
        gdi::DeleteDC(dc);
        gdi::ReleaseDC(std::ptr::null_mut(), screen);
        let mut out = b"BM".to_vec();
        out.extend((54 + pixels.len() as u32).to_le_bytes());
        out.extend([0; 4]);
        out.extend(54u32.to_le_bytes());
        out.extend(40u32.to_le_bytes());
        out.extend(w.to_le_bytes());
        out.extend(h.to_le_bytes());
        out.extend([1, 0, 32, 0]);
        out.extend([0; 24]);
        out.extend(pixels);
        std::fs::write(file, out).unwrap();
    }
}

/// Pictures of every page beside the test program, for a look at them. The
/// windows stay behind the others and never take the focus.
#[test]
#[ignore = "opens windows"]
fn picture_the_pages() {
    let folder = std::env::current_exe().unwrap().with_file_name("launcher-pictures");
    std::fs::create_dir_all(&folder).unwrap();
    let room = |free: u64| Room { converted: false, stored: 0, free: Some(free << 30) };
    let game = |app: &mut App, state: State, room: Room| {
        app.config.as_mut().unwrap().game_dir = (state != State::NotChosen).then(|| PathBuf::from(r"D:\Games\My copy of the game"));
        let pc = super::super::pc::Pc { card: Some("AMD Radeon RX 7900 XTX".into()), memory: Some(32 << 30), avx2: true };
        app.looked(Look { game: state, room, hashed: None, shaders: Ok(ShaderSets { current: 1_300 << 20, old: 3, old_list: false, old_bytes: 3_700 << 20 }), pc: Some(pc) });
    };
    type Set = Box<dyn Fn(&mut Ui)>;
    let line = "STRICT STOP seam=upscaler refusal=fsr4-model-not-supported model=\"INT8 Lite\" reason=\"the FidelityFX library does not offer this model on this graphics card; choose another FSR 4 model or upscaler in the settings\" at=crates/enginehook-d3d12/src/upscale/model.rs:1";
    let found = move |ui: &mut Ui| game(&mut ui.app, State::Found("1.0.2.1"), room(412));
    let ended = move |ui: &mut Ui, outcome: Outcome| {
        found(ui);
        ui.app.preparing = Some(Session::pretend(None, Some(outcome)));
        ui.app.follow();
    };
    let settings = |group: usize| -> Set { Box::new(move |ui| ui.show_page(Page::Settings, group)) };
    let shots: Vec<(&str, Set)> = vec![
        ("play-first-start", Box::new(move |ui| game(&mut ui.app, State::NotChosen, room(412)))),
        ("play-valid", Box::new(found)),
        ("play-invalid", Box::new(move |ui| game(&mut ui.app, State::Missing(vec!["levels.rpf".into(), "packs.rpf".into()]), room(96)))),
        ("play-no-executable", Box::new(move |ui| game(&mut ui.app, State::NoExecutable, room(412)))),
        (
            "play-failed",
            Box::new(move |ui| {
                found(ui);
                ui.app.failure = Some(Failure { during: During::Game, code: "0xC0000409".into(), line: Some(line.into()), log: Some("a.log".into()) });
            }),
        ),
        (
            "play-bad-toml",
            Box::new(|ui| ui.app.config = Err("parsing D:\\EngineHook\\enginehook.toml: TOML parse error at line 2, column 1: unknown field `game_folder`, expected one of `game_dir`, `cache_dir`, `data_dir`".into())),
        ),
        ("preparing-checking", Box::new(|ui| ui.app.preparing = Some(Session::pretend(None, None)))),
        ("play-checking", Box::new(|_| {})),
        ("preparing-ready", Box::new(|ui| ui.app.preparing = Some(Session::pretend(Some(Snapshot { done: 0, total: 0, ..textures() }), None)))),
        ("preparing", Box::new(|ui| ui.app.preparing = Some(Session::pretend(Some(textures()), None)))),
        ("preparing-pipelines", Box::new(|ui| ui.app.preparing = Some(Session::pretend(Some(pipelines()), None)))),
        (
            "preparing-stopping",
            Box::new(|ui| {
                let session = Session::pretend(Some(textures()), None);
                session.stop();
                ui.app.preparing = Some(session);
            }),
        ),
        ("preparing-stopped", Box::new(move |ui| ended(ui, Outcome::Stopped))),
        (
            "preparing-failed",
            Box::new(move |ui| {
                let line = "Error: textures: STRICT STOP seam=convert refusal=cache-io reason=\"not enough space on the disk\"";
                ended(ui, Outcome::Failed(Failure { during: During::Preparation, code: "1".into(), line: Some(line.into()), log: Some("a.log".into()) }));
            }),
        ),
        (
            "settings-old-shaders",
            Box::new(move |ui| {
                found(ui);
                ui.show_page(Page::Settings, 6);
                ui.app.shaders.confirm = true;
            }),
        ),
        ("settings-display", settings(0)),
        (
            "settings-list",
            Box::new(|ui| {
                ui.show_page(Page::Settings, 0);
                ui.focus = Some(Id::Row(2));
                ui.key(VK_RETURN, false);
            }),
        ),
        ("settings-graphics", settings(1)),
        (
            "settings-graphics-changed",
            Box::new(|ui| {
                let settings = ui.app.settings.as_mut().unwrap();
                settings.set_profile(Profile::Ps5);
                settings.title[0] = Some(0);
                ui.show_page(Page::Settings, 1);
                // The keyboard's ring on the first row; no key that changes it.
                ui.focus = Some(Id::Row(1));
                ui.key(VK_UP, false);
            }),
        ),
        ("settings-advanced", settings(2)),
        (
            "settings-advanced-not-supported",
            Box::new(|ui| {
                ui.show_page(Page::Settings, 2);
                ui.focus = Some(Id::Deed(0));
                ui.key(VK_UP, false);
                ui.key(VK_RETURN, false);
                ui.wheel(300);
            }),
        ),
        (
            "settings-search",
            Box::new(|ui| {
                ui.show_page(Page::Settings, 0);
                for letter in "shadow".chars() {
                    ui.letter(letter);
                }
            }),
        ),
        ("settings-game", settings(3)),
        ("settings-controls", settings(4)),
        ("settings-preparation", Box::new(move |ui| {
            found(ui);
            ui.show_page(Page::Settings, 6);
        })),
        ("settings-fixes", settings(7)),
        ("settings-folders", settings(8)),
        (
            "settings-bad-file",
            Box::new(|ui| {
                ui.show_page(Page::Settings, 0);
                ui.app.settings = Err("line 3: fps_cap cannot be 61fps".into());
            }),
        ),
    ];
    // SAFETY: windows of this thread, made and destroyed here.
    unsafe {
        SetThreadDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
        for dpi in [96u32, 144] {
            for (name, set) in &shots {
                let cell = Window::around(App::for_test());
                if let (Ok(config), "settings-folders") = (&mut cell.borrow_mut().ui.app.config, *name) {
                    (config.data_dir, config.cache_dir) = (r"D:\EngineHook\data".into(), r"D:\EngineHook\data\cache".into());
                }
                cell.borrow_mut().ui.guide = None;
                set(&mut cell.borrow_mut().ui);
                // No look at the disks: the pictures' states are made up.
                cell.borrow_mut().looking = true;
                let hwnd = open(&cell, Some(dpi)).unwrap();
                wm::SetWindowPos(hwnd, wm::HWND_BOTTOM, 0, 0, 0, 0, wm::SWP_NOMOVE | wm::SWP_NOSIZE | wm::SWP_NOACTIVATE | wm::SWP_SHOWWINDOW);
                gdi::UpdateWindow(hwnd);
                let mut msg: wm::MSG = std::mem::zeroed();
                while wm::PeekMessageW(&mut msg, std::ptr::null_mut(), 0, 0, wm::PM_REMOVE) != 0 {
                    wm::DispatchMessageW(&msg);
                }
                capture(hwnd, &folder.join(format!("{name}-{}.bmp", dpi * 100 / 96)));
                wm::DestroyWindow(hwnd);
                while wm::PeekMessageW(&mut msg, std::ptr::null_mut(), 0, 0, wm::PM_REMOVE) != 0 {}
            }
        }
    }
}
