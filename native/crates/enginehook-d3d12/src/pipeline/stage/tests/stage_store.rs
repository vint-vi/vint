//! What the store gives back of a stage and of its samplers.

use super::*;

const KEY: [u8; 32] = [7; 32];

fn stage(dxil: &[u8]) -> HostStage {
    HostStage { stage: ShaderStage::Pixel, dxil: Arc::from(dxil), samplers: Arc::from([]) }
}

fn open(root: &Path) -> StageStore {
    StageStore::open(root, 1).unwrap()
}

/// The stage under `KEY`, when one is.
fn load(store: &StageStore) -> Option<HostStage> {
    super::super::stages::load(store, &KEY)
}

#[test]
fn a_row_round_trips_and_a_bad_one_is_no_stage() {
    let of = |stage: &HostStage| decode(&row(stage).info, stage.dxil.clone());
    let plain = stage(b"DXIL bytes");
    assert_eq!(of(&plain), Some(plain));
    let slots = [ImmediateSlot { slot: 3, bits: [1, 2, 3, 4, 5, 6, 7, 8, 9, 10] }, ImmediateSlot { slot: 1000, bits: [0xFFFF_FFFF; 10] }];
    let with_slots = HostStage { samplers: Arc::from(slots), ..stage(b"more DXIL") };
    assert_eq!(of(&with_slots), Some(with_slots));
    let dxil = || Arc::from(&b"DXIL"[..]);
    assert_eq!(decode(&[6, 2, 0, 0], dxil()), None, "a slot that is not whole");
    assert_eq!(decode(&[0], dxil()), None, "an unknown stage byte");
    assert_eq!(decode(&[6], Arc::from([])), None, "no DXIL");
    assert_eq!(decode(&[], dxil()), None);
}

#[test]
fn a_slot_table_round_trips_and_a_bad_length_is_refused() {
    let slots = vec![(0u32, [1u32; 10]), (77, [0xFFFF_FFFF; 10])];
    assert_eq!(decode_slots(&encode_slots(&slots)), Some(slots));
    assert_eq!(decode_slots(&encode_slots(&[])), Some(Vec::new()));
    assert_eq!(decode_slots(&[2, 0, 0, 0, 1]), None, "a count longer than the note");
    assert_eq!(decode_slots(&[1, 2]), None);
}

#[test]
fn a_stage_is_answered_at_once_and_its_bytes_are_let_go_once_written() {
    let dir = tempfile::tempdir().unwrap();
    let store = open(dir.path());
    let made = stage(&[0x5C; 8192]);
    assert!(load(&store).is_none() && !store.holds(&KEY));
    store.keep(&KEY, &made);
    assert_eq!(load(&store).as_ref(), Some(&made));
    store.flush().unwrap();
    assert_eq!(Arc::strong_count(&made.dxil), 1, "nothing but the test holds the emitted bytes");
    assert_eq!(load(&store).as_ref(), Some(&made));
    assert!(store.holds(&KEY) && !store.refuses(&KEY));
    drop(store);
    let store = open(dir.path());
    assert_eq!(load(&store), Some(made));
    assert_eq!(store.content(&KEY).map(|(_, len)| len), Some(8192));
}

#[test]
fn a_refusal_is_no_stage() {
    let dir = tempfile::tempdir().unwrap();
    let store = open(dir.path());
    let error = Stopped { name: "shader-read-unsupported", why: "no rule for this line".into() };
    store.refuse(&KEY, &error);
    store.flush().unwrap();
    assert!(store.holds(&KEY) && store.refuses(&KEY) && load(&store).is_none() && store.content(&KEY).is_none());
    assert!(matches!(store.load(&KEY), Some(Answer::Refusal(stored)) if stored == error));
}

#[test]
fn a_damaged_stage_is_a_miss_and_can_be_made_again() {
    let dir = tempfile::tempdir().unwrap();
    let store = open(dir.path());
    store.keep(&KEY, &stage(&[0x33; 1024]));
    store.flush().unwrap();
    drop(store);
    for pack in std::fs::read_dir(folder(dir.path()).join("blobs/packs")).unwrap() {
        let path = pack.unwrap().path();
        let mut bytes = std::fs::read(&path).unwrap();
        if let Some(last) = bytes.last_mut() {
            *last ^= 0xFF;
        }
        std::fs::write(&path, &bytes).unwrap();
    }
    let store = open(dir.path());
    assert!(load(&store).is_none() && !store.holds(&KEY), "never served, and gone");
    store.keep(&KEY, &stage(&[0x33; 1024]));
    store.flush().unwrap();
    assert_eq!(load(&store), Some(stage(&[0x33; 1024])));
}

/// A stage is stored behind the slot table that covers its samplers; the next
/// set begins with what this one knows, and has the same DXIL once.
#[test]
fn a_stage_carries_its_slots_into_a_later_open_and_into_the_next_set() {
    let dir = tempfile::tempdir().unwrap();
    // A description no other test books (its LOD bias bits).
    let sampler = slots::tests::sampler(0x3A7);
    let slot = slots::slot(&sampler).unwrap();
    let made = HostStage { samplers: Arc::from([ImmediateSlot { slot, bits: sampler.bits() }]), ..stage(&[0x5A; 512]) };
    let store = open(dir.path());
    store.keep(&KEY, &made);
    store.flush().unwrap();
    drop(store);

    let store = open(dir.path());
    let table = decode_slots(&store.note(SAMPLERS).expect("stored with the stage")).unwrap();
    assert!(table.contains(&(slot, sampler.bits())));
    assert!(super::super::stages::stored_stage(Some(&store), &KEY).is_some_and(|stage| stage == made));
    let content = store.content(&KEY);
    drop(store);

    let folder = folder(dir.path());
    let known = known(&folder);
    assert_eq!(known, slots::arranged(table.iter().map(|(_, bits)| *bits)).unwrap());
    let next = StageStore::open(dir.path(), 2).unwrap();
    assert!(load(&next).is_none(), "another translator's stage is not this one's");
    next.keep(&KEY, &made);
    next.flush().unwrap();
    assert_eq!(next.content(&KEY), content);
    drop(next);
    let packs = std::fs::read_dir(folder.join("blobs/packs")).unwrap();
    let bytes: u64 = packs.map(|pack| pack.unwrap().metadata().unwrap().len()).sum();
    assert!(bytes < 2 * 512, "the DXIL is there once: {bytes}");
}

#[test]
fn stages_of_many_threads_all_reach_the_disk() {
    let dir = tempfile::tempdir().unwrap();
    let key = |thread: u8, n: u8| {
        let mut key = [0xC4; 32];
        key[..2].copy_from_slice(&[thread, n]);
        key
    };
    let store = open(dir.path());
    std::thread::scope(|scope| {
        for thread in 0..16 {
            let store = &store;
            scope.spawn(move || (0..60).for_each(|n| store.keep_wait(&key(thread, n), &stage(&[thread, n, 3, 4])).unwrap()));
        }
    });
    drop(store);
    let store = open(dir.path());
    for (thread, n) in (0..16).flat_map(|thread| (0..60).map(move |n| (thread, n))) {
        assert_eq!(super::super::stages::load(&store, &key(thread, n)), Some(stage(&[thread, n, 3, 4])));
    }
}
