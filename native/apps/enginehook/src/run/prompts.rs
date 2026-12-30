// VINT, 2026-12-30. Apply the launcher's fixed layouts or follow the active controller.
//! The title's prompt artwork is independent of permitted input devices.

#[cfg(windows)]
use enginehook_game::prompts::{Style, shown::PadPictures};

#[cfg(windows)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum KeyPictures {
    Never,
    WhenUsed,
    Always,
}

#[cfg(windows)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct PromptChoice {
    keys: KeyPictures,
    pad: PadPictures,
}

#[cfg(windows)]
fn pictures(prompts: Option<&str>, controls: Option<&str>, keys: bool) -> PromptChoice {
    let asked = |name: &str| prompts.is_some_and(|p| p.eq_ignore_ascii_case(name));
    let (keys, pad) = if asked("keys") {
        (KeyPictures::Always, PadPictures::Xbox)
    } else if asked("xbox") {
        (KeyPictures::Never, PadPictures::Xbox)
    } else if asked("playstation") || controls == Some("dualsense") {
        (KeyPictures::Never, PadPictures::PlayStation)
    } else {
        // The standalone default remains Xbox with keycaps when typing.
        let pad = if asked("auto") { PadPictures::Active } else { PadPictures::Xbox };
        (if keys { KeyPictures::WhenUsed } else { KeyPictures::Never }, pad)
    };
    PromptChoice { keys, pad }
}

#[cfg(windows)]
impl PromptChoice {
    fn style(self, keyboard_last: bool, sony_active: bool) -> Option<Style> {
        if self.keys == KeyPictures::Always || self.keys == KeyPictures::WhenUsed && keyboard_last {
            return Some(Style::KeyCaps);
        }
        match self.pad {
            PadPictures::Xbox => None,
            PadPictures::PlayStation => Some(Style::PlayStation),
            PadPictures::Active => sony_active.then_some(Style::PlayStation),
        }
    }
}

#[cfg(all(windows, test))]
mod prompt_choice_tests {
    use super::*;

    #[test]
    fn pinned_pictures_never_follow_another_device() {
        for (value, style) in [
            ("PlayStation", Some(Style::PlayStation)),
            ("Xbox", None),
            ("keys", Some(Style::KeyCaps)),
        ] {
            for keys in [true, false] {
                let fixed = pictures(Some(value), None, keys);
                for keyboard in [true, false] {
                    for sony in [true, false] {
                        assert_eq!(fixed.style(keyboard, sony), style);
                    }
                }
            }
        }
    }

    #[test]
    fn auto_follows_the_active_pad_and_only_allowed_key_input() {
        for keys in [true, false] {
            let auto = pictures(Some("auto"), None, keys);
            assert_eq!(auto.style(false, false), None);
            assert_eq!(auto.style(false, true), Some(Style::PlayStation));
            assert_eq!(auto.style(true, true), Some(if keys { Style::KeyCaps } else { Style::PlayStation }));
            assert_eq!(auto.style(true, false), keys.then_some(Style::KeyCaps));
        }
        let standalone = pictures(None, None, true);
        assert_eq!(standalone.style(true, false), Some(Style::KeyCaps));
        assert_eq!(standalone.style(false, true), None);
        assert_eq!(pictures(None, Some("dualsense"), false).style(false, false), Some(Style::PlayStation));
    }
}

#[cfg(windows)]
pub(super) fn live_prompts(image: &enginehook_loader::LoadedImage, build: Option<&enginehook_game::KnownBuild>) {
    use enginehook_game::prompts::{hook, shown, use_printed_letters};
    use enginehook_hle::modules::gameinput;
    static CHOICE: std::sync::OnceLock<PromptChoice> = std::sync::OnceLock::new();
    let choice = *CHOICE.get_or_init(|| {
        let prompts = std::env::var("ENGINEHOOK_PROMPTS").ok();
        let controls = std::env::var("ENGINEHOOK_CONTROLS").ok();
        pictures(prompts.as_deref(), controls.as_deref(), gameinput::key_prompts())
    });
    use enginehook_settings::menu_view::{self, Hints};
    menu_view::set_hints(|by_pad| {
        let Some(choice) = CHOICE.get() else { return Hints::Keyboard };
        match choice.style(!by_pad, gameinput::playstation_pad_active()) {
            Some(Style::PlayStation) => Hints::PlayStation,
            Some(Style::KeyCaps) => Hints::Keyboard,
            None => Hints::Xbox,
        }
    });
    if choice == (PromptChoice { keys: KeyPictures::Never, pad: PadPictures::Xbox }) {
        println!("prompts        gamepad pictures: the title's own");
        return;
    }
    let Some(build) = build else {
        println!("prompts        gamepad pictures: other ones require a known build");
        return;
    };
    if choice.keys != KeyPictures::Never {
        use_printed_letters(gameinput::printed_letters());
    }
    let pictures = shown::Pictures {
        pad: choice.pad,
        pick: || CHOICE.get().and_then(|c| c.style(gameinput::keyboard_last(), gameinput::playstation_pad_active())),
        keys: gameinput::prompt_keys,
        changes: gameinput::prompt_key_changes,
    };
    match unsafe { hook::install(image, build.key_prompts, pictures) } {
        Ok(()) => {
            if choice.pad != PadPictures::PlayStation {
                enginehook_adapter::prompt_icons::answer_with(shown::answer);
            }
            println!("prompts        keys {:?}, pad {:?}", choice.keys, choice.pad);
        }
        Err(refused) => println!("prompts        gamepad pictures: {refused}"),
    }
}
