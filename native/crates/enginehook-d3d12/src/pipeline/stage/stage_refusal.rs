//! Stored refusals: a program the translator refuses is kept in the stage
//! store under its stage key, so a later boot's precompile counts it as
//! present-refused instead of translating it again.
//!
//! A refusal entry (kind [`KIND_REFUSAL`]) is never a stage: the title's
//! create that reaches the key stops with the same name and the same reason it
//! would have got from the translator. The entry is `[name]\0[reason]`, UTF-8.

use std::collections::HashMap;
use std::sync::{Mutex, OnceLock, PoisonError};

use super::translator::Stopped;

/// The kind of a refusal's row in the store.
pub(in crate::pipeline) const KIND_REFUSAL: u8 = 3;

pub(in crate::pipeline) fn encode(error: &Stopped) -> Vec<u8> {
    [error.name.as_bytes(), &[0], error.why.as_bytes()].concat()
}

pub(in crate::pipeline) fn decode(bytes: &[u8]) -> Option<Stopped> {
    let (name, why) = std::str::from_utf8(bytes).ok()?.split_once('\0')?;
    (!name.is_empty()).then(|| Stopped { name: intern(name), why: why.into() })
}

/// A refusal name as `&'static str`. The translator's names are a small fixed
/// set, so the table (and the leaked strings behind it) stays that small.
fn intern(name: &str) -> &'static str {
    static NAMES: OnceLock<Mutex<HashMap<String, &'static str>>> = OnceLock::new();
    let mut names = NAMES.get_or_init(Mutex::default).lock().unwrap_or_else(PoisonError::into_inner);
    if let Some(&known) = names.get(name) {
        return known;
    }
    let leaked: &'static str = Box::leak(name.to_owned().into_boxed_str());
    names.insert(name.to_owned(), leaked);
    leaked
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_refusal_comes_back_with_its_reason() {
        for why in ["", "no rule for this line", "a\0b"] {
            let error = Stopped { name: "shader-read-unsupported", why: why.into() };
            assert_eq!(decode(&encode(&error)), Some(error));
        }
        assert!(decode(b"no end").is_none());
        assert!(decode(b"\0no name").is_none());
    }
}
