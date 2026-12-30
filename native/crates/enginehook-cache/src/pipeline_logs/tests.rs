use super::*;

fn driver() -> Driver {
    Driver { card: "1002-744c-00000000-c8".into(), version: 0x20_0000_0001, generation: "0a1b2c3d".into() }
}

fn soon() -> Instant {
    Instant::now() + Duration::from_secs(60)
}

fn open(root: &Path) -> (Writer, Opened) {
    Writer::open(root, Some(&driver())).unwrap()
}

#[test]
fn what_a_session_told_is_there_for_the_next() {
    let dir = tempfile::tempdir().unwrap();
    let (writer, opened) = open(dir.path());
    assert!(opened.used.is_empty() && opened.prepared.is_empty() && opened.recipes.recipes().len() == 0);
    writer.root(5, b"root".to_vec());
    for _ in 0..3 {
        writer.recipe(20, b"twenty".to_vec());
        writer.recipe(10, b"ten".to_vec());
        writer.used(10, 1);
        writer.used(10, 0);
        writer.prepared(77, Answer::Made);
        writer.prepared(78, Answer::Refused("E_INVALIDARG".into()));
    }
    writer.prepared(77, Answer::Crashed);
    writer.listed(10, 100);
    writer.listed(20, 100);
    writer.listed(10, 101);
    writer.mark("imported");
    writer.flush_until(soon()).unwrap();
    assert_eq!(Writer::open(dir.path(), Some(&driver())).err(), Some(CACHE_IN_USE));
    // Read by the launcher while the writer lives.
    let recipes = Recipes::read(dir.path()).unwrap();
    assert_eq!(recipes.recipes().collect::<Vec<_>>(), [(20, &b"twenty"[..]), (10, b"ten")]);
    drop(writer);
    let (_writer, opened) = open(dir.path());
    assert_eq!((opened.recipes.recipe(10), opened.recipes.recipe(11)), (Some(&b"ten"[..]), None));
    assert_eq!(opened.recipes.root(5), Some(&b"root"[..]));
    assert!(opened.recipes.marked("imported") && !opened.recipes.marked("other"));
    assert_eq!(opened.recipes.listed().collect::<HashMap<_, _>>(), HashMap::from([(10, 101), (20, 100)]), "the last holds");
    assert_eq!(opened.used.wanted(), HashMap::from([(10, 0b11)]));
    assert_eq!(opened.used.records, 2, "once for each form");
    assert_eq!(opened.prepared.get(77), Some(&Answer::Crashed), "the last holds");
    assert_eq!(opened.prepared.get(78), Some(&Answer::Refused("E_INVALIDARG".into())));
    assert_eq!(opened.prepared.records, 3);
}

/// Every file cut or zeroed from any byte on: it opens, says a part of what it
/// said and nothing else, and takes new records.
#[test]
fn a_kill_or_a_dead_pc_at_any_byte_loses_the_end_alone() {
    let dir = tempfile::tempdir().unwrap();
    let (writer, _) = open(dir.path());
    for n in 1..=4u8 {
        writer.recipe(n.into(), vec![n; 3 + usize::from(n)]);
        writer.used(n.into(), 0);
        writer.prepared(n.into(), Answer::Refused(n.to_string()));
    }
    drop(writer);
    for (which, path) in [dir.path().join(RECIPES_FILE), dir.path().join(USED_FILE), driver().path(dir.path())].into_iter().enumerate() {
        let whole = std::fs::read(&path).unwrap();
        let says = || -> Vec<u128> {
            let opened = (Recipes::read(dir.path()).unwrap(), Used::read(dir.path()).unwrap(), Prepared::read(dir.path(), &driver()).unwrap());
            let mut keys: Vec<u128> = match which {
                0 => opened.0.recipes().map(|(key, recipe)| (key, assert_eq!(recipe[0] as u128, key)).0).collect(),
                1 => opened.1.wanted().into_keys().collect(),
                _ => opened.2.answers.into_iter().map(|(key, answer)| (key, assert_eq!(answer, Answer::Refused(key.to_string()))).0).collect(),
            };
            keys.sort_unstable();
            keys
        };
        // A cut and zeros apart: a record may end in zeros of its own.
        let mut least = [4; 2];
        for at in (log_file::HEADER..whole.len()).rev().step_by(3) {
            for zeroed in [false, true] {
                let mut bytes = whole[..at].to_vec();
                bytes.resize(if zeroed { whole.len() } else { at }, 0);
                std::fs::write(&path, bytes).unwrap();
                let had = says();
                assert_eq!(had, (1..=had.len() as u128).collect::<Vec<_>>());
                assert!(had.len() <= least[usize::from(zeroed)], "{path:?} byte {at}");
                least[usize::from(zeroed)] = had.len();
            }
        }
        // The session after it goes on.
        let (writer, _) = open(dir.path());
        writer.recipe(1, vec![1; 4]);
        writer.used(1, 0);
        writer.prepared(1, Answer::Refused("1".into()));
        drop(writer);
        assert!(says().contains(&1));
    }
}

#[test]
fn a_use_counts_from_the_last_day_of_play_and_is_not_written_every_day() {
    let mut used = Used::default();
    used.take(1, 0b01, 1000);
    used.take(1, 0b10, 1000 - KEEP_DAYS - 1);
    used.take(2, 0b01, 1000 - KEEP_DAYS);
    used.take(3, 0b01, 1000 - KEEP_DAYS - 1);
    assert_eq!(used.wanted(), HashMap::from([(1, 0b01), (2, 0b01)]));
    assert!(used.news(4, 0, 1000) && used.news(1, 2, 1000));
    assert!(!used.news(1, 0, 1000 + REFRESH_DAYS - 1) && used.news(1, 0, 1000 + REFRESH_DAYS));
    assert!(!used.news(1, 0, 5), "a clock set back writes nothing");
    assert_eq!(Used::default().wanted(), HashMap::new());
}

#[test]
fn a_few_compiles_of_what_a_walk_made_are_written_out() {
    let written: Vec<u64> = (1..=400).filter(|nth| told(*nth)).collect();
    assert_eq!(written, [1, 2, 3, 4, 5, 6, 7, 8, 16, 32, 64, 128, 256]);
}

#[test]
fn a_compile_in_play_does_not_take_a_finished_walks_word_back() {
    let dir = tempfile::tempdir().unwrap();
    for _ in 0..2 {
        let (writer, _) = open(dir.path());
        writer.prepared(1, Answer::Made);
        writer.prepared(1, Answer::MadeInPlay);
        writer.prepared(2, Answer::Crashed);
        writer.prepared(2, Answer::MadeInPlay);
    }
    let prepared = Prepared::read(dir.path(), &driver()).unwrap();
    assert_eq!((prepared.get(1), prepared.get(2)), (Some(&Answer::Made), Some(&Answer::MadeInPlay)));
}

#[test]
fn the_parent_writes_what_its_child_died_of() {
    let dir = tempfile::tempdir().unwrap();
    let (writer, _) = open(dir.path());
    assert_eq!(answered(dir.path(), &driver(), 1, &Answer::Crashed), Err(CACHE_IN_USE), "the child lives");
    drop(writer);
    assert_eq!(answered(dir.path(), &driver(), 1, &Answer::Crashed), Ok(()));
    assert_eq!(answered(dir.path(), &driver(), 2, &Answer::TimedOut), Ok(()));
    let prepared = Prepared::read(dir.path(), &driver()).unwrap();
    assert_eq!((prepared.get(1), prepared.get(2)), (Some(&Answer::Crashed), Some(&Answer::TimedOut)));
}

#[test]
fn an_emptied_driver_cache_forgets_what_was_made_and_not_what_failed() {
    let dir = tempfile::tempdir().unwrap();
    assert_eq!(forget_made(dir.path(), &driver()), Ok(()), "no log yet");
    let (writer, _) = open(dir.path());
    for (key, answer) in [Answer::Made, Answer::MadeInPlay, Answer::Crashed, Answer::Refused("E_INVALIDARG".into()), Answer::Found].into_iter().enumerate() {
        writer.prepared(key as u128, answer);
    }
    writer.linked(70, 0, WALK);
    drop(writer);
    assert_eq!(forget_made(dir.path(), &driver()), Ok(()));
    let prepared = Prepared::read(dir.path(), &driver()).unwrap();
    let mut left: Vec<_> = prepared.answers.keys().copied().collect();
    left.sort_unstable();
    assert_eq!(left, [2, 3]);
    // Which record was which stays, and says nothing without the answer.
    assert_eq!((prepared.key_of(70, WALK), prepared.made(70, WALK)), (Some(0), false));
}

/// A build, as a walk names it.
const WALK: u64 = 0x51;

#[test]
fn a_record_is_made_when_its_own_driver_key_was_and_not_by_what_else_was_walked() {
    let dir = tempfile::tempdir().unwrap();
    let (writer, opened) = open(dir.path());
    assert!(!opened.prepared.walked(WALK));
    // A walk ends: the records 70 and 71 are the keys 1 and 2, and the driver made 1.
    writer.prepared(1, Answer::Made);
    writer.prepared(2, Answer::Refused("E_INVALIDARG".into()));
    writer.linked(70, 1, WALK);
    writer.linked(71, 2, WALK);
    drop(writer);
    let prepared = Prepared::read(dir.path(), &driver()).unwrap();
    assert!(prepared.walked(WALK) && !prepared.walked(WALK + 1));
    assert!(prepared.made(70, WALK), "listed before the walk, and made by it");
    assert!(!prepared.made(71, WALK), "walked, and refused");
    assert!(!prepared.made(72, WALK), "listed after the walk: nothing says what it is");
    assert!(!prepared.made(70, WALK + 1), "another build makes another pipeline of the record");
    assert_eq!((prepared.get(1), prepared.len()), (Some(&Answer::Made), 2), "a link is no answer");
}

#[test]
fn a_log_without_links_is_read_and_says_of_no_record_that_it_was_made() {
    let dir = tempfile::tempdir().unwrap();
    // As an earlier version left it: answers alone.
    let (writer, _) = open(dir.path());
    (0..50).for_each(|key| writer.prepared(key, Answer::Made));
    drop(writer);
    let prepared = Prepared::read(dir.path(), &driver()).unwrap();
    assert_eq!(prepared.len(), 50);
    assert!(!prepared.walked(WALK) && !prepared.made(7, WALK));
    // The walk that follows asks for none of them again: their answers stand.
    assert!((0..50).all(|key| prepared.get(key) == Some(&Answer::Made)));
}

#[test]
fn what_was_found_in_play_holds_until_a_compile_in_play_says_otherwise() {
    let dir = tempfile::tempdir().unwrap();
    let (writer, _) = open(dir.path());
    writer.prepared(1, Answer::MadeInPlay);
    writer.prepared(1, Answer::Found);
    writer.prepared(2, Answer::Found);
    writer.prepared(2, Answer::MadeInPlay);
    writer.prepared(3, Answer::Made);
    writer.prepared(3, Answer::Found);
    [1, 2, 3].into_iter().for_each(|key| writer.linked(70 + key, key, WALK));
    drop(writer);
    let prepared = Prepared::read(dir.path(), &driver()).unwrap();
    assert_eq!((prepared.get(1), prepared.get(2), prepared.get(3)), (Some(&Answer::Found), Some(&Answer::MadeInPlay), Some(&Answer::Made)));
    assert_eq!([71, 72, 73].map(|record| prepared.made(record, WALK)), [true, false, true]);
}

#[test]
fn a_compacted_prepared_log_keeps_which_record_is_which() {
    let dir = tempfile::tempdir().unwrap();
    for n in 0..4u8 {
        let (writer, _) = open(dir.path());
        writer.prepared(1, Answer::Refused(n.to_string()));
        writer.prepared(2, Answer::Made);
        // A new build's walk names the record again; the last word holds.
        writer.linked(70, 1, u64::from(n));
        writer.linked(71, 2, WALK);
        drop(writer);
    }
    let before = Prepared::read(dir.path(), &driver()).unwrap();
    assert_eq!(before.records, 1 + 4 + 4 + 4, "the same answer is written once, a link as told");
    assert_eq!(compact(dir.path(), Some(&driver())), Ok(1));
    let after = Prepared::read(dir.path(), &driver()).unwrap();
    assert_eq!(after.records, 4);
    assert_eq!((after.key_of(70, 3), after.key_of(70, 2), after.made(71, WALK)), (Some(1), None, true));
    assert_eq!(compact(dir.path(), Some(&driver())), Ok(0));
}

#[test]
fn a_prepared_log_is_one_driver_s() {
    let dir = tempfile::tempdir().unwrap();
    let (writer, _) = open(dir.path());
    writer.prepared(1, Answer::Made);
    drop(writer);
    for other in [Driver { version: 1, ..driver() }, Driver { generation: "ffffffff".into(), ..driver() }, Driver { card: "x".into(), ..driver() }] {
        assert!(Prepared::read(dir.path(), &other).unwrap().is_empty());
        // Nor by its name alone.
        std::fs::copy(driver().path(dir.path()), other.path(dir.path())).unwrap();
        assert!(Prepared::read(dir.path(), &other).unwrap().is_empty());
    }
    assert_eq!(Prepared::read(dir.path(), &driver()).unwrap().len(), 1);
}

#[test]
fn a_new_generation_pays_only_when_nearly_all_is_new() {
    let prepared = Prepared { answers: (0..100).map(|key| (key, Answer::Made)).collect(), records: 100, ..Prepared::default() };
    let asked = |keys: std::ops::Range<u128>| keys.collect::<HashSet<_>>();
    assert!(!prepared.worth_a_new_generation(&asked(0..100)));
    assert!(!prepared.worth_a_new_generation(&asked(89..189)), "11 of 100 are still asked for");
    assert!(prepared.worth_a_new_generation(&asked(90..190)));
    assert!(!prepared.worth_a_new_generation(&asked(1000..2000)), "a cache with little in it");
    assert!(!Prepared::default().worth_a_new_generation(&asked(0..10)));
    assert!(!prepared.worth_a_new_generation(&HashSet::new()));
}

#[test]
fn a_file_of_repeats_is_compacted_and_says_the_same() {
    let dir = tempfile::tempdir().unwrap();
    for n in 0..4u8 {
        let (writer, _) = open(dir.path());
        writer.recipe(1, vec![n; 5]);
        writer.recipe(2, b"same".to_vec());
        writer.root(9, b"root".to_vec());
        writer.prepared(1, Answer::Refused(n.to_string()));
        drop(writer);
    }
    let path = dir.path().join(USED_FILE);
    let day = 20_000;
    let uses: Vec<_> = (0..9).map(|n| use_record(1, 1, day + n)).chain([use_record(2, 2, day - 500)]).collect();
    log_file::rewrite(&path, &USED, uses.iter().map(Vec::as_slice)).unwrap();
    let before = Used::read(dir.path()).unwrap().wanted();

    let (held, _) = open(dir.path());
    assert_eq!(compact(dir.path(), Some(&driver())), Err(CACHE_IN_USE), "a game runs");
    drop(held);
    assert_eq!(compact(dir.path(), Some(&driver())), Ok(3));
    assert_eq!(compact(dir.path(), Some(&driver())), Ok(0));
    let recipes = Recipes::read(dir.path()).unwrap();
    assert_eq!((recipes.recipe(1), recipes.recipe(2), recipes.root(9)), (Some(&[3u8; 5][..]), Some(&b"same"[..]), Some(&b"root"[..])));
    assert_eq!(recipes.contents.payloads().len(), 3);
    let used = Used::read(dir.path()).unwrap();
    assert_eq!((used.wanted(), used.records), (before, 1));
    assert_eq!(Prepared::read(dir.path(), &driver()).unwrap().get(1), Some(&Answer::Refused("3".into())));
}

#[test]
fn a_driver_key_changes_with_everything_the_driver_reads() {
    let key = |stages: &[(u8, u128)], root: &[u8], state: &[u8]| driver_key(stages, root, state);
    let base = key(&[(5, 1), (6, 2)], b"root", b"state");
    assert_eq!(base, key(&[(5, 1), (6, 2)], b"root", b"state"));
    for other in [
        key(&[(5, 2), (6, 1)], b"root", b"state"),
        key(&[(5, 1)], b"root", b"state"),
        key(&[(4, 1), (6, 2)], b"root", b"state"),
        key(&[(5, 1), (6, 2)], b"roots", b"tate"),
        key(&[(5, 1), (6, 2)], b"root", b"other"),
    ] {
        assert_ne!(base, other);
    }
}

#[test]
fn a_game_opens_no_prepared_log() {
    let dir = tempfile::tempdir().unwrap();
    let (writer, _) = Writer::open(dir.path(), None).unwrap();
    writer.prepared(1, Answer::Made);
    writer.listed(1, 2);
    writer.used(1, 0);
    writer.flush_until(soon()).unwrap();
    drop(writer);
    assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 2);
    let (_writer, opened) = Writer::open(dir.path(), None).unwrap();
    assert!(opened.recipes.listed().eq([(1, 2)]) && !opened.used.is_empty());
}

#[test]
fn a_body_is_found_again_by_its_place() {
    let dir = tempfile::tempdir().unwrap();
    let (writer, _) = Writer::open(dir.path(), None).unwrap();
    writer.root(9, b"root".to_vec());
    writer.recipe(1, b"first".to_vec());
    writer.listed(1, 2);
    writer.recipe(2, b"other".to_vec());
    writer.recipe(1, b"last".to_vec());
    drop(writer);
    let file = std::fs::read(dir.path().join(RECIPES_FILE)).unwrap();
    let recipes = Recipes::read(dir.path()).unwrap();
    let bodies: Vec<_> = recipes.bodies().collect();
    assert_eq!(bodies.iter().map(|(key, _, bytes)| (*key, *bytes)).collect::<Vec<_>>(), [(9, &b"root"[..]), (2, b"other"), (1, b"last")]);
    assert!(bodies.iter().all(|(_, at, bytes)| file[*at as usize..].starts_with(bytes)));
}

#[test]
fn what_was_used_last_comes_first() {
    let mut used = Used::default();
    let day = 20_000;
    used.take(5, 1, day - 3);
    used.take(6, 2, day);
    used.take(7, 1, day - 3);
    used.take(7, 4, day - 1);
    used.take(8, 1, day - KEEP_DAYS - 1);
    assert_eq!(used.newest(), [(6, 2), (7, 5), (5, 1)], "8 no longer counts; 7 by its last use, with both forms");
    assert_eq!(used.newest().len(), used.wanted().len());
}

#[test]
fn a_use_another_pc_tells_of_is_older_than_the_players_own() {
    let dir = tempfile::tempdir().unwrap();
    let (writer, _) = open(dir.path());
    writer.used_on(1, 1, today() - 45);
    writer.used(2, 0);
    // Older than what is known: no news.
    writer.used_on(2, 0, today() - 45);
    writer.mark(format!("shipped {:x}", 7));
    drop(writer);
    let (_writer, opened) = open(dir.path());
    assert_eq!(opened.used.newest(), [(2, 0b1), (1, 0b10)]);
    assert_eq!(opened.used.records, 2);
    assert!(opened.recipes.marked("shipped 7"));
}

#[test]
fn a_prepared_logs_name_says_whose_it_is() {
    let path = driver().path(Path::new(""));
    assert_eq!(Driver::of_file(path.to_str().unwrap()), Some(driver()));
    for other in ["used.log", "prepared.card.log", "prepared.card.xyz.0a1b2c3d.log", "prepared.card.10.0a1b2c3d.more.log"] {
        assert_eq!(Driver::of_file(other), None, "{other}");
    }
}
