//! What a row of `scenes.rs` must keep to. The rows are written by hand and
//! read by nothing else before the game runs them.

use enginehook_keys::bindings::{Action, Bindings};

use super::*;

fn keys_of(give: &Gives) -> Vec<Action> {
    match *give {
        Gives::Trigger { key, .. } => vec![key],
        Gives::Mouse { .. } => vec![],
        Gives::Edge { .. } => vec![Action::Left, Action::Right],
        Gives::Either { keys, .. } => keys.to_vec(),
    }
}

fn families() -> impl Iterator<Item = &'static Family> {
    FAMILIES.into_iter().chain([&PEDALS])
}

fn rows() -> impl Iterator<Item = &'static Scene> {
    families().flat_map(|family| family.scenes)
}

#[test]
fn every_row_is_told_by_a_control_and_gives_something() {
    for scene in rows() {
        let sticks = scene.gives.iter().any(|give| matches!(give, Gives::Mouse { .. } | Gives::Edge { .. }));
        assert!(!scene.name.is_empty());
        assert!(!scene.all.is_empty() || !scene.any.is_empty() || sticks, "{}: always on", scene.name);
        assert!(!scene.gives.is_empty(), "{}", scene.name);
        let wanted = [scene.all, scene.any, scene.lasts].concat();
        assert!(!scene.without.iter().any(|control| wanted.contains(control)), "{}: never on", scene.name);
    }
}

#[test]
fn no_row_hides_behind_an_earlier_one() {
    for family in families() {
        for (i, later) in family.scenes.iter().enumerate() {
            for earlier in &family.scenes[..i] {
                let hides = earlier.any.is_empty()
                    && !earlier.all.is_empty()
                    && earlier.all.iter().all(|control| later.all.contains(control))
                    && [0, later.reel].contains(&earlier.reel);
                assert!(!hides, "{} before {}", earlier.name, later.name);
            }
        }
    }
}

#[test]
fn every_hand_has_one_thing_that_moves() {
    let b = Bindings::default();
    for scene in rows() {
        let name = scene.name;
        let mut moved: Vec<String> = Vec::new();
        for give in scene.gives {
            moved.push(match *give {
                Gives::Trigger { trigger, down, back, .. } => {
                    assert!(down > 0.0 && back > 0.0 && trigger <= RT, "{name}");
                    format!("trigger {trigger}")
                }
                Gives::Mouse { of } => {
                    assert!(!of.is_empty(), "{name}");
                    "mouse".to_owned()
                }
                Gives::Edge { of, degrees_a_second } => {
                    assert!(!of.is_empty() && degrees_a_second > 0.0, "{name}");
                    "edge".to_owned()
                }
                Gives::Either { moves, .. } => {
                    assert!(
                        match moves {
                            // Less stands still for the title, more is a jump.
                            Moves::Circle { degrees_a_frame, .. } => (1.0..90.0).contains(&degrees_a_frame),
                            Moves::Tilt { level, .. } => level > 0.0 && level <= 1.0,
                            Moves::Press { controls, .. } => controls.iter().all(|names| !names.is_empty()),
                        },
                        "{name}"
                    );
                    "either".to_owned()
                }
            });
            assert!(keys_of(give).iter().all(|&key| !b.keys(key).is_empty()), "{name}: a key without a default");
        }
        let all = moved.len();
        moved.sort();
        moved.dedup();
        assert_eq!(moved.len(), all, "{name}: twice");
        let pulls = |wanted: Option<usize>| {
            scene.gives.iter().any(|give| matches!(give, Gives::Trigger { trigger, .. } if wanted.is_none_or(|t| t == *trigger)))
        };
        match scene.wheel {
            None => {}
            Some(Wheel::PressedLast) => assert!(pulls(None), "{name}"),
            Some(Wheel::Always(trigger)) => assert!(pulls(Some(trigger)), "{name}"),
        }
    }
}

#[test]
fn what_is_held_back_is_let_go_with_a_key_of_the_scene() {
    for scene in rows() {
        let keys: Vec<Action> = scene.gives.iter().flat_map(keys_of).collect();
        for hold in scene.holds {
            assert!(!hold.controls.is_empty() && !hold.keys.is_empty(), "{}", scene.name);
            assert!(hold.keys.iter().all(|key| keys.contains(key)), "{}", scene.name);
        }
    }
}

#[test]
fn the_title_is_asked_about_each_control_once() {
    let mut names = ASKED.to_vec();
    names.sort_unstable();
    names.dedup();
    assert_eq!(names.len(), ASKED.len());
    assert!(ASKED.len() <= AskedNow::default().controls.len());
}

#[test]
fn the_families_are_where_the_poll_looks_for_them() {
    for (at, family) in [(OF_LOCKS, &LOCKS), (OF_TRIGGERS, &TRIGGERS), (OF_RODS, &RODS)] {
        assert!(std::ptr::eq(FAMILIES[at], family));
    }
}
