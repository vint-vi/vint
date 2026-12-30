use super::corrections::CORRECTIONS;
use super::{Asked, Row, TUNINGS, Tuned, choices, code, containers, correct, corrected, programs, tune};
use crate::build::Build;
use crate::empty::empty_compute;
use enginehook_decompiler::read;

mod early_reads;
mod hair_search;
mod late_lines;
mod step_reads;

/// Every tuning runs, those that are off until asked for too.
const ALL: Asked<'static> = &|_| Some(true);
/// Nothing is asked: each tuning is as its line has it.
const OWN: Asked<'static> = &|_| None;

/// A container that says no more than its digest.
fn named(digest: &[u8; 16]) -> Vec<u8> {
    [b"DXBC".as_slice(), digest].concat()
}

/// The programs of a tuning that have no correction, which stops one without
/// its form.
fn uncorrected(row: &Row) -> impl Iterator<Item = &'static [u8; 16]> {
    row.programs.iter().filter(|digest| corrected(&named(*digest)).is_none())
}

/// The tunings of a program, in the order they run.
fn names(digest: &[u8; 16]) -> Vec<&'static str> {
    TUNINGS.iter().filter(|row| row.programs.contains(digest)).map(|row| row.name).collect()
}

#[test]
fn a_program_without_the_form_is_left_and_named() {
    let empty = Build::new([1; 3]).finish();
    for row in TUNINGS {
        for digest in uncorrected(row) {
            let mut p = empty.clone();
            let said = tune(&named(digest), &mut p, ALL).unwrap();
            assert_eq!(said, Tuned { done: vec![], missed: names(digest) });
            assert!(said.missed.contains(&row.name));
            assert_eq!(p, empty);
        }
    }
    let mut p = empty.clone();
    assert_eq!(tune(&named(&[0; 16]), &mut p, ALL).unwrap(), Tuned::default());
    assert_eq!(tune(b"none", &mut p, ALL).unwrap_err().name, "shader-read-container");
}

#[test]
fn a_correction_without_its_form_stops_with_or_without_the_tunings() {
    let mut p = Build::new([1; 3]).finish();
    for row in CORRECTIONS {
        for digest in row.programs {
            // The first of several.
            let name = CORRECTIONS.iter().find(|row| row.programs.contains(digest)).unwrap().name;
            let container = empty_compute(*digest);
            read::program(&container).unwrap();
            assert_eq!(corrected(&container), Some(name));
            for stopped in [tune(&container, &mut p, ALL).unwrap_err(), correct(&container, &mut p).unwrap_err()] {
                assert_eq!(stopped.name, "shader-repair");
                assert!(stopped.why.starts_with(name), "{stopped}");
            }
        }
    }
    let other = empty_compute([0; 16]);
    assert_eq!((corrected(&other), correct(&other, &mut p)), (None, Ok(())));
}

/// Where two change one program, each finds its form behind the other
/// (`tests/rows.rs`) and is chosen by itself.
#[test]
fn a_program_has_one_row_but_for_the_fog_the_reflections_and_three_lights() {
    let reflections = ["repair-untraced-rays", "reads-reflections"].map(|other| ["repair-reflection-tile", other]);
    let lamps = ["repair-lamp-shadows", "late-lines-lights"];
    let two_rows = [["sun-march", "step-reads-cloud"], reflections[0], reflections[1], lamps];
    let mut two = 0;
    for (name, digest) in programs() {
        let all: Vec<_> = programs().filter(|(_, other)| *other == digest).map(|(name, _)| name).collect();
        assert!(all == [name] || two_rows.iter().any(|two| all == *two), "{all:?}");
        two += all.len() - 1;
    }
    assert_eq!(two, 44, "twenty-two programs, seen from each of the two rows");
}

/// The host keeps a program's stage under this: a row that is new, gone or
/// written otherwise gives the programs it names another name, and no others.
#[test]
fn a_program_is_known_by_the_code_of_its_own_rows() {
    let codes: Vec<_> = CORRECTIONS.iter().chain(TUNINGS).map(|row| row.code).collect();
    assert!((1..codes.len()).all(|n| !codes[..n].contains(&codes[n])), "{codes:?}");
    for row in CORRECTIONS.iter().chain(TUNINGS) {
        let (name, file) = (row.code.split(' ').next(), row.code.rsplit(' ').next().unwrap());
        assert_eq!((name, file.len()), (Some(row.name), 32), "{}", row.code);
        for digest in row.programs {
            let rows = CORRECTIONS.iter().chain(TUNINGS).filter(|row| row.programs.contains(digest)).map(|row| row.code);
            assert!(code(digest, ALL).eq([env!("ROW_rows")].into_iter().chain(rows)));
        }
    }
    assert_eq!(code(&[0; 16], ALL).count(), 0, "a program without a row depends on nothing here");
}

/// Without its line the host refuses the program.
#[test]
fn every_program_with_a_row_has_its_container_and_no_other_has() {
    let mut rows: Vec<_> = programs().map(|(_, digest)| digest).collect();
    let mut lines: Vec<_> = containers().iter().map(|(digest, _)| *digest).collect();
    rows.sort_unstable();
    rows.dedup();
    lines.sort_unstable();
    assert_eq!(rows, lines);
}

/// A tuning that is off is no row of its programs: they are made as without its
/// line, and the host keeps them under the names of programs without a row. What
/// is asked of one tuning leaves the programs of every other as they were.
#[test]
fn a_tuning_that_is_off_is_no_row_of_its_programs() {
    let empty = Build::new([1; 3]).finish();
    assert!(choices().eq(TUNINGS.iter().map(|row| (row.name, row.on))));
    for row in TUNINGS {
        let only = |on: bool| move |name: &str| (name == row.name).then_some(on);
        let alone = |on: bool| move |name: &str| Some(on && name == row.name);
        let (on, off) = (alone(true), alone(false));
        for digest in uncorrected(row) {
            let mut p = empty.clone();
            assert_eq!(tune(&named(digest), &mut p, &off).unwrap(), Tuned::default(), "{}", row.name);
            assert_eq!(p, empty);
            assert_eq!(code(digest, &off).count(), 0, "{}", row.name);
            assert_eq!(tune(&named(digest), &mut p, &on).unwrap().missed, [row.name]);
            assert_eq!(code(digest, &on).collect::<Vec<_>>(), [env!("ROW_rows"), row.code]);
            let own = TUNINGS.iter().filter(|other| other.on && other.programs.contains(digest)).count();
            assert_eq!(code(digest, OWN).count(), if own > 0 { own + 1 } else { 0 }, "{}", row.name);
        }
        let (on, off) = (only(true), only(false));
        for other in TUNINGS.iter().filter(|other| other.name != row.name) {
            for digest in other.programs.iter().filter(|digest| !row.programs.contains(*digest)) {
                assert!(code(digest, &on).eq(code(digest, OWN)) && code(digest, &off).eq(code(digest, OWN)));
            }
        }
    }
    for row in CORRECTIONS {
        let corrections = CORRECTIONS.iter().filter(|other| other.programs.contains(&row.programs[0])).count();
        assert_eq!(code(&row.programs[0], &|_| Some(false)).count(), 1 + corrections, "{}: a correction is no choice", row.name);
    }
}

/// The tunings that gained nothing on the card wait to be asked for: nothing of the
/// product changes with their lines.
#[test]
fn the_rows_of_the_fog_march_run_only_where_they_are_asked_for() {
    let off: Vec<_> = TUNINGS.iter().filter(|row| !row.on).map(|row| (row.name, row.programs.len())).collect();
    let fog = [("sun-march", 16), ("step-reads-cloud", 16), ("step-reads-clear", 16)];
    assert_eq!(off, fog);
}
