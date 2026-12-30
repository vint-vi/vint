//! Console shader programs to a clean program, and that to HLSL or DXIL.
//!
//! `read` knows the console, `clean` is the program as data, `improve` makes a clean program better, `write` knows
//! where it goes. They meet in `clean` only; `pass` runs their passes, and `edit`, `rules`, `range`, `functions`,
//! `numbers`, `uniform` and `uses` are tools on a clean program that any of them may use.
//!
//! The library is a function of its arguments: it opens no file, starts no
//! thread, keeps nothing between two calls and prints nothing.

#![forbid(unsafe_code)]

// The files that unit tests share with the tool and with `tests/` name the
// crate as an outsider does.
#[cfg(test)]
extern crate self as enginehook_decompiler;

#[cfg(test)]
#[path = "../tests/common/build.rs"]
mod build;
pub mod clean;
#[cfg(test)]
#[path = "../tests/common/compute.rs"]
mod compute;
pub mod constants;
#[cfg(test)]
#[path = "../tests/common/culling.rs"]
mod culling;
mod bits_read;
mod dead;
pub mod edit;
pub mod engine;
pub mod effects;
mod functions;
#[cfg(test)]
#[allow(dead_code, reason = "shared with the tests that run it")]
#[path = "../tests/common/queries.rs"]
mod queries;
#[cfg(test)]
mod form_tests;
#[cfg(test)]
#[path = "../tests/common/groups.rs"]
mod groups;
#[cfg(test)]
#[path = "../tests/common/halves.rs"]
mod halves;
mod hash;
pub mod improve;
mod live;
mod numbers;
pub mod pass;
pub mod range;
pub mod read;
mod rules;
pub mod savings;
#[cfg(test)]
#[allow(dead_code, reason = "shared with the tests that draw")]
#[path = "../tests/common/run.rs"]
mod run;
#[cfg(test)]
#[path = "../tests/common/swizzles.rs"]
mod swizzles;
#[cfg(test)]
#[path = "../tests/common/tables.rs"]
mod tables;
mod together;
mod uniform;
mod uses;
pub mod write;

/// Why a container has no DXIL.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum Refused {
    #[error("not read: {0}")]
    Read(#[from] read::Refused),
    #[error(transparent)]
    Broken(#[from] pass::Broken),
    #[error("not written: {0}")]
    Write(#[from] write::dxil::Refused),
}
