//! Which group of the title goes with the one before it, and how its own call
//! finds it. Device-free; the way through the title's slot is in
//! `tests_upload_cycle.rs`.

use windows::Win32::Graphics::Direct3D12::ID3D12CommandList;

use super::*;
use crate::console::labels::LabelSync;
use crate::error::Error;

/// A list that only answers what a group is asked.
struct Asked {
    work: u32,
    commands: bool,
    sync: LabelSync,
    update: bool,
    sealed: bool,
    faulted: bool,
    submitted: u64,
    unsynced: [bool; 2],
}

fn asked(work: u32) -> Asked {
    Asked { work, commands: true, sync: LabelSync::EMPTY, update: false, sealed: false, faulted: false, submitted: 0, unsynced: [false; 2] }
}

impl Submitted for Asked {
    fn faulted(&self) -> bool {
        self.faulted
    }
    fn sealed(&self) -> bool {
        self.sealed
    }
    fn handle(&self, _: usize) -> Result<ID3D12CommandList> {
        Err(named("console-list-native-missing"))
    }
    fn close_for_submission(&mut self) -> Result<()> {
        unreachable!("a group asked about is not closed")
    }
    fn ready(&self) -> Result<()> {
        Ok(())
    }
    fn submitted_value(&self) -> u64 {
        self.submitted
    }
    fn mark_submitted(&mut self, _: u64) {}
    fn update_waits(&self) -> bool {
        self.update
    }
    fn read_labels(&self, _: usize, read: &mut dyn FnMut(&LabelSync) -> std::result::Result<(), &'static str>) -> std::result::Result<(), &'static str> {
        read(&self.sync)
    }
    fn work(&self, _: usize) -> u32 {
        self.work
    }
    fn has_commands(&self, _: usize) -> bool {
        self.commands
    }
    fn unsynced(&self) -> [bool; 2] {
        self.unsynced
    }
}

/// D3D12 lets a barrier with `SYNC_NONE` before follow no use of its resource
/// in the same execute, and one with `SYNC_NONE` after come before none.
#[test]
fn a_barrier_without_a_sync_keeps_the_groups_apart() {
    let apart = |front: [bool; 2], next: [bool; 2]| {
        let list = |unsynced| -> &'static mut dyn Submitted { Box::leak(Box::new(Asked { unsynced, ..asked(1) })) };
        bounded(&[list([false; 2]), list(front)], &[list(next), list([false; 2])])
    };
    assert!(!apart([false, false], [false, false]));
    assert!(apart([false, false], [true, false]), "the next group's resource may have been used in front");
    assert!(apart([false, true], [false, false]), "the front group's resource may be used behind");
    assert!(!apart([true, false], [false, true]), "nothing stands on that side of either");
}

fn join(mut lists: Vec<Asked>) -> bool {
    joins(&lists.iter_mut().map(|list| list as &mut dyn Submitted).collect::<Vec<_>>())
}

#[test]
fn only_a_short_group_that_waits_for_nothing_joins() {
    assert!(join(vec![asked(1)]), "the measured copy");
    assert!(join(vec![asked(3), asked(4)]));
    let mut writes = asked(1);
    writes.sync.writes.add(11, 1).unwrap();
    assert!(join(vec![writes]), "a label it writes comes earlier");
    assert!(!join(vec![asked(3), asked(5)]), "no short group");
    assert!(!join(vec![asked(crate::console::labels::UNKNOWN_WORK)]));
    let mut waits = asked(1);
    waits.sync.waits.add(8, 1).unwrap();
    assert!(!join(vec![asked(1), waits]));
    assert!(!join(vec![Asked { commands: false, ..asked(0) }]), "it executes nothing");
    assert!(!join(vec![Asked { update: true, ..asked(1) }]));
    assert!(!join(vec![Asked { sealed: true, ..asked(1) }]));
    assert!(!join(vec![Asked { faulted: true, ..asked(1) }]));
    assert!(!join(vec![Asked { submitted: 256, ..asked(1) }]));
}

fn group(lists: &[usize]) -> Vec<This> {
    lists.iter().map(|at| *at as This).collect()
}

fn shape(error: Error) -> &'static str {
    match error {
        Error::Unsupported { shape, .. } => shape,
        other => panic!("{other:?}"),
    }
}

#[test]
fn a_group_has_one_to_four_lists() {
    assert_eq!(NextGroup::new(&[]), None);
    assert_eq!(NextGroup::new(&group(&[8, 16, 24, 32, 40])), None);
    assert_eq!(NextGroup::new(&group(&[8, 16])).unwrap().lists(), group(&[8, 16]));
}

/// The title's call for a group taken along finds it once; other lists are
/// not it; a part of it, or another order, is a stop.
#[test]
fn the_title_s_own_call_claims_the_group_once() {
    let ahead = Ahead::default();
    let taken = group(&[8, 16]);
    assert_eq!(ahead.claim(&taken).unwrap(), None);
    ahead.keep(NextGroup::new(&taken).unwrap(), 512).unwrap();
    assert_eq!(ahead.claim(&group(&[24])).unwrap(), None, "another thread's lists");
    for other in [&[8][..], &[16, 8], &[8, 16, 24], &[24, 8]] {
        assert_eq!(shape(ahead.claim(&group(other)).unwrap_err()), DIFFERS);
    }
    assert_eq!(shape(ahead.keep(NextGroup::new(&group(&[24])).unwrap(), 768).unwrap_err()), UNCLAIMED);
    assert_eq!(ahead.claim(&taken).unwrap(), Some(512));
    assert_eq!(ahead.claim(&taken).unwrap(), None);
}

/// Nothing is taken without a group in the ring, when it is no list of ours,
/// or when it names a list of the call itself.
#[test]
fn a_group_that_is_not_there_or_not_ours_is_left_to_its_own_call() {
    let ahead = Ahead::default();
    let next = |lists: &[usize]| Look::Next(NextGroup::new(&group(lists)).unwrap());
    // An object whose table is not a list's.
    static FOREIGN: crate::object::Table<3> = crate::object::Table(crate::object::missing_table::<0, 3>());
    let foreign = crate::object::Object::new(&FOREIGN);
    let foreign = std::ptr::from_ref(&foreign) as usize;
    let entries = group(&[8]);
    for look in [Look::None, Look::NotLast, Look::Other, next(&[8]), next(&[foreign]), next(&[0])] {
        let mut targets = submission::targets(&[], ListKind::Direct).unwrap();
        assert_eq!(ahead.take(look, &entries, &mut targets), None, "{look:?}");
        assert_eq!(targets.as_mut().len(), 0);
    }
}
