//! Device-free: where a queue stands, what holds it, and when a stall prints.

use super::*;

const A: usize = 0xA0;
const B: usize = 0xB0;

fn queue(name: &str, commands: &[Command]) -> Queue {
    Queue { raw: 0, name: name.into(), commands: commands.iter().copied().collect() }
}

fn wait(fence: usize, value: u64) -> Command {
    Command::Wait { fence, value }
}

fn signal(fence: usize, value: u64) -> Command {
    Command::Signal { fence, value }
}

fn execute(n: u64) -> Command {
    Command::Execute { n, lists: 1 }
}

fn name(fence: usize) -> String {
    format!("f{fence:x}")
}

#[test]
fn a_queue_stands_after_its_last_completed_signal() {
    let q = queue("q", &[execute(1), signal(A, 1), wait(B, 5), execute(2), signal(A, 2)]);
    let at = |a, b| move |f: usize| if f == A { a } else { b };
    assert_eq!(stand(&q.commands, &at(0, 0)), Stand::Execute { n: 1, lists: 1 });
    assert_eq!(stand(&q.commands, &at(1, 4)), Stand::Wait { fence: B, value: 5 });
    assert_eq!(stand(&q.commands, &at(1, 5)), Stand::Execute { n: 2, lists: 1 });
    assert_eq!(stand(&q.commands, &at(2, 5)), Stand::Idle);
}

#[test]
fn the_chain_ends_at_the_execute_that_holds_it() {
    let queues = [queue("direct", &[wait(A, 3), execute(9)]), queue("copy", &[execute(7), signal(A, 3)])];
    let out = chain(&queues, 0, &|_| 2, &name);
    assert_eq!(out, "direct waits fa0>=3 (completed 2) from copy: execute 7 of 1 lists handed over and not finished, no wait before it");
}

#[test]
fn a_wait_cycle_and_a_missing_signal_are_named() {
    let queues = [
        queue("direct", &[wait(A, 1), execute(1), signal(B, 1)]),
        queue("compute", &[wait(B, 1), execute(2), signal(A, 1)]),
        queue("copy", &[wait(0xC0, 4)]),
    ];
    let of = |at| chain(&queues, at, &|_| 0, &name);
    assert_eq!(of(0), "direct waits fa0>=1 (completed 0) from compute waits fb0>=1 (completed 0) from direct: CYCLE");
    assert!(of(2).contains("fc0>=4 (completed 0) from no queue"), "{}", of(2));
}

/// Two compute queues write one label in consecutive frames (the hang): the
/// wait for the older value belongs to the queue that hangs before signalling
/// it, not to the queue that signals the newer one after its own wait for the
/// direct queue.
#[test]
fn a_label_two_queues_write_is_held_by_the_lowest_value_that_reaches() {
    let queues = [
        queue("direct", &[wait(A, 5), execute(9), signal(B, 6), wait(A, 6)]),
        queue("compute1", &[wait(B, 6), execute(8), signal(A, 6)]),
        queue("compute2", &[execute(7), signal(A, 5)]),
    ];
    assert_eq!((signaller(&queues, A, 5), signaller(&queues, A, 6), signaller(&queues, A, 7)), (Some(2), Some(1), None));
    let of = |at| chain(&queues, at, &|f| if f == A { 4 } else { 5 }, &name);
    assert!(of(0).ends_with("from compute2: execute 7 of 1 lists handed over and not finished, no wait before it"), "{}", of(0));
    assert!(!of(1).contains("CYCLE"), "{}", of(1));
}

#[test]
fn a_stall_prints_once_after_two_seconds_and_again_after_progress() {
    let mut stall = Stall { key: Vec::new(), since_ms: 0, printed: false, prints: 0 };
    assert!(!stall.due(&[0, 0], 0));
    assert!(!stall.due(&[0, 0], 9_000), "nothing was ever submitted");
    assert!(!stall.due(&[4, 1], 10_000));
    assert!(!stall.due(&[4, 1], 11_999));
    assert!(stall.due(&[4, 1], 12_000));
    assert!(!stall.due(&[4, 1], 20_000));
    assert!(!stall.due(&[5, 1], 20_250));
    assert!(stall.due(&[5, 1], 22_250));
}
