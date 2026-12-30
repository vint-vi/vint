//! Text as the filter compares it: one unit per character, lower case, any
//! run of slashes as one `/`, URL and source escapes decoded, each with the
//! bytes it came from.

/// A character that could not be read (a lossy conversion, an ANSI byte): it
/// stands for any run of non-ASCII characters.
pub(super) const UNREADABLE: char = '\u{fffd}';
pub(super) const SLASH: char = '/';

#[derive(Clone, Copy, Debug)]
pub(super) struct Unit {
    pub c: char,
    pub start: usize,
    pub end: usize,
}

/// Which spelling of the text a pass reads.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Spelling {
    Plain,
    /// `\u00e9`, `\u{e9}` and `\xe9` are characters.
    Escapes,
}

fn push(units: &mut Vec<Unit>, c: char, start: usize, end: usize) {
    let c = match c {
        '\\' => SLASH,
        c if c.is_ascii() => c.to_ascii_lowercase(),
        c => c.to_lowercase().next().unwrap_or(c),
    };
    if (c == SLASH || c == UNREADABLE)
        && let Some(last) = units.last_mut()
        && last.c == c
        && last.end == start
    {
        last.end = end;
        return;
    }
    units.push(Unit { c, start, end });
}

fn hex(bytes: &[u8]) -> Option<u32> {
    if bytes.is_empty() || !bytes.iter().all(u8::is_ascii_hexdigit) {
        return None;
    }
    u32::from_str_radix(std::str::from_utf8(bytes).ok()?, 16).ok()
}

/// A run of byte escapes (`%C3%A9`, `\xc3\xa9`) at `at`: each is `lead` plus
/// two hex digits. Pushes the characters; the end of the run.
fn byte_escapes(bytes: &[u8], at: usize, lead: &[u8], units: &mut Vec<Unit>) -> Option<usize> {
    let step = lead.len() + 2;
    let mut run = Vec::new();
    let mut end = at;
    while bytes[end..].starts_with(lead)
        && let Some(value) = bytes.get(end + lead.len()..end + step).and_then(hex)
    {
        run.push(value as u8);
        end += step;
    }
    if run.is_empty() {
        return None;
    }
    let mut from = at;
    for chunk in run.utf8_chunks() {
        for c in chunk.valid().chars() {
            let to = from + c.len_utf8() * step;
            push(units, c, from, to);
            from = to;
        }
        if !chunk.invalid().is_empty() {
            let to = from + chunk.invalid().len() * step;
            push(units, UNREADABLE, from, to);
            from = to;
        }
    }
    Some(end)
}

/// One `\u` escape at `at`: its value and its end.
fn unicode_escape(bytes: &[u8], at: usize) -> Option<(u32, usize)> {
    if !bytes[at..].starts_with(b"\\u") {
        return None;
    }
    if bytes.get(at + 2) == Some(&b'{') {
        let len = bytes[at + 3..].iter().take(9).position(|&b| b == b'}')?;
        return Some((hex(&bytes[at + 3..at + 3 + len])?, at + 4 + len));
    }
    Some((hex(bytes.get(at + 2..at + 6)?)?, at + 6))
}

fn escape(bytes: &[u8], at: usize, units: &mut Vec<Unit>) -> Option<usize> {
    if let Some((first, end)) = unicode_escape(bytes, at) {
        if let Some(c) = char::from_u32(first) {
            push(units, c, at, end);
            return Some(end);
        }
        let (second, end) = unicode_escape(bytes, end)?;
        let pair = [first as u16, second as u16];
        let c = char::decode_utf16(pair).next()?.ok()?;
        push(units, c, at, end);
        return Some(end);
    }
    byte_escapes(bytes, at, b"\\x", units)
}

/// UTF-8 text (with unreadable bytes) in `spelling`.
pub(super) fn decode(bytes: &[u8], spelling: Spelling) -> Vec<Unit> {
    let mut units = Vec::with_capacity(bytes.len());
    let mut base = 0;
    // Bytes before this were consumed by an escape.
    let mut done = 0;
    for chunk in bytes.utf8_chunks() {
        for (at, c) in chunk.valid().char_indices() {
            let at = base + at;
            if at < done {
                continue;
            }
            if c == '%'
                && let Some(end) = byte_escapes(bytes, at, b"%", &mut units)
            {
                done = end;
                continue;
            }
            if spelling == Spelling::Escapes
                && c == '\\'
                && let Some(end) = escape(bytes, at, &mut units)
            {
                done = end;
                continue;
            }
            push(&mut units, c, at, at + c.len_utf8());
        }
        base += chunk.valid().len();
        if !chunk.invalid().is_empty() {
            if base >= done {
                push(&mut units, UNREADABLE, base, base + chunk.invalid().len());
            }
            base += chunk.invalid().len();
        }
    }
    units
}

/// Text taken out of its container: the characters as UTF-8, and for each of
/// its bytes the range it has in the original.
#[derive(Default)]
struct Inner {
    text: Vec<u8>,
    from: Vec<(usize, usize)>,
}

impl Inner {
    fn push(&mut self, c: char, start: usize, end: usize) {
        let mut buf = [0; 4];
        for byte in c.encode_utf8(&mut buf).bytes() {
            self.text.push(byte);
            self.from.push((start, end));
        }
    }

    /// Read like any text, escapes included, with the original ranges.
    fn units(&self) -> Vec<Unit> {
        let mut units = decode(&self.text, Spelling::Plain);
        for unit in &mut units {
            (unit.start, unit.end) = (self.from[unit.start].0, self.from[unit.end - 1].1);
        }
        units
    }
}

/// UTF-16 shown byte by byte: one NUL after a character belongs to it.
pub(super) fn decode_nuls(bytes: &[u8]) -> Vec<Unit> {
    let mut inner = Inner::default();
    let mut at = 0;
    for chunk in bytes.utf8_chunks() {
        let bad = (!chunk.invalid().is_empty()).then_some((UNREADABLE, chunk.invalid().len()));
        for (c, len) in chunk.valid().chars().map(|c| (c, c.len_utf8())).chain(bad) {
            let end = at + len;
            // A NUL that follows a character was taken with it.
            let taken = c == '\0' && inner.from.last().is_some_and(|&(_, end)| end > at);
            if !taken {
                let nul = c != '\0' && bytes.get(end) == Some(&0);
                inner.push(c, at, end + usize::from(nul));
            }
            at = end;
        }
    }
    inner.units()
}

/// UTF-16 (little endian) text that begins at byte `from`.
pub(super) fn decode_utf16(bytes: &[u8], from: usize) -> Vec<Unit> {
    let words = bytes.get(from..).unwrap_or_default().chunks_exact(2).map(|w| u16::from_le_bytes([w[0], w[1]]));
    let mut inner = Inner::default();
    let mut at = from;
    for c in char::decode_utf16(words) {
        let (c, len) = c.map_or((UNREADABLE, 2), |c| (c, c.len_utf16() * 2));
        inner.push(c, at, at + len);
        at += len;
    }
    inner.units()
}
