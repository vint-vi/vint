//! The F10 menu: its rows, what keys, mouse and pad do, and its layout. The
//! widths of the letters are tested where the font is
//! (`enginehook-adapter::title_settings::menu_picture`).

use std::collections::HashSet;

use crate::group::{Page, State};
use crate::hub;
use crate::input::{Key, Pad, PadKeys, vk};
use crate::knobs::{KNOB_COUNT, KNOBS};
use crate::menu::{Action, Effect, Menu, Row, Tab};
use crate::menu_view::{self, Area, HEIGHT, Hit, LIST_H, MenuView, Placed, Scene, Shape, WIDTH};
use crate::model::{Applies, Field, FpsCap, PerfOverlay, Settings};
use crate::profiles::Profile;
use crate::tests::HUB_TESTS;

fn opened() -> (Menu, Settings) {
    let (mut menu, mut settings) = (Menu::default(), Settings::default());
    assert_eq!(menu.key(Key::Down, &mut settings), Effect::None, "closed: nothing");
    assert_eq!(menu.key(Key::F10, &mut settings), Effect::Opened);
    (menu, settings)
}

fn scene_of(menu: &Menu, settings: &Settings, live: Option<&[u32]>) -> Scene {
    let mut scene = Scene::default();
    let view = MenuView { menu, settings, live, own: live, unavailable: &[None; KNOB_COUNT], status: None };
    menu_view::build(&view, &mut scene);
    scene
}

fn texts(scene: &Scene) -> Vec<&str> {
    scene.shapes.iter().filter_map(|s| if let Shape::Text { text, .. } = s { Some(text.as_ref()) } else { None }).collect()
}

#[test]
fn every_setting_of_the_table_is_reached_by_key_and_shows() {
    let (mut menu, mut settings) = opened();
    let mut seen = HashSet::new();
    for tab in Tab::ALL {
        menu.show(tab);
        if tab == Tab::Advanced {
            // Its last button opens what the title does not support.
            menu.key(Key::Last, &mut settings);
            assert_eq!(menu.focused(), Some(Row::Button(Action::Unsupported)));
            menu.key(Key::Enter, &mut settings);
            menu.key(Key::First, &mut settings);
        }
        let first = menu.row;
        loop {
            let row = menu.focused().unwrap();
            if let Row::Set(Field::Title(index)) = row {
                assert!(seen.insert(index), "{} twice", KNOBS[index].key);
                assert_eq!(Tab::of(Field::Title(index)), tab);
            }
            let scene = scene_of(&menu, &settings, None);
            for shape in &scene.shapes {
                if let Shape::Fill { area, radius, .. } = shape {
                    let dot = area.w == area.h && area.w <= 7.;
                    assert!(dot || *radius == 0., "square F10 controls and description footer: {shape:?}");
                }
            }
            let place = scene.places.iter().find(|(_, hit)| *hit == Hit::Row(menu.row)).expect("the focused row shows").0;
            let whole = menu_view::top_of(&menu.rows, menu.row + 1) - menu_view::top_of(&menu.rows, menu.row);
            assert_eq!(place.h as i32, whole, "whole, not cut by the list's edge: {row:?}");
            menu.key(Key::Down, &mut settings);
            if menu.row == first {
                break;
            }
        }
    }
    assert_eq!(seen.len(), KNOB_COUNT);
    assert_eq!(settings, Settings::default(), "walking changes nothing");
}

#[test]
fn keys_step_values_tabs_and_groups() {
    let (mut menu, mut settings) = opened();
    assert_eq!(menu.field(), Some(Field::Profile), "the consoles first");
    menu.key(Key::NextGroup, &mut settings);
    assert!(matches!(menu.rows[menu.row - 1], Row::Heading(_)));
    let field = menu.field().unwrap();
    let Field::Title(index) = field else { panic!("{field:?}") };
    assert_eq!(menu.key(Key::Right, &mut settings), Effect::Changed(field));
    assert_eq!(settings.title[index], Some(0));
    let mut by_mouse = settings.clone();
    assert!(scene_of(&menu, &settings, None).places.iter().any(|(_, hit)| *hit == Hit::Reset(menu.row)), "marked as changed");
    assert_eq!(menu.press(Hit::Reset(menu.row), &mut by_mouse), Effect::Changed(field));
    assert_eq!(by_mouse, Settings::default());
    assert!(!scene_of(&menu, &by_mouse, None).places.iter().any(|(_, hit)| matches!(hit, Hit::Reset(_))));
    assert_eq!(menu.key(Key::Left, &mut settings), Effect::Changed(field));
    assert_eq!(settings.title[index], None);
    assert_eq!(menu.key(Key::Reset, &mut settings), Effect::None, "already the title's");
    menu.key(Key::PreviousGroup, &mut settings);
    assert_eq!(menu.row, 0);
    menu.key(Key::Up, &mut settings);
    assert_eq!(menu.row, menu.rows.len() - 1, "round to the last");
    menu.show(Tab::Display);
    assert_eq!(menu.key(Key::Enter, &mut settings), Effect::Changed(Field::FpsCap));
    assert_eq!(settings.fps_cap, FpsCap::whole(75), "Enter steps from the default 60");
    assert_eq!(menu.key(Key::Reset, &mut settings), Effect::Changed(Field::FpsCap));
    menu.key(Key::PreviousTab, &mut settings);
    assert_eq!(menu.tab, Tab::Advanced);
    assert_eq!(menu.key(Key::Escape, &mut settings), Effect::Closed { dirty: true });
    assert_eq!(menu.key(Key::F10, &mut settings), Effect::Opened);
    assert_eq!(menu.key(Key::F10, &mut settings), Effect::Closed { dirty: false });
    assert_eq!(Field::FpsCap.applies(), Applies::Now);
    assert_eq!(Field::AntiLag.applies(), Applies::NextLaunch);
    assert_eq!(Field::Internal.applies(), Applies::TitleReset);
    assert_eq!(Field::Present.applies(), Applies::Now);
}

#[test]
fn everything_goes_back_to_the_title_only_after_a_second_press() {
    let (mut menu, mut settings) = opened();
    settings.set_preset(Some(3));
    settings.fps_cap = FpsCap::whole(240);
    menu.row = menu.rows.iter().position(|r| *r == Row::Button(Action::GiveBack)).unwrap();
    assert_eq!(menu.key(Key::Enter, &mut settings), Effect::None);
    assert!(texts(&scene_of(&menu, &settings, None)).contains(&"Press again to do it"));
    menu.key(Key::Down, &mut settings);
    menu.key(Key::Up, &mut settings);
    assert_eq!(menu.key(Key::Enter, &mut settings), Effect::None, "another key takes the first press back");
    assert_eq!(menu.key(Key::Enter, &mut settings), Effect::Changed(Field::Profile));
    assert!(settings.title.iter().all(Option::is_none) && settings.fps_cap == FpsCap::whole(240));
}

#[test]
fn a_row_that_cannot_change_only_shows_and_one_decided_elsewhere_leads_there() {
    for (index, knob) in KNOBS.iter().enumerate() {
        let (mut menu, mut settings) = opened();
        menu.show_field(Field::Title(index));
        assert_eq!(menu.field(), Some(Field::Title(index)), "{}", knob.key);
        if knob.state.adjustable() {
            continue;
        }
        for key in [Key::Left, Key::Right, Key::Reset, Key::Enter] {
            assert_eq!(menu.key(key, &mut settings), Effect::None, "{}", knob.key);
        }
        assert_eq!(settings, Settings::default());
        if let State::Elsewhere(to, _) = knob.state {
            assert_eq!(menu.field(), Some(to), "{}", knob.key);
        } else {
            assert_eq!(Page::of(knob), Page::Unsupported);
            let scene = scene_of(&menu, &settings, None);
            assert!(!scene.places.iter().any(|(_, hit)| *hit == Hit::More(menu.row)), "no arrows");
        }
    }
}

#[test]
fn a_console_is_taken_whole_and_a_change_by_hand_is_custom() {
    let (mut menu, mut settings) = opened();
    let before = settings.clone();
    let profile = |s: &Settings| crate::layout::value_text(s, Field::Profile);
    assert_eq!(profile(&settings), "Xbox Series X", "what the title is here");
    assert_eq!(menu.press(Hit::Choice(0, 3), &mut settings), Effect::Changed(Field::Profile));
    assert_eq!(settings.profile(), Some(Profile::Ps5Pro));
    assert_eq!((settings.fps_cap, settings.internal, settings.upscaler), (before.fps_cap, before.internal, before.upscaler));
    assert_eq!(menu.key(Key::Left, &mut settings), Effect::Changed(Field::Profile));
    assert_eq!(settings.profile(), Some(Profile::Ps5));
    let (index, _) = Profile::Ps5.choices()[0];
    settings.step(Field::Title(index), true);
    assert_eq!(profile(&settings), "Custom");
    let scene = scene_of(&menu, &settings, None);
    assert!(texts(&scene).contains(&"Now: Custom") && texts(&scene).iter().all(|t| *t != "Custom"), "not one to pick");
    assert_eq!(menu.key(Key::Reset, &mut settings), Effect::Changed(Field::Profile));
    assert_eq!(settings, before);
}

#[test]
fn the_scrolled_list_stops_at_its_ends() {
    let (mut menu, _) = opened();
    menu.scroll_to(-500);
    assert_eq!(menu.scroll, 0);
    menu.scroll_to(1_000_000);
    let end = menu_view::top_of(&menu.rows, menu.rows.len());
    assert_eq!(menu.scroll, end - LIST_H, "the last row at the lower edge");
    assert_eq!(menu_view::scroll_at(&menu, 0.0).min(0), menu_view::scroll_at(&menu, 0.0), "above the bar is the start or before");
    menu.show(Tab::Game);
    assert_eq!((menu.scroll, menu_view::most_scroll(&menu.rows)), (0, 0));
    assert!(scene_of(&menu, &Settings::default(), None).places.iter().all(|(_, hit)| *hit != Hit::ScrollBar));
}

#[test]
fn what_is_drawn_and_pressed_stays_in_the_menu_and_apart() {
    let (mut menu, settings) = opened();
    for tab in Tab::ALL {
        menu.unsupported = true;
        menu.show(tab);
        for scroll in [0, 37, 1_000_000] {
            menu.scroll_to(scroll);
            let scene = scene_of(&menu, &settings, Some(&[1; KNOB_COUNT]));
            for (area, hit) in &scene.places {
                assert!(area.x >= 0.0 && area.y >= 0.0 && area.x + area.w <= WIDTH && area.y + area.h <= HEIGHT, "{hit:?}");
            }
            // A row holds its own controls; nothing else may overlap.
            let apart: Vec<_> = scene.places.iter().filter(|(_, hit)| !matches!(hit, Hit::Row(_) | Hit::Ground)).collect();
            for (i, (a, hit)) in apart.iter().enumerate() {
                for (b, other) in &apart[i + 1..] {
                    let meets = a.x + 0.01 < b.x + b.w && b.x + 0.01 < a.x + a.w && a.y < b.y + b.h && b.y < a.y + a.h;
                    assert!(!meets, "{hit:?} and {other:?}");
                }
            }
        }
    }
}

#[test]
fn the_menu_fits_every_output_and_grows_with_it() {
    for (output, windows, size) in [
        ((1280, 720), 1.0, 1.0),
        ((1920, 1080), 1.0, 1.0),
        ((1920, 1080), 1.5, 1.2),
        ((2560, 1440), 1.0, 1.0),
        ((3840, 2160), 1.5, 1.2),
        ((5120, 1440), 1.0, 1.0),
        ((1024, 1280), 1.0, 1.0),
    ] {
        let p = Placed::new(output, windows, size);
        assert!(p.at.0 + p.size.0 as u32 <= output.0 && p.at.1 + p.size.1 as u32 <= output.1, "{output:?} {p:?}");
        let (x, y) = p.from_share((0.5, 0.5));
        assert!((x - WIDTH / 2.0).abs() < 1.0 && (y - HEIGHT / 2.0).abs() < 1.0, "the middle is the middle");
    }
    assert_eq!(Placed::new((1920, 1080), 1.0, 1.0).scale, 1.0);
    assert_eq!(Placed::new((3840, 2160), 1.5, 1.0).scale, 2.0);
}

#[test]
fn a_held_pad_presses_once_and_only_directions_repeat() {
    let mut keys = PadKeys::default();
    let down = Pad { down: true, ..Pad::default() };
    assert_eq!(keys.step(down, 0), Some(Key::Down));
    assert_eq!(keys.step(down, PadKeys::FIRST_MS - 1), None);
    assert_eq!(keys.step(down, PadKeys::FIRST_MS), Some(Key::Down));
    assert_eq!(keys.step(down, PadKeys::FIRST_MS + PadKeys::EVERY_MS), Some(Key::Down));
    let press = Pad { accept: true, ..Pad::default() };
    assert_eq!(keys.step(press, 1_000), Some(Key::Enter));
    assert_eq!(keys.step(press, 90_000), None);
    keys.mute(down);
    assert_eq!(keys.step(down, 100_000), None, "held as the menu opened");
    assert_eq!(keys.step(Pad::default(), 100_001), None);
    assert_eq!(keys.step(down, 100_002), Some(Key::Down));
}

/// The middle of `hit` as a share of the output.
fn share(scene: &Scene, placed: Placed, hit: Hit) -> (f32, f32) {
    let Area { x, y, w, h } = scene.places.iter().find(|(_, at)| *at == hit).unwrap_or_else(|| panic!("{hit:?}")).0;
    let to = |v: f32, at: u32, whole: u32| (at as f32 + v * placed.scale) / whole as f32;
    (to(x + w / 2.0, placed.at.0, placed.output.0), to(y + h / 2.0, placed.at.1, placed.output.1))
}

#[test]
fn mouse_and_pad_work_the_open_menu_and_nothing_while_it_is_closed() {
    let _one = HUB_TESTS.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
    hub::reset_for_test(Settings { perf_overlay: PerfOverlay::Off, ..Settings::default() });
    let mut scene = Scene::default();
    assert_eq!((hub::opening(), hub::scene((2560, 1440), 1.0, &mut scene)), (0, None));
    assert!(!hub::pad(|| panic!("closed: the pads are not even looked at"), 0));
    hub::key(vk::F10, false, false);
    let opening = hub::opening();
    assert!(opening != 0 && hub::counter().0 == PerfOverlay::Off, "the menu is no work of the counter's");
    let placed = hub::scene((2560, 1440), 1.0, &mut scene).unwrap();

    let seen = hub::revision();
    let tab = share(&scene, placed, Hit::Tab(Tab::Display));
    hub::pointer(tab);
    let lit = hub::revision();
    assert_ne!(lit, seen, "a control under the mouse lights up");
    hub::pointer(tab);
    assert_eq!(hub::revision(), lit, "the same place draws nothing again");
    hub::press(tab);
    hub::release();
    let placed = hub::scene((2560, 1440), 1.0, &mut scene).unwrap();
    hub::press(share(&scene, placed, Hit::More(0)));
    assert_eq!(hub::settings().fps_cap, FpsCap::whole(75));

    // A long list by wheel and by its bar.
    hub::press(share(&scene, placed, Hit::Tab(Tab::Graphics)));
    let rows = |s: &Scene| s.places.iter().filter_map(|(_, h)| if let Hit::Row(r) = h { Some(*r) } else { None }).collect::<Vec<_>>();
    let placed = hub::scene((2560, 1440), 1.0, &mut scene).unwrap();
    let top = rows(&scene);
    hub::wheel(-2.0);
    hub::scene((2560, 1440), 1.0, &mut scene).unwrap();
    assert!(rows(&scene)[0] > top[0]);
    let bar = share(&scene, placed, Hit::ScrollBar);
    hub::press(bar);
    hub::pointer((bar.0, 1.0));
    hub::scene((2560, 1440), 1.0, &mut scene).unwrap();
    let last = Tab::Graphics.rows(false).len() - 1;
    assert_eq!(rows(&scene).last(), Some(&last), "the bar held down to the end");
    hub::release();

    let back = Pad { back: true, ..Pad::default() };
    assert!(hub::pad(|| back, 0), "held as the menu opened: no press");
    assert!(hub::pad(Pad::default, 1));
    assert!(hub::pad(|| back, 2), "the closing press is the menu's, not the title's");
    assert!(!hub::menu_open() && !hub::pad(Pad::default, 3));
    hub::key(vk::F10, false, false);
    assert_ne!(hub::opening(), opening, "an old picture is not this opening's");
    hub::key(vk::F10, false, false);
}

#[test]
fn a_live_value_that_stays_draws_nothing_again() {
    let _one = HUB_TESTS.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
    hub::reset_for_test(Settings::default());
    hub::key(vk::F10, false, false);
    hub::publish_title_levels([1; KNOB_COUNT]);
    let seen = hub::revision();
    hub::publish_title_levels([1; KNOB_COUNT]);
    assert_eq!(hub::revision(), seen);
    let mut scene = Scene::default();
    hub::scene((1920, 1080), 1.0, &mut scene).unwrap();
    assert!(texts(&scene).iter().any(|t| *t == "Default: Medium"), "{:?}", texts(&scene));
    hub::publish_title_levels([2; KNOB_COUNT]);
    assert_ne!(hub::revision(), seen);
    hub::key(vk::F10, false, false);
}

#[test]
fn the_games_own_graphics_tab_and_this_menu_show_one_value() {
    let _one = HUB_TESTS.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
    hub::reset_for_test(Settings::default());
    let trees = crate::knobs::by_key("trees").unwrap();
    hub::key(vk::F10, false, false);
    hub::show_for_test(Field::Title(trees));
    let mut scene = Scene::default();
    hub::scene((1920, 1080), 1.0, &mut scene).unwrap();
    let seen = hub::revision();
    hub::title_menu::set(trees, Some(1));
    assert_ne!(hub::revision(), seen, "the open menu is drawn again");
    hub::scene((1920, 1080), 1.0, &mut scene).unwrap();
    assert!(texts(&scene).contains(&"Medium"));
    hub::key(vk::RIGHT, false, false);
    assert_eq!(hub::title_menu::value(trees), Some(2), "what the game's tab reads next");
    hub::key(vk::F10, false, false);
}

#[test]
fn full_renderer_switches_keep_mouse_pad_and_key_semantics() {
    use crate::effects::Effect::AimVignette;
    use menu_view::Tone;
    let (mut menu, mut settings) = opened();
    let field = Field::Effect(AimVignette);
    menu.show_field(field);
    let switch = |s: &Scene| s.shapes.iter().find_map(|shape| match shape {
        Shape::Fill { area, tone: Tone::SwitchOn | Tone::SwitchOff, .. } if area.w == 44. => Some(*area),
        _ => None,
    });
    let scene = scene_of(&menu, &settings, None);
    assert!(switch(&scene).is_some());
    let at = scene.places.iter().find(|(_, hit)| *hit == Hit::More(menu.row)).unwrap().0;
    assert!(!scene.places.iter().any(|(_, hit)| *hit == Hit::Less(menu.row)));
    let hit = scene.at((at.x + at.w - 10., at.y + 14.)).unwrap();
    assert_eq!(menu.press(hit, &mut settings), Effect::Changed(field));
    assert!(!settings.effects.on(AimVignette));
    assert_eq!(menu.key(Key::Enter, &mut settings), Effect::Changed(field));
    assert!(settings.effects.on(AimVignette));
    assert_eq!(Placed::new((1920, 1080), 1., 1.).size, (1000, 760));
}
