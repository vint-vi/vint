use super::super::disk::Room;
use super::super::game_folder::State;
use super::super::options::groups;
use super::*;
use enginehook_settings::file;
use enginehook_settings::model::{FpsCap, Language, Settings};
use enginehook_settings::profiles::Profile;

const XBOX: Family = Family::Letters;

fn pad(ui: &mut Ui, presses: &[Press]) -> Do {
    presses.iter().fold(Do::Nothing, |_, press| ui.pad(*press, XBOX))
}

fn ready(ui: &mut Ui) {
    ui.app.game = State::Found("1.0");
    ui.app.room = Some(Room { converted: true, stored: 0, free: None });
}

/// A window's state whose data folder is a new one.
fn ui() -> (tempfile::TempDir, Ui) {
    let dir = tempfile::tempdir().unwrap();
    let mut ui = Ui::new(App::for_test());
    ui.app.config.as_mut().unwrap().data_dir = dir.path().join("data");
    // A player who knows the way: the first start's guide has its own tests.
    ui.guide = None;
    (dir, ui)
}

fn click(ui: &mut Ui, id: Id) -> Do {
    let area = ui.scene().find(id).unwrap_or_else(|| panic!("{id:?} is not there")).shown;
    let (x, y) = (area.x + 3, area.y + 3);
    ui.press(x, y);
    ui.release(x, y)
}

#[test]
fn a_value_is_chosen_from_its_list_with_the_mouse() {
    let (_dir, mut ui) = ui();
    click(&mut ui, Id::Group(0));
    click(&mut ui, Id::Row(0));
    click(&mut ui, Id::Choice(3));
    let path = ui.app.settings_path().unwrap();
    assert_eq!(file::load(&path).unwrap().fps_cap, FpsCap::whole(90));
    assert!(ui.open.is_none());
    // A click beside the open list only closes it.
    click(&mut ui, Id::Row(0));
    ui.press(5, 5);
    assert!(ui.open.is_none() && ui.page == Page::Settings);
}

/// DLSS and XeSS are no values of ours: their entry opens the guide and changes nothing,
/// and the arrows beside the value never reach it.
#[test]
fn the_list_of_upscalers_ends_with_the_guide_on_the_others() {
    let (_dir, mut ui) = ui();
    let (group, row) = place_of(Field::Upscaler).unwrap();
    let item = Item::Setting(Field::Upscaler);
    let values = item.choices(&ui.app).len();
    assert_eq!(item.entries(&ui.app).len(), values + 1);
    click(&mut ui, Id::Group(group));
    let before = ui.app.settings_or_default().clone();
    click(&mut ui, Id::Row(row));
    assert_eq!(click(&mut ui, Id::Choice(values)), Do::OpenGuide);
    assert!(ui.open.is_none() && *ui.app.settings_or_default() == before);
    ui.focus = Some(Id::Row(row));
    ui.key(vk::VK_RETURN, false);
    ui.key(vk::VK_END, false);
    assert_eq!(ui.key(vk::VK_RETURN, false), Some(Do::OpenGuide), "with the keyboard too");
    for _ in 0..values {
        ui.app.step(item, true);
    }
    assert_eq!(*ui.app.settings_or_default(), before, "once round the values");
}

#[test]
fn the_keyboard_alone_changes_a_setting_and_comes_back() {
    let (_dir, mut ui) = ui();
    ui.focus = Some(Id::Tab(Page::Play));
    ui.key(vk::VK_DOWN, false);
    assert_eq!((ui.focus, ui.page), (Some(Id::Find), Page::Play), "the search field is on the way");
    for group in 0..=3 {
        ui.key(vk::VK_DOWN, false);
        assert_eq!((ui.focus, ui.page, ui.group), (Some(Id::Group(group)), Page::Settings, group), "a theme shows as the rail reaches it");
    }
    ui.key(vk::VK_RIGHT, false);
    assert_eq!(ui.focus, Some(Id::Row(0)), "the Game group's first row");
    ui.key(vk::VK_RETURN, false);
    ui.key(vk::VK_DOWN, false);
    ui.key(vk::VK_RETURN, false);
    assert_eq!(ui.app.settings_or_default().language, Language::English);
    ui.key(vk::VK_DELETE, false);
    assert_eq!(ui.app.settings_or_default().language, Language::Auto);
    assert_eq!(ui.key(vk::VK_ESCAPE, false), Some(Do::Draw));
    assert_eq!((ui.page, ui.focus), (Page::Play, Some(Id::Tab(Page::Play))));
    assert_eq!(ui.key(vk::VK_ESCAPE, false), Some(Do::Close));
}

#[test]
fn the_list_scrolls_with_the_wheel_and_after_the_focus() {
    let (_dir, mut ui) = ui();
    ui.show_page(Page::Settings, 1);
    ui.focus = Some(Id::Row(0));
    ui.key(vk::VK_UP, false);
    let last_row = groups(false)[1].items.len() - 1;
    assert!(ui.scroll > 0 && ui.focus == Some(Id::Row(last_row)), "round to the last row");
    let (area, _) = ui.scene().list.unwrap();
    let last = ui.scene().find(ui.focus.unwrap()).unwrap();
    assert!(last.area.bottom() <= area.bottom());
    ui.wheel(-100_000);
    assert_eq!(ui.scroll, 0);
}

#[test]
fn a_disabled_control_does_nothing_and_the_field_keeps_its_letters() {
    let (_dir, mut ui) = ui();
    assert_eq!(click(&mut ui, Id::Play), Do::Nothing, "still checking the folder");
    ui.focus = Some(Id::GamePath);
    assert_eq!(ui.key(vk::VK_DELETE, false), None);
    assert_eq!(ui.key(vk::VK_LEFT, false), None);
    assert_eq!(ui.key(vk::VK_RETURN, false), Some(Do::TakePath));
}

#[test]
fn a_preparation_leaves_only_stop_and_a_skip_where_it_is_allowed() {
    use super::super::session::Session;
    use crate::progress::{PIPELINES, SHADERS, Snapshot};
    let (_dir, mut ui) = ui();
    let at = |stage, step| Snapshot { stage, step, name: "a".into(), index: 0, count: 1, done: 1, total: 2, seconds: 3 };
    ui.app.preparing = Some(Session::pretend(Some(at(SHADERS, 2)), None));
    assert_eq!(ui.scene().targets.iter().map(|t| t.id).collect::<Vec<_>>(), [Id::Stop]);
    assert_eq!(ui.key(vk::VK_ESCAPE, false), Some(Do::Nothing), "only the button stops it");
    ui.app.preparing = Some(Session::pretend(Some(at(PIPELINES, 3)), None));
    click(&mut ui, Id::Skip);
    let session = ui.app.preparing.as_ref().unwrap();
    assert!(session.skipped() && !session.stopping());
    ui.key(vk::VK_TAB, false);
    assert_eq!(ui.focus, Some(Id::Stop), "Skip counts once");
    ui.key(vk::VK_RETURN, false);
    assert!(ui.app.preparing.as_ref().unwrap().stopping());
    assert!(!ui.scene().find(Id::Stop).unwrap().enabled);
}

#[test]
fn the_driver_cache_is_offered_only_when_it_has_grown_and_asks_first() {
    let (_dir, mut ui) = ui();
    ui.app.game = State::Found("1.0");
    ui.app.room = Some(Room { converted: true, stored: 0, free: None });
    ui.show_page(Page::Play, 0);
    assert!(ui.scene().find(Id::CleanCache).is_none(), "nothing to free");
    ui.app.driver_cache.frees = 256 << 20;
    assert!(ui.scene().find(Id::CleanNow).is_none());
    click(&mut ui, Id::CleanCache);
    assert_eq!(ui.focus, Some(Id::KeepCache), "the safe answer first");
    click(&mut ui, Id::KeepCache);
    assert!(ui.scene().find(Id::CleanNow).is_none());
    click(&mut ui, Id::CleanCache);
    ui.show_page(Page::Settings, 0);
    ui.show_page(Page::Play, 0);
    assert!(ui.scene().find(Id::CleanNow).is_none(), "the question goes with the page");
    click(&mut ui, Id::CleanCache);
    assert_eq!(click(&mut ui, Id::CleanNow), Do::Start(Kind::Clean));
}

#[test]
fn old_shaders_go_only_after_a_second_yes() {
    let (_dir, mut ui) = ui();
    ui.app.shaders.sets = Some(Ok(enginehook_d3d12::pipeline::ShaderSets { current: 1, old: 1, old_list: false, old_bytes: 1 }));
    ui.show_page(Page::Settings, 6);
    assert!(ui.scene().find(Id::DeleteOld).is_none());
    click(&mut ui, Id::OldShaders);
    assert_eq!(ui.focus, Some(Id::KeepOld));
    ui.show_page(Page::Play, 0);
    ui.show_page(Page::Settings, 6);
    assert!(ui.scene().find(Id::DeleteOld).is_none(), "the question goes with the page");
    click(&mut ui, Id::OldShaders);
    click(&mut ui, Id::KeepOld);
    assert!(ui.scene().find(Id::DeleteOld).is_none());
    click(&mut ui, Id::OldShaders);
    assert_eq!(click(&mut ui, Id::DeleteOld), Do::DeleteOldShaders);
}

#[test]
fn a_key_is_bound_from_its_row_and_goes_to_the_file() {
    use enginehook_keys::bindings::{Action, Bindings};
    let (dir, mut ui) = ui();
    let keys = groups(false).iter().position(|g| g.name == "Keys").unwrap();
    let row = groups(false)[keys].items.iter().position(|i| matches!(i, Item::Key(Action::Y))).unwrap();
    ui.show_page(Page::Settings, keys);
    ui.focus = Some(Id::Row(row));
    let value = |ui: &Ui| Item::Key(Action::Y).value(&ui.app);
    let before = value(&ui);
    ui.key(vk::VK_RETURN, false);
    assert!(ui.waits_for_key());
    ui.take_key(Some(0x1B));
    assert!(!ui.waits_for_key() && value(&ui) == before, "Esc changes nothing");
    click(&mut ui, Id::Row(0));
    assert!(ui.waits_for_key());
    ui.take_key(None);
    assert!(ui.app.notice.as_ref().unwrap().bad);
    ui.key(vk::VK_RETURN, false);
    ui.take_key(Some(0x78));
    assert!(ui.app.notice.as_ref().unwrap().bad, "F9 is not free");
    ui.focus = Some(Id::Row(row));
    ui.key(vk::VK_RETURN, false);
    ui.take_key(Some(5));
    assert_eq!((value(&ui).as_str(), &ui.app.notice), ("Mouse4", &None));
    let text = std::fs::read_to_string(dir.path().join("data").join(enginehook_host::layout::KEYS)).unwrap();
    assert!(Bindings::parse(&text).0.keys(Action::Y).contains(5));
    ui.focus = Some(Id::Row(row));
    ui.key(vk::VK_DELETE, false);
    assert_eq!(value(&ui), before);
    ui.key(vk::VK_RETURN, false);
    ui.show_page(Page::Play, 0);
    assert!(!ui.waits_for_key(), "another page asks nothing");
}

fn row_of(ui: &Ui, field: Field) -> Id {
    let group = ui.listed().unwrap();
    Id::Row(group.items.iter().position(|i| matches!(i, Item::Setting(f) if *f == field)).unwrap())
}

fn title(key: &str) -> Field {
    Field::Title(enginehook_settings::knobs::by_key(key).unwrap())
}

#[test]
fn typing_searches_every_group_and_escape_ends_it() {
    let (_dir, mut ui) = ui();
    assert_eq!(ui.letter('h'), None, "not on the Play page");
    ui.show_page(Page::Settings, 0);
    ui.focus = Some(Id::Row(0));
    assert_eq!(ui.letter(' '), None, "Space presses the row");
    for letter in "hair mem".chars() {
        assert_eq!(ui.letter(letter), Some(Do::Draw));
        assert!(ui.key(u16::from(letter as u8 & 0x5F), false).is_none(), "the field's keys become letters");
    }
    assert_eq!(ui.listed().unwrap().items.len(), 1);
    ui.key(vk::VK_DOWN, false);
    assert_eq!(ui.focus, Some(Id::Row(0)));
    ui.key(vk::VK_RIGHT, false);
    let Field::Title(index) = title("hair_memory") else { unreachable!() };
    assert_eq!(ui.app.settings_or_default().title[index], Some(0));
    ui.key(vk::VK_BACK, false);
    assert_eq!(ui.find, "hair me");
    assert_eq!(ui.key(vk::VK_ESCAPE, false), Some(Do::Draw));
    assert!(ui.find.is_empty() && ui.page == Page::Settings);
    ui.letter('x');
    click(&mut ui, Id::ClearFind);
    assert!(ui.find.is_empty());
    ui.letter('x');
    click(&mut ui, Id::Group(4));
    assert!(ui.find.is_empty() && ui.group == 4);
}

#[test]
fn the_search_field_keeps_the_letters_when_the_mouse_moves_or_opens_a_page() {
    let (_dir, mut ui) = ui();
    let shown = |ui: &Ui| ui.scene().hot.focus;
    click(&mut ui, Id::Find);
    ui.pointer(Some((400, 300)));
    ui.pointer(Some((401, 300)));
    assert_eq!((ui.input, shown(&ui)), (Input::Mouse, Some(Id::Find)), "the field shows that it takes letters");
    ui.letter('x');
    for (id, page) in [(Id::Group(4), Page::Settings), (Id::Tab(Page::Play), Page::Play)] {
        click(&mut ui, id);
        assert!(ui.find.is_empty() && ui.page == page, "the page that was clicked shows");
        assert_eq!((ui.focus, shown(&ui)), (Some(Id::Find), Some(Id::Find)));
    }
    ui.letter('h');
    assert_eq!((ui.find.as_str(), ui.page), ("h", Page::Settings), "a new search from the Play page too");
    // A control of the page takes the place, as any click does.
    click(&mut ui, Id::ClearFind);
    click(&mut ui, Id::Row(0));
    assert_eq!(ui.focus, Some(Id::Row(0)));
    // The row's click opened its list: Escape closes it.
    ui.key(vk::VK_ESCAPE, false);
    // Without a search, a click on a page is the keyboard's place.
    click(&mut ui, Id::Group(2));
    assert_eq!((ui.focus, shown(&ui)), (Some(Id::Group(2)), None));
}

/// What the launcher saves is what the game starts with and the F10 menu
/// shows, and the other way round: one file, one table.
#[test]
fn a_title_setting_is_saved_marked_and_reset_by_its_row() {
    let (_dir, mut ui) = ui();
    ui.show_page(Page::Settings, 1);
    let field = title("hair");
    let Field::Title(index) = field else { unreachable!() };
    let Id::Row(row) = row_of(&ui, field) else { unreachable!() };
    ui.go(Some(Id::Row(row)));
    assert!(ui.scene().find(Id::Reset(row)).is_none());
    ui.key(vk::VK_LEFT, false);
    let path = ui.app.settings_path().unwrap();
    assert_eq!(file::load(&path).unwrap().title[index], Some(3), "Ultra, in the game's file");
    // The game's menu writes the same file; the launcher reads it again.
    let mut other = file::load(&path).unwrap();
    other.title[index] = Some(1);
    file::save(&path, &other).unwrap();
    ui.app.load_settings();
    assert_eq!(Item::Setting(field).value(&ui.app), "Medium");
    click(&mut ui, Id::Reset(row));
    assert_eq!(file::load(&path).unwrap().title[index], None);
    assert!(ui.scene().find(Id::Reset(row)).is_none());
}

#[test]
fn the_advanced_page_warns_resets_only_itself_and_opens_what_is_not_supported() {
    let (_dir, mut ui) = ui();
    let settings = ui.app.settings.as_mut().unwrap();
    let index = |field| if let Field::Title(index) = field { index } else { unreachable!() };
    let (hair, risky) = (index(title("hair")), index(title("motion_blur")));
    (settings.title[hair], settings.title[risky]) = (Some(1), Some(0));
    ui.show_page(Page::Settings, 2);
    let deed = |ui: &Ui, deed| Id::Deed(ui.listed().unwrap().items.iter().position(|i| matches!(i, Item::Deed(d) if *d == deed)).unwrap());
    let reset = deed(&ui, Deed::ResetAdvanced);
    click(&mut ui, reset);
    assert_eq!(ui.app.settings_or_default().title[risky], Some(0), "asks first");
    click(&mut ui, reset);
    assert_eq!((ui.app.settings_or_default().title[risky], ui.app.settings_or_default().title[hair]), (None, Some(1)));
    let closed = ui.listed().unwrap().items.len();
    let more = deed(&ui, Deed::Unsupported);
    ui.go(Some(more));
    ui.key(vk::VK_RETURN, false);
    assert!(ui.listed().unwrap().items.len() > closed);
    let before = ui.app.settings_or_default().clone();
    let row = row_of(&ui, title("textures"));
    assert!(!ui.scene().find(row).unwrap().enabled);
    ui.focus = Some(row);
    for key in [vk::VK_RIGHT, vk::VK_RETURN, vk::VK_DELETE] {
        ui.key(key, false);
    }
    assert_eq!(*ui.app.settings_or_default(), before, "no key changes it");
    assert!(ui.open.is_none());
}

#[test]
fn a_row_decided_by_a_setting_of_ours_leads_there_and_a_topic_scrolls() {
    let (_dir, mut ui) = ui();
    ui.show_page(Page::Settings, 1);
    ui.go(Some(row_of(&ui, title("frame_rate_limit"))));
    ui.key(vk::VK_RETURN, false);
    assert_eq!((ui.group, ui.focus), (0, Some(row_of(&ui, Field::FpsCap))));
    ui.show_page(Page::Settings, 1);
    let topics: Vec<Id> = ui.scene().targets.iter().map(|t| t.id).filter(|id| matches!(id, Id::Topic(_))).collect();
    click(&mut ui, topics[3]);
    let Id::Topic(row) = topics[3] else { unreachable!() };
    assert_eq!(ui.scroll, page_settings::top_of(&ui.app, &ui.listed().unwrap(), row, ui.frame.page().w));
}

#[test]
fn the_benchmark_starts_from_its_button_and_its_result_is_copied() {
    let (_dir, mut ui) = ui();
    ui.show_page(Page::Play, 0);
    ui.app.game = State::NotChosen;
    assert!(ui.scene().find(Id::Benchmark).is_none(), "not without a game");
    ui.app.game = State::Found("1.0");
    assert_eq!(click(&mut ui, Id::Benchmark), Do::Start(Kind::Benchmark));
    let file = std::path::PathBuf::from("result.txt");
    ui.app.result = Some(crate::benchmark::Summary { file: file.clone(), valid: true, lines: "Average".into(), text: "whole".into() });
    assert_eq!(click(&mut ui, Id::CopyResult), Do::Copy("whole".into()));
    assert_eq!(click(&mut ui, Id::OpenResult), Do::OpenText(file));
    click(&mut ui, Id::Dismiss);
    assert!(ui.app.result.is_none() && ui.scene().find(Id::CopyResult).is_none());
}

const DOWN: Press = Press::Way(Way::Down);
const UP: Press = Press::Way(Way::Up);
const LEFT: Press = Press::Way(Way::Left);
const RIGHT: Press = Press::Way(Way::Right);

#[test]
fn a_pad_alone_goes_from_play_to_a_setting_changes_it_and_comes_back_level_by_level() {
    let (_dir, mut ui) = ui();
    ready(&mut ui);
    pad(&mut ui, &[DOWN]);
    assert_eq!((ui.focus, ui.input), (Some(Id::Play), Input::Pad(XBOX)), "the first press only shows where the pad is");
    assert_eq!(pad(&mut ui, &[Press::Accept]), Do::Start(Kind::Play));
    pad(&mut ui, &[LEFT]);
    assert_eq!(ui.focus, Some(Id::Tab(Page::Play)), "left of the page is the rail");
    pad(&mut ui, &[DOWN]);
    assert_eq!((ui.focus, ui.page), (Some(Id::Group(0)), Page::Settings), "a pad writes nothing: the search field is passed by");
    pad(&mut ui, &[DOWN, RIGHT]);
    assert_eq!((ui.group, ui.focus), (1, Some(Id::Row(0))));
    // A list: open, down, choose.
    pad(&mut ui, &[Press::Back, DOWN, DOWN, RIGHT]);
    assert_eq!((ui.group, ui.focus), (3, Some(Id::Row(0))));
    pad(&mut ui, &[Press::Accept]);
    assert!(ui.open.is_some());
    pad(&mut ui, &[Press::Back]);
    assert!(ui.open.is_none() && ui.focus == Some(Id::Row(0)), "back closes the list first");
    pad(&mut ui, &[Press::Accept, DOWN, Press::Accept]);
    assert_eq!(ui.app.settings_or_default().language, Language::English);
    pad(&mut ui, &[Press::Fourth]);
    assert_eq!(ui.app.settings_or_default().language, Language::Auto, "the fourth button gives the default back");
    // Back: the rail, Play, and there it stays: a pad never closes the window.
    pad(&mut ui, &[Press::Back]);
    assert_eq!((ui.focus, ui.page), (Some(Id::Group(3)), Page::Settings));
    pad(&mut ui, &[Press::Back]);
    assert_eq!((ui.focus, ui.page), (Some(Id::Tab(Page::Play)), Page::Play));
    assert_eq!(pad(&mut ui, &[Press::Back]), Do::Draw);
    assert_eq!(ui.focus, Some(Id::Play));
}

#[test]
fn a_pad_steps_a_row_with_left_and_right_and_reaches_every_row() {
    let (_dir, mut ui) = ui();
    pad(&mut ui, &[Press::Next, RIGHT]);
    let field = row_of(&ui, Field::FpsCap);
    assert_eq!(ui.focus, Some(field));
    let before = ui.app.settings_or_default().fps_cap;
    pad(&mut ui, &[RIGHT]);
    assert_ne!(ui.app.settings_or_default().fps_cap, before, "right is one step of the value");
    pad(&mut ui, &[LEFT]);
    assert_eq!(ui.app.settings_or_default().fps_cap, before);
    let rows = ui.listed().unwrap().items.len();
    let mut seen = vec![ui.focus.unwrap()];
    for _ in 1..rows {
        pad(&mut ui, &[DOWN]);
        seen.push(ui.focus.unwrap());
        let scene = ui.scene();
        let (area, _) = scene.list.unwrap();
        let row = scene.find(ui.focus.unwrap()).unwrap();
        assert!(row.area.y >= area.y && row.area.bottom() <= area.bottom(), "the list follows the pad");
    }
    seen.dedup();
    assert_eq!(seen.len(), rows, "{seen:?}");
}

#[test]
fn the_shoulders_go_through_the_rail_and_the_other_buttons_have_their_places() {
    let (_dir, mut ui) = ui();
    ready(&mut ui);
    pad(&mut ui, &[Press::Next]);
    assert_eq!((ui.page, ui.group, ui.focus), (Page::Settings, 0, Some(Id::Group(0))));
    pad(&mut ui, &[Press::Next, Press::Next, Press::Previous]);
    assert_eq!(ui.group, 1);
    pad(&mut ui, &[Press::Previous, Press::Previous]);
    assert_eq!((ui.page, ui.focus), (Page::Play, Some(Id::Tab(Page::Play))));
    pad(&mut ui, &[Press::Previous]);
    assert_eq!((ui.page, ui.group), (Page::Settings, groups(false).len() - 1), "round to the last theme");
    assert_eq!(pad(&mut ui, &[Press::View]), Do::FullScreen);
    pad(&mut ui, &[Press::Menu]);
    assert_eq!((ui.page, ui.focus), (Page::Play, Some(Id::Play)));
    assert_eq!(ui.key(vk::VK_F11, false), Some(Do::FullScreen));
}

#[test]
fn the_input_used_last_decides_what_is_shown_and_nothing_else() {
    let (_dir, mut ui) = ui();
    ready(&mut ui);
    let ring = |ui: &Ui| ui.scene().hot.focus;
    pad(&mut ui, &[DOWN]);
    assert_eq!((ui.input, ring(&ui)), (Input::Pad(XBOX), Some(Id::Play)));
    ui.pad(DOWN, Family::Shapes);
    assert_eq!(ui.input, Input::Pad(Family::Shapes), "another pad, its own pictures");
    let focus = ui.focus;
    // The window came under a pointer that rests: no use of the mouse.
    ui.pointer(Some((400, 300)));
    assert_eq!(ui.pointer(Some((400, 300))), Do::Nothing);
    assert_eq!(ui.input, Input::Pad(Family::Shapes));
    assert_eq!(ui.pointer(Some((401, 300))), Do::Draw);
    assert_eq!((ui.input, ring(&ui), ui.focus), (Input::Mouse, None, focus), "no ring under the mouse; the place is kept");
    ui.key(vk::VK_DOWN, false);
    assert!(ui.input == Input::Keys && ring(&ui).is_some());
    pad(&mut ui, &[UP]);
    assert_eq!(ui.input, Input::Pad(XBOX));
}

#[test]
fn a_pad_chooses_the_game_folder_from_the_launchers_own_list() {
    let (_dir, mut ui) = ui();
    let disk = tempfile::tempdir().unwrap();
    for name in ["Another", "Game", "Zeta"] {
        std::fs::create_dir_all(disk.path().join("Games").join(name).join("inside")).unwrap();
    }
    let game = disk.path().join("Games").join("Game");
    std::fs::write(game.join(enginehook_host::layout::GAME_EXE), "MZ").unwrap();
    let config = ui.app.config.as_mut().unwrap();
    (config.file, config.program_dir) = (disk.path().join("enginehook.toml"), disk.path().to_path_buf());
    config.game_dir = Some(disk.path().join("Games").join("gone"));
    ui.app.game = State::NoFolder;
    // The mouse and the keyboard keep Windows' own window.
    assert_eq!(click(&mut ui, Id::Pick(Folder::Game)), Do::Pick(Folder::Game));
    ui.focus = Some(Id::Pick(Folder::Game));
    assert_eq!(ui.key(vk::VK_RETURN, false), Some(Do::Pick(Folder::Game)));
    pad(&mut ui, &[DOWN]);
    ui.focus = Some(Id::Pick(Folder::Game));
    pad(&mut ui, &[Press::Accept]);
    let browse = ui.browse.as_ref().expect("the list is open");
    assert_eq!(browse.at.as_deref(), Some(disk.path().join("Games").as_path()), "the nearest folder that is there");
    assert_eq!(browse.entries.iter().map(|e| e.name.as_str()).collect::<Vec<_>>(), ["Game", "Another", "Zeta"], "the game first");
    assert_eq!(ui.focus, Some(Id::Entry(0)));
    assert!(ui.scene().find(Id::Group(0)).is_none(), "the rail is away while the list is open");
    pad(&mut ui, &[LEFT, Press::Next, Press::Menu]);
    assert!(ui.browse.is_some() && ui.page == Page::Play, "nothing else is reached while the list is open");
    // Into a folder and back out: the focus is on where one came from.
    pad(&mut ui, &[DOWN]);
    assert_eq!(ui.focus, Some(Id::Entry(1)));
    pad(&mut ui, &[Press::Accept]);
    assert!(ui.browse.as_ref().unwrap().at.as_deref().unwrap().ends_with("Another"));
    pad(&mut ui, &[Press::Back]);
    assert_eq!(ui.focus, Some(Id::Entry(1)));
    // The list has ends: below the last folder is the button that takes it.
    pad(&mut ui, &[DOWN, DOWN]);
    assert_eq!(ui.focus, Some(Id::BrowseTake));
    pad(&mut ui, &[UP]);
    assert_eq!(ui.focus, Some(Id::Entry(2)));
    // The game's folder is taken with the third button from inside it.
    ui.focus = Some(Id::Entry(0));
    pad(&mut ui, &[Press::Accept]);
    assert!(ui.browse.as_ref().unwrap().holds_game());
    assert_eq!(pad(&mut ui, &[Press::Third]), Do::Look);
    assert!(ui.browse.is_none() && ui.focus == Some(Id::Pick(Folder::Game)));
    assert_eq!(ui.app.config.as_ref().unwrap().game(), game);
}

#[test]
fn back_leaves_the_list_of_folders_at_the_drives_and_changes_nothing() {
    let (_dir, mut ui) = ui();
    let before = ui.app.config.as_ref().unwrap().game();
    pad(&mut ui, &[DOWN]);
    ui.focus = Some(Id::Pick(Folder::Game));
    pad(&mut ui, &[Press::Accept]);
    for _ in 0..64 {
        if ui.browse.as_ref().is_none_or(|b| b.at.is_none()) {
            break;
        }
        pad(&mut ui, &[Press::Back]);
    }
    let browse = ui.browse.as_ref().expect("still open at the drives");
    assert!(browse.at.is_none() && !browse.entries.is_empty());
    assert!(!ui.scene().find(Id::BrowseTake).unwrap().enabled, "the drives are no folder to take");
    pad(&mut ui, &[Press::Back]);
    assert!(ui.browse.is_none());
    assert_eq!(ui.app.config.as_ref().unwrap().game(), before);
}

#[test]
fn a_pad_stops_a_preparation_only_with_its_button_and_binds_no_key() {
    use super::super::session::Session;
    let (_dir, mut ui) = ui();
    ui.app.preparing = Some(Session::pretend(None, None));
    pad(&mut ui, &[Press::Back, Press::Menu, Press::Next, LEFT]);
    assert!(!ui.app.preparing.as_ref().unwrap().stopping() && ui.page == Page::Play);
    pad(&mut ui, &[DOWN]);
    assert_eq!(ui.focus, Some(Id::Stop));
    pad(&mut ui, &[Press::Accept]);
    assert!(ui.app.preparing.as_ref().unwrap().stopping());
    ui.app.preparing = None;
    let keys = groups(false).iter().position(|g| g.name == "Keys").unwrap();
    ui.show_page(Page::Settings, keys);
    ui.focus = Some(Id::Group(keys));
    pad(&mut ui, &[RIGHT, Press::Accept]);
    assert!(ui.waits_for_key());
    pad(&mut ui, &[Press::Accept, DOWN]);
    assert!(ui.waits_for_key(), "the row waits for the keyboard");
    pad(&mut ui, &[Press::Back]);
    assert!(!ui.waits_for_key() && ui.app.notice.is_none());
}

#[test]
fn play_asks_first_when_the_graphics_were_not_tested() {
    let (_dir, mut ui) = ui();
    ui.show_page(Page::Play, 0);
    ready(&mut ui);
    assert_eq!(click(&mut ui, Id::Play), Do::Start(Kind::Play), "the title's own graphics");
    // The port's own settings are no reason to ask.
    ui.app.change(|settings| [Field::Internal, Field::Upscaler, Field::Subtitles].into_iter().for_each(|field| settings.step(field, true)));
    assert_eq!(click(&mut ui, Id::Play), Do::Start(Kind::Play));

    ui.app.change(|settings| drop(settings.set_profile(Profile::Ps5Pro)));
    let chosen = ui.app.settings.clone().unwrap();
    assert_eq!((click(&mut ui, Id::Play), ui.focus), (Do::Draw, Some(Id::Dismiss)));
    // Away with it, in three ways: nothing started and nothing changed.
    click(&mut ui, Id::Dismiss);
    assert!(!ui.app.asks && ui.scene().find(Id::StartAnyway).is_none());
    click(&mut ui, Id::Play);
    ui.key(vk::VK_ESCAPE, false);
    assert!(!ui.app.asks);
    click(&mut ui, Id::Play);
    ui.show_page(Page::Settings, 1);
    ui.show_page(Page::Play, 0);
    assert!(!ui.app.asks);
    assert_eq!(ui.app.settings.as_ref().unwrap(), &chosen);

    click(&mut ui, Id::Play);
    assert_eq!(click(&mut ui, Id::StartAnyway), Do::Start(Kind::Play));
    assert_eq!(ui.app.settings.as_ref().unwrap(), &chosen, "started as chosen");
    assert_eq!(click(&mut ui, Id::PlayDefaults), Do::Start(Kind::Play));
    let saved = file::load(&ui.app.settings_path().unwrap()).unwrap();
    assert_eq!((saved.untested(), &saved), (None, &Settings { title: saved.title, console_profile: None, ..chosen }), "only the graphics go back");
    assert_eq!(click(&mut ui, Id::Play), Do::Start(Kind::Play));
}
