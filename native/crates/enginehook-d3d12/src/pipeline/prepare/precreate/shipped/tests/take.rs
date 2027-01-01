//! The join into a player's list.

use std::collections::HashMap;
use std::time::{Duration, Instant};

use enginehook_cache::pipeline_logs::{KEEP_DAYS, RECIPES_FILE, Recipes, Used, Writer, today};

use super::*;
use crate::pipeline::prepare::precreate::merge::Merged;
use crate::pipeline::prepare::precreate::shipped::format;
use crate::pipeline::prepare::precreate::stored;
use crate::pipeline::stage::stage_store;

/// A player's cache folder, and the file beside the program.
struct Player(tempfile::TempDir);

impl Player {
    fn new() -> Self {
        Self(tempfile::tempdir().unwrap())
    }

    fn cache(&self) -> PathBuf {
        self.0.path().join("cache")
    }

    fn logs(&self) -> PathBuf {
        stage_store::folder(&self.cache())
    }

    fn ships(&self, bytes: &[u8]) -> ShippedList {
        let file = self.0.path().join("pipelines.list");
        std::fs::write(&file, bytes).unwrap();
        list_of(file, TITLE)
    }

    fn prepare(&self, list: &ShippedList) -> Merged {
        stored::merge_extras(&self.cache(), Some(list)).unwrap()
    }

    /// The keys of the listed pipelines.
    fn listed(&self) -> Vec<u128> {
        Recipes::read(&self.logs()).unwrap().recipes().map(|(key, _)| key).collect()
    }
}

fn list_of(file: PathBuf, title: Title) -> ShippedList {
    ShippedList::new(file, blake3::Hash::from_bytes(title).to_hex().as_str()).unwrap()
}

fn key(record: &Record) -> u128 {
    record.id().key()
}

#[test]
fn an_empty_list_starts_with_the_shipped_one_once() {
    let (a, player) = (root(4), Player::new());
    let entries = [(compute(1, &a), false), (mesh(5, &a, false), false), (mesh(5, &a, true), true)];
    let list = player.ships(&format::write(&contents(&[&a], &entries)).unwrap());
    assert_eq!(player.prepare(&list), Merged { added: 4, total: 4, ..Merged::default() });

    let mut want: Vec<u128> = entries.iter().map(|(record, _)| key(record)).collect();
    let mut listed = player.listed();
    want.sort_unstable();
    listed.sort_unstable();
    assert_eq!(listed, want);
    let recipes = Recipes::read(&player.logs()).unwrap();
    assert_eq!(recipes.root(a.key), Some(&list::encode(&Record::Root(a.clone()))[..]), "as this PC's runtime writes it");
    assert_eq!(recipes.listed().len(), 0, "the player's game asked for nothing yet");
    // The variant our runs drew with, half the time a use counts ago.
    let used = Used::read(&player.logs()).unwrap();
    assert_eq!(used.newest(), [(key(&entries[2].0), 0b100)]);

    let bytes = std::fs::read(player.logs().join(RECIPES_FILE)).unwrap();
    assert_eq!(player.prepare(&list).added, 0);
    assert_eq!(std::fs::read(player.logs().join(RECIPES_FILE)).unwrap(), bytes, "once");
}

#[test]
fn a_new_list_is_waited_for_until_it_is_joined_and_a_useless_one_never() {
    let (a, player) = (root(4), Player::new());
    let whole = format::write(&contents(&[&a], &[(compute(1, &a), false)])).unwrap();
    let list = player.ships(&whole);
    assert!(list.waits(&player.cache()), "a first start");
    player.prepare(&list);
    assert!(!list.waits(&player.cache()), "joined");
    let newer = player.ships(&format::write(&contents(&[&a], &[(compute(2, &a), false)])).unwrap());
    assert!(newer.waits(&player.cache()), "the next release's");
    player.prepare(&newer);
    assert!(!newer.waits(&player.cache()) && !player.ships(&whole).waits(&player.cache()), "both are known");

    let fresh = Player::new();
    let mut torn = whole.clone();
    let last = torn.len() - 1;
    torn.truncate(last);
    assert!(!fresh.ships(&torn).waits(&fresh.cache()), "damaged");
    fresh.ships(&whole);
    assert!(!list_of(fresh.0.path().join("pipelines.list"), [9; 32]).waits(&fresh.cache()), "another build of the game");
    assert!(!list_of(fresh.0.path().join("none"), TITLE).waits(&fresh.cache()), "no list");
}

#[test]
fn a_player_with_a_list_gets_what_it_lacks_and_keeps_the_own_uses_first() {
    let (a, player) = (root(4), Player::new());
    let (own, both, new) = (compute(1, &a), mesh(5, &a, true), mesh(6, &a, true));
    let logs = Writer::open(&player.logs(), None).unwrap().0;
    for record in [&Record::Root(a.clone()), &own, &both] {
        stored::keep(&logs, record.id(), list::encode(record));
    }
    logs.used(key(&both), both.form() as u8);
    drop(logs);
    let list = player.ships(&format::write(&contents(&[&a], &[(both.clone(), true), (new.clone(), true)])).unwrap());
    assert_eq!(player.prepare(&list), Merged { added: 1, total: 4, ..Merged::default() });
    assert_eq!(player.listed(), [key(&own), key(&both), key(&new)]);
    assert_eq!(Used::read(&player.logs()).unwrap().newest(), [(key(&both), 0b100), (key(&new), 0b100)]);

    // After weeks of play in which nothing drew with it, it is as any other variant.
    let logs = Writer::open(&player.logs(), None).unwrap().0;
    logs.used_on(key(&own), 0, today() + KEEP_DAYS / 2 + 1);
    logs.flush_until(Instant::now() + Duration::from_secs(60)).unwrap();
    let wanted = Used::read(&player.logs()).unwrap().wanted();
    assert_eq!(wanted, HashMap::from([(key(&own), 0b1), (key(&both), 0b100)]));
}

#[test]
fn a_list_that_is_not_for_this_game_or_does_not_read_is_left_and_nothing_is_made() {
    let (a, player) = (root(4), Player::new());
    let file = format::write(&contents(&[&a], &[(compute(1, &a), false)])).unwrap();
    let _ = player.ships(&file);
    assert_eq!(player.prepare(&list_of(player.0.path().join("pipelines.list"), [1; 32])), Merged::default());
    assert_eq!(player.prepare(&player.ships(b"a list of a later version")), Merged::default());
    assert_eq!(player.prepare(&list_of(player.0.path().join("none"), TITLE)), Merged::default());
    assert!(!player.logs().exists());
    assert!(ShippedList::new(PathBuf::new(), "no hash").is_none());

    let mut bad = file.clone();
    let middle = bad.len() / 2;
    bad[middle] ^= 0x40;
    assert_eq!(player.prepare(&player.ships(&bad)).added, 0);
    assert!(player.listed().is_empty());
    // The whole one that follows it is taken.
    assert_eq!(player.prepare(&player.ships(&file)).added, 2);
}

#[test]
fn a_new_list_adds_what_it_has_more() {
    let (a, player) = (root(4), Player::new());
    let first = [(compute(1, &a), false)];
    let second = [(compute(1, &a), false), (compute(2, &a), false)];
    assert_eq!(player.prepare(&player.ships(&format::write(&contents(&[&a], &first)).unwrap())).added, 2);
    assert_eq!(player.prepare(&player.ships(&format::write(&contents(&[&a], &second)).unwrap())).added, 1);
    assert_eq!(player.listed(), [key(&compute(1, &a)), key(&compute(2, &a))]);
}
