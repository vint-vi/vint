//! The rows of the Settings page: which settings, in which group, and how
//! each is read and changed. The pages Graphics and Advanced are the F10
//! menu's own lists (`enginehook_settings::menu::Tab::rows`), with its names,
//! values, help and reasons: a setting added there appears here by itself.

use std::borrow::Cow;

use enginehook_host::config::file::Folder;
use enginehook_settings::first_start::Undecided;
use enginehook_settings::fixes::Fix;
use enginehook_settings::group::{Page, State};
use enginehook_settings::knobs::KNOBS;
use enginehook_settings::layout::{about_text, label_text, value_text};
use enginehook_settings::menu::{Action as Deed, Row, Tab};
use enginehook_settings::menu_view::{WARNING, action_text, unsupported_count};
use enginehook_settings::model::{Field, InternalResolution, Settings};
use enginehook_settings::profiles::{self, Profile, RUNNING};

use enginehook_keys::bindings::{ACTIONS, Action};

use super::app::App;
use super::pads::{CONTROLS, FULLSCREEN, PadOption};
use super::words;

/// One row.
#[derive(Clone, Copy)]
pub(super) enum Item {
    Setting(Field),
    Threads,
    Fix(Fix),
    Pad(&'static PadOption),
    /// The keys of an action.
    Key(Action),
    /// "Skip intro": a launch option, in the same file as the pads'.
    SkipIntro,
    Folder(Folder),
    OldShaders,
    /// The name of what follows.
    Heading(&'static str),
    /// A button of the F10 menu's lists.
    Deed(Deed),
}

pub(super) struct Group {
    pub name: &'static str,
    /// One line under the name.
    pub note: Cow<'static, str>,
    /// The note is a warning.
    pub warns: bool,
    pub items: Vec<Item>,
}

/// The rows of a page the F10 menu has too.
fn of_the_menu(tab: Tab, unsupported: bool) -> Vec<Item> {
    let rows = tab.rows(unsupported).into_iter();
    rows.filter_map(|row| match row {
        // The page's note says it.
        Row::Warning => None,
        Row::Heading(group) => Some(Item::Heading(group.label())),
        Row::Set(field) => Some(Item::Setting(field)),
        Row::Button(deed) => Some(Item::Deed(deed)),
    })
    .collect()
}

/// Every group; `unsupported`: with the settings the title does nothing with.
pub(super) fn groups(unsupported: bool) -> Vec<Group> {
    use Field::{Fsr4Model, Internal, Language, OverlayScale, PerfOverlay, Present, RenderScale, Subtitles};
    let group = |name, note: &'static str, items| Group { name, note: note.into(), warns: false, items };
    let set = |fields: &[Field]| fields.iter().map(|&f| Item::Setting(f)).collect::<Vec<_>>();
    let mut display = set(&[Field::FpsCap, Present, Internal, Field::Upscaler, RenderScale, Fsr4Model, Field::AntiLag]);
    display.push(Item::Pad(&FULLSCREEN));
    let mut game = set(&[Language, Subtitles, Field::FirstPerson, Field::FirstPersonFov, PerfOverlay, Field::OverlayCorner, Field::CounterSize, OverlayScale, Field::InterfaceLanguage]);
    game.push(Item::SkipIntro);
    vec![
        group("Display", "The picture and how it reaches the screen", display),
        group("Graphics", "\"Default\" leaves the choice to the game; the other values are experimental", of_the_menu(Tab::Graphics, false)),
        Group { warns: true, ..group("Advanced", WARNING, of_the_menu(Tab::Advanced, unsupported)) },
        group("Game", "Language and subtitles win over what a save remembers", game),
        group("Controls", "Used when the game is started from this window", CONTROLS.iter().map(Item::Pad).collect()),
        group("Keys", "Choose a row, then press the new key or mouse button. It replaces the first one", ACTIONS.iter().map(|a| Item::Key(a.action)).collect()),
        group("Preparation", "The work done before the game starts", vec![Item::Threads, Item::OldShaders]),
        group("Fixes", "Corrections of faults of the game itself", Fix::ALL.into_iter().map(Item::Fix).collect()),
        group("Folders", "Changing a folder moves and deletes nothing: copy your files yourself", vec![Item::Folder(Folder::Data), Item::Folder(Folder::Cache)]),
    ]
}

/// The place of the group that has `field`, and its row there.
pub(super) fn place_of(field: Field) -> Option<(usize, usize)> {
    groups(true).iter().enumerate().find_map(|(g, group)| {
        let row = group.items.iter().position(|item| matches!(item, Item::Setting(f) if *f == field))?;
        Some((g, row))
    })
}

/// The settings of every group that have all words of `find` in their name,
/// help, topic, group, place in the game's own menu or file key; those with
/// the first word in the name lead.
pub(super) fn found(app: &App, find: &str) -> Group {
    let words: Vec<String> = find.split_whitespace().map(str::to_lowercase).collect();
    let mut items: Vec<(bool, Item)> = Vec::new();
    for group in groups(true) {
        let mut topic = "";
        for item in group.items {
            match item {
                Item::Heading(name) => topic = name,
                Item::Deed(_) => {}
                _ => {
                    let label = item.label().to_lowercase();
                    let table = if let Item::Setting(Field::Title(i)) = item { Some(&KNOBS[i]) } else { None };
                    let (key, section) = table.map_or(("", ""), |k| (k.key, k.section().map_or("", |s| s.label())));
                    let all = format!("{label} {} {topic} {} {section} {key} {}", item.help(app), group.name, item.guide().unwrap_or("")).to_lowercase();
                    if words.iter().all(|word| all.contains(word)) {
                        items.push((!words.first().is_some_and(|word| label.contains(word)), item));
                    }
                }
            }
        }
    }
    items.sort_by_key(|(later, _)| *later);
    let note = match items.len() {
        0 => "No setting has these words".into(),
        1 => "1 setting".into(),
        n => format!("{n} settings").into(),
    };
    Group { name: "Found", note, warns: false, items: items.into_iter().map(|(_, item)| item).collect() }
}

/// The numbers of threads offered on a PC with `most` processors.
fn threads(most: u16, now: Option<u16>) -> Vec<Option<u16>> {
    let steps = [1, 2, 4, 6, 8, 12, 16, 24, 32, 48, 64];
    let mut all: Vec<u16> = steps.into_iter().filter(|&n| n < most).chain([most]).chain(now).collect();
    all.sort_unstable();
    all.dedup();
    std::iter::once(None).chain(all.into_iter().map(Some)).collect()
}

fn processors() -> u16 {
    std::thread::available_parallelism().map_or(1, |n| n.get().min(256) as u16)
}

fn on_off(on: bool) -> String {
    if on { "On" } else { "Off" }.to_owned()
}

/// The resolutions of the list: those that fit the main monitor, never less
/// than 1440p, up to 4K when the monitor is not known. A larger one that is in
/// force (a file from another PC) stays until the player picks another; none
/// is while the row is open.
fn resolutions(monitor: Option<(u32, u32)>, now: Option<InternalResolution>) -> Vec<InternalResolution> {
    let offered = InternalResolution::offered(monitor);
    InternalResolution::ALL.into_iter().filter(|v| offered.contains(v) || Some(*v) == now).collect()
}

/// The settings once with each value of `field` that the list offers: those
/// the title can draw (5120x2880 only with an upscaler). A row of the picture
/// starts with the game's own choice.
fn offered(settings: &Settings, field: Field, monitor: Option<(u32, u32)>) -> Vec<Settings> {
    let mut all = settings.choices(field);
    all.retain(Settings::drawable);
    if field == Field::Internal {
        let sizes = resolutions(monitor, (!settings.undecided.has(field)).then_some(settings.internal));
        all.retain(|s| sizes.contains(&s.internal));
    }
    if Undecided::covers(field) {
        let mut open = settings.clone();
        open.leave_to_first_start(field);
        all.insert(0, open);
    }
    all
}

/// The value of `field` in words.
fn shown(settings: &Settings, field: Field) -> &'static str {
    if settings.undecided.has(field) { words::the_game_chooses() } else { value_text(settings, field) }
}

/// The help of the resolution, with the size the list goes by.
fn resolution_help(settings: &Settings, monitor: Option<(u32, u32)>) -> String {
    let about = about_text(settings, Field::Internal);
    match monitor {
        Some((w, h)) => format!("{about}. Your main monitor: {w} x {h}"),
        None => about.to_owned(),
    }
}

/// The value the title ships for member `index`, when its preset or its row
/// names it and the value has a name.
fn own_text(index: usize) -> Option<&'static str> {
    let bits = KNOBS[index].own.or_else(|| profiles::shipped(index))?;
    let label = KNOBS[index].kind.label_of_bits(bits)?;
    Some(label.strip_suffix(" (default)").unwrap_or(label))
}

impl Item {
    pub fn label(self) -> &'static str {
        match self {
            Item::Setting(field) => label_text(field),
            Item::Threads => "Conversion threads",
            Item::Fix(fix) => fix.label(),
            Item::Pad(option) => option.label,
            Item::Key(action) => action.about().label,
            Item::SkipIntro => "Skip intro",
            Item::Folder(Folder::Game) => "Game folder",
            Item::Folder(Folder::Data) => "Data folder",
            Item::Folder(Folder::Cache) => "Cache folder",
            Item::OldShaders => "Translated shaders",
            Item::Heading(name) => name,
            Item::Deed(deed) => action_text(deed).0,
        }
    }

    /// The help under the name: a line, or a few for a warning.
    pub fn help(self, app: &App) -> String {
        let settings = app.settings_or_default();
        match self {
            Item::Setting(field) if settings.undecided.has(field) => words::the_game_chooses_help().to_owned(),
            Item::Setting(Field::Internal) => resolution_help(settings, app.monitor),
            Item::Setting(field) => about_text(settings, field).to_owned(),
            Item::Threads => "Auto follows the PC. Fewer leave it freer and need less memory".to_owned(),
            Item::Fix(fix) => fix.about().join(" "),
            Item::Pad(option) => option.help.to_owned(),
            Item::Key(action) => app.keys.help(action),
            Item::SkipIntro => "Goes past the opening video. Only for a start from this window".to_owned(),
            Item::Folder(Folder::Data) => "Settings, saves, logs and, unless named below, the cache".to_owned(),
            Item::Folder(_) => "The converted game data, about 190 GB. A fast drive is best".to_owned(),
            Item::OldShaders => app.shaders.text(),
            Item::Heading(_) => String::new(),
            Item::Deed(Deed::Unsupported) => format!("{} settings. {}", unsupported_count(), action_text(Deed::Unsupported).1),
            Item::Deed(deed) => action_text(deed).1.to_owned(),
        }
    }

    /// What the settings table says of the row.
    pub fn state(self) -> State {
        if let Item::Setting(Field::Title(index)) = self { KNOBS[index].state } else { State::Works }
    }

    /// A second line under the help: the risk of an advanced row, or why it
    /// cannot be changed here. `true`: a risk.
    pub fn reason(self) -> Option<(bool, String)> {
        let Item::Setting(Field::Title(index)) = self else { return None };
        let knob = &KNOBS[index];
        let risk = knob.advanced.filter(|_| Page::of(knob) == Page::Advanced).map(|why| (true, format!("Risk: {why}")));
        knob.state.why().map(|why| (false, why.to_owned())).or(risk)
    }

    /// Whether the row is not at its default.
    pub fn changed(self, app: &App) -> bool {
        match self {
            Item::Setting(field) if field.of_the_title() => app.settings_or_default().changed(field),
            Item::Key(_) | Item::Folder(_) | Item::OldShaders | Item::Heading(_) | Item::Deed(_) => false,
            _ => self.default_choice(app).is_some_and(|default| self.current(app) != Some(default)),
        }
    }

    /// Why the row cannot be used now.
    pub fn locked(self, app: &App) -> Option<String> {
        match self {
            Item::Pad(option) => {
                if crate::play::set_outside(option.key).is_some() {
                    return Some(format!("Set by the environment variable {}", option.key));
                }
                (option.with_keyboard && !app.pads.keyboard_on()).then(|| "Only with keyboard and mouse on".to_owned())
            }
            Item::Key(_) => (!app.pads.keyboard_on()).then(|| "Only with keyboard and mouse on".to_owned()),
            Item::Folder(folder) => app.folder_locked(folder),
            Item::Setting(Field::RenderScale | Field::Fsr4Model) if !app.settings_or_default().upscaler.uses_render_scale() => {
                Some("Only with the FSR 4 upscaler".to_owned())
            }
            // Its reason has a line of its own.
            Item::Setting(Field::Title(_)) if matches!(self.state(), State::NoEffect(_) | State::Locked(_)) => Some(self.help(app)),
            _ => None,
        }
    }

    /// The names of the values, in order.
    pub fn choices(self, app: &App) -> Vec<String> {
        let settings = app.settings_or_default();
        match self {
            Item::Setting(field) => offered(settings, field, app.monitor).iter().map(|s| shown(s, field).to_owned()).collect(),
            Item::Threads => {
                let name = |n: &Option<u16>| n.map_or_else(|| "Auto".to_owned(), |n| n.to_string());
                threads(processors(), settings.conversion_threads).iter().map(name).collect()
            }
            Item::Fix(_) | Item::SkipIntro => vec![on_off(false), on_off(true)],
            Item::Pad(option) => option.choices.iter().map(|c| c.0.to_owned()).collect(),
            Item::Key(_) | Item::Folder(_) | Item::OldShaders | Item::Heading(_) | Item::Deed(_) => Vec::new(),
        }
    }

    /// The last entry of the open list, which is no value: it opens a guide.
    /// DLSS and XeSS are not in the program; it says why, and how to add them.
    pub fn guide(self) -> Option<&'static str> {
        matches!(self, Item::Setting(Field::Upscaler)).then(words::upscaler_guide_entry)
    }

    /// What the open list shows: the values, then the guide.
    pub fn entries(self, app: &App) -> Vec<String> {
        self.choices(app).into_iter().chain(self.guide().map(str::to_owned)).collect()
    }

    /// Which of [`Item::choices`] holds (none: a mixed preset, a value
    /// written by hand).
    pub fn current(self, app: &App) -> Option<usize> {
        let settings = app.settings_or_default();
        match self {
            // Its name can be older than the rows, and "Custom" is none of them.
            Item::Setting(Field::Profile) => settings.profile().and_then(|now| Profile::ALL.iter().position(|p| *p == now)),
            Item::Setting(field) => offered(settings, field, app.monitor).iter().position(|s| s == settings),
            Item::Threads => threads(processors(), settings.conversion_threads).iter().position(|n| *n == settings.conversion_threads),
            Item::Fix(fix) => Some(usize::from(settings.fixes.on(fix))),
            Item::Pad(option) => {
                let value = Item::pad_value(option, app);
                let known = option.choices.iter().position(|c| c.1 == value.as_deref());
                // An older file names what is now the default of a switch.
                known.or_else(|| (value.as_deref() == Some("1")).then(|| option.choices.iter().position(|c| *c == ("On", None)))?)
            }
            Item::SkipIntro => Some(usize::from(app.pads.skip_intro())),
            Item::Key(_) | Item::Folder(_) | Item::OldShaders | Item::Heading(_) | Item::Deed(_) => None,
        }
    }

    fn pad_value(option: &PadOption, app: &App) -> Option<String> {
        crate::play::set_outside(option.key).or_else(|| app.pads.get(option.key)).filter(|v| !v.is_empty())
    }

    /// The value as the row shows it.
    pub fn value(self, app: &App) -> String {
        match self {
            Item::Setting(Field::Title(index)) if app.settings_or_default().title[index].is_none() => {
                own_text(index).map_or_else(|| "Default".to_owned(), |own| format!("Default: {own}"))
            }
            Item::Setting(field) => shown(app.settings_or_default(), field).to_owned(),
            Item::Folder(folder) => app.config.as_ref().map(|c| c.folder(folder).display().to_string()).unwrap_or_default(),
            Item::Key(action) => app.keys.shown(action, &app.printed),
            _ => match (self.current(app), self) {
                (Some(at), _) => self.choices(app).swap_remove(at),
                (None, Item::Pad(option)) => Item::pad_value(option, app).unwrap_or_default(),
                (None, _) => String::new(),
            },
        }
    }

    /// On or off, for a row that is only that.
    pub fn switch(self, app: &App) -> Option<bool> {
        (self.choices(app) == ["Off", "On"]).then(|| self.current(app) == Some(1))
    }

    /// The settings with choice `at` taken (`None`: not one of the file's).
    pub fn chosen(self, app: &App, at: usize) -> Option<Settings> {
        let settings = app.settings_or_default();
        let mut next = settings.clone();
        match self {
            Item::Setting(field) => return offered(settings, field, app.monitor).get(at).cloned(),
            Item::Threads => next.conversion_threads = *threads(processors(), settings.conversion_threads).get(at)?,
            Item::Fix(fix) => next.fixes.set(fix, at == 1),
            Item::Pad(_) | Item::Key(_) | Item::SkipIntro | Item::Folder(_) | Item::OldShaders | Item::Heading(_) | Item::Deed(_) => return None,
        }
        Some(next)
    }

    /// The default's place among the choices.
    pub fn default_choice(self, app: &App) -> Option<usize> {
        let (now, default) = (app.settings_or_default(), &app.defaults);
        match self {
            Item::Setting(Field::Profile) => Profile::ALL.iter().position(|p| *p == RUNNING),
            // The first of the list.
            Item::Setting(field) if default.undecided.has(field) => Some(0),
            Item::Setting(field) => {
                // The cap's list also has the number in use, which moves the others.
                if field == Field::FpsCap {
                    return now.choices(field).iter().position(|s| s.fps_cap == default.fps_cap);
                }
                // The lists have one order whatever the other settings are.
                let at = default.choices(field).iter().position(|s| s == default)?;
                let wanted = now.choices(field).into_iter().nth(at)?;
                offered(now, field, app.monitor).iter().position(|s| *s == wanted)
            }
            Item::Threads => threads(processors(), now.conversion_threads).iter().position(|n| *n == default.conversion_threads),
            Item::Fix(fix) => Some(usize::from(default.fixes.on(fix))),
            Item::Pad(option) => option.choices.iter().position(|c| c.1.is_none()),
            Item::SkipIntro => Some(0),
            Item::Key(_) | Item::Folder(_) | Item::OldShaders | Item::Heading(_) | Item::Deed(_) => None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_thread_list_ends_at_the_processors_and_keeps_a_number_written_by_hand() {
        assert_eq!(threads(8, None), [None, Some(1), Some(2), Some(4), Some(6), Some(8)]);
        assert_eq!(threads(4, Some(10)), [None, Some(1), Some(2), Some(4), Some(10)]);
    }

    #[test]
    fn the_monitor_decides_how_far_the_resolutions_go() {
        let all = InternalResolution::ALL;
        let small = InternalResolution::P1440;
        assert_eq!(resolutions(None, Some(small)), all[..3], "an unknown monitor");
        assert_eq!(resolutions(Some((5120, 2880)), Some(small)), all);
        let up_to_1440: Vec<_> = all.into_iter().filter(|v| v.size().1 <= 1440).collect();
        for monitor in [(1366, 768), (1920, 1080), (2560, 1440), (3440, 1440)] {
            assert_eq!(resolutions(Some(monitor), Some(small)), up_to_1440, "{monitor:?}");
        }
    }

    #[test]
    fn the_5k_output_is_listed_only_with_an_upscaler_and_keeps_it_on() {
        use enginehook_settings::model::Upscaler;
        let mut app = App::for_test();
        app.monitor = Some((5120, 2880));
        let at = |upscaler, internal| Settings { upscaler, internal, render_scale: 50, ..Settings::default() };
        let names = |app: &App, field| Item::Setting(field).choices(app);
        let five = InternalResolution::P2880.label().to_owned();
        app.settings = Ok(at(Upscaler::Native, InternalResolution::P2160));
        assert!(!names(&app, Field::Internal).contains(&five));
        app.settings = Ok(at(Upscaler::Temporal, InternalResolution::P2160));
        assert!(names(&app, Field::Internal).contains(&five));
        app.settings = Ok(at(Upscaler::Temporal, InternalResolution::P2880));
        assert!(!names(&app, Field::Upscaler).contains(&Upscaler::Native.label().to_owned()));
        assert_eq!(names(&app, Field::RenderScale).len(), 5, "the game's choice and four scales");
        assert!(Item::Setting(Field::Internal).current(&app).is_some());
    }

    #[test]
    fn a_larger_resolution_of_another_pc_stays_until_another_is_picked() {
        let item = Item::Setting(Field::Internal);
        let mut app = App::for_test();
        app.monitor = Some((1920, 1080));
        app.settings = Ok(Settings { internal: InternalResolution::P2160, ..Settings::default() });
        let names = item.choices(&app);
        assert_eq!(item.current(&app).map(|at| names[at].as_str()), Some(InternalResolution::P2160.label()));
        app.settings = Ok(item.chosen(&app, item.default_choice(&app).unwrap()).unwrap());
        assert!(app.settings_or_default().undecided.has(Field::Internal));
        assert_eq!(item.value(&app), words::the_game_chooses());
        assert_eq!(item.choices(&app).len(), names.len() - 1);
        app.settings = Ok(item.chosen(&app, 1).unwrap());
        assert!(item.help(&app).ends_with("1920 x 1080"));
    }

    #[test]
    fn every_row_has_a_name_help_and_a_default_among_its_choices() {
        let app = App::for_test();
        for group in groups(true) {
            assert!(!group.items.is_empty() && !group.note.is_empty());
            for item in group.items {
                if matches!(item, Item::Heading(_)) {
                    continue;
                }
                assert!(!item.label().is_empty() && !item.help(&app).is_empty(), "{}", item.label());
                let shown_only = !item.state().adjustable() || matches!(item, Item::Setting(Field::Profile));
                if !shown_only && !matches!(item, Item::Key(_) | Item::Folder(_) | Item::OldShaders | Item::Deed(_)) {
                    let at = item.default_choice(&app).unwrap();
                    assert!(at < item.choices(&app).len(), "{}", item.label());
                }
            }
        }
    }

    #[test]
    fn a_file_from_when_the_keyboard_had_to_be_turned_on_still_says_on() {
        let mut app = App::for_test();
        let item = CONTROLS.iter().find(|o| o.key == "ENGINEHOOK_MNK").map(Item::Pad).unwrap();
        for (written, on) in [(None, true), (Some("1"), true), (Some("0"), false)] {
            app.pads.set("ENGINEHOOK_MNK", written);
            assert_eq!(item.switch(&app), Some(on), "{written:?}");
            assert_eq!(Item::Key(Action::A).locked(&app).is_none(), on);
        }
    }

    /// Both interfaces draw the settings table: a row of it is in each once.
    #[test]
    fn every_setting_of_the_table_and_every_menu_row_is_here_once() {
        let fields: Vec<Field> = (groups(true).iter().flat_map(|g| &g.items))
            .filter_map(|i| if let Item::Setting(field) = i { Some(*field) } else { None })
            .collect();
        let count = |field| fields.iter().filter(|f| **f == field).count();
        for (index, knob) in KNOBS.iter().enumerate() {
            assert_eq!(count(Field::Title(index)), 1, "{}", knob.key);
        }
        for tab in Tab::ALL {
            for row in tab.rows(true) {
                if let Row::Set(field) = row {
                    assert_eq!(count(field), 1, "{field:?}");
                    assert!(place_of(field).is_some());
                }
            }
        }
    }

    #[test]
    fn a_search_finds_names_help_and_topics() {
        let app = App::for_test();
        let names = |find: &str| found(&app, find).items.iter().map(|i| i.label()).collect::<Vec<_>>();
        assert_eq!(names("local light")[0], "Local light shadows");
        assert!(names("SHADOW").len() > 5 && names("shadow lamp").len() < names("shadow").len());
        assert!(names("fog and air").contains(&"Volumetrics lighting"), "by its topic");
        assert!(names("frame cap").contains(&"Frame cap"), "the port's own too");
        assert!(names("no such words").is_empty());
        let every = groups(true).iter().flat_map(|g| &g.items).filter(|i| !matches!(i, Item::Heading(_) | Item::Deed(_))).count();
        assert_eq!(names("").len(), every);
    }
}
