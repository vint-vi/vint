//! Puts the pre-create list of an earlier version on this build's root
//! signatures, at its import ([`super::stored`]).
//!
//! Every root signature a create makes now ends with the ring record's root
//! SRV ([`crate::pipeline::variant::mesh_limit_param`]), so an older list names root
//! signatures no create asks for: its walk would make pipelines nobody uses.

use std::collections::HashMap;

use super::list::{Record, Root};
use crate::pipeline::variant::mesh_limit_param::{append_mesh_limit_param, carried};

/// `records` on the root signatures this build's creates make. One that takes no
/// parameter (local, or full: its create refuses by name) keeps its key.
pub(super) fn moved(mut records: Vec<Record>) -> Vec<Record> {
    let mut moved: HashMap<u128, u128> = HashMap::new();
    for record in &mut records {
        let Record::Root(root) = record else { continue };
        if carried(&root.blob) {
            continue;
        }
        let Ok((blob, _)) = append_mesh_limit_param(&root.blob) else { continue };
        let key = xxhash_rust::xxh3::xxh3_128(&blob);
        if key != root.key {
            moved.insert(root.key, key);
            *root = Root { key, blob, ..*root };
        }
    }
    let to = |key: u128| moved.get(&key).copied().unwrap_or(key);
    for record in &mut records {
        match record {
            Record::Graphics(g) => g.root = to(g.root),
            Record::Compute(c) => c.root = to(c.root),
            Record::Mesh(m) => m.root = to(m.root),
            Record::Root(_) => {}
        }
    }
    records
}

#[cfg(test)]
#[path = "limit_roots_tests.rs"]
mod tests;
