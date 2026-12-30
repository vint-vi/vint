//! Which programs have a version, and what a changed row does to the store.

use std::borrow::Cow;
use std::sync::{Mutex, PoisonError};

use crate::pipeline::prepare::precompile::{PrecompileReport, complete, precompile_into};
use super::super::stage_store::{StageStore, cache_key};
use crate::pipeline::{
    PixelForm, ShaderBytecode, ShaderContainer, ShaderStage, prepare::disk, stage::{mesh_memo, stages},
};
use super::*;

#[path = "../../../../../enginehook-decompiler/tests/common/empty.rs"]
mod empty;
use empty::empty_compute;

/// Versions a test gives its own programs, by source key.
static GIVEN: Mutex<Vec<([u8; 32], u128)>> = Mutex::new(Vec::new());

pub(super) fn given(source: &[u8; 32]) -> Option<u128> {
    let given = GIVEN.lock().unwrap_or_else(PoisonError::into_inner);
    given.iter().find(|(key, _)| key == source).map(|(_, version)| *version)
}

/// As if the row of `container` had this code; `None`: as if it had no row.
pub(in crate::pipeline) fn give(container: &[u8], version: Option<u128>) {
    let ours: Vec<_> = stage_key::source_keys(*blake3::hash(container).as_bytes()).collect();
    let mut given = GIVEN.lock().unwrap_or_else(PoisonError::into_inner);
    given.retain(|(key, _)| !ours.contains(key));
    given.extend(version.into_iter().flat_map(|version| ours.iter().map(move |key| (*key, version))));
}

/// A program of its own for a test: its digest starts with `test`.
fn program(test: u8, n: u8) -> Vec<u8> {
    let mut digest = [n; 16];
    digest[0] = test;
    empty_compute(digest)
}

fn run(cache: &StageStore, programs: &[Vec<u8>]) -> PrecompileReport {
    precompile_into(cache, "title", programs, Vec::len, |p| Some(Cow::Borrowed(&p[..])), 2).unwrap()
}

/// What one run made anew and what it found.
fn made(cache: &StageStore, programs: &[Vec<u8>]) -> (usize, usize) {
    let report = run(cache, programs);
    assert!(report.refused.is_empty(), "{:?}", report.refused);
    (report.translated, report.present)
}

#[test]
fn a_changed_row_redoes_its_own_program_only() {
    let dir = tempfile::tempdir().unwrap();
    let programs: Vec<_> = (0..4).map(|n| program(0xA1, n)).collect();
    give(&programs[1], Some(1));
    {
        let cache = disk::open_shaders(dir.path()).unwrap();
        assert_eq!(made(&cache, &programs), (4, 0), "an empty store");
        assert_eq!(made(&cache, &programs), (0, 4), "nothing changed");
        give(&programs[1], Some(2));
        assert_eq!(made(&cache, &programs), (1, 3), "its row changed");
    }
    // The next start of that build, and of the one before it: both in the same
    // folder, and nothing of either is lost.
    let cache = disk::open_shaders(dir.path()).unwrap();
    assert_eq!(made(&cache, &programs), (0, 4));
    give(&programs[1], Some(1));
    assert_eq!(made(&cache, &programs), (0, 4), "the earlier row again");
    assert_eq!(std::fs::read_dir(dir.path()).unwrap().flatten().filter(|e| e.path().is_dir()).count(), 1);
}

#[test]
fn a_first_row_and_a_removed_one_never_find_the_others_stage() {
    let dir = tempfile::tempdir().unwrap();
    let cache = disk::open_shaders(dir.path()).unwrap();
    let programs = [program(0xA2, 0), program(0xA2, 1)];
    assert_eq!(made(&cache, &programs), (2, 0), "no row yet: the store of an earlier build");
    let key = stage_key::stage_key(&programs[0], PixelForm::PLAIN);
    let without = cache_key(&key);
    give(&programs[0], Some(7));
    let with = cache_key(&key);
    assert_ne!(without, with);
    assert!(cache.contains(&without) && !cache.contains(&with));
    assert!(stages::load(&cache, &key).is_none(), "the stage made without the row is not its");
    assert_eq!(made(&cache, &programs), (1, 1));
    give(&programs[0], None);
    assert_eq!(cache_key(&key), without);
    assert_eq!(made(&cache, &programs), (0, 2));
}

/// The pre-create list names a stage by its source key, with no container.
#[test]
fn a_listed_stage_has_its_version_in_every_form() {
    let program = program(0xA3, 0);
    let forms = [
        PixelForm::default(),
        PixelForm { force_z_order: true, ..PixelForm::default() },
        PixelForm { quad_mask: true, mask_row: Some(3), mask_early: true, ..PixelForm::default() },
    ];
    let names = || {
        forms.map(|form| {
            let source = stage_key::source_key(&program, form);
            cache_key(&stage_key::host_key(&source))
        })
    };
    let before = names();
    give(&program, Some(1));
    let one = names();
    give(&program, Some(2));
    let two = names();
    for n in 0..forms.len() {
        assert!(before[n] != one[n] && one[n] != two[n] && before[n] != two[n], "form {n}");
    }
}

#[test]
fn a_linked_pair_is_known_by_the_rows_of_both() {
    let (ms, ps, other) = (program(0xA4, 0), program(0xA4, 1), program(0xA4, 2));
    let keys = |pixel: &[u8]| {
        let stage = |stage, bytes| ShaderBytecode { stage, bytes, container: ShaderContainer::Console };
        let inputs = mesh_memo::Inputs::of(&stage(ShaderStage::Mesh, &ms), Some(&stage(ShaderStage::Pixel, pixel)), PixelForm::default()).unwrap();
        (inputs.linked_mesh_key(), inputs.linked_pixel_key().unwrap())
    };
    let (before, others) = (keys(&ps), keys(&other));
    give(&ps, Some(1));
    let pixel = keys(&ps);
    assert!(pixel.0 != before.0 && pixel.1 != before.1, "the mesh is written for the pixel behind it");
    give(&ms, Some(1));
    let both = keys(&ps);
    assert!(both.0 != pixel.0 && both.1 == pixel.1, "the pixel's linked form asks nothing of the mesh");
    give(&ms, None);
    assert_eq!(keys(&other), others);
}

#[test]
fn each_row_of_the_crate_has_a_version_and_its_right_line() {
    let waits = |digest: &[u8; 16]| tuning::code(digest, &|_| None).next().is_none();
    for (digest, content) in tuning::containers() {
        let source = stage_key::source_keys(*content).next().unwrap();
        assert_eq!(version(&source), code(digest));
        assert_eq!(version(&source).is_none(), waits(digest), "a tuning that waits to be asked for is no row yet");
    }
    for (_, digest) in tuning::programs() {
        assert!(tuning::containers().iter().any(|(known, _)| *known == digest));
    }
    assert_eq!(version(&stage_key::source_key(b"another", PixelForm::PLAIN)), None);
}

#[test]
fn the_name_of_all_rows_changes_with_each() {
    let two = [([1; 16], [1; 32]), ([2; 16], [2; 32])];
    let id = |version: u128| of(&two, |digest| Some(if digest[0] == 2 { version } else { 5 })).id;
    assert_eq!(id(1), id(1));
    assert_ne!(id(1), id(2));
    assert_ne!(id(1), of(&two[..1], |_| Some(5)).id);
}

/// A row without its container, or with another one's, would leave a stage made
/// by an older build in its place.
#[test]
fn a_row_with_a_wrong_container_ends_the_pass_by_name() {
    let (_, digest) = tuning::programs().next().unwrap();
    assert!(code(&digest).is_some(), "its row runs");
    let container = empty_compute(digest);
    let right = *blake3::hash(&container).as_bytes();
    assert_eq!(known(&digest, &container, &[(digest, right)], &|_| None), Ok(true));
    for lines in [&[][..], &[(digest, [0; 32])], &[([0; 16], right)]] {
        let stopped = known(&digest, &container, lines, &|_| None).unwrap_err();
        assert_eq!(stopped.name, ROW_CONTAINER);
        assert!(stopped.why.contains(&blake3::hash(&container).to_string()), "says the right line: {stopped}");
    }
    let dir = tempfile::tempdir().unwrap();
    let cache = disk::open_shaders(dir.path()).unwrap();
    let programs = [program(0xA5, 0), container];
    let ended = precompile_into(&cache, "title", &programs, Vec::len, |p| Some(Cow::Borrowed(&p[..])), 2).unwrap_err();
    assert!(ended.to_string().contains(ROW_CONTAINER), "{ended}");
    assert!(!complete(&cache, "title"), "every start says so until the line is right");
}

#[test]
fn a_marker_of_other_rows_runs_the_pass_again() {
    let dir = tempfile::tempdir().unwrap();
    let cache = disk::open_shaders(dir.path()).unwrap();
    run(&cache, &[program(0xA6, 0)]);
    assert!(complete(&cache, "title"));
    for other in [format!("title\nrows = {}", "0".repeat(32)), "title".to_owned()] {
        cache.finish(&other).unwrap();
        assert!(!complete(&cache, "title"));
    }
}

/// The general rules are the store's identity: another one is another set.
#[test]
fn a_changed_translator_redoes_all_beside_the_earlier_store() {
    let dir = tempfile::tempdir().unwrap();
    let programs: Vec<_> = (0..3).map(|n| program(0xA7, n)).collect();
    let open = |set: &u128| StageStore::open(dir.path(), *set).unwrap();
    let (now, other) = (disk::stage_set(), 0);
    assert_eq!(made(&open(&now), &programs), (3, 0));
    assert_eq!(made(&open(&other), &programs), (3, 0), "nothing of it is taken");
    assert_eq!(made(&open(&now), &programs), (0, 3));
}

/// Turning one tuning on or off gives other names to the stages of its own
/// programs, and to no other stage of the store.
#[test]
fn a_tuning_turned_on_moves_the_names_of_its_own_programs_alone() {
    let rows = |asked: tuning::Asked<'_>| of(tuning::containers(), |digest| code_as(digest, asked));
    let own = rows(&|_| None);
    for (name, on) in tuning::choices() {
        let other = rows(&|asked| (asked == name).then_some(!on));
        let its: Vec<_> = tuning::programs().filter(|(row, _)| *row == name).map(|(_, digest)| digest).collect();
        assert_ne!(own.id, other.id, "{name}: the pass over all programs runs again");
        for (digest, content) in tuning::containers() {
            for source in stage_key::source_keys(*content) {
                let (before, after) = (own.versions.get(&source), other.versions.get(&source));
                assert_eq!(before != after, its.contains(digest), "{name}");
                // One with another tuning that is on, or with a correction, which
                // always is, is in the list either way.
                let off = |row| tuning::choices().any(|(other, on)| other == row && !on);
                let others = tuning::programs().any(|(row, own)| own == *digest && row != name && !off(row));
                assert!(!its.contains(digest) || before.is_some() == (on || others) && after.is_some() == (!on || others), "{name}");
            }
        }
    }
    let waiting: Vec<_> = tuning::choices().filter(|(_, on)| !on).map(|(name, _)| name).collect();
    assert_eq!(waiting, ["sun-march", "step-reads-cloud", "step-reads-clear"]);
    // The march's thirty-two programs.
    let moved = 32 * stage_key::source_keys([0; 32]).count();
    assert_eq!(own.versions.len() + moved, rows(&|_| Some(true)).versions.len());
}
