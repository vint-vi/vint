use super::super::app::{Look, Notice};
use super::super::browse::Entry as Listed;
use super::super::pc::Pc;
use super::super::scene::Family;
use super::super::canvas::{Canvas, Fit, Rect};
use super::super::child::{During, Failure};
use super::super::disk::Room;
use super::super::game_folder::State;
use super::super::options::groups;
use super::super::driver_cache::DriverCache;
use super::super::old_shaders::{self, OldShaders};
use super::super::session::Session;
use super::*;
use crate::progress::{CHECK, COMPACT, STEPS, Snapshot};
use enginehook_d3d12::pipeline::ShaderSets;
use enginehook_host::config::{Chosen, file::Folder};
use enginehook_host::layout;
use enginehook_settings::profiles::Profile;

fn view_at(frame: Frame, page: Page, group: usize) -> View<'static> {
    View { frame, page, group, scroll: 0, open: None, waits: None, find: String::new(), unsupported: true, sure: None, guide: None, browse: None, hot: Hot::default() }
}

fn view(page: Page, group: usize) -> View<'static> {
    view_at(Frame::SMALLEST, page, group)
}

fn pc(card: &str) -> Option<Pc> {
    Some(Pc { card: (!card.is_empty()).then(|| card.to_owned()), memory: Some(31 << 30), avx2: !card.contains("old") })
}

fn found(app: &mut App, game: State) {
    app.looked(Look { game, room: Room { converted: false, stored: 0, free: Some(300 << 30) }, hashed: None, shaders: Err("not looked".into()), pc: pc("AMD Radeon RX 7900 XTX") });
}

/// The frames the layouts are proved at: the smallest, the one the window
/// opens with, a wide and low one, a narrow and high one, the largest, and
/// the one of a screen of 32:9.
const FRAMES: [Frame; 6] = [Frame::SMALLEST, Frame { w: 1120, h: 720 }, Frame { w: Frame::LARGEST.w, h: Frame::SMALLEST.h }, Frame { w: Frame::SMALLEST.w, h: Frame::LARGEST.h }, Frame::LARGEST, Frame { w: 3200, h: 900 }];

/// The texts of the bar of hints: what is drawn after its ground.
fn hints_of_scene(scene: &Scene, frame: Frame) -> Vec<(Rect, String)> {
    let bar = Rect::new(RAIL + 1, frame.h - BAR, frame.w - RAIL - 1, BAR);
    let from = scene.shapes.iter().rposition(|s| matches!(s, Shape::Fill { area, .. } if *area == bar)).expect("the bar is drawn");
    scene.shapes[from..].iter().filter_map(|s| if let Shape::Text { area, text, .. } = s { Some((*area, text.clone())) } else { None }).collect()
}

/// The first start's steps in every state, the list of folders, and the
/// hints of every input.
fn led(frame: Frame, out: &mut Vec<(String, Scene)>) {
    let view = |page, group| view_at(frame, page, group);
    let cards = ["", "AMD Radeon RX 7900 XTX", "NVIDIA GeForce RTX 4080 SUPER", "Intel(R) UHD Graphics 770 old", "A graphics adapter with a very long name that some layer between the game and the card made up"];
    for step in Step::ALL {
        for state in [State::Checking, State::NotChosen, State::NoExecutable, State::Found("1.0.2.1")] {
            for card in cards {
                for free in [Some(300u64 << 30), Some(3 << 30), None] {
                    let mut app = App::for_test();
                    app.looked(Look { game: state.clone(), room: Room { converted: false, stored: 0, free }, hashed: None, shaders: Err("not looked".into()), pc: pc(card) });
                    out.push((format!("guide {step:?} {state:?} {card} {free:?}"), build(&app, &View { guide: Some(step), ..view(Page::Play, 0) })));
                }
            }
            let mut app = App::for_test();
            app.game = state.clone();
            out.push((format!("guide {step:?} {state:?} before the look"), build(&app, &View { guide: Some(step), ..view(Page::Play, 0) })));
            app.failure = Some(Failure { during: During::Preparation, code: "1".into(), line: Some("Error: textures: STRICT STOP seam=convert refusal=cache-io reason=\"not enough space on the disk\"".into()), log: Some("a.log".into()) });
            out.push((format!("guide {step:?} {state:?} failed"), build(&app, &View { guide: Some(step), ..view(Page::Play, 0) })));
            app.preparing = Some(Session::pretend(Some(Snapshot { stage: STEPS[1], step: 1, name: "x64e.rpf".into(), index: 3, count: 9, done: 155_713, total: 155_714, seconds: 9_000 }), None));
            out.push((format!("guide {step:?} {state:?} preparing"), build(&app, &View { guide: Some(step), ..view(Page::Play, 0) })));
        }
    }
    let entry = |name: &str, game: bool| Listed { name: name.into(), path: name.into(), game };
    let long = "A folder whose name is long enough to pass the right end of any list that a window of this size can hold, and then some more of it".repeat(2);
    let lists = [
        ("drives", None, vec![entry("C:\\", false), entry("D:\\", true)], None),
        ("folders", Some("D:\\Games"), vec![entry("The game", true), entry(&long, true), entry(&long, false)], None),
        ("many", Some("D:\\Games"), (0..300).map(|i| entry(&format!("Folder {i}"), false)).collect(), None),
        ("empty", Some("D:\\Games\\Empty"), vec![], None),
        ("unreadable", Some("D:\\Games\\Locked"), vec![], Some("Access is denied. (os error 5)".to_owned())),
    ];
    for (name, at, entries, error) in lists {
        for folder in [Folder::Game, Folder::Data, Folder::Cache] {
            for scroll in [0, 400] {
                let browse = Browse { folder, at: at.map(Into::into), entries: entries.clone(), error: error.clone(), scroll: if entries.len() > 100 { scroll } else { 0 } };
                let app = App::for_test();
                for guide in [None, Some(Step::Folder)] {
                    out.push((format!("browse {name} {folder:?} {scroll} {guide:?}"), build(&app, &View { browse: Some(&browse), guide, ..view(Page::Play, 0) })));
                }
            }
        }
    }
    // The hints: every input, on every kind of place.
    for input in [Input::Mouse, Input::Keys, Input::Pad(Family::Letters), Input::Pad(Family::Shapes)] {
        let hot = |focus| Hot { focus: Some(focus), input, ..Hot::default() };
        let mut app = App::for_test();
        found(&mut app, State::Found("1.0.2.1"));
        for focus in [Id::Play, Id::Tab(Page::Play), Id::GamePath] {
            out.push((format!("hints {input:?} {focus:?}"), build(&app, &View { hot: hot(focus), ..view(Page::Play, 0) })));
        }
        for step in Step::ALL {
            out.push((format!("hints {input:?} guide {step:?}"), build(&app, &View { hot: hot(Id::Next), guide: Some(step), ..view(Page::Play, 0) })));
        }
        let browse = Browse { folder: Folder::Game, at: Some("D:\\Games".into()), entries: vec![entry("The game", true)], error: None, scroll: 0 };
        out.push((format!("hints {input:?} browse"), build(&app, &View { hot: hot(Id::Entry(0)), browse: Some(&browse), ..view(Page::Play, 0) })));
        app.preparing = Some(Session::pretend(None, None));
        out.push((format!("hints {input:?} preparing"), build(&app, &View { hot: hot(Id::Stop), ..view(Page::Play, 0) })));
        for (i, group) in groups(true).iter().enumerate() {
            let app = App::for_test();
            out.push((format!("hints {input:?} {} rail", group.name), build(&app, &View { hot: hot(Id::Group(i)), ..view(Page::Settings, i) })));
            for row in 0..group.items.len() {
                let on_row = View { hot: hot(Id::Row(row)), ..view(Page::Settings, i) };
                out.push((format!("hints {input:?} {} {row}", group.name), build(&app, &on_row)));
                out.push((format!("hints {input:?} {} {row} open", group.name), build(&app, &View { open: Some(Open { row, at: 0 }), ..on_row })));
            }
            out.push((format!("hints {input:?} {} waits", group.name), build(&app, &View { waits: Some(0), hot: hot(Id::Row(0)), ..view(Page::Settings, i) })));
        }
    }
}

/// Every state of the Play page a player can meet, every group, the first
/// start and the list of folders, in a window of `frame`.
fn scenes_at(frame: Frame) -> Vec<(String, Scene)> {
    let view = |page, group| view_at(frame, page, group);
    let mut out = Vec::new();
    led(frame, &mut out);
    let states = [
        State::Checking,
        State::NotChosen,
        State::NoFolder,
        State::NoExecutable,
        State::Missing(["common.rpf", "data.rpf", "levels.rpf", "movies.rpf", "packs.rpf"].map(str::to_owned).to_vec()),
        State::OtherVersion,
        State::Found("1.0.2.1"),
    ];
    for state in states {
        let mut app = App::for_test();
        found(&mut app, state.clone());
        out.push((format!("play {state:?}"), build(&app, &view(Page::Play, 0))));
        app.failure = Some(Failure { during: During::Preparation, code: "0xC0000409".into(), line: Some("STRICT STOP seam=a refusal=b".into()), log: Some("a.log".into()) });
        out.push((format!("failed {state:?}"), build(&app, &view(Page::Play, 0))));
        // The longest of the sentences that say what to do.
        for stop in ["gpu-upload-required", "storage-request-failed"] {
            app.failure.as_mut().unwrap().line = Some(format!("STRICT STOP seam=a refusal={stop} at=crates/a.rs:7"));
            out.push((format!("failed {stop} {state:?}"), build(&app, &view(Page::Play, 0))));
        }
        app.failure = None;
        app.result = Some(crate::benchmark::Summary {
            file: "a.txt".into(),
            valid: true,
            lines: "Average 1234.5 fps   1 % low 1234.5 fps   0.1 % low 1234.5 fps   Worst frame 1234.5 ms\n\
                    UPSCALED with FSR 4, FSR 4.1.2 INT8 Lite: rendered at 2560x1440, shown at 3840x2160 (67 %)\n\
                    Limited by frame cap 240 fps and V-sync: a fast PC could do more"
                .into(),
            text: String::new(),
        });
        out.push((format!("result {state:?}"), build(&app, &view(Page::Play, 0))));
        app.result = None;
        app.notice = Some(Notice::new(true, "a line".into()));
        out.push((format!("notice {state:?}"), build(&app, &view(Page::Play, 0))));
        app.notice = Some(Notice::new(false, super::super::words::upscaler_guide_open().into()));
        out.push((format!("guide on upscalers {state:?}"), build(&app, &view(Page::Settings, 0))));
        app.asks = true;
        for profile in [None, Some(Profile::SeriesS), Some(Profile::Ps5Pro)] {
            let settings = app.settings.as_mut().unwrap();
            match profile {
                Some(profile) => drop(settings.set_profile(profile)),
                None => settings.title[0] = Some(0),
            }
            assert!(app.untested().is_some());
            out.push((format!("untested {profile:?} {state:?}"), build(&app, &view(Page::Play, 0))));
        }
        app.asks = false;
        for confirm in [false, true] {
            app.room = Some(Room { converted: true, stored: 0, free: None });
            app.driver_cache = DriverCache { frees: 1792 << 20, confirm };
            out.push((format!("driver cache {state:?} {confirm}"), build(&app, &view(Page::Play, 0))));
        }
    }
    let stages = STEPS.into_iter().enumerate().chain([(1, COMPACT), (0, CHECK)]);
    for at in stages.map(|(step, stage)| Some((step, stage))).chain([None]) {
        for (stop, skip) in [(false, false), (false, true), (true, false)] {
            let mut app = App::for_test();
            let at = at.map(|(step, stage)| Snapshot { stage, step, name: "x64e.rpf".into(), index: 3, count: 9, done: 155_713, total: 155_714, seconds: 9_000 });
            let name = format!("preparing {:?} {stop} {skip}", at.as_ref().map(|a| a.stage.id));
            let session = Session::pretend(at, None);
            if stop {
                session.stop();
            }
            if skip {
                session.skip();
            }
            app.preparing = Some(session);
            out.push((name, build(&app, &view(Page::Play, 0))));
        }
    }
    // The program beside the game folder, and in it; saves are there already.
    let disk = tempfile::tempdir().unwrap();
    let game = disk.path().join("Program Files (x86)").join("Launcher").join("common").join("A Game With A Long Name");
    for name in [layout::SAVES, layout::CACHE, layout::LOGS] {
        std::fs::create_dir_all(game.join("data").join(name)).unwrap();
    }
    std::fs::write(game.join(layout::GAME_EXE), "MZ").unwrap();
    for program in [disk.path().join("EngineHook"), game.clone()] {
        let mut app = App::of(Ok(enginehook_host::Config {
            game_dir: Some(game.clone()),
            data_dir: game.join("data"),
            data_from: if program == game { Chosen::Default } else { Chosen::File("data_dir") },
            cache_dir: game.join("data").join("cache"),
            file: program.join(layout::CONFIG),
            program_dir: program.clone(),
            ..enginehook_host::Config::default()
        }));
        found(&mut app, State::Found("1.0.2.1"));
        let scene = build(&app, &view(Page::Play, 0));
        assert_eq!(scene.find(Id::Pick(Folder::Data)).is_some_and(|b| b.enabled), program != game);
        assert!(!scene.find(Id::Play).unwrap().enabled && !scene.find(Id::Prepare).unwrap().enabled);
        out.push((format!("data in the game folder, program in it: {}", program == game), scene));
    }
    let broken = App::of(Err(anyhow::anyhow!("parsing enginehook.toml")));
    out.push(("no configuration".into(), build(&broken, &view(Page::Play, 0))));
    for (i, group) in groups(true).iter().enumerate() {
        for bad_file in [false, true] {
            let mut app = App::for_test();
            app.monitor = Some((2560, 1440));
            if bad_file {
                app.settings = Err("line 3: fps_cap cannot be 61fps".into());
            }
            out.push((format!("{} {bad_file}", group.name), build(&app, &view(Page::Settings, i))));
        }
        for sets in [Ok(ShaderSets { current: 1 << 30, old: 12, old_list: true, old_bytes: 99 << 30 }), old_shaders::look(std::path::Path::new(r"C:\no such cache"))] {
            for (confirm, deleting) in [(false, false), (true, false), (false, true)] {
                let mut app = App::for_test();
                app.shaders = OldShaders { confirm: confirm && sets.is_ok(), deleting, sets: Some(sets.clone()) };
                out.push((format!("{} old shaders {confirm} {deleting}", group.name), build(&app, &view(Page::Settings, i))));
            }
        }
        let mut app = App::for_test();
        let config = app.config.as_mut().unwrap();
        config.game_from = Chosen::Env("ENGINEHOOK_GAME_DIR");
        config.cache_from = Chosen::Env("ENGINEHOOK_CACHE_DIR");
        config.data_from = Chosen::Env("ENGINEHOOK_HOME");
        out.push((format!("{} locked", group.name), build(&app, &view(Page::Settings, i))));
        for row in 0..group.items.len() {
            let open = View { open: Some(Open { row, at: 0 }), ..view(Page::Settings, i) };
            out.push((format!("{} open {row}", group.name), build(&App::for_test(), &open)));
            let waits = View { waits: Some(row), ..view(Page::Settings, i) };
            out.push((format!("{} waits {row}", group.name), build(&App::for_test(), &waits)));
            let sure = View { sure: Some(row), unsupported: false, ..view(Page::Settings, i) };
            out.push((format!("{} sure {row}", group.name), build(&App::for_test(), &sure)));
        }
    }
    let mut changed = App::for_test();
    changed.settings.as_mut().unwrap().set_preset(Some(3));
    out.push(("changed".into(), build(&changed, &view(Page::Settings, 1))));
    for find in ["shadow", "texture dist., far model", "a"] {
        out.push((format!("find {find}"), build(&changed, &View { find: find.into(), ..view(Page::Settings, 1) })));
    }
    out
}

fn scenes() -> Vec<(String, Scene)> {
    scenes_at(Frame::SMALLEST)
}

/// The smallest frame at every scale Windows has, down to the one a window
/// on a low screen is drawn with; the other frames at one, and the largest at
/// the scale of a television, and the one of a screen of 32:9.
fn sizes() -> Vec<(u32, Frame)> {
    let mut all: Vec<_> = [72, 96, 120, 144, 168, 192].into_iter().map(|dpi| (dpi, Frame::SMALLEST)).collect();
    all.extend([(96, FRAMES[1]), (96, Frame::LARGEST), (288, Frame::LARGEST), (96, FRAMES[5])]);
    all
}

#[test]
fn no_text_is_cut_at_any_scale_in_any_window() {
    for (dpi, frame) in sizes() {
        let mut canvas = Canvas::new((8, 8), dpi).unwrap();
        // What was measured once is not measured again: most texts are in many scenes.
        let mut seen = std::collections::HashSet::new();
        for (name, scene) in scenes_at(frame) {
            for shape in &scene.shapes {
                let Shape::Text { area, text, font, fit, .. } = shape else { continue };
                assert!(area.x >= 0 && area.right() <= frame.w, "{name}, {frame:?}: {text:?} leaves the window at {area:?}");
                if !seen.insert((text.clone(), font.size, font.bold, area.w, area.h, matches!(fit, Fit::Wrap))) {
                    continue;
                }
                let (width, height) = match fit {
                    Fit::Path => continue,
                    Fit::Wrap => canvas.measure(text, *font, Some(area.w)),
                    _ => canvas.measure(text, *font, None),
                };
                let most = (super::super::canvas::px(area.w, dpi), super::super::canvas::px(area.h, dpi));
                assert!(width <= most.0 && height <= most.1 + 1, "{name}, {dpi} dpi, {frame:?}: {text:?} takes {width}x{height} of {most:?}");
            }
        }
    }
}

/// What the title ships can be any choice of a setting: the words each can give
/// are measured on their own.
#[test]
fn every_own_value_of_the_table_fits_its_box() {
    use enginehook_settings::knobs::KNOBS;
    let mut canvas = Canvas::new((8, 8), 96).unwrap();
    for knob in KNOBS {
        for label in (0..=u8::MAX).map_while(|i| knob.kind.label(i)) {
            let text = format!("Default: {}", label.trim_end_matches(" (default)"));
            let (width, _) = canvas.measure(&text, super::super::scene::BODY, None);
            assert!(width <= 196, "{}: {text} takes {width}", knob.key);
        }
    }
}

#[test]
fn controls_stay_in_the_window_and_apart() {
    for frame in FRAMES {
        controls_at(frame);
    }
}

fn controls_at(frame: Frame) {
    let whole = Rect::new(0, 0, frame.w, frame.h);
    for (name, scene) in scenes_at(frame).iter().filter(|(name, _)| !name.contains(" open")) {
        let press: Vec<_> = scene.targets.iter().filter(|t| t.shown.w > 0 && t.shown.h > 0).collect();
        for t in &press {
            assert!(whole.holds(t.shown.x, t.shown.y) && t.shown.right() <= frame.w && t.shown.bottom() <= frame.h - BAR, "{name}, {frame:?}: {t:?}");
        }
        // A row holds its own controls; nothing else may overlap.
        let apart: Vec<_> = press.iter().filter(|t| !matches!(t.id, Id::Row(_))).collect();
        for (i, a) in apart.iter().enumerate() {
            for b in &apart[i + 1..] {
                assert!(!a.shown.meets(b.shown), "{name}, {frame:?}: {a:?} and {b:?}");
            }
        }
    }
}

#[test]
fn the_folder_is_asked_first_and_play_waits() {
    let mut app = App::for_test();
    found(&mut app, State::NotChosen);
    let scene = build(&app, &view(Page::Play, 0));
    let text = |s: &Scene, t: &str| s.shapes.iter().any(|x| matches!(x, Shape::Text { text, .. } if text == t));
    assert!(text(&scene, words::play_head_no_folder()));
    assert!(!scene.find(Id::Play).unwrap().enabled && text(&scene, "Choose the game folder first"));
    found(&mut app, State::Found("1"));
    assert!(build(&app, &view(Page::Play, 0)).find(Id::Play).unwrap().enabled);
}

#[test]
fn a_folder_from_the_environment_is_shown_and_locked() {
    let mut app = App::for_test();
    app.config.as_mut().unwrap().game_from = enginehook_host::config::Chosen::Env("ENGINEHOOK_GAME_DIR");
    found(&mut app, State::Found("1"));
    let scene = build(&app, &view(Page::Play, 0));
    assert!(!scene.find(Id::Pick(enginehook_host::config::file::Folder::Game)).unwrap().enabled);
    assert!(scene.shapes.iter().any(|x| matches!(x, Shape::Text { text, .. } if text.contains("ENGINEHOOK_GAME_DIR"))));
}

/// A long reason under a locked folder's name must not run into its path.
/// That group alone does not scroll, so what is drawn is what shows.
#[test]
fn the_text_of_a_row_ends_above_the_next() {
    for (name, scene) in scenes().iter().filter(|(name, _)| name == "Folders locked") {
        let texts: Vec<_> = scene
            .shapes
            .iter()
            .filter_map(|s| match s {
                Shape::Text { area, text, fit: Fit::Wrap | Fit::Path, .. } => Some((*area, text)),
                _ => None,
            })
            .collect();
        for (i, a) in texts.iter().enumerate() {
            for b in &texts[i + 1..] {
                assert!(!a.0.meets(b.0), "{name}: {a:?} and {b:?}");
            }
        }
    }
}

#[test]
fn the_keyboard_reaches_every_control_in_turn() {
    let mut app = App::for_test();
    found(&mut app, State::Found("1"));
    let scene = build(&app, &view(Page::Play, 0));
    let mut seen = vec![scene.next_stop(None, true).unwrap()];
    while let Some(next) = scene.next_stop(seen.last().copied(), true).filter(|n| *n != seen[0]) {
        seen.push(next);
    }
    assert!(seen.contains(&Id::Play) && seen.contains(&Id::GamePath) && seen.contains(&Id::Group(0)) && seen.contains(&Id::Find), "{seen:?}");
    assert_eq!(scene.next_stop(Some(seen[1]), false), Some(seen[0]));
}

#[test]
fn the_frame_is_the_monitors_scale_between_its_ends_and_follows_the_window_past_them() {
    // The window as it opens, at 100 % and at 150 %.
    assert_eq!(fitted(96, (1120, 720)), (96, Frame { w: 1120, h: 720 }));
    assert_eq!(fitted(144, (1680, 1080)), (144, Frame { w: 1120, h: 720 }));
    // Between the ends the room grows, not the units.
    assert_eq!(fitted(96, (1300, 700)), (96, Frame { w: 1300, h: 700 }));
    // 1280x800 at 100 % with the window maximised: about 1280x740 of room.
    assert_eq!(fitted(96, (1280, 740)), (96, Frame { w: 1280, h: 740 }));
    // A handheld of 1280x800 at 150 %, full screen: smaller units, the whole frame.
    let (dpi, frame) = fitted(144, (1280, 800));
    assert!(dpi < 144 && frame.w >= Frame::SMALLEST.w && frame.h >= Frame::SMALLEST.h, "{dpi} {frame:?}");
    assert!(super::super::canvas::px(Frame::SMALLEST.w, dpi) <= 1280 && super::super::canvas::px(Frame::SMALLEST.h, dpi) <= 800, "{dpi}");
    // 1920x1080 at 200 %: the same.
    let (dpi, frame) = fitted(192, (1920, 1080));
    assert!(dpi < 192 && super::super::canvas::px(frame.h, dpi) <= 1080 + 1 && frame.h >= Frame::SMALLEST.h, "{dpi} {frame:?}");
    // Full screen on a television at 100 %: larger units, as a game has.
    let (dpi, frame) = fitted(96, (3840, 2160));
    assert!(dpi > 200 && frame.h <= Frame::LARGEST.h + 4 && frame.w >= Frame::LARGEST.w, "{dpi} {frame:?}");
    // A screen of 32:9: the units follow its height, the room its width.
    let (dpi, frame) = fitted(96, (5120, 1440));
    assert!(dpi > 96 && frame.h <= Frame::LARGEST.h + 4 && frame.w > 2 * Frame::LARGEST.w, "{dpi} {frame:?}");
    // No window at all yet.
    assert_eq!(fitted(96, (0, 0)).1, Frame::SMALLEST);
}

/// The rail holds the pages above and the themes of the settings below; when
/// the window is too low for all of them it scrolls, and what is chosen shows.
#[test]
fn the_rail_shows_what_is_chosen_in_the_lowest_window() {
    let app = App::for_test();
    let count = groups(false).len();
    for frame in [Frame::SMALLEST, Frame { w: Frame::SMALLEST.w, h: 420 }] {
        for group in 0..count {
            let scene = build(&app, &view_at(frame, Page::Settings, group));
            let chosen = scene.find(Id::Group(group)).unwrap();
            assert_eq!(chosen.shown, chosen.area, "{frame:?}: theme {group} is cut");
            assert!(chosen.area.bottom() <= frame.h, "{frame:?}");
        }
        let scene = build(&app, &view_at(frame, Page::Play, 0));
        let play = scene.find(Id::Tab(Page::Play)).unwrap();
        assert_eq!(play.shown, play.area);
    }
    // Play first, then the settings in the order of their groups.
    let scene = build(&app, &view(Page::Play, 0));
    let rail: Vec<Id> = scene.targets.iter().map(|t| t.id).filter(|id| matches!(id, Id::Tab(_) | Id::Group(_) | Id::Find)).collect();
    let mut wanted = vec![Id::Tab(Page::Play), Id::Find];
    wanted.extend((0..count).map(Id::Group));
    assert_eq!(rail, wanted);
}

#[test]
fn the_hints_stay_in_their_bar_and_show_only_for_the_keyboard_and_a_pad() {
    for frame in FRAMES {
        for (name, scene) in scenes_at(frame).iter().filter(|(name, _)| name.starts_with("hints ")) {
            let in_bar = hints_of_scene(scene, frame);
            assert_eq!(in_bar.is_empty(), name.contains("Mouse"), "{name}: {in_bar:?}");
            for (i, (area, text)) in in_bar.iter().enumerate() {
                assert!(area.x > RAIL && area.right() <= frame.w && area.y >= frame.h - BAR && area.bottom() <= frame.h, "{name}, {frame:?}: {text:?} at {area:?}");
                assert!(in_bar[i + 1..].iter().all(|(other, _)| !other.meets(*area)), "{name}: {text:?} lies on another");
            }
        }
    }
}

#[test]
fn a_pad_is_told_its_own_buttons() {
    let mut app = App::for_test();
    found(&mut app, State::Found("1"));
    let texts = |input| {
        let hot = Hot { focus: Some(Id::Play), input, ..Hot::default() };
        let scene = build(&app, &View { hot, ..view(Page::Play, 0) });
        hints_of_scene(&scene, Frame::SMALLEST).into_iter().map(|(_, text)| text).collect::<Vec<_>>()
    };
    let (keys, letters, shapes) = (texts(Input::Keys), texts(Input::Pad(Family::Letters)), texts(Input::Pad(Family::Shapes)));
    assert!(keys.iter().any(|t| t == words::key_enter()), "{keys:?}");
    assert!(letters.iter().any(|t| t == "A") && !letters.iter().any(|t| t == words::key_enter()), "{letters:?}");
    assert!(!shapes.iter().any(|t| t == "A" || t == words::key_enter()), "the shapes are drawn, not written: {shapes:?}");
    assert!(shapes.iter().any(|t| t == words::hint_choose()));
}

/// Pictures of the pages, drawn without a window and written to the test's
/// output as runs of colours (`PICTURE name width height`, lines of runs,
/// `END`): a look at the layouts from a machine that shows nothing.
#[test]
#[ignore = "writes pictures to its output"]
fn picture_the_layouts() {
    let entry = |name: &str, game: bool| Listed { name: name.into(), path: name.into(), game };
    let browse = Browse {
        folder: Folder::Game,
        at: Some(r"D:\Games".into()),
        entries: vec![entry("My copy of the game", true), entry("Another game", false), entry("Old saves", false), entry("Tools", false)],
        error: None,
        scroll: 0,
    };
    let ready = |converted: bool, state: State| {
        let mut app = App::for_test();
        app.monitor = Some((2560, 1440));
        app.config.as_mut().unwrap().game_dir = (state != State::NotChosen).then(|| r"D:\Games\My copy of the game".into());
        app.looked(Look { game: state, room: Room { converted, stored: 0, free: Some(412 << 30) }, hashed: None, shaders: Err("not looked".into()), pc: pc("AMD Radeon RX 7900 XTX") });
        app.first = !converted;
        app
    };
    let found = || State::Found("1.0.2.1");
    let hot = |focus, input| Hot { focus: Some(focus), input, ..Hot::default() };
    let (keys, xbox, sony) = (Input::Keys, Input::Pad(Family::Letters), Input::Pad(Family::Shapes));
    let opens = Frame { w: 1120, h: 720 };
    let mut failed = ready(true, found());
    failed.failure = Some(Failure { during: During::Game, code: "0xC0000409".into(), line: Some("STRICT STOP seam=upscaler refusal=fsr4-model-not-supported reason=\"the FidelityFX library does not offer this model on this graphics card; choose another FSR 4 model or upscaler in the settings\"".into()), log: Some("a.log".into()) });
    let mut preparing = ready(false, found());
    preparing.preparing = Some(Session::pretend(Some(Snapshot { stage: STEPS[1], step: 1, name: "x64/levels/city_01/streamed_textures.rpf".into(), index: 2, count: 7, done: 41_250, total: 155_714, seconds: 754 }), None));
    let mut short = ready(false, found());
    short.room = Some(Room { converted: false, stored: 0, free: Some(9 << 30) });
    let asks = |profile: Option<Profile>| {
        let mut app = ready(true, found());
        let settings = app.settings.as_mut().unwrap();
        match profile {
            Some(profile) => drop(settings.set_profile(profile)),
            None => (settings.title[0], settings.title[2], settings.title[3]) = (Some(3), Some(3), Some(3)),
        }
        app.asks = true;
        app
    };
    let low = fitted(144, (1280, 800));
    let wide = fitted(96, (2560, 1440));
    let shots: Vec<(&str, u32, App, View<'_>)> = vec![
        ("play-ready-pad", 96, ready(true, found()), View { hot: hot(Id::Play, xbox), ..view_at(opens, Page::Play, 0) }),
        ("play-ready-mouse", 96, ready(true, found()), view_at(opens, Page::Play, 0)),
        ("play-no-folder-keys", 96, ready(false, State::NotChosen), View { hot: hot(Id::Pick(Folder::Game), keys), ..view_at(opens, Page::Play, 0) }),
        ("play-failed", 96, failed, View { hot: hot(Id::Dismiss, sony), ..view_at(opens, Page::Play, 0) }),
        ("play-untested-rows", 96, asks(None), view_at(opens, Page::Play, 0)),
        ("play-untested-preset", 96, asks(Some(Profile::Ps5Pro)), View { hot: hot(Id::Dismiss, xbox), ..view_at(opens, Page::Play, 0) }),
        ("small-screen-untested", low.0, asks(Some(Profile::Ps5Pro)), View { hot: hot(Id::Dismiss, xbox), ..view_at(low.1, Page::Play, 0) }),
        ("settings-display-pad", 96, ready(true, found()), View { hot: hot(Id::Row(1), xbox), ..view_at(opens, Page::Settings, 0) }),
        ("settings-graphics-list-playstation", 96, ready(true, found()), View { hot: hot(Id::Row(0), sony), open: Some(Open { row: 0, at: 1 }), ..view_at(opens, Page::Settings, 1) }),
        ("settings-display-upscalers", 96, ready(true, found()), View { hot: hot(Id::Row(3), keys), open: Some(Open { row: 3, at: 3 }), ..view_at(opens, Page::Settings, 0) }),
        ("settings-controls-keys", 96, ready(true, found()), View { hot: hot(Id::Group(4), keys), ..view_at(opens, Page::Settings, 4) }),
        ("settings-search", 96, ready(true, found()), View { find: "shadow".into(), hot: hot(Id::Find, keys), ..view_at(opens, Page::Settings, 0) }),
        ("first-1-folder", 96, ready(false, State::NotChosen), View { guide: Some(Step::Folder), hot: hot(Id::Pick(Folder::Game), xbox), ..view_at(opens, Page::Play, 0) }),
        ("first-1-folder-list", 96, ready(false, State::NotChosen), View { guide: Some(Step::Folder), browse: Some(&browse), hot: hot(Id::Entry(0), xbox), ..view_at(opens, Page::Play, 0) }),
        ("first-2-pc", 96, ready(false, found()), View { guide: Some(Step::Pc), hot: hot(Id::Next, xbox), ..view_at(opens, Page::Play, 0) }),
        ("first-2-pc-short", 96, short, View { guide: Some(Step::Pc), hot: hot(Id::Next, sony), ..view_at(opens, Page::Play, 0) }),
        ("first-3-prepare", 96, ready(false, found()), View { guide: Some(Step::Prepare), hot: hot(Id::Next, xbox), ..view_at(opens, Page::Play, 0) }),
        ("first-3-preparing", 96, preparing, View { guide: Some(Step::Prepare), hot: hot(Id::Stop, xbox), ..view_at(opens, Page::Play, 0) }),
        // 1280x800 at 150 %, full screen: the smallest frame in smaller units.
        ("small-screen-play", low.0, ready(true, found()), View { hot: hot(Id::Play, xbox), ..view_at(low.1, Page::Play, 0) }),
        ("small-screen-settings", low.0, ready(true, found()), View { hot: hot(Id::Row(1), xbox), ..view_at(low.1, Page::Settings, 1) }),
        // 1280x800 at 100 %, maximised.
        ("1280x800-play", 96, ready(true, found()), View { hot: hot(Id::Play, xbox), ..view_at(fitted(96, (1280, 740)).1, Page::Play, 0) }),
        // 200 % in a window, and full screen at 2560x1440 and 100 %.
        ("scale-200-play", 192, ready(true, found()), View { hot: hot(Id::Play, sony), ..view_at(opens, Page::Play, 0) }),
        ("full-screen-1440p-settings", wide.0, ready(true, found()), View { hot: hot(Id::Row(3), xbox), ..view_at(wide.1, Page::Settings, 1) }),
    ];
    use std::fmt::Write as _;
    for (name, dpi, app, view) in &shots {
        let (frame, px) = (view.frame, super::super::canvas::px);
        let size = (px(frame.w, *dpi), px(frame.h, *dpi));
        let mut canvas = Canvas::new(size, *dpi).unwrap();
        build(app, view).draw(&mut canvas, Rect::new(0, 0, frame.w + 1, frame.h + 1), std::ptr::null_mut());
        let pixels = canvas.pixels_now();
        assert_eq!(pixels.len(), (size.0 * size.1) as usize);
        let mut out = String::new();
        let (mut at, mut line) = (0, 0);
        while at < pixels.len() {
            let colour = pixels[at] & 0xFF_FFFF;
            let run = pixels[at..].iter().take(0xFFFF).take_while(|p| **p & 0xFF_FFFF == colour).count();
            write!(out, "{run:04x}{colour:06x}").unwrap();
            at += run;
            line += 1;
            if line % 400 == 0 {
                out.push('\n');
            }
        }
        println!("PICTURE {name} {} {}\n{out}\nEND", size.0, size.1);
    }
}

#[test]
fn a_stop_is_said_in_plain_words_first_and_its_line_small_under_them() {
    let mut app = App::for_test();
    found(&mut app, State::Found("1"));
    let line = "STRICT STOP seam=upscaler refusal=fsr4-model-not-supported reason=\"the library does not offer this model on this graphics card; choose another one in the settings\" at=crates/a.rs:1";
    app.failure = Some(Failure { during: During::Game, code: "1".into(), line: Some(line.into()), log: Some("a.log".into()) });
    let message = super::super::page_play::message(&app).unwrap();
    assert_eq!(message.text, "The library does not offer this model on this graphics card; choose another one in the settings.");
    assert_eq!(message.raw.as_deref(), Some(line));
    // A stop the PC's setup causes: what to do about it.
    let setup = "STRICT STOP seam=device refusal=gpu-upload-required at=crates/a.rs:7";
    app.failure.as_mut().unwrap().line = Some(setup.into());
    let message = super::super::page_play::message(&app).unwrap();
    assert_eq!((Some(message.text.as_str()), message.raw.as_deref()), (super::super::last_error::setup_words(setup), Some(setup)));
    // A line that names no reason is all there is to say.
    app.failure.as_mut().unwrap().line = Some("Error: the game ended".into());
    let message = super::super::page_play::message(&app).unwrap();
    assert_eq!((message.text.as_str(), message.raw), ("Error: the game ended", None));
}

#[test]
fn what_is_converted_is_said_once_and_the_cache_offer_keeps_its_card() {
    let mut app = App::for_test();
    found(&mut app, State::Found("1"));
    app.room = Some(Room { converted: true, stored: 0, free: None });
    let count = |app: &App, wanted: &str| build(app, &view(Page::Play, 0)).shapes.iter().filter(|s| matches!(s, Shape::Text { text, .. } if text.contains(wanted))).count();
    assert_eq!((count(&app, "files are converted"), count(&app, words::files_title())), (1, 0));
    app.driver_cache = DriverCache { frees: 1792 << 20, confirm: false };
    assert_eq!((count(&app, "files are converted"), count(&app, words::files_title())), (1, 1));
    assert!(build(&app, &view(Page::Play, 0)).find(Id::CleanCache).is_some());
}
