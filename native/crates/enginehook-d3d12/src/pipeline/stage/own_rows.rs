//! The programs whose stage depends on more than their container and the
//! translator: those that [`enginehook_shader_tuning`] has a row for.
//!
//! A row changes its own programs and no other. So its code is not in the
//! store's identity ([`super::super::prepare::disk::stage_identity`]), where a change of it would
//! leave every stage behind: it is in the name of its programs' entries, as their
//! *version* ([`version`]). A changed row gives its programs other names, finds
//! nothing there and translates them again. The entries under the earlier names
//! stay, and a build with the earlier row finds them. A tuning that the settings
//! turn off ([`super::savings::tuning`]) is no row of its programs: they have the
//! names of programs without one, and turning it on moves theirs alone.
//!
//! The name has to say so wherever a stage is looked up, and the pre-create list
//! knows a stage by its source key alone. The tuning crate therefore gives the
//! BLAKE3 of each container beside its digest, and the table here holds the
//! version of every source key those containers have. A row whose container is not
//! given, or another one's, would leave its programs under the name of a program
//! without a row, where an older build may have put another stage: [`proven`]
//! refuses such a program by name with its container in hand, before the store is
//! asked, and the precompile then ends the start.

use std::collections::HashMap;
use std::sync::LazyLock;

use enginehook_shader_tuning as tuning;
use xxhash_rust::xxh3::Xxh3;

use super::stage_key;
use super::translator::Stopped;

/// The refusal of a program that has a row and no right line in the tuning
/// crate's `containers.rs`.
pub(in crate::pipeline) const ROW_CONTAINER: &str = "shader-row-container";

struct Rows {
    /// By source key ([`stage_key::source_key`]).
    versions: HashMap<[u8; 32], u128>,
    id: String,
}

static ROWS: LazyLock<Rows> = LazyLock::new(|| of(tuning::containers(), |digest| code(digest)));

/// What the rows of the program with this digest are made of; `None` for a
/// program without one.
fn code(digest: &[u8; 16]) -> Option<u128> {
    code_as(digest, &super::savings::tuning)
}

/// [`code`] with the tunings that `asked` turns on and off.
fn code_as(digest: &[u8; 16], asked: tuning::Asked<'_>) -> Option<u128> {
    let mut parts = tuning::code(digest, asked).peekable();
    parts.peek()?;
    let mut h = Xxh3::new();
    for part in parts {
        h.update(&(part.len() as u64).to_le_bytes());
        h.update(part.as_bytes());
    }
    Some(h.digest128())
}

fn of(containers: &[([u8; 16], [u8; 32])], code: impl Fn(&[u8; 16]) -> Option<u128>) -> Rows {
    let mut versions = HashMap::new();
    let mut all = Xxh3::new();
    for (digest, content) in containers {
        let Some(version) = code(digest) else { continue };
        all.update(content);
        all.update(&version.to_le_bytes());
        versions.extend(stage_key::source_keys(*content).map(|source| (source, version)));
    }
    Rows { versions, id: format!("{:032x}", all.digest128()) }
}

/// The version of the program with this source key; `None` for one without a
/// row, whose stage is what the translator alone makes.
pub(in crate::pipeline) fn version(source: &[u8; 32]) -> Option<u128> {
    #[cfg(test)]
    if let Some(version) = tests::given(source) {
        return Some(version);
    }
    ROWS.versions.get(source).copied()
}

/// All rows with their programs, as one name: what a pass over every program
/// covered besides the store's identity.
pub(in crate::pipeline) fn id() -> &'static str {
    &ROWS.id
}

/// Whether the program of `container` has a row; refused when it has and the
/// table does not know it.
pub(in crate::pipeline) fn proven(container: &[u8]) -> Result<bool, Stopped> {
    proven_as(container, &super::savings::tuning)
}

/// [`proven`] with the tunings that `asked` turns on and off.
pub(in crate::pipeline) fn proven_as(container: &[u8], asked: tuning::Asked<'_>) -> Result<bool, Stopped> {
    #[cfg(test)]
    if version_given(container) {
        return Ok(true);
    }
    match container.get(4..20).and_then(|digest| digest.try_into().ok()) {
        Some(digest) => known(&digest, container, tuning::containers(), asked),
        // No container: the translator's to refuse.
        None => Ok(false),
    }
}

fn known(digest: &[u8; 16], container: &[u8], containers: &[([u8; 16], [u8; 32])], asked: tuning::Asked<'_>) -> Result<bool, Stopped> {
    if tuning::code(digest, asked).next().is_none() {
        return Ok(false);
    }
    let content = blake3::hash(container);
    if containers.contains(&(*digest, *content.as_bytes())) {
        return Ok(true);
    }
    let digest: String = digest.iter().map(|byte| format!("{byte:02x}")).collect();
    let why = format!("the program has a row, and its line in containers.rs has to be line(\"{digest}\", \"{content}\")");
    Err(Stopped { name: ROW_CONTAINER, why })
}

#[cfg(test)]
fn version_given(container: &[u8]) -> bool {
    tests::given(&stage_key::source_key(container, super::super::PixelForm::PLAIN)).is_some()
}

#[cfg(test)]
#[path = "tests/own_rows.rs"]
pub(in crate::pipeline) mod tests;
