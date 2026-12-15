//! In-process display language. Protocol text and saved option values are kept in English.

use std::borrow::Cow;
use std::fmt::Display;
use std::sync::atomic::{AtomicUsize, Ordering};

pub const LANGUAGE: &str = "VINT_LANGUAGE";

struct Catalog {
    tag: &'static str,
    name: &'static str,
    aliases: &'static [&'static str],
    messages: &'static [(&'static str, &'static str)],
}

impl Catalog {
    fn message(&self, key: &str) -> Option<&'static str> {
        let index = self
            .messages
            .binary_search_by_key(&key, |&(key, _)| key)
            .ok()?;
        Some(self.messages[index].1)
    }
}

include!(concat!(env!("OUT_DIR"), "/locales.rs"));

// Only the generated English index or an index found in CATALOGS is stored.
static SELECTED: AtomicUsize = AtomicUsize::new(ENGLISH);

fn find_index(tag: &str) -> Option<usize> {
    let tag = tag.trim().split(['.', '@']).next().unwrap_or_default();
    let tag = if tag.contains('_') {
        Cow::Owned(tag.replace('_', "-"))
    } else {
        Cow::Borrowed(tag)
    };
    let mut candidate = tag.as_ref();
    loop {
        if let Some(index) = CATALOGS.iter().position(|locale| {
            locale.tag.eq_ignore_ascii_case(candidate)
                || locale
                    .aliases
                    .iter()
                    .any(|alias| alias.eq_ignore_ascii_case(candidate))
        }) {
            return Some(index);
        }
        (candidate, _) = candidate.rsplit_once('-')?;
    }
}

pub fn languages() -> impl Iterator<Item = (&'static str, &'static str)> {
    CATALOGS.iter().map(|locale| (locale.tag, locale.name))
}

pub fn language_tag(tag: &str) -> Option<&'static str> {
    find_index(tag).map(|idx| CATALOGS[idx].tag)
}

pub fn language_name(tag: &str) -> Option<&'static str> {
    find_index(tag).map(|idx| CATALOGS[idx].name)
}

fn non_empty(s: Option<&str>) -> Option<&str> {
    s.map(str::trim).filter(|tag| !tag.is_empty())
}

fn select_index<T: AsRef<str>>(
    explicit: Option<&str>,
    env: Option<&str>,
    system: impl IntoIterator<Item = T>,
) -> usize {
    // English unless a language is asked for; `auto` or `system` asks for the OS language.
    let idx = match non_empty(explicit).or_else(|| non_empty(env)) {
        Some(tag) if !tag.eq_ignore_ascii_case("auto") && !tag.eq_ignore_ascii_case("system") => {
            find_index(tag)
        }
        Some(_) => system.into_iter().find_map(|tag| find_index(tag.as_ref())),
        None => Some(ENGLISH),
    };
    idx.unwrap_or(ENGLISH)
}

fn select(explicit: Option<&str>, env: Option<&str>) {
    // Query the OS only for an explicit auto/system request.
    let system = std::iter::once_with(system_languages).flatten();
    let idx = select_index(explicit, env, system);
    SELECTED.store(idx, Ordering::Release);
}

/// Uses the command line first, then `VINT_LANGUAGE`, then English.
pub fn initialize(explicit: Option<&str>) {
    let env = non_empty(explicit)
        .is_none()
        .then(|| std::env::var(LANGUAGE).ok())
        .flatten();
    select(explicit, env.as_deref());
}

/// Switches the active language at runtime (for example from the F10 settings menu).
/// `None` restores English even if `VINT_LANGUAGE` is set. Use `"auto"` or `"system"` for the OS language.
pub fn set_language(tag: Option<&str>) {
    select(tag, None);
}

#[cfg(windows)]
fn system_languages() -> Vec<String> {
    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn GetUserPreferredUILanguages(
            flags: u32,
            count: *mut u32,
            names: *mut u16,
            size: *mut u32,
        ) -> i32;
    }

    const MUI_LANGUAGE_NAME: u32 = 8;
    let (mut count, mut size) = (0, 0);
    // SAFETY: a null buffer queries the required count of UTF-16 units.
    if unsafe {
        GetUserPreferredUILanguages(
            MUI_LANGUAGE_NAME,
            &mut count,
            std::ptr::null_mut(),
            &mut size,
        )
    } == 0
    {
        return Vec::new();
    }
    let mut names = vec![0; size as usize];
    // SAFETY: the UTF-16 output buffer contains size units.
    if unsafe {
        GetUserPreferredUILanguages(MUI_LANGUAGE_NAME, &mut count, names.as_mut_ptr(), &mut size)
    } == 0
    {
        return Vec::new();
    }
    names
        .split(|&unit| unit == 0)
        .take_while(|tag| !tag.is_empty())
        .map(String::from_utf16_lossy)
        .collect()
}

#[cfg(not(windows))]
fn system_languages() -> Vec<String> {
    ["LC_ALL", "LC_MESSAGES", "LANG"]
        .into_iter()
        .find_map(|key| std::env::var(key).ok().filter(|tag| !tag.is_empty()))
        .into_iter()
        .collect()
}

pub fn language() -> &'static str {
    CATALOGS[SELECTED.load(Ordering::Acquire)].tag
}

pub fn lookup(key: &str) -> Option<&'static str> {
    let selected = SELECTED.load(Ordering::Acquire);
    let found = CATALOGS[selected].message(key);
    if found.is_none() && selected != ENGLISH {
        CATALOGS[ENGLISH].message(key)
    } else {
        found
    }
}

pub fn text(key: &str) -> &str {
    lookup(key).unwrap_or(key)
}

fn format_template(mut message: &str, args: &[&dyn Display]) -> String {
    use std::fmt::Write;

    let mut out = String::with_capacity(message.len());
    while let Some((before, rest)) = message.split_once('{') {
        out.push_str(before);
        if let Some((index, after)) = rest.split_once('}')
            && let Ok(index) = index.parse::<usize>()
            && let Some(value) = args.get(index)
        {
            write!(out, "{value}").unwrap();
            message = after;
        } else {
            out.push('{');
            message = rest;
        }
    }
    out.push_str(message);
    out
}

pub fn format(key: &str, args: &[&dyn Display]) -> String {
    format_template(text(key), args)
}

/// Terminal / overlay column width of a single Unicode scalar value:
/// 2 for CJK / full-width characters, 1 for ASCII and European Latin.
pub fn char_width(c: char) -> usize {
    let cp = c as u32;
    if matches!(
        cp,
        0x1100..=0x115F
            | 0x2E80..=0x303E
            | 0x3040..=0xA4CF
            | 0xAC00..=0xD7A3
            | 0xF900..=0xFAFF
            | 0xFE10..=0xFE6F
            | 0xFF00..=0xFF60
            | 0xFFE0..=0xFFE6
            | 0x20000..=0x2FFFD
    ) {
        2
    } else {
        1
    }
}

/// Total overlay column width of `text`.
pub fn display_width(text: &str) -> usize {
    text.chars().map(char_width).sum()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeSet;

    #[test]
    fn tags_normalise_separators_encodings_aliases_and_subtags() {
        assert_eq!(language_tag("en"), Some("en"));
        assert_eq!(language_tag("en-GB"), Some("en"));
        assert_eq!(language_tag("en_US.UTF-8"), Some("en"));
        assert_eq!(language_tag("de-AT"), Some("de"));
        assert_eq!(language_tag("fr-CA"), Some("fr"));
        assert_eq!(language_tag("pl-PL"), Some("pl"));
        assert_eq!(language_tag("tr-TR"), Some("tr"));
        assert_eq!(language_tag("ZH_cn.UTF-8@Hans"), Some("zh-CN"));
        assert_eq!(language_tag("zh-Hant-TW"), Some("zh-TW"));
        assert_eq!(language_tag("zh-HK"), Some("zh-TW"));
        assert_eq!(language_tag("  zh-CN  "), Some("zh-CN"));
        assert_eq!(language_tag(""), None);
        assert_eq!(language_tag("xx-YY"), None);
    }

    #[test]
    fn explicit_overrides_environment_and_system_while_auto_uses_system() {
        let tag = |idx: usize| CATALOGS[idx].tag;

        assert_eq!(
            tag(select_index(Some("en"), Some("zh-CN"), ["zh-CN"])),
            "en"
        );
        assert_eq!(
            tag(select_index(Some("   "), Some("zh-CN"), ["en"])),
            "zh-CN"
        );
        assert_eq!(
            tag(select_index(
                Some("auto"),
                Some("en"),
                ["xx_YY.UTF-8", "zh_CN.UTF-8"]
            )),
            "zh-CN"
        );
        assert_eq!(tag(select_index(None, Some("SYSTEM"), ["de-DE"])), "de");
        assert_eq!(tag(select_index(None, None, ["de-DE"])), "en");
        // An unknown explicit tag falls back to English rather than picking a different language.
        assert_eq!(
            tag(select_index(Some("xx-YY"), Some("zh-CN"), ["zh-CN"])),
            "en"
        );
    }

    #[test]
    fn live_selection_uses_aliases_and_unknown_messages_keep_the_key() {
        set_language(Some("zh-HK"));
        assert_eq!(language(), "zh-TW");
        let &(key, translation) = CATALOGS[find_index("zh-TW").unwrap()]
            .messages
            .first()
            .unwrap();
        assert_eq!(lookup(key), Some(translation));
        assert_eq!(text("unknown.key"), "unknown.key");
        set_language(None);
        assert_eq!(language(), "en");
        assert_eq!(lookup("unknown.key"), None);
    }

    #[test]
    fn templates_replace_numbered_arguments_and_keep_other_braces_literal() {
        assert_eq!(
            format_template("{1} of {0} ({0} again)", &[&"two", &1]),
            "1 of two (two again)"
        );
        assert_eq!(
            format_template("missing {2}, named {name}, trailing {", &[&"a"]),
            "missing {2}, named {name}, trailing {"
        );
    }

    #[test]
    fn display_width_counts_cjk_double_and_latin_single() {
        assert_eq!(display_width("Settings"), 8);
        assert_eq!(display_width("Français / Türkçe / Łódź"), 24);
        assert_eq!(display_width("设置 Settings"), 13);
        assert_eq!(display_width("繁體中文"), 8);
    }

    fn placeholders(text: &str) -> BTreeSet<&str> {
        let mut set = BTreeSet::new();
        let mut rest = text;
        while let Some((_, after_open)) = rest.split_once('{') {
            if let Some((token, after_close)) = after_open.split_once('}') {
                set.insert(token);
                rest = after_close;
            } else {
                break;
            }
        }
        set
    }

    #[test]
    fn every_catalog_is_sorted_unique_complete_and_keeps_english_placeholders() {
        let english = &CATALOGS[ENGLISH];
        assert_eq!(CATALOGS.len(), 7, "expected 7 bundled languages");
        let mut seen_names = Vec::<&str>::new();
        for locale in CATALOGS {
            for id in std::iter::once(locale.tag).chain(locale.aliases.iter().copied()) {
                assert!(
                    !seen_names.iter().any(|prev| prev.eq_ignore_ascii_case(id)),
                    "duplicate locale tag or alias {id:?}"
                );
                seen_names.push(id);
            }
            for pair in locale.messages.windows(2) {
                assert!(
                    pair[0].0 < pair[1].0,
                    "{}: unsorted keys {:?} >= {:?}",
                    locale.tag,
                    pair[0].0,
                    pair[1].0
                );
            }
            assert_eq!(
                locale.messages.len(),
                english.messages.len(),
                "{}: must translate every English key (got {} of {})",
                locale.tag,
                locale.messages.len(),
                english.messages.len()
            );
            for &(key, translated) in locale.messages {
                let base = english
                    .message(key)
                    .unwrap_or_else(|| panic!("{}: key {key:?} missing in English", locale.tag));
                assert_eq!(
                    placeholders(translated),
                    placeholders(base),
                    "{}: placeholder mismatch on {key:?}",
                    locale.tag
                );
            }
        }
    }
}
