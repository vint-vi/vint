//! Which pictures the title's prompts show: the pad's or the keys'.

/// The pictures of `ENGINEHOOK_PROMPTS` and of the devices in use: the pad's
/// and, with keyboard and mouse on, the keys while those were used last.
#[cfg(windows)]
fn pictures(prompts: Option<&str>, controls: Option<&str>, keys: bool) -> PromptChoice {
    let asked = |choice: Option<&str>, name: &str| choice.is_some_and(|c| c.eq_ignore_ascii_case(name));
    let pad = if asked(controls, "dualsense") || asked(prompts, "playstation") {
        PadPictures::PlayStation
    } else if asked(prompts, "auto") {
        PadPictures::Connected
    } else {
        PadPictures::Xbox
    };
    PromptChoice { keys: keys && !asked(prompts, "xbox"), pad }
}

#[cfg(windows)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum PadPictures {
    Xbox,
    PlayStation,
    /// PlayStation's while such a pad is connected.
    Connected,
}

#[cfg(windows)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct PromptChoice {
    keys: bool,
    pad: PadPictures,
}

#[cfg(windows)]
impl PromptChoice {
    fn style(
        self,
        keyboard_last: bool,
        playstation_there: impl FnOnce() -> bool,
    ) -> Option<enginehook_game::prompts::Style> {
        use enginehook_game::prompts::Style;
        if self.keys && keyboard_last {
            return Some(Style::KeyCaps);
        }
        match self.pad {
            PadPictures::Xbox => None,
            PadPictures::PlayStation => Some(Style::PlayStation),
            PadPictures::Connected => playstation_there().then_some(Style::PlayStation),
        }
    }
}

#[cfg(windows)]
#[cfg(test)]
mod prompt_choice_tests {
    use super::{PadPictures, PromptChoice, pictures};
    use enginehook_game::prompts::Style;

    #[test]
    fn keys_while_the_keyboard_was_used_last_else_the_pads_own() {
        let normal = pictures(None, None, true);
        assert_eq!(normal.style(true, || false), Some(Style::KeyCaps));
        assert_eq!(normal.style(false, || true), None, "Xbox is the title's own");
        assert_eq!(pictures(None, None, false).style(true, || true), None, "keyboard and mouse off");
        let sony = pictures(Some("PlayStation"), None, true);
        assert_eq!(sony.style(true, || false), Some(Style::KeyCaps));
        assert_eq!(sony.style(false, || false), Some(Style::PlayStation));
        assert_eq!(pictures(None, Some("dualsense"), false).style(false, || false), Some(Style::PlayStation));
    }

    #[test]
    fn auto_asks_which_pad_is_there_and_xbox_is_always_xbox() {
        let auto = pictures(Some("auto"), None, false);
        assert_eq!((auto.style(false, || true), auto.style(false, || false)), (Some(Style::PlayStation), None));
        let xbox = pictures(Some("Xbox"), None, true);
        assert_eq!(xbox, PromptChoice { keys: false, pad: PadPictures::Xbox });
        assert_eq!(xbox.style(true, || true), None);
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
    if choice == (PromptChoice { keys: false, pad: PadPictures::Xbox }) {
        println!("prompts        gamepad pictures: the title's own");
        return;
    }
    let Some(build) = build else {
        println!("prompts        gamepad pictures: other ones require a known build");
        return;
    };
    if choice.keys {
        use_printed_letters(gameinput::printed_letters());
    }
    let pictures = shown::Pictures {
        playstation: choice.pad != PadPictures::Xbox,
        pick: || CHOICE.get().and_then(|c| c.style(gameinput::keyboard_last(), gameinput::playstation_pad_present)),
        keys: gameinput::prompt_keys,
        changes: gameinput::prompt_key_changes,
    };
    match unsafe { hook::install(image, build.key_prompts, pictures) } {
        Ok(()) => {
            enginehook_adapter::prompt_icons::answer_with(shown::answer);
            println!("prompts        keys {}, pad {:?}: they follow the device used last", choice.keys, choice.pad);
        }
        Err(refused) => println!("prompts        gamepad pictures: {refused}"),
    }
}
