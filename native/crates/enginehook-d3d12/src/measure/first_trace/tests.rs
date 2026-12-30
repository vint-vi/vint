use std::collections::HashMap;

use super::*;

const DIRECT: Sent = Sent { queue: 0, value: 1, frame: 10 };

/// Structures by address, and those a list has recorded a build of.
#[derive(Default)]
struct Book {
    watches: Mutex<HashMap<u64, Watch>>,
    recorded: Vec<u64>,
}

impl Book {
    fn with(structures: &[u64]) -> Self {
        Self { watches: Mutex::new(structures.iter().map(|&va| (va, Watch::default())).collect()), recorded: Vec::new() }
    }

    fn of(&self, va: u64) -> Watch {
        self.watches.lock().unwrap()[&va]
    }
}

impl Structures for Book {
    fn frame(&self) -> u64 {
        0
    }

    fn first_build(&self, va: u64) -> Option<FirstBuild> {
        let watch = *self.watches.lock().unwrap().get(&va)?;
        Some(match (watch.built, self.recorded.contains(&va)) {
            (Some(_), _) => FirstBuild::Submitted,
            (None, true) => FirstBuild::Recorded,
            (None, false) => FirstBuild::NotRecorded,
        })
    }

    fn built(&self, va: u64, at: Sent) -> bool {
        self.watches.lock().unwrap().get_mut(&va).is_some_and(|watch| watch.built(at))
    }

    fn traced(&self, va: u64, programs: Programs, at: Sent) -> bool {
        self.watches.lock().unwrap().get_mut(&va).is_some_and(|watch| watch.traced(programs, at))
    }

    fn ended(&self, frame: u64) -> (Vec<(u64, Watch)>, bool) {
        let mut watches = self.watches.lock().unwrap();
        let ended = watches.iter_mut().filter_map(|(&va, watch)| Some((va, watch.ended(frame)?))).collect();
        (ended, watches.values().any(Watch::is_open))
    }
}

fn traced(program: u64, structures: &[u64]) -> Step {
    let programs = Programs::compute(program);
    Step::Traced(Traced { marker: 7, programs, work: "dispatch", tables: Vec::new(), structures: structures.to_vec() })
}

fn none(_: Table) -> Vec<u64> {
    Vec::new()
}

/// The early work found, as (structure, build).
fn early(lists: &[Vec<Step>], book: &Book) -> Vec<(u64, Build)> {
    let found = judge(lists, DIRECT, book, &none);
    found.iter().filter_map(|found| if let Found::Early { va, build, .. } = found { Some((*va, *build)) } else { None }).collect()
}

#[test]
fn work_after_the_build_is_only_counted() {
    let book = Book::with(&[0xA]);
    let lists = [vec![Step::Built(0xA), traced(1, &[0xA])], vec![traced(2, &[0xA])]];
    assert_eq!(judge(&lists, DIRECT, &book, &none), [Found::First { va: 0xA, early: false }]);
    let watch = book.of(0xA);
    assert_eq!((watch.early, watch.after, watch.queues), (0, 2, 1));
}

#[test]
fn work_before_the_build_says_where_the_build_is() {
    let book = Book { recorded: vec![0xC], ..Book::with(&[0xA, 0xB, 0xC, 0xD]) };
    let lists = [vec![traced(1, &[0xA, 0xB, 0xC, 0xD]), Step::Built(0xA)], vec![Step::Built(0xB)]];
    assert_eq!(
        early(&lists, &book),
        [
            (0xA, Build::LaterInThisList),
            (0xB, Build::LaterInThisSubmission),
            (0xC, Build::OnAListNotSubmitted),
            (0xD, Build::NotRecorded),
        ]
    );
}

#[test]
fn the_order_is_the_submission_s_and_not_the_recording_s() {
    // The build's list was recorded first and is submitted last.
    let (built, work) = (vec![Step::Built(0xA)], vec![traced(1, &[0xA])]);
    let book = Book { recorded: vec![0xA], ..Book::with(&[0xA]) };
    assert_eq!(early(&[work], &book), [(0xA, Build::OnAListNotSubmitted)]);
    assert_eq!(judge(&[built], DIRECT, &book, &none), [Found::First { va: 0xA, early: false }]);
    assert_eq!(book.of(0xA).early, 1);
}

#[test]
fn a_program_is_named_once_and_so_many_at_most() {
    let book = Book::with(&[0xA]);
    assert_eq!(early(&[vec![traced(1, &[0xA]), traced(1, &[0xA])]], &book).len(), 1);
    let many = (2..40).map(|program| traced(program, &[0xA])).collect();
    assert_eq!(early(&[many], &book).len(), NAMED - 1);
    assert_eq!(book.of(0xA).early, 40);
}

#[test]
fn a_table_s_structures_are_found_at_submit() {
    let book = Book::with(&[0xA]);
    let table = Table { first: 64, entry: None };
    let work = Traced { marker: 0, programs: Programs::compute(1), work: "dispatch", tables: vec![table], structures: vec![0xA] };
    let lists = [vec![Step::Traced(work)]];
    let found = judge(&lists, DIRECT, &book, &|at| if at == table { vec![0xA, 0xF] } else { Vec::new() });
    assert_eq!(found.len(), 1, "one structure named twice, one that is no structure: {found:?}");
    assert_eq!(book.of(0xA).early, 1);
}

#[test]
fn a_watch_ends_once_after_its_frames() {
    let mut watch = Watch::default();
    assert_eq!(watch.ended(u64::MAX), None, "never built: still watched");
    assert!(watch.built(DIRECT));
    assert!(!watch.built(Sent { frame: 50, ..DIRECT }), "a rebuild");
    assert_eq!(watch.ended(DIRECT.frame + FRAMES - 1), None);
    assert!(watch.ended(DIRECT.frame + FRAMES).is_some() && !watch.is_open());
    assert_eq!(watch.ended(DIRECT.frame + FRAMES), None);
}

#[test]
fn a_filled_table_answers_its_last_fill() {
    // No other test of the crate watches structures.
    OPEN.store(true, Relaxed);
    let at = |entry| filled_in(Table { first: 100, entry });
    filled(100, &[(103, 0xA), (107, 0xB)]);
    filled(200, &[(203, 0xC)]);
    assert_eq!(at(None), [0xA, 0xB]);
    assert_eq!(at(Some(7)), [0xB]);
    assert_eq!(at(Some(8)), []);
    filled(100, &[]);
    assert_eq!(at(None), [], "filled again without a structure");
    let many = (0..FILLS as u32 + 5).map(|slot| (slot, 1)).collect::<Vec<_>>();
    filled(0, &many[..FILLS]);
    filled(300, &[(300, 2)]);
    assert_eq!(FILLED.with_borrow(Vec::len), FILLS);
}
