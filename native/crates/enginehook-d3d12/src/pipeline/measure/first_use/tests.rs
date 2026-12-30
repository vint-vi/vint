//! The replay of the policy over small noted sessions, and the tables.

use super::policy::{Kind, Policy};
use super::*;

const LOAD: Load = Load(1_000);

fn create(host: usize, program: usize, shape: Shape, at: u64) -> Note {
    let mut states = States::default();
    states.colors[0] = 28;
    Note::Create(Create { at, host, program, shape, states, name: host as u128, ..Create::default() })
}

fn placement(effect: u32, programs: &[usize], at: u64, in_play: bool) -> Note {
    Note::Placement(Placement { at, effect, programs: programs.to_vec(), in_play })
}

fn used(host: usize, at: u64) -> Use {
    Use { at, frame: at / 1_000, base: host, host, ..Use::default() }
}

fn book(notes: impl IntoIterator<Item = Note>) -> Book {
    let mut book = Book::default();
    notes.into_iter().for_each(|note| book.add(note));
    book
}

fn outcomes(book: &Book) -> Vec<(Policy, Option<u64>, u64)> {
    policy::replay(book, &LOAD).uses.iter().map(|o| (o.policy, o.lead, o.wait)).collect()
}

#[test]
fn a_placement_loads_its_meshes_on_two_threads_in_play() {
    let meshes = (1..=5).map(|host| create(host, 0x10, Shape::Mesh, 0));
    let at = 10_000;
    // Two load at once: they end 1, 1, 2, 2 and 3 ms after the placement.
    let uses = [used(1, at + 1_500), used(4, at + 1_600), used(5, at + 1_700)];
    let book = book(meshes.chain([placement(7, &[0x10], at, true)]).chain(uses.map(Note::Use)));
    assert_eq!(outcomes(&book), [
        (Policy::InTime, Some(500), 0),
        // A worker has it: the rest of the load.
        (Policy::Late, None, 400),
        // Still queued: the using thread loads it.
        (Policy::Late, None, 1_000),
    ]);
    let replay = policy::replay(&book, &LOAD);
    assert_eq!((replay.placements[0].loads, replay.placements[0].hold), (5, 3_000));
    assert_eq!((replay.uses[0].placed, replay.uses[0].effect), (Some(at), Some(7)));
}

#[test]
fn eight_threads_load_behind_a_loading_screen_and_a_second_effect_queues() {
    let meshes = (1..=8).map(|host| create(host, 0x10, Shape::Mesh, 0)).chain([create(9, 0x20, Shape::Mesh, 0)]);
    let placements = [placement(1, &[0x10], 100, false), placement(2, &[0x20, 0x10], 600, false)];
    let replay = policy::replay(&book(meshes.chain(placements)), &LOAD);
    assert_eq!((replay.placements[0].loads, replay.placements[0].queued, replay.placements[0].hold), (8, 0, 1_000));
    // One load of its own, after the eight that run.
    assert_eq!((replay.placements[1].loads, replay.placements[1].queued, replay.placements[1].hold), (1, 8, 1_500));
    assert_eq!(replay.held["mesh loaded"], 9);
}

#[test]
fn what_no_placement_named_is_loaded_by_the_draw() {
    let late = [create(1, 0x10, Shape::Mesh, 0), Note::Use(used(1, 5_000)), placement(1, &[0x10], 6_000, true)];
    let book = book(late);
    assert_eq!(outcomes(&book), [(Policy::Unplaced, None, 1_000)]);
    let replay = policy::replay(&book, &LOAD);
    assert_eq!((replay.uses[0].placed, replay.placements[0].loads), (None, 0), "the draw loaded it already");
}

#[test]
fn creates_that_load_at_once_never_wait() {
    let mut in_play = Create { host: 4, program: 0x20, shape: Shape::Mesh, at: 50, ..Create::default() };
    in_play.in_play = true;
    let notes = [
        create(1, 0, Shape::Compute, 0),
        create(2, 0x10, Shape::Vertex, 0),
        placement(1, &[0x30], 10, true),
        // After its effect's placement.
        create(3, 0x30, Shape::Mesh, 40),
        Note::Create(in_play),
    ];
    let book = book(notes.into_iter().chain((1..=4).map(|host| Note::Use(used(host, 100)))));
    assert!(outcomes(&book).iter().all(|o| *o == (Policy::AtCreate, None, 0)), "{:?}", outcomes(&book));
}

#[test]
fn the_interface_keeps_its_rgba8_rows() {
    let mut notes: Vec<Note> = (1..=102).map(|host| create(host, 0x10, Shape::Vertex, 0)).collect();
    if let Note::Create(other) = &mut notes[1] {
        other.states.colors[0] = 87;
    }
    // Five targets with an RGBA8 first are another row.
    if let Note::Create(other) = &mut notes[2] {
        other.states.colors[1] = 28;
    }
    notes.extend((1..=3).map(|host| Note::Use(used(host, 1_000))));
    let replay = policy::replay(&book(notes), &LOAD);
    assert_eq!(replay.uses.iter().map(|o| (o.kind, o.policy)).collect::<Vec<_>>(), [
        (Kind::Interface, Policy::AtCreate),
        (Kind::Interface, Policy::Row),
        (Kind::Interface, Policy::Row),
    ]);
    // Of 102, two rows were left out until their first use.
    assert_eq!(replay.held["interface given"], 102);
}

#[test]
fn a_masked_variant_follows_its_base_when_an_earlier_session_used_it() {
    let masked = |at| Use { host: 0x99, form: Form::Masked, ..used(1, at) };
    let mut book = book([create(1, 0x10, Shape::Mesh, 0), placement(1, &[0x10], 100, true), Note::Use(used(1, 5_000)), Note::Use(masked(5_000))]);
    assert_eq!(outcomes(&book)[1], (Policy::NewVariant, None, 1_000));
    book.seen.insert(!1);
    assert_eq!(outcomes(&book)[1], (Policy::InTime, Some(2_900), 0));
}

#[test]
fn a_pipeline_shared_by_two_objects_counts_once() {
    let book = book([create(1, 0x10, Shape::Mesh, 0), create(1, 0x20, Shape::Mesh, 5), create(1, 0x20, Shape::Mesh, 6), Note::Use(used(1, 10)), Note::Use(used(1, 20))]);
    assert_eq!((book.creates.len(), book.uses.len()), (1, 1));
    assert_eq!((&book.by_program[&0x10], &book.by_program[&0x20]), (&vec![0], &vec![0]), "either program names it");
}

#[test]
fn the_tables_have_one_cell_for_each_column_and_the_names_come_back() {
    let dir = std::env::temp_dir().join(format!("enginehook-first-use-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let notes = [create(1, 0x10, Shape::Mesh, 0), placement(7, &[0x10], 100, true), Note::Use(used(1, 5_000)), Note::Use(used(2, 5_100))];
    write(&dir, &book(notes));
    let table = std::fs::read_to_string(dir.join("pipeline-first-use.tsv")).unwrap();
    let rows: Vec<Vec<&str>> = table.lines().map(|line| line.split('\t').collect()).collect();
    assert_eq!(rows.len(), 3);
    assert!(rows.iter().all(|row| row.len() == rows[0].len()), "{table}");
    let cell = |row: usize, name: &str| rows[row][rows[0].iter().position(|column| *column == name).unwrap()];
    assert_eq!((cell(1, "kind"), cell(1, "policy"), cell(1, "seen_before"), cell(1, "uses_in_frame")), ("mesh", "in-time", "0", "2"));
    assert_eq!((cell(1, "placed_before_ms"), cell(1, "created_before_ms")), ("4.900", "5.000"));
    // No create slot made it.
    assert_eq!((cell(2, "kind"), cell(2, "seen_before"), cell(2, "created_before_ms")), ("unknown", "unknown", ""));
    let placements = std::fs::read_to_string(dir.join("pipeline-placements.tsv")).unwrap();
    assert!(placements.contains("# mesh loaded\t1"), "{placements}");
    assert_eq!(read_seen(&dir.join(SEEN_FILE)), HashSet::from_iter([1]));
    assert!(read_seen(&dir.join("none")).is_empty());
    std::fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn a_create_is_filed_under_the_program_of_its_decision() {
    assert_eq!(program(5, || (PROGRAM.get(), program(6, || PROGRAM.get()), PROGRAM.get())), (5, 6, 5));
    assert_eq!(PROGRAM.get(), 0);
}
