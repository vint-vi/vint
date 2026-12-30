use super::*;

pub(super) fn root_wide(root: &Path) -> Vec<u16> {
    let root = if root.as_os_str().is_empty() {
        Path::new(".")
    } else {
        root
    };
    let root = std::path::absolute(root).unwrap_or_else(|_| root.to_owned());
    let mut wide: Vec<u16> = root.as_os_str().encode_wide().collect();
    while wide.len() > 3 && wide.last().is_some_and(|c| SEPARATORS.contains(c)) {
        wide.pop();
    }
    wide
}

pub(super) const SEPARATORS: [u16; 2] = [b'\\' as u16, b'/' as u16];
pub(super) const VERBATIM: [u16; 4] = [b'\\' as u16, b'\\' as u16, b'?' as u16, b'\\' as u16];

/// Past this length (under MAX_PATH, which counts the NUL and a file name) a
/// translated path switches to the `\\?\` form so deep folders keep working.
pub(super) const LONG: usize = 248;

/// Builds `\\?\root\tail` with `.`/`..` resolved by hand: the verbatim form
/// makes the OS skip its own normalisation, so a stray `..` would otherwise be
/// taken literally.
pub(super) fn verbatim(root: &[u16], tail: &[u16]) -> Vec<u16> {
    let backslash = u16::from(b'\\');
    let mut out = if root.starts_with(&VERBATIM) {
        root.to_vec()
    } else if let Some(unc) = root.strip_prefix(&[backslash; 2][..]) {
        let mut out = VERBATIM.to_vec();
        out.extend("UNC\\".encode_utf16());
        out.extend_from_slice(unc);
        out
    } else {
        [&VERBATIM[..], root].concat()
    };
    while out.last() == Some(&backslash) {
        out.pop();
    }
    let dot = u16::from(b'.');
    let mut parts: Vec<&[u16]> = Vec::new();
    for part in tail.split(|c| SEPARATORS.contains(c)) {
        match part {
            [] => {}
            [d] if *d == dot => {}
            [d, e] if [*d, *e] == [dot; 2] => drop(parts.pop()),
            _ => parts.push(part),
        }
    }
    for part in parts {
        out.push(backslash);
        out.extend_from_slice(part);
    }
    out
}

pub(super) fn clean_path(tail: &[u16]) -> Option<(Vec<&[u16]>, bool)> {
    let dot = u16::from(b'.');
    // Almost every title path has no "." or ".." part: say so without
    // building the part list.
    let has_dots = tail.split(|c| SEPARATORS.contains(c)).any(|part| {
        matches!(part, [d] if *d == dot) || matches!(part, [d, e] if [*d, *e] == [dot; 2])
    });
    if !has_dots {
        return None;
    }
    let mut parts: Vec<&[u16]> = Vec::new();
    let mut dotted = false;
    for part in tail.split(|c| SEPARATORS.contains(c)) {
        match part {
            [] => {}
            [d] if *d == dot => dotted = true,
            [d, e] if [*d, *e] == [dot; 2] => {
                dotted = true;
                parts.pop();
            }
            _ => parts.push(part),
        }
    }
    dotted.then_some((parts, tail.last().is_some_and(|c| SEPARATORS.contains(c))))
}

/// Rewrites `X:\rest` to the host path when `X` is a mounted virtual drive, with
/// a trailing NUL, or `None` to leave the path alone. `.` and `..` are resolved
/// here (never above the mounted root) because the title may use them freely
/// and the host would walk out of the mounted folder.
pub(crate) fn translate(path: &[u16]) -> Option<Vec<u16>> {
    let (prefix, rest) = match path.strip_prefix(&VERBATIM[..]) {
        Some(rest) => (&VERBATIM[..], rest),
        None => (&[][..], path),
    };
    let &[letter, colon, ..] = rest else {
        return None;
    };
    if colon != u16::from(b':') {
        return None;
    }
    let letter = u8::try_from(letter).ok().filter(u8::is_ascii_alphabetic)?;
    let letter = u16::from(letter.to_ascii_uppercase());
    let drives = drives();
    let (_, root) = drives.iter().find(|(l, _)| *l == letter)?;
    let tail = &rest[2..];
    if prefix.is_empty() && root.len() + tail.len() >= LONG {
        let mut out = verbatim(root, tail);
        out.push(0);
        return Some(out);
    }
    if let Some((parts, trailing)) = clean_path(tail) {
        let mut out = Vec::with_capacity(prefix.len() + root.len() + tail.len() + 2);
        out.extend_from_slice(prefix);
        out.extend_from_slice(root);
        for part in parts {
            out.push(b'\\'.into());
            out.extend_from_slice(part);
        }
        if trailing {
            out.push(b'\\'.into());
        }
        out.push(0);
        return Some(out);
    }
    let mut out = Vec::with_capacity(prefix.len() + root.len() + tail.len() + 2);
    out.extend_from_slice(prefix);
    out.extend_from_slice(root);
    if !tail.first().is_some_and(|c| SEPARATORS.contains(c)) {
        out.push(b'\\'.into());
    }
    let verbatim = !prefix.is_empty();
    out.extend(tail.iter().map(|&c| {
        if verbatim && c == u16::from(b'/') {
            b'\\'.into()
        } else {
            c
        }
    }));
    out.push(0);
    Some(out)
}

/// A title path argument and, when it names a virtual drive, its host form.
/// `ptr()` is what to hand to the host call.
pub(super) struct Wide(pub(super) *const u16, pub(super) Option<Vec<u16>>);

impl Wide {
    pub(super) fn ptr(&self) -> *const u16 {
        self.1.as_ref().map_or(self.0, |p| p.as_ptr())
    }

    pub(super) fn shown(&self) -> String {
        let ptr = self.ptr();
        if ptr.is_null() {
            return String::new();
        }
        unsafe {
            let len = (0..).take_while(|&i| *ptr.add(i) != 0).count();
            String::from_utf16_lossy(std::slice::from_raw_parts(ptr, len))
        }
    }
}

pub(super) fn wide(path: *const u16) -> Wide {
    if path.is_null() {
        return Wide(path, None);
    }
    let path_slice = unsafe {
        let len = (0..).take_while(|&i| *path.add(i) != 0).count();
        std::slice::from_raw_parts(path, len)
    };
    let host = translate(path_slice);
    trace(path_slice, host.as_deref());
    Wide(path, host)
}

pub(super) fn trace(path: &[u16], host: Option<&[u16]>) {
    tracing::debug!(
        path = %String::from_utf16_lossy(path),
        host = host.map(|h| String::from_utf16_lossy(&h[..h.len() - 1])),
        "title path"
    );
}

pub(super) fn narrow(path: *const c_char) -> Option<Vec<u16>> {
    if path.is_null() {
        return None;
    }
    let bytes = unsafe { CStr::from_ptr(path) }.to_bytes();
    match bytes.strip_prefix(br"\\?\").unwrap_or(bytes) {
        [letter, b':', ..] if letter.is_ascii_alphabetic() => {}
        _ => {
            tracing::debug!(path = %String::from_utf8_lossy(bytes), "title path");
            return None;
        }
    }
    let len = i32::try_from(bytes.len()).ok()?;
    // Short paths (nearly all) convert on the stack; only long ones allocate.
    let mut stack = [0u16; 260];
    let mut heap;
    let wide: &[u16] = unsafe {
        let n = MultiByteToWideChar(CP_ACP, 0, bytes.as_ptr(), len, std::ptr::null_mut(), 0);
        let n = usize::try_from(n).ok()?;
        let buffer: &mut [u16] = if n <= stack.len() {
            &mut stack[..n]
        } else {
            heap = vec![0u16; n];
            &mut heap
        };
        MultiByteToWideChar(CP_ACP, 0, bytes.as_ptr(), len, buffer.as_mut_ptr(), n as i32);
        buffer
    };
    let host = translate(wide);
    trace(wide, host.as_deref());
    host
}

pub(super) fn widen(mode: *const c_char) -> Vec<u16> {
    if mode.is_null() {
        return vec![0];
    }
    let bytes = unsafe { CStr::from_ptr(mode) }.to_bytes();
    bytes.iter().map(|&b| u16::from(b)).chain([0]).collect()
}
