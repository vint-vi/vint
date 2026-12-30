//! Reads a language file: a small part of the Fluent syntax
//! (<https://projectfluent.org/fluent/guide/>), so that the editors and the
//! translation sites that know Fluent open it, without its library.
//!
//! ```text
//! # A note for the translator, above the text it is about.
//! # room: 24
//! f10-close = Close
//! launcher-files-found =
//!     { $count ->
//!         [one] One file found
//!        *[other] { $count } files found
//!     }
//! ```
//!
//! Taken: `name = text`, a text carried on over indented lines, `{ $value }`,
//! `{ "text" }` (for a brace or a space at an end), one choice by a value with
//! its arms on lines of their own, and `#` notes. Everything else of Fluent
//! (terms, attributes, functions, references to other texts) is refused by
//! name, so a file never means something else here than there.
//! Shared with the build script: nothing here may need the rest of the crate.

/// A piece of a text.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Part {
    Text(String),
    /// `{ $name }`.
    Value(String),
    /// `{ $name -> [key] ... *[key] ... }`: the arm of the value's plural form
    /// or of the value itself, else the starred one.
    Choice { value: String, arms: Vec<Arm>, starred: usize },
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Arm {
    pub key: String,
    /// Texts and values only.
    pub parts: Vec<Part>,
}

/// One named text of a file.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Message {
    pub name: String,
    /// The line of its name, from 1.
    pub line: usize,
    /// The `#` lines right above it.
    pub notes: Vec<String>,
    pub parts: Vec<Part>,
}

impl Message {
    /// The widest the text may be, from a `# room: N` note (English file).
    pub fn room(&self) -> Option<u32> {
        self.notes.iter().find_map(|note| note.strip_prefix("room:")?.trim().parse().ok())
    }

    /// The values the text takes, in the order they first stand.
    pub fn values(&self) -> Vec<&str> {
        let mut all = Vec::new();
        values_of(&self.parts, &mut all);
        all
    }
}

fn values_of<'a>(parts: &'a [Part], all: &mut Vec<&'a str>) {
    for part in parts {
        let name = match part {
            Part::Text(_) => continue,
            Part::Value(name) => name,
            Part::Choice { value, arms, .. } => {
                if !all.contains(&value.as_str()) {
                    all.push(value);
                }
                arms.iter().for_each(|arm| values_of(&arm.parts, all));
                continue;
            }
        };
        if !all.contains(&name.as_str()) {
            all.push(name);
        }
    }
}

/// What is wrong at a line of a file.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Problem {
    pub line: usize,
    /// The text it is about, empty when the line belongs to none.
    pub name: String,
    pub what: String,
}

impl std::fmt::Display for Problem {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self.name.as_str() {
            "" => write!(f, "line {}: {}", self.line, self.what),
            name => write!(f, "line {}: {name}: {}", self.line, self.what),
        }
    }
}

fn name_char(c: char) -> bool {
    c.is_ascii_alphanumeric() || c == '-' || c == '_'
}

/// The texts of `source`, and what could not be read. A text with a problem is
/// left out; the others stand.
pub fn parse(source: &str) -> (Vec<Message>, Vec<Problem>) {
    let (mut messages, mut problems): (Vec<Message>, Vec<Problem>) = (Vec::new(), Vec::new());
    let mut notes: Vec<String> = Vec::new();
    let lines: Vec<&str> = source.trim_start_matches('\u{FEFF}').lines().collect();
    let mut at = 0;
    while at < lines.len() {
        let (line, number) = (lines[at], at + 1);
        at += 1;
        if line.trim().is_empty() {
            notes.clear();
            continue;
        }
        if let Some(note) = line.strip_prefix('#') {
            // `##` and `###` head a part or the file; `#` is about the next text.
            if !note.starts_with('#') {
                notes.push(note.trim().to_owned());
            }
            continue;
        }
        let mut problem = |name: &str, what: String| problems.push(Problem { line: number, name: name.to_owned(), what });
        if !line.starts_with(|c: char| c.is_ascii_alphabetic()) {
            let what = match line.chars().next() {
                Some('-') => "terms (names that start with '-') are not supported",
                Some('\t') => "a tab at the start of a line: indent with spaces",
                Some(' ') => "an indented line that follows no text",
                _ => "a line must be 'name = text', a '#' note, or an indented line that carries a text on",
            };
            problem("", what.to_owned());
            notes.clear();
            continue;
        }
        let end = line.find(|c: char| !name_char(c)).unwrap_or(line.len());
        let name = &line[..end];
        let Some(first) = line[end..].trim_start().strip_prefix('=') else {
            problem(name, "'=' expected after the name".to_owned());
            notes.clear();
            continue;
        };
        let mut body = first.trim().to_owned();
        // The brace that ends a choice may stand at the start of its line.
        let closes = |body: &str, line: &str| line.starts_with('}') && body.matches('{').count() > body.matches('}').count();
        while at < lines.len() && (lines[at].starts_with(' ') || lines[at].trim().is_empty() || closes(&body, lines[at])) {
            // A blank line ends the text unless more of it follows.
            if lines[at].trim().is_empty() && !lines[at + 1..].iter().find(|l| !l.trim().is_empty()).is_some_and(|l| l.starts_with(' ')) {
                break;
            }
            body.push('\n');
            body.push_str(lines[at].trim());
            at += 1;
        }
        let taken = std::mem::take(&mut notes);
        if messages.iter().any(|m| m.name == name) {
            problem(name, "the name stands twice in the file".to_owned());
            continue;
        }
        if body.trim().starts_with('.') || body.contains("\n.") {
            problem(name, "attributes (indented lines that start with '.') are not supported".to_owned());
            continue;
        }
        let mut reader = Reader { rest: body.trim() };
        match reader.pattern(false) {
            Ok(parts) if parts.is_empty() => problem(name, "the text is empty".to_owned()),
            Ok(parts) => messages.push(Message { name: name.to_owned(), line: number, notes: taken, parts }),
            Err(what) => problem(name, what),
        }
    }
    (messages, problems)
}

struct Reader<'a> {
    rest: &'a str,
}

impl Reader<'_> {
    fn skip_space(&mut self) {
        self.rest = self.rest.trim_start();
    }

    fn eat(&mut self, token: &str) -> bool {
        match self.rest.strip_prefix(token) {
            Some(rest) => {
                self.rest = rest;
                true
            }
            None => false,
        }
    }

    fn name(&mut self) -> Result<String, String> {
        let end = self.rest.find(|c: char| !name_char(c)).unwrap_or(self.rest.len());
        if end == 0 {
            return Err("a value's name expected after '$'".to_owned());
        }
        let name = self.rest[..end].to_owned();
        self.rest = &self.rest[end..];
        Ok(name)
    }

    /// Pieces up to the end, or inside an arm up to the end of its line.
    fn pattern(&mut self, arm: bool) -> Result<Vec<Part>, String> {
        let mut parts: Vec<Part> = Vec::new();
        let text = |parts: &mut Vec<Part>, piece: &str| match parts.last_mut() {
            Some(Part::Text(last)) => last.push_str(piece),
            _ if piece.is_empty() => {}
            _ => parts.push(Part::Text(piece.to_owned())),
        };
        loop {
            let stop = self.rest.find(|c| c == '{' || c == '}' || (arm && c == '\n')).unwrap_or(self.rest.len());
            text(&mut parts, &self.rest[..stop]);
            self.rest = &self.rest[stop..];
            if self.rest.is_empty() || self.rest.starts_with('\n') {
                break;
            }
            if self.rest.starts_with('}') {
                return Err("'}' without a '{' before it: write { \"}\" } for the sign itself".to_owned());
            }
            self.rest = &self.rest[1..];
            self.skip_space();
            if self.eat("\"") {
                let piece = self.quoted()?;
                text(&mut parts, &piece);
                self.skip_space();
            } else if self.eat("$") {
                let value = self.name()?;
                self.skip_space();
                if self.eat("->") {
                    if arm {
                        return Err("a choice inside a choice is not supported".to_owned());
                    }
                    parts.push(self.choice(value)?);
                } else {
                    parts.push(Part::Value(value));
                }
            } else {
                return Err("inside braces only { $value }, { \"text\" } and a choice by a value are supported".to_owned());
            }
            if !self.eat("}") {
                return Err("'}' expected".to_owned());
            }
        }
        if arm && let Some(Part::Text(last)) = parts.last_mut() {
            *last = last.trim_end().to_owned();
            if last.is_empty() {
                parts.pop();
            }
        }
        Ok(parts)
    }

    /// The inside of `"..."`, after its first quote.
    fn quoted(&mut self) -> Result<String, String> {
        let mut out = String::new();
        let mut chars = self.rest.char_indices();
        while let Some((at, c)) = chars.next() {
            match c {
                '"' => {
                    self.rest = &self.rest[at + 1..];
                    return Ok(out);
                }
                '\n' => break,
                '\\' => match chars.next() {
                    Some((_, c @ ('"' | '\\'))) => out.push(c),
                    Some((from, 'u')) => {
                        let code = self.rest.get(from + 1..from + 5).and_then(|hex| u32::from_str_radix(hex, 16).ok());
                        out.push(code.and_then(char::from_u32).ok_or("\\u needs four hex digits of a character")?);
                        chars.nth(3);
                    }
                    _ => return Err("after '\\' only '\"', '\\' and 'uXXXX' are supported".to_owned()),
                },
                c => out.push(c),
            }
        }
        Err("a quoted text must end with '\"' on its line".to_owned())
    }

    /// The arms of a choice, after its `->`.
    fn choice(&mut self, value: String) -> Result<Part, String> {
        let (mut arms, mut starred): (Vec<Arm>, Option<usize>) = (Vec::new(), None);
        loop {
            self.skip_space();
            if self.rest.starts_with('}') || self.rest.is_empty() {
                break;
            }
            if self.eat("*") {
                if starred.replace(arms.len()).is_some() {
                    return Err("two arms of a choice are starred: one is".to_owned());
                }
            }
            if !self.eat("[") {
                return Err("an arm of a choice starts with [key] or *[key] on a line of its own".to_owned());
            }
            let end = self.rest.find(']').ok_or("']' expected after an arm's key")?;
            let key = self.rest[..end].trim().to_owned();
            self.rest = &self.rest[end + 1..];
            if key.is_empty() || arms.iter().any(|arm: &Arm| arm.key == key) {
                return Err(format!("the arm [{key}] is empty or stands twice"));
            }
            self.rest = self.rest.trim_start_matches(' ');
            let parts = self.pattern(true)?;
            if parts.is_empty() {
                return Err(format!("the arm [{key}] has no text"));
            }
            arms.push(Arm { key, parts });
        }
        let starred = starred.ok_or("a choice needs one starred arm, *[other], for every value no arm names")?;
        Ok(Part::Choice { value, arms, starred })
    }
}
