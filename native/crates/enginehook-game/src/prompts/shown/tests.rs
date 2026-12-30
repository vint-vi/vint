use super::*;

fn has() -> Has {
    Has { live: vec![17, 30, 35], pad: vec![30, 35], labels: vec!["W", "A", "S", "LMB"] }
}

fn text(name: Name) -> &'static str {
    std::str::from_utf8(name).unwrap()
}

#[test]
fn only_the_icons_of_the_served_movie_are_answered() {
    let shown = Shown::new();
    assert_eq!(shown.answer(titles_name(30).as_bytes(), Meant::Now), None, "nothing was served");
    assert!(shown.serves(&has()));
    for meant in Meant::ALL {
        assert_eq!(shown.answer(titles_name(30).as_bytes(), meant).map(text), Some(&*live_name(30, meant)));
    }
    for other in [titles_name(31), titles_name(200), titles_name(30) + "x", "other.Main_Button_30".to_owned(), String::new()] {
        assert_eq!(shown.answer(other.as_bytes(), Meant::Now), None, "{other}");
    }
    // Not told what to show: the name stays, and no class has it.
    assert_eq!(shown.answer(b"enginehook_icons.Now", Meant::Now), None);
    assert!(shown.serves(&has()));
    assert!(!shown.serves(&Has { pad: vec![30], ..has() }), "one table cannot be right for two movies");
}

#[test]
fn a_button_whose_keys_cannot_all_be_drawn_keeps_the_titles_picture() {
    let keys = vec![
        (PadControl::LeftTrigger, vec![0x01]),
        (PadControl::A, vec![0x0D]),
        (PadControl::LeftStickUp, vec![b'W']),
        (PadControl::LeftStickLeft, vec![b'A']),
        (PadControl::LeftStickDown, vec![b'S']),
        (PadControl::LeftStickRight, vec![b'D']),
    ];
    let all = places(&has(), Some(Style::KeyCaps), &keys);
    assert_eq!(all[35][..3].iter().map(|n| text(n)).collect::<Vec<_>>(), [CAP, &key_name(3), NOTHING]);
    assert_eq!(text(all[30][0]), titles_name(30), "no label for Enter");
    assert_eq!(text(all[17][0]), titles_name(17), "no label for D");
    let pad = places(&has(), Some(Style::PlayStation), &keys);
    assert_eq!([17, 30].map(|n| text(pad[n][0]).to_owned()), [titles_name(17), pad_name(30)]);
    assert_eq!(text(places(&has(), None, &keys)[35][0]), titles_name(35));
}

#[test]
fn a_stick_of_two_keys_or_of_the_mouse_has_its_own_picture() {
    let has = Has { live: vec![8, 17, 19, 26, 24], pad: vec![], labels: vec!["A", "D", "\u{2190}", "\u{2192}"] };
    let mouse = |control| (control, vec![MOUSE_MOVES]);
    let mut keys = vec![
        (PadControl::LeftStickLeft, vec![b'A']),
        (PadControl::LeftStickRight, vec![b'D']),
        (PadControl::Left, vec![0x25]),
        (PadControl::Right, vec![0x27]),
        mouse(PadControl::RightStickUp),
        mouse(PadControl::RightStickLeft),
        mouse(PadControl::RightStickDown),
        mouse(PadControl::RightStickRight),
    ];
    let shows = |keys: &[_], icon: usize| places(&has, Some(Style::KeyCaps), keys)[icon].map(text);
    // In the middle row of the cell, where the icon of two keys has them.
    assert_eq!(shows(&keys, 17), [CAP, &middle_name(0), &middle_name(1), NOTHING, NOTHING]);
    assert_eq!(shows(&keys, 19)[..3], [CAP, &key_name(0), &key_name(1)]);
    assert_eq!(shows(&keys, 8)[0], titles_name(8), "the directional pad is no stick");
    for icon in [26, 24] {
        assert_eq!(shows(&keys, icon), [MOUSE, NOTHING, NOTHING, NOTHING, NOTHING]);
    }
    keys.push((PadControl::LeftStickUp, vec![b'W']));
    assert_eq!(shows(&keys, 17)[0], titles_name(17), "a key for up and none for down");
}
