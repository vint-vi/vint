//! The title's drives: engine paths (`G:\\…`) to host paths, through the one
//! resolver the application registers before the title runs.

use std::sync::OnceLock;

use enginehook_contract::refusal::{Refusal, Value, hex};

use super::{SEAM_READ, refuse_with};

const PATH_RESOLVER_UNSET: Refusal = Refusal::new("dstorage-path-resolver-unset");
const PATH_UNMAPPED: Refusal = Refusal::new("dstorage-path-unmapped");
/// A second, different resolver: the drive table has one owner.
const PATH_RESOLVER_TWICE: Refusal = Refusal::new("dstorage-path-resolver-twice");

/// Resolves an engine wide path (`G:\…`, `T:\…`) to a NUL-terminated host
/// path, or `None` for a path outside the title's drives.
pub type PathResolver = fn(&[u16]) -> Option<Vec<u16>>;

static RESOLVER: OnceLock<PathResolver> = OnceLock::new();

/// The host's virtual-drive table, registered once before the title runs.
/// Registering the same resolver again is a no-op; a different one stops by
/// name (never silently ignored).
pub fn set_path_resolver(resolver: PathResolver) {
    let held = *RESOLVER.get_or_init(|| resolver);
    if held as usize != resolver as usize {
        refuse_with(SEAM_READ, PATH_RESOLVER_TWICE, &[("held", hex(held as usize as u64)), ("asked", hex(resolver as usize as u64))]);
    }
}

/// The host path of the title's install root (`G:\\` through the resolver,
/// without NUL or trailing separator): archive identities are relative to it.
pub fn title_root() -> &'static [u16] {
    static ROOT: OnceLock<Vec<u16>> = OnceLock::new();
    ROOT.get_or_init(|| {
        let mut root = resolve_path(&[u16::from(b'G'), u16::from(b':'), 0x5C]);
        while root.last().is_some_and(|&u| u == 0 || u == 0x5C) {
            root.pop();
        }
        root
    })
}

pub(super) fn resolve_path(path: &[u16]) -> Vec<u16> {
    let shown = || String::from_utf16_lossy(path);
    let Some(resolver) = RESOLVER.get() else {
        refuse_with(SEAM_READ, PATH_RESOLVER_UNSET, &[("path", Value::Show(&shown())), ("path_units", Value::U(path.len() as u64))])
    };
    resolver(path).unwrap_or_else(|| {
        refuse_with(SEAM_READ, PATH_UNMAPPED, &[("path", Value::Show(&shown())), ("path_units", Value::U(path.len() as u64))])
    })
}
