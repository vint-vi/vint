//! The list of pipelines a release brings, for a player who has none yet.
//!
//! Without it the first preparation finds nothing to compile, and the first
//! session compiles all the title asks for while it loads and plays. The file is made
//! from the lists of our own runs ([`make`]) and lies beside the program. A
//! preparation adds it to the player's list once ([`take`]), before the shader
//! stage. From there its records are records like any other: the same walk, the
//! same refusals, the same progress.
//!
//! # What the file says
//!
//! Of each pipeline: the source keys of its shaders (BLAKE3 hashes,
//! [`crate::pipeline::stage::stage_key`]), its state as D3D12 numbers, and which
//! root signature it is made on; of each root signature our own parameters, as numbers
//! ([`roots`]). The player's own copy of the game has the shaders; one it lacks is
//! skipped by name, as ever.
//!
//! It holds no shader, translated or not, no bytes of the game, and nothing of
//! the PC the runs were made on: no name of a translated pipeline, no serialized blob,
//! no day, no driver, no card, no order in which anything was asked for. What is
//! not known to be so is refused by name when the file is made
//! ([`SEMANTIC_UNKNOWN`], [`ROOT_NOT_PLAIN`]).

use enginehook_contract::refusal::Refusal;

use super::list::Record;

mod format;
mod make;
mod roots;
pub(super) mod take;

pub use make::{Made, make, show};
pub use take::ShippedList;

/// An input element's semantic is not one of Microsoft's own names: it could be a
/// word of the title's.
const SEMANTIC_UNKNOWN: Refusal = Refusal::new("shipped-list-semantic-unknown");
/// A root signature is not wholly said by its parameters' numbers.
const ROOT_NOT_PLAIN: Refusal = Refusal::new("shipped-list-root-not-plain");
/// A pipeline names a root signature its list does not hold.
const ROOT_MISSING: Refusal = Refusal::new("shipped-list-root-missing");
/// The lists were recorded on cards the translator is told different things of.
const OTHER_DEVICE: Refusal = Refusal::new("shipped-list-other-device");
/// No finished preparation of this build made anything of the list: what is left
/// over from old translations and trials cannot be told from the rest.
const NOT_PREPARED: Refusal = Refusal::new("shipped-list-not-prepared");
/// The file could not be packed.
const NOT_PACKED: Refusal = Refusal::new("shipped-list-not-packed");
/// The file is not a list of this program version's form.
const OTHER_FORM: Refusal = Refusal::new("shipped-list-format");
/// The file is damaged.
const DAMAGED: Refusal = Refusal::new("shipped-list-damaged");

/// The BLAKE3 of a build of the title's executable.
pub type Title = [u8; 32];

/// One pipeline of the file.
#[derive(Clone, Debug)]
struct Entry {
    /// Under source keys, without a name.
    record: Record,
    /// A variant that a draw of our runs asked for.
    drawn: bool,
}

/// What the file says.
struct Contents {
    title: Title,
    /// The root signatures the entries are made on ([`Record::Root`]), serialized here.
    roots: Vec<Record>,
    entries: Vec<Entry>,
}

#[cfg(test)]
#[path = "shipped/tests/mod.rs"]
mod tests;
