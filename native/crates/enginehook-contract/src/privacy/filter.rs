//! The matcher: known folders and names, and the shapes of personal data that
//! need no list (a profile folder, an address, a device path).

use std::borrow::Cow;

use super::units::{SLASH, Spelling, UNREADABLE, Unit, decode, decode_nuls, decode_utf16};
use super::words::ordinary;
use super::{DEVICE, ID, IP, Known, MAC, MAIL, PATH, PC, USER};

/// What [`Known`] says, prepared for matching. Pure: no global state.
pub struct Filter {
    /// Folders, longest first.
    roots: Vec<(Vec<char>, &'static str)>,
    /// Names replaced wherever they stand as a whole word, longest first.
    names: Vec<(Vec<char>, &'static str)>,
    /// Names that are ordinary words: replaced only where the text says it is
    /// a name.
    ordinary: Vec<(Vec<char>, &'static str)>,
}

/// A replacement for the units up to `end`; the rest of a path follows it.
struct Found {
    end: usize,
    text: Cow<'static, str>,
}

impl Found {
    fn new(end: usize, text: &'static str) -> Option<Self> {
        Some(Self { end, text: Cow::Borrowed(text) })
    }
}

fn units_of(text: &str) -> Vec<char> {
    decode(text.as_bytes(), Spelling::Plain).iter().map(|u| u.c).collect()
}

/// The folder's characters without `\\?\` and without a last slash.
fn root_of(folder: &str) -> Vec<char> {
    let mut root = units_of(folder);
    if root.starts_with(&['/', '?', '/']) {
        root.drain(..3);
        if root.starts_with(&['u', 'n', 'c', '/']) {
            root.drain(..3);
        }
    }
    while root.last() == Some(&SLASH) {
        root.pop();
    }
    root
}

/// The 8.3 names Windows makes from `name`: `PETERS~1` to `~4`.
fn short_names(name: &str) -> Vec<String> {
    let upper: String = name.chars().filter(|c| !matches!(c, ' ' | '.')).flat_map(char::to_uppercase).collect();
    let stem: String = upper.chars().take(6).collect();
    if stem.chars().count() < 2 || (!name.contains([' ', '.']) && upper.chars().count() <= 8) {
        return Vec::new();
    }
    (1..=4).map(|n| format!("{stem}~{n}")).collect()
}

/// The words inside a name that tell it by themselves (`Peter`, `Smith`).
fn parts(name: &str, least: usize) -> impl Iterator<Item = &str> {
    name.split([' ', '.', '_', '-', '@']).filter(move |part| {
        part.chars().count() >= least && part.chars().all(char::is_alphabetic)
    })
}

fn word(c: char) -> bool {
    c.is_alphanumeric() && c != UNREADABLE
}

/// Scripts written without spaces between words.
fn unspaced(c: char) -> bool {
    ('\u{2e80}'..='\u{ffef}').contains(&c) || c >= '\u{20000}'
}

/// A character no path goes past.
fn ends_path(c: char) -> bool {
    matches!(c, '"' | '<' | '>' | '|' | '*' | '?' | ':' | '`') || c.is_control()
}

fn ends_word(c: char) -> bool {
    ends_path(c) || c.is_whitespace() || matches!(c, ',' | ';' | ')' | ']' | '}' | '\'')
}

/// `needle` at unit `at`: the unit after it. An unreadable unit stands for a
/// run of the needle's non-ASCII characters.
fn matches(units: &[Unit], at: usize, needle: &[char]) -> Option<usize> {
    let (mut at, mut n) = (at, 0);
    while n < needle.len() {
        let unit = units.get(at)?;
        if unit.c == needle[n] {
            n += 1;
        } else if unit.c == UNREADABLE && !needle[n].is_ascii() {
            while n < needle.len() && !needle[n].is_ascii() {
                n += 1;
            }
        } else {
            return None;
        }
        at += 1;
    }
    Some(at)
}

fn is(units: &[Unit], at: usize, text: &str) -> Option<usize> {
    let mut end = at;
    for c in text.chars() {
        if units.get(end)?.c != c {
            return None;
        }
        end += 1;
    }
    Some(end)
}

fn at(units: &[Unit], i: usize) -> char {
    units.get(i).map_or('\n', |u| u.c)
}

/// Folders of a source tree or of a program's data: the path below them says
/// where, not who.
const KEPT: [&str; 5] = ["/crates/", "/apps/enginehook/", "/registry/src/", "/library/", "/appdata/"];

/// The path from unit `from` (just after a drive, a share or a profile): its
/// folders are dropped, its file name stays. The unit where the kept part
/// begins, and whether a slash belongs before it.
fn last_part(units: &[Unit], from: usize, quoted: bool) -> (usize, bool) {
    let (mut last, mut kept) = (None, None);
    let mut i = from;
    while i < units.len() && !ends_path(units[i].c) {
        if units[i].c == SLASH {
            last = Some(i);
            if kept.is_none() && KEPT.iter().any(|k| is(units, i, k).is_some()) {
                kept = Some(i);
            }
        }
        i += 1;
    }
    if let Some(kept) = kept {
        return (kept + 1, true);
    }
    let name = last.map_or(from, |last| last + 1);
    let mut end = name;
    while end < units.len() && !(ends_path(units[end].c) || (!quoted && ends_word(units[end].c))) {
        end += 1;
    }
    let text: String = units[name..end].iter().map(|u| u.c).collect();
    let file = text.trim_end_matches('.').rsplit_once('.').is_some_and(|(stem, kind)| {
        !stem.is_empty() && (1..=8).contains(&kind.len()) && kind.bytes().all(|b| b.is_ascii_alphanumeric())
    });
    if file { (name, true) } else { (end, false) }
}

/// The end of a profile folder's name that begins at `from`. With nothing
/// after it, a name with spaces is whole only inside quotes.
fn profile_end(units: &[Unit], from: usize, quoted: bool) -> Option<usize> {
    let stop = (from..units.len()).find(|&i| units[i].c == SLASH || ends_path(units[i].c)).unwrap_or(units.len());
    let end = if quoted || at(units, stop) == SLASH {
        stop
    } else {
        (from..stop).find(|&i| ends_word(units[i].c)).unwrap_or(stop)
    };
    (end > from).then_some(end)
}

fn joined(token: &'static str, (end, slash): (usize, bool)) -> Option<Found> {
    Some(Found { end, text: if slash { format!("{token}/").into() } else { token.into() } })
}

/// The part of a path below a profile folder that ends at `end`.
fn below_profile(units: &[Unit], end: usize, quoted: bool) -> Option<Found> {
    if at(units, end) != SLASH || is(units, end, "/appdata").is_some() {
        return Found::new(end, USER);
    }
    joined(USER, last_part(units, end + 1, quoted))
}

impl Filter {
    pub fn new(known: &Known) -> Self {
        let mut roots: Vec<(Vec<char>, &'static str)> = Vec::new();
        for (folder, token) in &known.roots {
            let root = root_of(folder);
            // A bare drive names no one; the drive rule covers what is on it.
            if root.contains(&SLASH) && root.len() > 3 && !roots.iter().any(|(r, _)| *r == root) {
                roots.push((root, token));
            }
        }
        let (mut names, mut plain) = (Vec::new(), Vec::new());
        let mut name = |text: &str, token: &'static str| {
            let chars = units_of(text);
            let lower: String = chars.iter().collect();
            let list = if ordinary(&lower) { &mut plain } else { &mut names };
            if !chars.is_empty() && !list.iter().any(|(n, _)| *n == chars) {
                list.push((chars, token));
            }
        };
        for user in &known.users {
            name(user, USER);
            for short in short_names(user) {
                name(&short, USER);
            }
            for part in parts(user, 3).filter(|part| !ordinary(&part.to_lowercase())) {
                name(part, USER);
            }
        }
        for computer in &known.computers {
            name(computer, PC);
            for part in parts(computer, 4).filter(|part| !ordinary(&part.to_lowercase())) {
                name(part, PC);
            }
        }
        roots.sort_by_key(|(r, _)| std::cmp::Reverse(r.len()));
        names.sort_by_key(|(n, _)| std::cmp::Reverse(n.len()));
        plain.sort_by_key(|(n, _)| std::cmp::Reverse(n.len()));
        Self { roots, names, ordinary: plain }
    }

    /// `text` without personal data; borrowed when nothing was found.
    pub fn scrub<'t>(&self, text: &'t [u8]) -> Cow<'t, [u8]> {
        let mut out = Cow::Borrowed(text);
        let pass = |out: &mut Cow<'t, [u8]>, units: Vec<Unit>, wide: bool| {
            if let Some(changed) = self.rewrite(out, &units, wide) {
                *out = Cow::Owned(changed);
            }
        };
        let units = decode(&out, Spelling::Plain);
        pass(&mut out, units, false);
        if out.windows(2).any(|w| w[0] == b'\\' && matches!(w[1], b'u' | b'x')) {
            let units = decode(&out, Spelling::Escapes);
            pass(&mut out, units, false);
        }
        if out.contains(&0) {
            let units = decode_nuls(&out);
            pass(&mut out, units, false);
        }
        if out.iter().any(|&b| b < 0x20 && !matches!(b, b'\n' | b'\r' | b'\t' | 0x1b)) {
            for from in [0, 1] {
                let units = decode_utf16(&out, from);
                pass(&mut out, units, true);
            }
        }
        out
    }

    fn rewrite(&self, bytes: &[u8], units: &[Unit], wide: bool) -> Option<Vec<u8>> {
        let mail = units.iter().any(|u| u.c == '@');
        let mut out = Vec::new();
        let mut copied = 0;
        let mut put = |from: usize, to: usize, text: &str| {
            out.extend_from_slice(&bytes[copied..units[from].start]);
            out.extend_from_slice(text.as_bytes());
            copied = units[to - 1].end;
        };
        // Inside a path whose root was replaced: its slashes are written `/`.
        let mut path = false;
        let mut i = 0;
        while i < units.len() {
            let c = units[i].c;
            // Next to UTF-16 text, other bytes read as rare characters.
            let fresh = i == 0 || !word(units[i - 1].c) || (wide && unspaced(units[i - 1].c));
            if path && (ends_path(c) || c.is_whitespace()) {
                path = false;
            }
            if !path && let Some(found) = self.path(units, i, fresh) {
                put(i, found.end, &found.text);
                i = found.end;
                path = true;
                continue;
            }
            if path && c == SLASH {
                let user = is(units, i, "/users/").and_then(|from| profile_end(units, from, false));
                let (end, text) = user.map_or((i + 1, "/"), |end| (end, "/users/<user>"));
                put(i, end, text);
                i = end;
                continue;
            }
            // Before the names: an address holds one.
            if mail && fresh && let Some((end, token)) = address_mail(units, i) {
                put(i, end, token);
                i = end;
                continue;
            }
            if let Some((end, token)) = self.name(units, i, fresh, wide) {
                put(i, end, token);
                i = end;
                continue;
            }
            if fresh && let Some((end, token)) = shape(units, i) {
                put(i, end, token);
                i = end;
                continue;
            }
            i += 1;
        }
        if copied == 0 {
            return None;
        }
        out.extend_from_slice(&bytes[copied..]);
        Some(out)
    }

    /// A path that begins at `i`.
    fn path(&self, units: &[Unit], i: usize, fresh: bool) -> Option<Found> {
        if !fresh && units[i].c != SLASH {
            return None;
        }
        let quoted = i > 0 && units[i - 1].c == '"';
        let mut s = i;
        let long = units[i].end - units[i].start >= 2;
        // `\\?\C:\..`, `\??\C:\..`, `\\.\C:\..`.
        for lead in ["/?/", "/??/", "/./"] {
            if units[i].c == SLASH && (long || lead == "/??/") && let Some(end) = is(units, i, lead) {
                s = end;
            }
        }
        if s > i && let Some(end) = is(units, s, "unc/") {
            s = end - 1;
        }
        if s > i || fresh {
            for (root, token) in &self.roots {
                if let Some(end) = matches(units, s, root) {
                    let next = at(units, end);
                    let longer = word(next) || matches!(next, '-' | '_') || (next == '.' && word(at(units, end + 1)));
                    if !longer {
                        return if *token == USER || *token == PATH {
                            if *token == USER {
                                below_profile(units, end, quoted)
                            } else if next == SLASH {
                                joined(PATH, last_part(units, end + 1, quoted))
                            } else {
                                Found::new(end, PATH)
                            }
                        } else {
                            Found::new(end, token)
                        };
                    }
                }
            }
            if at(units, s).is_ascii_alphabetic()
                && at(units, s + 1) == ':'
                && at(units, s + 2) == SLASH
                && !ends_word(at(units, s + 3))
            {
                if let Some(end) = is(units, s + 2, "/users/").and_then(|from| profile_end(units, from, quoted)) {
                    return below_profile(units, end, quoted);
                }
                return joined(PATH, last_part(units, s + 3, quoted));
            }
        }
        if units[i].c != SLASH {
            return None;
        }
        // The same folder below `/c`, `/mnt/c`, no drive at all, or `/home`.
        let mounted = is(units, i, "/mnt/").map_or(i, |end| end - 1);
        let drive = at(units, mounted + 1).is_ascii_alphabetic() && at(units, mounted + 2) == SLASH;
        let from = if drive { mounted + 2 } else { i };
        let from = is(units, from, "/users/").or_else(|| if fresh { is(units, i, "/home/") } else { None });
        if let Some(end) = from.and_then(|from| profile_end(units, from, quoted)) {
            return below_profile(units, end, quoted);
        }
        // `\\server\share\..` (`\\\\server\\share` when escaped).
        let raw = |u: &Unit| u.end - u.start;
        // After a colon it is a URL's host, no share.
        let share = s > i || (fresh && long && (i == 0 || units[i - 1].c != ':'));
        if share && at(units, s) == SLASH && word(at(units, s + 1)) {
            let end = (s + 1..units.len()).find(|&k| units[k].c == SLASH || ends_word(units[k].c))?;
            if units[end].c == SLASH && (s > i || raw(&units[i]) >= 2 * raw(&units[end])) && word(at(units, end + 1)) {
                return joined(PATH, last_part(units, end + 1, quoted));
            }
        }
        None
    }

    /// A known name at `i`, as a whole word.
    fn name(&self, units: &[Unit], i: usize, fresh: bool, wide: bool) -> Option<(usize, &'static str)> {
        let ends = |end: usize| {
            let next = at(units, end);
            !word(next) || (wide && unspaced(next))
        };
        for (name, token) in &self.names {
            if (fresh || unspaced(name[0]))
                && let Some(end) = matches(units, i, name)
                && (ends(end) || name.last().is_some_and(|&c| unspaced(c)))
            {
                return Some((end, token));
            }
        }
        if !fresh {
            return None;
        }
        self.ordinary.iter().find_map(|(name, token)| {
            let end = matches(units, i, name)?;
            let said = at(units, end) == '@' || named(units, i);
            (ends(end) && said).then_some((end, *token))
        })
    }
}

/// Whether the text before `i` says a name follows (`user=`, `Computer: `).
fn named(units: &[Unit], i: usize) -> bool {
    let mut k = i;
    let mut says = false;
    while k > 0 && i - k < 5 && matches!(units[k - 1].c, ' ' | '=' | ':' | '"' | '\'') {
        says |= matches!(units[k - 1].c, '=' | ':');
        k -= 1;
    }
    let before: String = units[k.saturating_sub(12)..k].iter().map(|u| u.c).collect();
    says && ["user", "username", "user name", "login", "computer", "computername", "host", "hostname", "userdomain"]
        .iter()
        .any(|word| before.ends_with(word))
}

/// Personal data told by its shape alone, at the start of a word.
fn shape(units: &[Unit], i: usize) -> Option<(usize, &'static str)> {
    let c = units[i].c;
    if !(c.is_ascii_alphanumeric() || c == ':') {
        return None;
    }
    device(units, i)
        .or_else(|| account(units, i))
        .or_else(|| mac(units, i))
        .or_else(|| address4(units, i))
        .or_else(|| address6(units, i))
}

fn run(units: &[Unit], from: usize, take: impl Fn(char) -> bool) -> usize {
    (from..units.len()).find(|&k| !take(units[k].c)).unwrap_or(units.len())
}

fn text(units: &[Unit], from: usize, to: usize) -> String {
    units[from..to].iter().map(|u| u.c).collect()
}

/// A device's system name: `hid#vid_054c&pid_0ce6#8&1a2b..#{..}`.
fn device(units: &[Unit], i: usize) -> Option<(usize, &'static str)> {
    let named = ["hid", "usb", "bthenum", "bthledevice", "bthle", "bthhfenum", "swd", "root", "display"].iter().any(|bus| {
        is(units, i, bus).is_some_and(|end| {
            at(units, end) == '#'
                || (at(units, end) == SLASH && ["vid", "{", "dev_"].iter().any(|id| is(units, end + 1, id).is_some()))
        })
    });
    named.then(|| (run(units, i, |c| !c.is_whitespace() && !matches!(c, '"' | '\'' | ',' | ')') && !c.is_control()), DEVICE))
}

/// A Windows account (`S-1-5-21-..`) or an Xbox user id.
fn account(units: &[Unit], i: usize) -> Option<(usize, &'static str)> {
    if is(units, i, "s-1-5-21-").is_some() || is(units, i, "s-1-12-1-").is_some() {
        return Some((run(units, i + 1, |c| c.is_ascii_digit() || c == '-'), ID));
    }
    let end = run(units, i, |c| c.is_ascii_digit());
    let id = end - i == 16 && ["2533", "2535"].iter().any(|lead| is(units, i, lead).is_some());
    (id && !word(at(units, end))).then_some((end, ID))
}

fn mac(units: &[Unit], i: usize) -> Option<(usize, &'static str)> {
    let mark = at(units, i + 2);
    let free = i == 0 || units[i - 1].c != mark;
    if !matches!(mark, ':' | '-') || !free {
        return None;
    }
    let digits = |k: usize| at(units, k).is_ascii_hexdigit() && at(units, k + 1).is_ascii_hexdigit();
    let whole = (0..6).all(|n| digits(i + 3 * n) && (n == 5 || at(units, i + 3 * n + 2) == mark));
    let end = i + 17;
    (whole && !word(at(units, end)) && at(units, end) != mark).then_some((end, MAC))
}

fn address4(units: &[Unit], i: usize) -> Option<(usize, &'static str)> {
    if !units[i].c.is_ascii_digit() || (i > 0 && units[i - 1].c == '.') {
        return None;
    }
    let mut end = run(units, i, |c| c.is_ascii_digit() || c == '.');
    while end > i && units[end - 1].c == '.' {
        end -= 1;
    }
    // Most numbers of a report end here, before a string is made.
    if units[i..end].iter().filter(|u| u.c == '.').count() != 3 {
        return None;
    }
    let ip: std::net::Ipv4Addr = text(units, i, end).parse().ok()?;
    if word(at(units, end)) || ip.is_loopback() || ip.is_unspecified() || ip.is_broadcast() {
        return None;
    }
    let before = text(units, i.saturating_sub(12), i);
    let version = before.trim_end_matches([' ', '=', ':', '"']).ends_with("version");
    (!version).then_some((end, IP))
}

fn address6(units: &[Unit], i: usize) -> Option<(usize, &'static str)> {
    if i > 0 && units[i - 1].c == ':' {
        return None;
    }
    let hex = |c: char| c.is_ascii_hexdigit() || c == ':';
    let mut end = run(units, i, |c| hex(c) || c == '.');
    let open = |end: usize| end >= i + 2 && units[end - 2..end].iter().all(|u| u.c == ':');
    while end > i && matches!(units[end - 1].c, '.' | ':') && !open(end) {
        end -= 1;
    }
    if word(at(units, end)) || units[i..end].iter().filter(|u| u.c == ':').count() < 2 {
        return None;
    }
    let shown = text(units, i, end);
    let ip: std::net::Ipv6Addr = shown.parse().ok()?;
    // `add::bad` is a module path, not an address.
    let module = !shown.contains(|c: char| c.is_ascii_digit());
    if module || ip.is_loopback() || ip.is_unspecified() {
        return None;
    }
    // The interface index names nothing, but it belongs to the address.
    let zone = if at(units, end) == '%' { run(units, end + 1, |c| c.is_ascii_alphanumeric()) } else { end };
    Some((zone, IP))
}

fn address_mail(units: &[Unit], i: usize) -> Option<(usize, &'static str)> {
    let name = run(units, i, |c| c.is_alphanumeric() || matches!(c, '.' | '_' | '+' | '-' | '%'));
    if at(units, name) != '@' {
        return None;
    }
    let end = run(units, name + 1, |c| c.is_alphanumeric() || matches!(c, '.' | '-'));
    let host = text(units, name + 1, end);
    let host = host.trim_end_matches('.');
    let (domain, kind) = host.rsplit_once('.')?;
    let real = !domain.is_empty() && kind.len() >= 2 && kind.chars().all(char::is_alphabetic) && kind != "dll";
    real.then(|| (name + 1 + host.chars().count(), MAIL))
}
