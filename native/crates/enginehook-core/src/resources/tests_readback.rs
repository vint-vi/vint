use super::readback::{ReadbackChild, ReadbackChildren, SELF_CHILD, TWICE};
use super::Key;

fn key(index: u32, generation: u32) -> Key {
    Key { index, generation }
}

fn tie(parent: Key, child: Key) -> ReadbackChild {
    ReadbackChild { parent, child, mapped: 0x1000, row_pitch: 1024, rows: 256, last_copy: 7 }
}

#[test]
fn a_child_is_tied_once_by_generation_and_detached_with_its_parent() {
    let ties = ReadbackChildren::default();
    ties.attach(tie(key(3, 1), key(4, 1))).unwrap();
    assert_eq!(ties.of(key(3, 1)).unwrap().child, key(4, 1));
    assert_eq!(ties.of(key(3, 1)).unwrap().last_copy, 0, "attach starts with no copy");
    assert_eq!(ties.of(key(3, 2)), None, "another generation of the slot is another parent");
    assert_eq!(ties.attach(tie(key(3, 1), key(5, 1))), Err(TWICE));
    assert_eq!(ties.attach(tie(key(6, 1), key(6, 1))), Err(SELF_CHILD));
    assert!(ties.copied(key(3, 1), 9));
    assert!(ties.copied(key(3, 1), 4));
    assert_eq!(ties.of(key(3, 1)).unwrap().last_copy, 9, "the copy fence only rises");
    assert!(!ties.copied(key(8, 1), 1));
    assert_eq!(ties.detach(key(3, 1)).unwrap().child, key(4, 1));
    assert!(ties.is_empty());
    assert_eq!(ties.detach(key(3, 1)), None);
}
