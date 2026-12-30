use super::super::app::Look;
use super::super::disk::Room;
use super::super::game_folder::State;
use super::super::pad::Press;
use super::super::pc::Pc;
use super::super::scene::{Family, Hot, Page, Way};
use super::super::session::{Kind, Session};
use super::super::ui::{Do, Ui};
use super::*;
use windows_sys::Win32::UI::Input::KeyboardAndMouse::{VK_ESCAPE, VK_RETURN};

fn pc() -> Option<Pc> {
    Some(Pc { card: Some("AMD Radeon RX 7900 XTX".into()), memory: Some(32 << 30), avx2: true })
}

fn look(ui: &mut Ui, game: State, converted: bool) {
    ui.app.looked(Look { game, room: Room { converted, stored: 0, free: Some(300 << 30) }, hashed: None, shaders: Err("not looked".into()), pc: pc() });
    ui.settle();
}

fn press(ui: &mut Ui, id: Id) -> Do {
    assert!(ui.scene().find(id).is_some_and(|t| t.enabled), "{id:?} cannot be pressed");
    ui.focus = Some(id);
    ui.key(VK_RETURN, false).unwrap()
}

#[test]
fn only_a_player_without_settings_is_led() {
    let app = App::for_test();
    assert!(wanted(&app), "no settings file yet");
    assert_eq!(Ui::new(app).guide, Some(Step::Folder));
    let mut app = App::for_test();
    app.first = false;
    assert!(!wanted(&app));
    let ui = Ui::new(app);
    assert!(ui.guide.is_none() && ui.scene().find(Id::Play).is_some(), "the Play page at once");
    let broken = App::of(Err(anyhow::anyhow!("parsing enginehook.toml")));
    assert!(!wanted(&broken), "the Play page says what is wrong with the file");
}

#[test]
fn the_steps_come_in_turn_and_each_waits_for_what_it_needs() {
    let mut ui = Ui::new(App::for_test());
    look(&mut ui, State::NotChosen, false);
    assert_eq!(ui.guide, Some(Step::Folder));
    let scene = ui.scene();
    assert!(!scene.find(Id::Next).unwrap().enabled, "no folder, no next step");
    assert!(scene.find(Id::Pick(Folder::Game)).is_some() && scene.find(Id::GamePath).is_some());
    assert!(scene.find(Id::Back).is_none(), "nothing before the first step");
    assert!(scene.targets.iter().all(|t| !matches!(t.id, Id::Group(_) | Id::Tab(_) | Id::Find | Id::Play)), "nothing but the step");
    // A pad's first press lands on what can be done here.
    ui.pad(Press::Way(Way::Down), Family::Letters);
    assert_eq!(ui.focus, Some(Id::Pick(Folder::Game)));
    // The player chose the folder: the step says so and waits for the press.
    look(&mut ui, State::Found("1.0"), false);
    assert_eq!(ui.guide, Some(Step::Folder), "what was found is shown before it goes on");
    assert_eq!(press(&mut ui, Id::Next), Do::Draw);
    assert_eq!((ui.guide, ui.focus), (Some(Step::Pc), Some(Id::Next)));
    assert!(ui.scene().find(Id::Back).is_some());
    press(&mut ui, Id::Next);
    assert_eq!(ui.guide, Some(Step::Prepare));
    assert_eq!(press(&mut ui, Id::Next), Do::Start(Kind::Prepare));
    // While it prepares only the preparation's own buttons are there.
    ui.app.preparing = Some(Session::pretend(None, None));
    assert_eq!(ui.scene().targets.iter().map(|t| t.id).collect::<Vec<_>>(), [Id::Stop]);
    // It was stopped: the step is there again.
    ui.app.preparing = None;
    ui.settle();
    assert_eq!(ui.guide, Some(Step::Prepare));
    // It ended: nothing is left to lead to.
    look(&mut ui, State::Found("1.0"), true);
    assert_eq!((ui.guide, ui.page, ui.focus), (None, Page::Play, Some(Id::Play)));
    assert!(ui.scene().find(Id::Play).unwrap().enabled);
}

#[test]
fn back_goes_a_step_at_a_time_and_one_press_leaves_the_guide() {
    let mut ui = Ui::new(App::for_test());
    look(&mut ui, State::NotChosen, false);
    look(&mut ui, State::Found("1.0"), false);
    press(&mut ui, Id::Next);
    press(&mut ui, Id::Next);
    assert_eq!(press(&mut ui, Id::Back), Do::Draw);
    assert_eq!(ui.guide, Some(Step::Pc));
    assert_eq!(ui.key(VK_ESCAPE, false), Some(Do::Draw));
    assert_eq!(ui.guide, Some(Step::Folder));
    assert_eq!(ui.pad(Press::Back, Family::Shapes), Do::Draw);
    assert_eq!(ui.guide, Some(Step::Folder), "a pad never closes the window");
    for other in [Press::Next, Press::Previous, Press::Menu] {
        ui.pad(other, Family::Shapes);
        assert_eq!((ui.guide, ui.page), (Some(Step::Folder), Page::Play), "{other:?} leads nowhere else");
    }
    assert_eq!(ui.key(VK_ESCAPE, false), Some(Do::Close), "Esc at the first step closes, as on the Play page");
    press(&mut ui, Id::SkipGuide);
    assert!(ui.guide.is_none() && ui.scene().find(Id::Group(0)).is_some(), "the whole launcher");
    look(&mut ui, State::Found("1.0"), false);
    assert!(ui.guide.is_none(), "it does not come back");
}

#[test]
fn a_game_beside_the_program_has_the_first_step_done() {
    let mut ui = Ui::new(App::for_test());
    assert_eq!(ui.app.game, State::Checking);
    ui.settle();
    assert_eq!(ui.guide, Some(Step::Folder), "nothing is known yet");
    look(&mut ui, State::Found("1.0"), false);
    assert_eq!(ui.guide, Some(Step::Pc));
    // All of it done already (the settings were deleted): nobody is led.
    let mut ui = Ui::new(App::for_test());
    look(&mut ui, State::Found("1.0"), true);
    assert!(ui.guide.is_none());
}

fn facts_of(card: Option<&str>, avx2: bool, free: Option<u64>, converted: bool) -> Vec<Fact> {
    let mut app = App::for_test();
    let pc = Pc { card: card.map(str::to_owned), memory: Some(16 << 30), avx2 };
    app.looked(Look { game: State::Found("1"), room: Room { converted, stored: 0, free }, hashed: None, shaders: Err("not looked".into()), pc: Some(pc) });
    facts(&app)
}

#[test]
fn what_the_pc_has_is_said_with_what_to_do_about_it() {
    let by = |facts: &[Fact], name: &str| facts.iter().position(|f| f.name == name).unwrap();
    // A card of the maker this build is for.
    let own = match Maker::of_this_build() {
        Some(Maker::Nvidia) => "NVIDIA GeForce RTX 4080",
        Some(Maker::Intel) => "Intel(R) Arc(TM) B580 Graphics",
        _ => "AMD Radeon RX 7900 XTX",
    };
    let good = facts_of(Some(own), true, Some(300 << 30), false);
    assert!(good.iter().all(|f| f.advice.is_none() && f.button.is_none() && f.verdict != Verdict::Bad && f.verdict != Verdict::Warning));
    assert_eq!(good[by(&good, words::pc_memory())].found, words::gigabytes(16));
    assert_eq!(good[by(&good, words::pc_card_features())].verdict, Verdict::Open, "only the game's start can tell");
    // An old processor cannot run the program at all.
    let old = facts_of(Some(own), false, Some(300 << 30), false);
    let processor = &old[by(&old, words::pc_processor())];
    assert_eq!((processor.verdict, processor.advice.as_deref()), (Verdict::Bad, Some(words::pc_processor_old())));
    // Too little room: how much is missing, and the way to another drive.
    let short = facts_of(Some(own), true, Some(3 << 30), false);
    let space = &short[by(&short, words::pc_space())];
    assert_eq!(space.verdict, Verdict::Warning);
    assert!(space.advice.is_some() && space.button.map(|b| b.0) == Some(Id::Pick(Folder::Cache)));
    // Converted already: the space is no question.
    let done = facts_of(None, true, Some(0), true);
    assert_eq!(done[by(&done, words::pc_space())].verdict, Verdict::Good);
    assert_eq!(done[by(&done, words::pc_card())].found, words::pc_card_unknown());
    // Nothing is claimed of a card whose name does not say who made it.
    let unknown = facts_of(Some("An adapter"), true, Some(300 << 30), false);
    assert!(unknown[by(&unknown, words::pc_card())].advice.is_none());
    // Before the look: no verdict yet.
    let before = facts(&App::for_test());
    assert!(before.iter().all(|f| f.verdict == Verdict::Open && f.advice.is_none()), "nothing is said before it is known");
}

/// A build warns on a card of another maker than the one it is made for.
#[test]
fn the_card_is_warned_about_only_by_a_build_for_another_maker() {
    let nvidia = facts_of(Some("NVIDIA GeForce RTX 4080"), true, Some(300 << 30), false);
    let amd = facts_of(Some("AMD Radeon RX 7900 XTX"), true, Some(300 << 30), false);
    let warned = |facts: &[Fact]| facts[0].verdict == Verdict::Warning && facts[0].advice.is_some();
    match Maker::of_this_build() {
        None => assert!(!warned(&nvidia) && !warned(&amd)),
        Some(Maker::Amd) => assert!(warned(&nvidia) && !warned(&amd)),
        Some(Maker::Nvidia) => assert!(!warned(&nvidia) && warned(&amd)),
        Some(Maker::Intel) => assert!(warned(&nvidia) && warned(&amd)),
    }
}

#[test]
fn the_rail_counts_the_steps_and_marks_the_done_ones() {
    let mut app = App::for_test();
    app.game = State::Found("1");
    let texts = |step| {
        let mut s = Scene::new(Hot::default());
        rail(step, &app, &mut s, Frame::SMALLEST);
        s.shapes.into_iter().filter_map(|x| if let super::super::scene::Shape::Text { text, .. } = x { Some(text) } else { None }).collect::<Vec<_>>()
    };
    let first = texts(Step::Folder);
    for wanted in ["1", "2", "3", words::guide_step_folder(), words::guide_step_pc(), words::guide_step_prepare()] {
        assert!(first.iter().any(|t| t == wanted), "{wanted}: {first:?}");
    }
    let last = texts(Step::Prepare);
    assert_eq!(last.iter().filter(|t| *t == "\u{2713}").count(), 2, "{last:?}");
    assert!(last.iter().any(|t| t == "3"));
}
