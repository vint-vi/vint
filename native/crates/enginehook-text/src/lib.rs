//! The words the player reads, in the language the player chose.
//!
//! One file a language in `lang/` ([`ftl`] says what a file may hold). The
//! English file is the only source: the build script turns each of its names
//! into a constant ([`t`], a text without values) or a function ([`m`], a text
//! with values), so code cannot ask for a text that does not exist or forget a
//! value. A text a translation does not have shows in English.
//!
//! English is the language until [`set_language`] says another: the language of
//! Windows is never looked at. What is never translated (log lines, names of
//! refusals, keys of the settings file, developer figures) does not come
//! through here at all.
//!
//! A text is looked up with one atomic load and an index; a language is read
//! once, when it is first chosen, outside any frame.

pub mod check;
pub mod ftl;
pub mod lang;

#[cfg(test)]
mod tests;

use std::path::PathBuf;
use std::sync::atomic::{AtomicPtr, AtomicU32, Ordering};
use std::sync::{Mutex, OnceLock};

use ftl::Part;
pub use lang::Lang;

include!(concat!(env!("OUT_DIR"), "/texts.rs"));

/// A text without values, by its place in the English file. Made only by the
/// build script ([`t`]).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Text(u16);

impl Text {
    /// The text in the language in use.
    pub fn get(self) -> &'static str {
        current().texts[usize::from(self.0)].plain
    }

    /// The English text, whatever the language: for what is written to a log
    /// or compared with a file.
    pub fn english(self) -> &'static str {
        book(Lang::En).texts[usize::from(self.0)].plain
    }

    /// The text in `lang`, without changing the language in use.
    pub fn of(self, lang: Lang) -> &'static str {
        book(lang).texts[usize::from(self.0)].plain
    }

    /// Its name in the language files.
    pub fn name(self) -> &'static str {
        NAMES[usize::from(self.0)]
    }
}

impl std::fmt::Display for Text {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.get())
    }
}

/// A text reads as its words in the language in use: `text.len()`,
/// `text.is_empty()`, `&*text`.
impl std::ops::Deref for Text {
    type Target = str;

    fn deref(&self) -> &str {
        self.get()
    }
}

impl PartialEq<&str> for Text {
    fn eq(&self, other: &&str) -> bool {
        self.get() == *other
    }
}

/// Keeps `words` to the end of the program and answers the kept ones: the
/// same words are kept once. For a made text that a table of `&'static str`
/// holds; only for texts of which there are few different ones.
pub fn kept(words: String) -> &'static str {
    static KEPT: Mutex<Vec<&'static str>> = Mutex::new(Vec::new());
    let mut kept = KEPT.lock().unwrap_or_else(|e| e.into_inner());
    if let Some(known) = kept.iter().find(|known| **known == words) {
        return known;
    }
    let new: &'static str = Box::leak(words.into_boxed_str());
    kept.push(new);
    new
}

/// A value of a text.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Arg<'a> {
    /// A whole number: chooses the plural form and is written as the language
    /// writes numbers.
    Whole(i64),
    /// A number with this many decimals.
    Decimal(f64, u8),
    /// Words or a number already written: put in as they are.
    Words(&'a str),
}

macro_rules! whole {
    ($($from:ty),*) => {
        $(impl From<$from> for Arg<'_> {
            fn from(n: $from) -> Self {
                Arg::Whole(n as i64)
            }
        })*
    };
}
whole!(u8, u16, u32, u64, usize, i32, i64);

impl<'a> From<&'a str> for Arg<'a> {
    fn from(words: &'a str) -> Self {
        Arg::Words(words)
    }
}

impl<'a> From<&'a String> for Arg<'a> {
    fn from(words: &'a String) -> Self {
        Arg::Words(words)
    }
}

/// One text of a language, kept until the program ends.
#[derive(Clone, Copy)]
struct Entry {
    /// The whole text when it has no values.
    plain: &'static str,
    parts: &'static [Part],
}

/// Every text of one language, English where it has none.
struct Book {
    lang: Lang,
    texts: Vec<Entry>,
}

static CURRENT: AtomicPtr<Book> = AtomicPtr::new(std::ptr::null_mut());
static REVISION: AtomicU32 = AtomicU32::new(0);
static BOOKS: [OnceLock<Book>; Lang::ALL.len()] = [const { OnceLock::new() }; Lang::ALL.len()];
/// The folder of language files beside the program, and what was wrong in the
/// files read from it.
static BESIDE: OnceLock<PathBuf> = OnceLock::new();
static REFUSED: Mutex<Vec<String>> = Mutex::new(Vec::new());

/// The file of `lang` built into the program.
pub const fn built_in(lang: Lang) -> &'static str {
    match lang {
        Lang::En => include_str!("../lang/en.ftl"),
        Lang::It => include_str!("../lang/it.ftl"),
        Lang::Fr => include_str!("../lang/fr.ftl"),
        Lang::De => include_str!("../lang/de.ftl"),
        Lang::Es => include_str!("../lang/es.ftl"),
        Lang::PtBr => include_str!("../lang/pt-br.ftl"),
        Lang::Pl => include_str!("../lang/pl.ftl"),
        Lang::Ru => include_str!("../lang/ru.ftl"),
        Lang::Ja => include_str!("../lang/ja.ftl"),
        Lang::Ko => include_str!("../lang/ko.ftl"),
        Lang::ZhCn => include_str!("../lang/zh-cn.ftl"),
        Lang::ZhTw => include_str!("../lang/zh-tw.ftl"),
        Lang::Tr => include_str!("../lang/tr.ftl"),
    }
}

fn keep(parts: &[Part]) -> Entry {
    let plain: &'static str = match parts {
        [Part::Text(text)] => Box::leak(text.clone().into_boxed_str()),
        _ => "",
    };
    Entry { plain, parts: Box::leak(parts.to_vec().into_boxed_slice()) }
}

fn english() -> &'static Book {
    BOOKS[Lang::En.index()].get_or_init(|| {
        // Checked when the program was built: every name has its text.
        let (messages, _) = ftl::parse(built_in(Lang::En));
        let texts = NAMES.iter().map(|name| messages.iter().find(|m| m.name == *name).map_or(Entry { plain: name, parts: &[] }, |m| keep(&m.parts)));
        Book { lang: Lang::En, texts: texts.collect() }
    })
}

/// Lays the texts of `source` over `texts`. A text that is wrong is left as it
/// was and named in the answer.
fn lay(texts: &mut [Entry], source: &str, lang: Lang) -> Vec<String> {
    let (english, _) = ftl::parse(built_in(Lang::En));
    let (messages, problems) = ftl::parse(source);
    let mut wrong: Vec<String> = problems.iter().map(ToString::to_string).collect();
    for message in &messages {
        let Some(at) = NAMES.iter().position(|name| *name == message.name) else {
            wrong.push(format!("line {}: {}: no English text has this name", message.line, message.name));
            continue;
        };
        let faults = english.iter().find(|e| e.name == message.name).map(|e| check::one(e, message, lang)).unwrap_or_default();
        if faults.is_empty() {
            texts[at] = keep(&message.parts);
        }
        wrong.extend(faults.iter().map(ToString::to_string));
    }
    wrong
}

fn book(lang: Lang) -> &'static Book {
    if lang == Lang::En {
        return english();
    }
    BOOKS[lang.index()].get_or_init(|| {
        let mut texts = english().texts.clone();
        // Checked when the program was built.
        lay(&mut texts, built_in(lang), lang);
        let beside = BESIDE.get().map(|dir| dir.join(format!("{}.ftl", lang.code())));
        if let Some(source) = beside.as_ref().and_then(|path| std::fs::read_to_string(path).ok()) {
            let wrong = lay(&mut texts, &source, lang);
            let mut refused = REFUSED.lock().unwrap_or_else(|e| e.into_inner());
            refused.extend(wrong.into_iter().map(|what| format!("{}.ftl: {what}", lang.code())));
        }
        Book { lang, texts }
    })
}

thread_local! {
    /// The language of this thread alone, while [`in_language`] runs.
    static HERE: std::cell::Cell<Option<&'static Book>> = const { std::cell::Cell::new(None) };
}

fn current() -> &'static Book {
    if let Some(here) = HERE.get() {
        return here;
    }
    let now = CURRENT.load(Ordering::Acquire);
    // SAFETY: only ever null or a book of `BOOKS`, which live to the end.
    unsafe { now.as_ref() }.unwrap_or_else(english)
}

/// Names the folder whose `<code>.ftl` files are laid over the built-in ones
/// (a translator's trial without building). Once, before a language is
/// chosen; a later call changes nothing.
pub fn read_beside(folder: PathBuf) {
    let _ = BESIDE.set(folder);
}

/// What was wrong in files of [`read_beside`] read since the last call: lines
/// for the log, in English.
pub fn take_refused() -> Vec<String> {
    std::mem::take(&mut *REFUSED.lock().unwrap_or_else(|e| e.into_inner()))
}

/// Chooses the language of every text from now on.
pub fn set_language(lang: Lang) {
    let next = std::ptr::from_ref(book(lang)).cast_mut();
    if CURRENT.swap(next, Ordering::AcqRel) != next {
        REVISION.fetch_add(1, Ordering::Release);
    }
}

/// The language in use.
pub fn language() -> Lang {
    current().lang
}

/// Changes when the language does: what keeps a drawn text compares it.
pub fn revision() -> u32 {
    REVISION.load(Ordering::Acquire)
}

fn write(parts: &[Part], args: &[(&str, Arg<'_>)], lang: Lang, out: &mut String) {
    let arg = |name: &str| args.iter().find(|(known, _)| *known == name).map(|(_, arg)| *arg);
    for part in parts {
        match part {
            Part::Text(text) => out.push_str(text),
            Part::Value(name) => match arg(name) {
                Some(Arg::Whole(n)) => lang.whole(n, out),
                Some(Arg::Decimal(value, places)) => lang.decimals(value, places, out),
                Some(Arg::Words(words)) => out.push_str(words),
                None => {}
            },
            Part::Choice { value, arms, starred } => {
                let by = |key: &str| arms.iter().find(|arm| arm.key == key);
                let arm = match arg(value) {
                    Some(Arg::Whole(n)) => by(&n.to_string()).or_else(|| by(lang.form(n.unsigned_abs()))),
                    Some(Arg::Words(words)) => by(words),
                    Some(Arg::Decimal(..)) | None => None,
                };
                write(&arm.unwrap_or(&arms[*starred]).parts, args, lang, out);
            }
        }
    }
}

fn made_in(book: &Book, text: Text, args: &[(&str, Arg<'_>)]) -> String {
    let mut out = String::new();
    write(book.texts[usize::from(text.0)].parts, args, book.lang, &mut out);
    out
}

/// A text with its values, in the language in use (the functions of [`m`]).
fn made(text: Text, args: &[(&str, Arg<'_>)]) -> String {
    made_in(current(), text, args)
}

/// Runs `f` with `lang` as the language of this thread only: what it asks for
/// comes in `lang`, every other thread keeps the language in use. For tests
/// and for a text wanted in a language of its own.
pub fn in_language<T>(lang: Lang, f: impl FnOnce() -> T) -> T {
    let before = HERE.replace(Some(book(lang)));
    let out = f();
    HERE.set(before);
    out
}

/// A translation file against the English texts, as the build checks it: for
/// the `check-language` command and the tests.
pub fn check_file(source: &str, lang: Lang) -> (Vec<ftl::Problem>, Vec<String>) {
    let (english, _) = ftl::parse(built_in(Lang::En));
    let (messages, mut problems) = ftl::parse(source);
    let report = check::translation(&english, &messages, lang);
    problems.extend(report.wrong);
    problems.sort_by_key(|p| p.line);
    (problems, report.missing)
}
