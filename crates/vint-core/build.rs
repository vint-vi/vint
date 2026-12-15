use std::collections::BTreeMap;
use std::fmt::Write;
use std::path::Path;

struct Locale {
    tag: String,
    name: String,
    aliases: Vec<String>,
    messages: BTreeMap<String, String>,
}

// A catalog has a fixed schema of strings, an optional alias list and a
// string-to-string map. The input is already valid UTF-8 from read_to_string.
struct Parser<'a> {
    chars: std::str::Chars<'a>,
    len: usize,
}

impl<'a> Parser<'a> {
    fn new(src: &'a str) -> Self {
        let src = src.strip_prefix('\u{feff}').unwrap_or(src);
        Self {
            chars: src.chars(),
            len: src.len(),
        }
    }

    fn position(&self) -> usize {
        self.len - self.chars.as_str().len()
    }

    fn peek(&mut self) -> Option<char> {
        let rest = self
            .chars
            .as_str()
            .trim_start_matches([' ', '\t', '\r', '\n']);
        self.chars = rest.chars();
        self.chars.clone().next()
    }

    fn expect(&mut self, expected: char) -> Result<(), String> {
        match self.peek() {
            Some(ch) if ch == expected => {
                self.chars.next();
                Ok(())
            }
            Some(ch) => Err(format!(
                "expected {expected:?} at byte {}, got {ch:?}",
                self.position()
            )),
            None => Err(format!("expected {expected:?} at EOF")),
        }
    }

    fn parse_hex4(&mut self) -> Result<u16, String> {
        let mut value = 0;
        for _ in 0..4 {
            let ch = self.chars.next().ok_or("unexpected EOF in \\u escape")?;
            let digit = ch
                .to_digit(16)
                .ok_or_else(|| format!("invalid hex digit {ch:?} in \\u escape"))?;
            value = (value << 4) | digit as u16;
        }
        Ok(value)
    }

    fn unicode_escape(&mut self) -> Result<char, String> {
        let first = self.parse_hex4()?;
        if !(0xD800..=0xDBFF).contains(&first) {
            return char::from_u32(u32::from(first))
                .ok_or_else(|| "invalid Unicode scalar value".into());
        }
        if self.chars.next() != Some('\\') || self.chars.next() != Some('u') {
            return Err("unpaired high surrogate in \\u escape".into());
        }
        let second = self.parse_hex4()?;
        char::decode_utf16([first, second])
            .next()
            .unwrap()
            .map_err(|_| "invalid low surrogate in \\u escape".into())
    }

    fn parse_string(&mut self) -> Result<String, String> {
        self.expect('"')?;
        let mut out = String::new();
        while let Some(ch) = self.chars.next() {
            let value = match ch {
                '"' => return Ok(out),
                '\\' => match self.chars.next().ok_or("unexpected EOF after \\")? {
                    ch @ ('"' | '\\' | '/') => ch,
                    'b' => '\u{0008}',
                    'f' => '\u{000c}',
                    'n' => '\n',
                    'r' => '\r',
                    't' => '\t',
                    'u' => self.unicode_escape()?,
                    other => return Err(format!("unsupported escape \\{other}")),
                },
                '\0'..='\u{1f}' => {
                    return Err(format!(
                        "unescaped control byte 0x{:02X} in string",
                        ch as u8
                    ));
                }
                other => other,
            };
            out.push(value);
        }
        Err("unterminated string".into())
    }

    fn sequence(
        &mut self,
        open: char,
        close: char,
        mut item: impl FnMut(&mut Self) -> Result<(), String>,
    ) -> Result<(), String> {
        self.expect(open)?;
        if self.peek() != Some(close) {
            loop {
                item(self)?;
                if self.peek() != Some(',') {
                    break;
                }
                self.chars.next();
            }
        }
        self.expect(close)
    }

    fn parse_string_array(&mut self) -> Result<Vec<String>, String> {
        let mut items = Vec::new();
        self.sequence('[', ']', |parser| {
            items.push(parser.parse_string()?);
            Ok(())
        })?;
        Ok(items)
    }

    fn parse_messages(&mut self) -> Result<BTreeMap<String, String>, String> {
        use std::collections::btree_map::Entry;

        let mut map = BTreeMap::new();
        self.sequence('{', '}', |parser| {
            let key = parser.parse_string()?;
            parser.expect(':')?;
            match map.entry(key) {
                Entry::Vacant(entry) => {
                    entry.insert(parser.parse_string()?);
                    Ok(())
                }
                Entry::Occupied(entry) => Err(format!("duplicate message key {:?}", entry.key())),
            }
        })?;
        Ok(map)
    }

    fn parse_locale(&mut self) -> Result<Locale, String> {
        let mut tag = None;
        let mut name = None;
        let mut aliases = None;
        let mut messages = None;
        self.sequence('{', '}', |parser| {
            let field = parser.parse_string()?;
            parser.expect(':')?;
            match field.as_str() {
                "tag" if tag.is_none() => tag = Some(parser.parse_string()?),
                "name" if name.is_none() => name = Some(parser.parse_string()?),
                "aliases" if aliases.is_none() => aliases = Some(parser.parse_string_array()?),
                "messages" if messages.is_none() => messages = Some(parser.parse_messages()?),
                "tag" | "name" | "aliases" | "messages" => {
                    return Err(format!("duplicate top-level field {field:?}"));
                }
                _ => return Err(format!("unknown top-level field {field:?}")),
            }
            Ok(())
        })?;
        if self.peek().is_some() {
            return Err(format!("trailing content at byte {}", self.position()));
        }
        Ok(Locale {
            tag: tag.ok_or("missing \"tag\"")?,
            name: name.ok_or("missing \"name\"")?,
            aliases: aliases.unwrap_or_default(),
            messages: messages.ok_or("missing \"messages\"")?,
        })
    }
}

fn main() {
    let dir = Path::new("../../locales");
    println!("cargo:rerun-if-changed={}", dir.display());
    let mut files: Vec<_> = std::fs::read_dir(dir)
        .unwrap_or_else(|e| panic!("{}: {e}", dir.display()))
        .map(|entry| entry.unwrap().path())
        .filter(|path| {
            path.extension()
                .is_some_and(|extension| extension == "json")
        })
        .collect();
    files.sort();
    for path in &files {
        println!("cargo:rerun-if-changed={}", path.display());
    }
    let locales: Vec<Locale> = files
        .iter()
        .map(|path| {
            let text =
                std::fs::read_to_string(path).unwrap_or_else(|e| panic!("{}: {e}", path.display()));
            Parser::new(&text)
                .parse_locale()
                .unwrap_or_else(|e| panic!("{}: {e}", path.display()))
        })
        .collect();
    let english = locales
        .iter()
        .position(|locale| locale.tag == "en")
        .expect("missing English catalog");
    let mut output =
        format!("const ENGLISH: usize = {english};\nconst CATALOGS: &[Catalog] = &[\n");
    for (i, locale) in locales.iter().enumerate() {
        let path = &files[i];
        assert!(
            !locale.tag.trim().is_empty() && !locale.name.trim().is_empty(),
            "{}: missing language tag or name",
            path.display()
        );
        assert!(
            !locales[..i]
                .iter()
                .any(|other| other.tag.eq_ignore_ascii_case(&locale.tag)),
            "{}: duplicate language tag {:?}",
            path.display(),
            locale.tag,
        );
        writeln!(
            output,
            "Catalog {{ tag: {:?}, name: {:?}, aliases: &{:?}, messages: &[",
            locale.tag, locale.name, locale.aliases
        )
        .unwrap();
        for (key, text) in &locale.messages {
            assert!(
                key.contains('.')
                    && key.split('.').all(|part| {
                        !part.is_empty()
                            && part
                                .bytes()
                                .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_')
                    }),
                "{}: invalid message key {key:?}",
                path.display(),
            );
            assert!(
                locales[english].messages.contains_key(key),
                "{}: message key {key:?} has no English text",
                path.display(),
            );
            writeln!(output, "({key:?}, {text:?}),").unwrap();
        }
        output.push_str("]},\n");
    }
    output.push_str("];\n");
    let out = std::env::var_os("OUT_DIR").unwrap();
    std::fs::write(Path::new(&out).join("locales.rs"), output).unwrap();
}
