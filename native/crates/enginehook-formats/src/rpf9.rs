//! The title's RPF9 archives read without the title: table-of-contents
//! decryption ([`cipher`]), layout and rows ([`toc`]) and the piece walk
//! ([`walk`]).
//! Every title table (cipher tables, keys) is input ([`cipher::KeyMaterial`]).

use std::fmt;

pub mod cipher;
pub mod toc;
pub mod walk;

/// A named refusal (the adapter stops or counts by this name).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Error(pub &'static str);

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "RPF9: {}", self.0)
    }
}

impl std::error::Error for Error {}

#[cfg(test)]
#[path = "rpf9/tests.rs"]
mod tests;
