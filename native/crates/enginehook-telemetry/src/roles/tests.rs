use super::*;

const ENTRIES: [Entry; 3] = [
    Entry { begin: 0x1000, end: 0x1100, role: Role::Render },
    Entry { begin: 0x2000, end: 0x2200, role: Role::Jobs0 },
    Entry { begin: 0x3000, end: 0x3010, role: Role::Record },
];

#[test]
fn the_outermost_entry_names_the_thread() {
    assert_eq!(of_stack(&[0x9000, 0x3005, 0x1010, 0x8000], &ENTRIES), Some(Role::Render));
    assert_eq!(of_stack(&[0x9000, 0x2000], &ENTRIES), Some(Role::Jobs0));
    assert_eq!(of_stack(&[0x9000, 0x2200], &ENTRIES), None, "the end is outside");
    assert_eq!(of_stack(&[], &ENTRIES), None);
}

#[test]
fn job_workers_split_by_queue() {
    assert_eq!([0, 1, 2, 3].map(of_queue), [Role::Jobs0, Role::Jobs1, Role::Title, Role::Audio]);
}

#[test]
fn names_round_trip_in_order() {
    for (i, role) in Role::ALL.into_iter().enumerate() {
        assert_eq!(role as usize, i);
        assert_eq!(Role::from_name(role.name()), Some(role));
    }
    assert_eq!(Role::from_name("nobody"), None);
}

#[test]
fn the_table_reuses_the_slot_of_a_dead_thread() {
    record(u32::MAX - 1, Role::Audio);
    assert_eq!(role_of(u32::MAX - 1), Some(Role::Audio));
    record(u32::MAX - 1, Role::Record);
    assert_eq!(role_of(u32::MAX - 1), Some(Role::Record));
    forget(u32::MAX - 1);
    assert_eq!(role_of(u32::MAX - 1), None);
}

/// A live thread is named from its stack, and its word of thread-local
/// storage is read the way the job workers' queue id is.
#[cfg(windows)]
#[test]
fn a_scan_names_a_live_thread_from_its_stack() {
    use std::sync::mpsc::channel;

    #[inline(never)]
    fn body(ready: &std::sync::mpsc::Sender<u32>, quit: &std::sync::mpsc::Receiver<()>) -> Role {
        ready.send(crate::perf::thread_id()).unwrap();
        quit.recv().unwrap();
        std::hint::black_box(current())
    }
    let (ready, tid) = channel();
    let (go, quit) = channel();
    let thread = std::thread::spawn(move || body(&ready, &quit));
    let tid = tid.recv().unwrap();
    let begin = body as *const () as usize;
    let facts = Facts {
        // Any start address counts as the title's here.
        title: (0, usize::MAX),
        entries: vec![Entry { begin, end: begin + 0x400, role: Role::Placement }],
        queue_id: (0, 0),
    };
    let mut scanner = Scanner::new(facts, (0, 0));
    for _ in 0..50 {
        scanner.scan([(tid, "", 1usize)].into_iter());
        if role_of(tid) == Some(Role::Placement) {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
    assert_eq!(role_of(tid), Some(Role::Placement));
    go.send(()).unwrap();
    assert_eq!(thread.join().unwrap(), Role::Placement, "the thread reads its own role");
    scanner.scan(std::iter::empty());
    assert_eq!(role_of(tid), None, "a dead thread is forgotten");
}
