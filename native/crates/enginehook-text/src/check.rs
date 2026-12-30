//! What is wrong with a language file, found when the program is built and
//! again when a file beside the program is read, never by the player.
//! Shared with the build script: nothing here may need the rest of the crate.

use crate::ftl::{Message, Part, Problem};
use crate::lang::Lang;

/// How many columns a character takes: two for the wide ones of Chinese,
/// Japanese and Korean, none for a mark that joins the letter before it.
fn columns(c: char) -> u32 {
    match u32::from(c) {
        0x0300..=0x036F | 0x200B..=0x200F | 0xFE00..=0xFE0F => 0,
        0x1100..=0x115F | 0x2E80..=0xA4CF | 0xAC00..=0xD7A3 | 0xF900..=0xFAFF | 0xFE30..=0xFE4F | 0xFF00..=0xFF60 | 0xFFE0..=0xFFE6 => 2,
        _ => 1,
    }
}

/// The room a value is counted as: a short number.
const VALUE: u32 = 3;

/// The columns of the widest form of a text.
pub fn width(parts: &[Part]) -> u32 {
    parts
        .iter()
        .map(|part| match part {
            Part::Text(text) => text.split('\n').map(|line| line.chars().map(columns).sum()).max().unwrap_or(0),
            Part::Value(_) => VALUE,
            Part::Choice { arms, .. } => arms.iter().map(|arm| width(&arm.parts)).max().unwrap_or(0),
        })
        .sum()
}

fn problem(message: &Message, what: String) -> Problem {
    Problem { line: message.line, name: message.name.clone(), what }
}

/// The arms of every choice are forms the language has, or numbers.
fn arms(message: &Message, lang: Lang, out: &mut Vec<Problem>) {
    for part in &message.parts {
        let Part::Choice { value, arms, .. } = part else { continue };
        // A choice by a word (not a count) names its own keys: not checked.
        let counted = arms.iter().any(|arm| ALL_FORMS.contains(&arm.key.as_str()) || arm.key.parse::<u64>().is_ok());
        for arm in arms.iter().filter(|_| counted) {
            if arm.key.parse::<u64>().is_err() && !lang.forms().contains(&arm.key.as_str()) {
                let forms = lang.forms().join(", ");
                out.push(problem(message, format!("the arm [{}] of ${value} is never chosen in this language: its forms are {forms}, or a number", arm.key)));
            }
        }
    }
}

const ALL_FORMS: [&str; 6] = ["zero", "one", "two", "few", "many", "other"];

/// What is wrong with the English file by itself.
pub fn english(messages: &[Message]) -> Vec<Problem> {
    let mut out = Vec::new();
    for message in messages {
        if !message.name.contains('-') || message.name.contains('_') || message.name.chars().any(|c| c.is_ascii_uppercase()) {
            out.push(problem(message, "a name is lower-case words joined by '-', the first saying where the text stands (f10-..., launcher-...)".to_owned()));
        }
        arms(message, Lang::En, &mut out);
        if let Some(room) = message.room() && width(&message.parts) > room {
            out.push(problem(message, format!("{} columns wide, its place has room for {room}", width(&message.parts))));
        }
    }
    out
}

/// A translation against the English file.
#[derive(Debug, Default)]
pub struct Report {
    /// What must be corrected: the text is not used until it is.
    pub wrong: Vec<Problem>,
    /// English texts the file does not have yet: shown in English.
    pub missing: Vec<String>,
}

/// What is wrong with one translated text; `english` is the text of its name.
pub fn one(english: &Message, message: &Message, lang: Lang) -> Vec<Problem> {
    let mut out = Vec::new();
    let (ours, theirs) = (english.values(), message.values());
    for value in &theirs {
        if !ours.contains(value) {
            let known = if ours.is_empty() { "none".to_owned() } else { ours.iter().map(|v| format!("${v}")).collect::<Vec<_>>().join(", ") };
            out.push(problem(message, format!("${value} is not a value of this text (the English one has: {known})")));
        }
    }
    for value in &ours {
        if !theirs.contains(value) {
            out.push(problem(message, format!("the value ${value} of the English text is not in the translation")));
        }
    }
    arms(message, lang, &mut out);
    if let Some(room) = english.room() && width(&message.parts) > room {
        out.push(problem(message, format!("{} columns wide, its place has room for {room} (a wide character counts two)", width(&message.parts))));
    }
    let ends = |parts: &[Part]| match (parts.first(), parts.last()) {
        (Some(Part::Text(first)), _) if first.starts_with(' ') => true,
        (_, Some(Part::Text(last))) if last.ends_with(' ') => true,
        _ => false,
    };
    if ends(&message.parts) != ends(&english.parts) {
        out.push(problem(message, "a space at an end where the English text has none, or none where it has one".to_owned()));
    }
    out
}

/// A whole translation against the English texts.
pub fn translation(english: &[Message], messages: &[Message], lang: Lang) -> Report {
    let mut report = Report::default();
    for message in messages {
        match english.iter().find(|e| e.name == message.name) {
            Some(source) => report.wrong.extend(one(source, message, lang)),
            None => report.wrong.push(problem(message, "no English text has this name: it was renamed or removed, delete the line".to_owned())),
        }
    }
    report.missing = english.iter().filter(|e| !messages.iter().any(|m| m.name == e.name)).map(|e| e.name.clone()).collect();
    report
}
