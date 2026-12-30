use super::*;

fn named(action: Action, bindings: &Bindings) -> String {
    bindings.keys(action).text()
}

#[test]
fn the_defaults_are_those_of_a_pc_game() {
    let b = Bindings::default();
    for (action, keys) in [
        (Action::Forward, "W"),
        (Action::Fire, "Mouse1"),
        (Action::Aim, "Mouse2"),
        (Action::Reload, "R"),
        (Action::Jump, "Space"),
        (Action::Sprint, "Shift"),
        (Action::Crouch, "Ctrl"),
        (Action::Rb, "Q, Mouse5"),
        (Action::Y, "F"),
        (Action::Interact, "E"),
        (Action::Lb, "Tab"),
        (Action::Throw, "G"),
        (Action::Camera, "V"),
        (Action::View, "M"),
        (Action::A, "Enter"),
        (Action::B, "Backspace"),
        (Action::Horn, "E"),
        (Action::PitchForward, "Num8, Shift"),
        (Action::RadioNext, "Period"),
    ] {
        assert_eq!(named(action, &b), keys, "{action:?}");
    }
}

#[test]
fn every_action_is_at_its_own_place_with_texts_and_a_free_default() {
    for (i, about) in ACTIONS.iter().enumerate() {
        assert_eq!(about.action as usize, i);
        assert!(!about.label.is_empty() && !about.help.is_empty(), "{}", about.name);
        assert!(about.default.iter().all(|key| !reserved(key)), "{}", about.name);
        assert_eq!(ACTIONS.iter().filter(|a| a.name.eq_ignore_ascii_case(about.name)).count(), 1);
        assert_eq!(Bindings::default().shared_with(about.action).count(), 0, "{}", about.name);
    }
    let keyless: Vec<_> = ACTIONS.iter().filter(|a| a.default.is_empty()).map(|a| a.name).collect();
    assert_eq!(keyless, ["X", "LS"], "what these do has keys of its own");
}

/// In each place a key means one thing: that place's own action, else the one
/// that is always read.
#[test]
fn no_default_key_means_two_things_in_one_place() {
    let b = Bindings::default();
    for place in Place::ALL {
        for key in 1..0xFF_u8 {
            let has = |a: &&About| b.keys(a.action).iter().any(|k| same_key(k, key));
            let own = ACTIONS.iter().filter(|a| a.when.only_in(place)).filter(has).count();
            let always = ACTIONS.iter().filter(|a| a.when == When::Always).filter(has).count();
            assert!(own <= 1 && always <= 1, "{} in {place:?}", key_name(key));
        }
    }
}

const FIRST_FILE: &str = "\
# The keyboard and mouse of EngineHook.
MoveUp = W                       # Forward, accelerate
RT = Mouse1
A = Shift, Enter                 # Sprint, confirm
B = R, Backspace                 # Reload, cancel
X = Space, X                     # Jump, hit
Y = F
LS = Ctrl
RS = C, Mouse3
View = V
DpadRight = E, Right
RightStickMouse = Alt

# Only while driving
Handbrake = Space
Horn = N
AircraftYawLeft = Q
";

#[test]
fn an_untouched_first_file_gets_todays_defaults() {
    assert_eq!(upgraded(FIRST_FILE).unwrap(), file_text(&Bindings::default()));
    assert_eq!(upgraded("").unwrap(), file_text(&Bindings::default()));
    assert_eq!(upgraded(&file_text(&Bindings::default())), None, "today's file stays as it is");
    let mine = with_keys(&file_text(&Bindings::default()), Action::A, Keys::of(&[SHIFT, ENTER]));
    assert_eq!(upgraded(&mine), None, "even with the first keys chosen in it");
}

#[test]
fn keys_the_player_chose_stay_and_no_new_default_takes_them() {
    let old = FIRST_FILE
        .replace("Y = F\n", "Y = E\n")
        .replace("Horn = N", "Horn = H")
        .replace("LS = Ctrl", "LS = LeftShift, Q")
        .replace("View = V", "View = none");
    let new = Bindings::parse(&upgraded(&old).unwrap()).0;
    for (action, keys) in [
        (Action::Y, "E"),
        (Action::Horn, "H"),
        (Action::Ls, "LeftShift, Q"),
        (Action::View, "none"),
        (Action::Interact, "none"),
        (Action::Lights, "none"),
        (Action::Sprint, "none"),
        (Action::Radio, "none"),
        (Action::RollRight, "Num6"),
        (Action::Rb, "Q, Mouse5"),
        (Action::Reload, "R"),
        (Action::A, "Enter"),
    ] {
        assert_eq!(named(action, &new), keys, "{action:?}");
    }
}

#[test]
fn the_first_file_is_replaced_once_and_kept_beside() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("keys.ini");
    assert!(!bring_up_to_date(&path).unwrap(), "no file");
    std::fs::write(&path, FIRST_FILE).unwrap();
    assert!(bring_up_to_date(&path).unwrap());
    assert!(!bring_up_to_date(&path).unwrap());
    assert_eq!(std::fs::read_to_string(dir.path().join("keys.old.ini")).unwrap(), FIRST_FILE);
    assert_eq!(Bindings::parse(&load(&path).unwrap()).0, Bindings::default());
}

#[test]
fn the_written_defaults_read_back() {
    let b = Bindings::default();
    assert_eq!(Bindings::parse(&file_text(&b)), (b, Vec::new()));
}

#[test]
fn every_key_has_a_name_that_reads_back() {
    for key in 1..0xFF_u8 {
        assert_eq!(key_code(&key_name(key)), Some(key), "{key:#x}");
    }
    assert_eq!(key_code("mouse1"), Some(1));
    assert_eq!(key_code("0x0E"), Some(WHEEL_UP));
    assert_eq!((key_code("Fire"), key_code(""), key_code("0xFF"), key_code("0")), (None, None, None, Some(b'0')));
}

#[test]
fn a_wrong_line_keeps_the_default_and_is_named() {
    let (b, wrong) = Bindings::parse("\u{FEFF}Y = E\nRT = LeftClick\n\n# x\nLeap = F\nLS\nX = F9\nMenu = none\nB = 1,2,3,4,5\n");
    assert_eq!(named(Action::Y, &b), "E");
    assert_eq!(named(Action::Fire, &b), "Mouse1");
    assert_eq!(named(Action::X, &b), "none");
    assert_eq!(named(Action::Menu, &b), "none");
    assert_eq!(named(Action::B, &b), "Backspace");
    let lines: Vec<&str> = wrong.iter().map(|w| w.split(':').next().unwrap()).collect();
    assert_eq!(lines, ["line 2", "line 5", "line 6", "line 7", "line 9"]);
}

#[test]
fn one_change_leaves_the_other_lines() {
    let text = "# mine\ny = E # exit\nX = Space\nY = F\n";
    let changed = with_keys(text, Action::Y, Keys::of(&[b'G']));
    let lines: Vec<&str> = changed.lines().collect();
    assert_eq!((lines.len(), lines[0], lines[2]), (3, "# mine", "X = Space"));
    assert!(lines[1].starts_with("Y = G "));
    assert_eq!(named(Action::Y, &Bindings::parse(&changed).0), "G");
    let added = with_keys("X = Space\n", Action::Horn, Keys::default());
    assert_eq!(named(Action::Horn, &Bindings::parse(&added).0), "none");
}

#[test]
fn a_key_of_two_actions_at_the_same_time_is_told() {
    let mut b = Bindings::default();
    b.set(Action::Y, Keys::of(&[b'R']));
    let shared: Vec<&str> = b.shared_with(Action::Y).map(|a| a.name).collect();
    assert_eq!(shared, ["Reload"]);
    b.set(Action::Horn, Keys::of(&[b'R']));
    assert_eq!(b.shared_with(Action::Horn).count(), 0, "driving wins there");
}

#[test]
fn a_missing_file_is_the_defaults_and_a_saved_one_reads_back() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("data").join("keys.ini");
    let text = load(&path).unwrap();
    assert_eq!(Bindings::parse(&text).0, Bindings::default());
    save(&path, &with_keys(&text, Action::Y, Keys::of(&[b'G']))).unwrap();
    assert_eq!(named(Action::Y, &Bindings::parse(&load(&path).unwrap()).0), "G");
}

/// The keys of a fishing rod come beside those on foot: the same key may have
/// both meanings, and no choice of the player takes it away.
#[test]
fn the_keys_of_the_rod_share_with_the_others() {
    let old = FIRST_FILE.replace("Y = F\n", "Y = Space\n");
    for b in [Bindings::default(), Bindings::parse(&upgraded(&old).unwrap()).0] {
        assert_eq!((named(Action::Reel, &b), named(Action::ReelOut, &b)), ("Space".to_owned(), "Shift".to_owned()));
        assert_eq!(b.shared_with(Action::Reel).count(), 0);
        assert!(Place::ALL.iter().all(|&place| !When::Fishing.reads(place)));
    }
}

#[test]
fn the_frame_log_key_is_the_programs_and_its_neighbours_stay_the_players() {
    assert!(reserved(0x75) && !reserved(0x74) && !reserved(0x7B), "F6, not F5 or F12");
    let (_, wrong) = Bindings::parse("Y = F6\nX = F5, F12\n");
    assert_eq!(wrong.len(), 1, "{wrong:?}");
    assert!(file_text(&Bindings::default()).contains("F1 to F5, F12.\n# F6 to F11, [ and ] belong to the program."));
}

/// The keys of the choice of the character are beside the others too, but one
/// key cannot choose two things.
#[test]
fn the_keys_of_the_choice_share_with_the_others_and_not_among_themselves() {
    let mut b = Bindings::default();
    for (action, keys) in [
        (Action::ToJason, "Q, Mouse4"),
        (Action::ToLucia, "E, Mouse5"),
        (Action::PartnerInDanger, "X"),
        (Action::PartnerMeet, "F"),
        (Action::PartnerBag, "G"),
        (Action::PartnerAsk, "T"),
        (Action::TakeWeapon, "C"),
    ] {
        assert_eq!(named(action, &b), keys, "{action:?}");
        assert_eq!(b.shared_with(action).count(), 0, "{action:?}");
        assert!(Place::ALL.iter().all(|&place| !action.about().when.reads(place)));
    }
    b.set(Action::PartnerBag, Keys::of(b"Q"));
    assert_eq!(b.shared_with(Action::PartnerBag).map(|a| a.name).collect::<Vec<_>>(), ["SwitchToJason"]);
}

/// The file as the second defaults wrote it: no line of what is new.
fn second_file() -> String {
    file_without(2, &["Waink", "SwitchToJason", "SwitchToLucia", "SwitchToPartnerInDanger", "MeetPartner", "HandOverBag", "AskPartner", "TakeWeapon"])
}

fn file_without(format: u32, new: &[&str]) -> String {
    let old = |line: &&str| !new.iter().any(|name| line.starts_with(&format!("{name} =")));
    let text = file_text(&Bindings::default()).replace("Format = 4", &format!("Format = {format}"));
    text.lines().filter(old).map(|line| format!("{line}\n")).collect()
}

#[test]
fn a_file_of_the_second_defaults_gets_the_new_lines_and_keeps_its_own() {
    let old = second_file().replace("# Which default keys", "# my own note\n# Which default keys");
    let new = upgraded(&old).unwrap();
    assert_eq!(Bindings::parse(&new), (Bindings::default(), Vec::new()));
    assert!(new.contains("# my own note\n") && new.contains("\nFormat = 4\n") && new.contains("\nWaink = T "));
    assert_eq!(upgraded(&new), None, "once");
    for line in old.lines().filter(|line| !line.starts_with("Format")) {
        assert!(new.lines().any(|l| l == line), "{line}");
    }
}

/// The file as the third defaults wrote it.
fn third_file() -> String {
    with_keys(&file_without(3, &["AskPartner", "TakeWeapon"]), Action::PartnerInDanger, Keys::of(b"R"))
}

#[test]
fn the_key_for_a_partner_in_danger_is_todays_unless_the_player_chose() {
    let of = |text: &str| Bindings::parse(&upgraded(text).unwrap()).0;
    assert_eq!(of(&third_file()), Bindings::default());
    for (chosen, name) in [(&b"U"[..], "U"), (b"RU", "R, U"), (b"", "none")] {
        let b = of(&with_keys(&third_file(), Action::PartnerInDanger, Keys::of(chosen)));
        assert_eq!(named(Action::PartnerInDanger, &b), name);
    }
    // X already chooses something else: the line stays.
    let b = of(&with_keys(&third_file(), Action::PartnerMeet, Keys::of(b"X")));
    assert_eq!((named(Action::PartnerInDanger, &b), named(Action::PartnerMeet, &b)), ("R".to_owned(), "X".to_owned()));
    // R in a file of today is the player's.
    assert_eq!(upgraded(&with_keys(&file_text(&Bindings::default()), Action::PartnerInDanger, Keys::of(b"R"))), None);
}

#[test]
fn a_file_of_the_third_defaults_gets_the_key_that_asks_the_partner() {
    let old = third_file();
    let new = upgraded(&with_keys(&old, Action::PartnerMeet, Keys::of(b"U"))).unwrap();
    let (b, wrong) = Bindings::parse(&new);
    assert_eq!((named(Action::PartnerAsk, &b), named(Action::PartnerMeet, &b), wrong.len()), ("T".to_owned(), "U".to_owned(), 0));
    assert_eq!(named(Action::Waink, &b), "T", "without the choice");
    assert_eq!(upgraded(&new), None, "once");
    // One key does not choose two things.
    let b = Bindings::parse(&upgraded(&with_keys(&old, Action::PartnerBag, Keys::of(b"T"))).unwrap()).0;
    assert_eq!((named(Action::PartnerAsk, &b), named(Action::PartnerBag, &b)), ("none".to_owned(), "T".to_owned()));
}

#[test]
fn a_key_the_player_chose_is_not_given_to_a_new_action_too() {
    let of = |action, keys: &[u8]| Bindings::parse(&upgraded(&with_keys(&second_file(), action, Keys::of(keys))).unwrap()).0;
    // T was free: on foot it now means what the player gave it, and only that.
    let b = of(Action::Reload, b"T");
    assert_eq!((named(Action::Reload, &b), named(Action::Waink, &b)), ("T".to_owned(), "none".to_owned()));
    // Another place, or the choice, takes nothing away.
    let b = of(Action::Horn, b"T");
    assert_eq!((named(Action::Horn, &b), named(Action::Waink, &b)), ("T".to_owned(), "T".to_owned()));
    let b = of(Action::Reload, b"Q");
    assert_eq!(named(Action::ToJason, &b), "Q, Mouse4");
    assert_eq!(named(Action::SwitchCharacter, &of(Action::SwitchCharacter, b"U")), "U");
}
