//! The source text the caches' code identities hash: a Rust file without
//! what no program depends on (comments, layout). A comment or indentation
//! edit then keeps the converted data that the code's identity guards.
//!
//! Included by path in the build scripts of `enginehook-d3d12` and
//! `enginehook-shader-tuning`, and in this crate's tests
//! (`src/build_strip_tests.rs`).

/// `source` without comments and with every run of whitespace (a comment
/// counts as whitespace) as one space. String, raw string, byte string, C
/// string and char literals are kept as they are; only `\r\n` is `\n`
/// everywhere, as rustc reads it (a checkout's line endings are not code).
pub fn strip(source: &str) -> String {
    let text = source.replace("\r\n", "\n");
    let mut out = String::with_capacity(text.len());
    let mut rest = text.as_str();
    let mut gap = false;
    while !rest.is_empty() {
        let blank = blank_len(rest);
        if blank > 0 {
            gap = true;
            rest = &rest[blank..];
            continue;
        }
        if gap && !out.is_empty() {
            out.push(' ');
        }
        gap = false;
        let (token, after) = rest.split_at(token_len(rest));
        out.push_str(token);
        rest = after;
    }
    out
}

/// Compiled only in the standard flavour (no `amd`).
const STANDARD_ONLY: &str = "#[cfg(not(feature = \"amd\"))]";
/// Compiled only in the `amd` flavour.
const AGS_ONLY: &str = "#[cfg(feature = \"amd\")]";

/// `source` as the `amd` flavour compiles it: what [`STANDARD_ONLY`]
/// marks is not there, and [`AGS_ONLY`] is no condition, so the mark goes and
/// its code stays. The caches' identities of that flavour then depend on the
/// code it holds, and an edit of the standard flavour alone keeps its
/// converted data. Any other spelling of a condition stays in the text.
///
/// # Panics
/// When a [`STANDARD_ONLY`] mark is on anything but a statement, a match arm
/// or an item that ends with `;` or `,` ([`marked_len`]): the build stops
/// rather than leave code out of an identity by a wrong guess.
pub fn amd_ags_form(source: &str) -> String {
    without(source, STANDARD_ONLY, Some(AGS_ONLY))
}

/// `source` without the code marked `gone`, and without the marks `kept`.
fn without(source: &str, gone: &str, kept: Option<&str>) -> String {
    let text = source.replace("\r\n", "\n");
    let mut out = String::with_capacity(text.len());
    let mut rest = text.as_str();
    while !rest.is_empty() {
        if let Some(after) = kept.and_then(|mark| rest.strip_prefix(mark)) {
            rest = after;
        } else if let Some(after) = rest.strip_prefix(gone) {
            rest = &after[marked_len(after)..];
        } else {
            let (piece, after) = rest.split_at(piece_len(rest));
            out.push_str(piece);
            rest = after;
        }
    }
    out
}

/// The length of the blank or token `text` starts with.
fn piece_len(text: &str) -> usize {
    match blank_len(text) {
        0 => token_len(text),
        blank => blank,
    }
}

/// The length of the marked code `text` starts with, through the `;` or `,`
/// that ends it outside every bracket. A block that closes there must be
/// followed by that end, by `else` or by a method call: a marked `fn` or an
/// arm without its comma would otherwise take the code after it along.
fn marked_len(text: &str) -> usize {
    let (mut at, mut depth, mut closed) = (0, 0usize, false);
    while at < text.len() {
        let len = piece_len(&text[at..]);
        let piece = &text[at..at + len];
        at += len;
        if blank_len(piece) > 0 {
            continue;
        }
        let ends = depth == 0 && matches!(piece, ";" | ",");
        assert!(!closed || ends || matches!(piece, "else" | "."), "amd-mark-shape: a flavour mark on code without its own `;` or `,`");
        closed = false;
        match piece {
            _ if ends => return at,
            "(" | "[" | "{" => depth += 1,
            ")" | "]" | "}" => {
                depth = depth.checked_sub(1).expect("amd-mark-shape: a flavour mark that ends with its block");
                closed = depth == 0 && piece == "}";
            }
            _ => {}
        }
    }
    panic!("amd-mark-shape: a flavour mark without an end");
}

/// The bytes of whitespace or of one comment `text` starts with (0: none).
fn blank_len(text: &str) -> usize {
    if text.starts_with("//") {
        return text.find('\n').unwrap_or(text.len());
    }
    if text.starts_with("/*") {
        return block_comment_len(text);
    }
    text.len() - text.trim_start().len()
}

/// The length of the nested block comment `text` starts with.
fn block_comment_len(text: &str) -> usize {
    let bytes = text.as_bytes();
    let (mut depth, mut at) = (0usize, 0usize);
    while at < bytes.len() {
        if bytes[at..].starts_with(b"/*") {
            depth += 1;
            at += 2;
        } else if bytes[at..].starts_with(b"*/") {
            depth -= 1;
            at += 2;
            if depth == 0 {
                return at;
            }
        } else {
            at += 1;
        }
    }
    text.len()
}

/// The length of the piece of code `text` starts with: a whole literal, a
/// whole word (so an `r` that ends a name never opens a raw string), or one
/// character.
fn token_len(text: &str) -> usize {
    let word = text.find(|c: char| !(c.is_alphanumeric() || c == '_')).unwrap_or(text.len());
    if word > 0 {
        if matches!(&text[..word], "r" | "br" | "cr") {
            if let Some(len) = raw_string_len(&text[word..]) {
                return word + len;
            }
        }
        return word;
    }
    if text.starts_with('"') {
        return quoted_len(text, b'"');
    }
    if let Some(inner) = text.strip_prefix('\'') {
        let mut chars = inner.chars();
        return match (chars.next(), chars.next()) {
            (Some('\\'), _) => quoted_len(text, b'\''),
            (Some(c), Some('\'')) => 2 + c.len_utf8(),
            // A lifetime or a loop label.
            _ => 1,
        };
    }
    text.chars().next().map_or(0, char::len_utf8)
}

/// The length of the literal between two `quote`s, escapes skipped.
fn quoted_len(text: &str, quote: u8) -> usize {
    let bytes = text.as_bytes();
    let mut at = 1;
    while at < bytes.len() {
        match bytes[at] {
            b'\\' => at += 2,
            b if b == quote => return at + 1,
            _ => at += 1,
        }
    }
    text.len()
}

/// The length of `#*"..."#*` (what follows a raw string's `r`), or `None`
/// for a raw identifier.
fn raw_string_len(text: &str) -> Option<usize> {
    let hashes = text.len() - text.trim_start_matches('#').len();
    let body = text[hashes..].strip_prefix('"')?;
    let close = format!("\"{}", "#".repeat(hashes));
    Some(body.find(&close).map_or(text.len(), |end| hashes + 1 + end + close.len()))
}

/// The FNV-1a pair the identities are printed from.
pub const FNV_START: [u64; 2] = [0xcbf2_9ce4_8422_2325, 0x8422_2325_cbf2_9ce4];

pub fn fnv(state: &mut [u64; 2], bytes: &[u8]) {
    for &b in bytes {
        for (i, s) in state.iter_mut().enumerate() {
            *s ^= u64::from(b) ^ (i as u64 * 0x9e);
            *s = s.wrapping_mul(0x0000_0100_0000_01b3);
        }
    }
}

/// Adds the source file `name` to `state`: its name, its stripped length and
/// its stripped text.
pub fn add_source(state: &mut [u64; 2], name: &str, source: &str) {
    let code = strip(source);
    fnv(state, name.as_bytes());
    fnv(state, &(code.len() as u64).to_le_bytes());
    fnv(state, code.as_bytes());
}
