use std::collections::HashMap;

use super::system::{Counters, Cpu, HEADER, Process, cpu, engine, largest, processes, row};

fn process(name: &str, created: u64, busy: u64) -> Process {
    Process { name: name.into(), created, busy }
}

#[test]
fn the_list_is_read_record_by_record() {
    let mut buffer = vec![0u8; 0x300];
    let base = 0x10_000usize;
    let mut put = |at: usize, value: u64| buffer[at..at + 8].copy_from_slice(&value.to_le_bytes());
    for (at, next, busy, id) in [(0usize, 0x100u64, 70u64, 0u64), (0x100, 0, 5, 42)] {
        put(at, next);
        put(at + 0x20, 9);
        put(at + 0x28, busy);
        put(at + 0x30, 1);
        put(at + 0x50, id);
    }
    put(0x138, 6);
    put(0x140, (base + 0x200) as u64);
    for (n, unit) in "abc".encode_utf16().enumerate() {
        buffer[0x200 + n * 2..0x202 + n * 2].copy_from_slice(&unit.to_le_bytes());
    }
    let read = processes(&buffer, base);
    assert_eq!(read[&0], process("", 9, 71));
    assert_eq!(read[&42], process("abc", 9, 6));
    assert!(processes(&[], base).is_empty());
}

#[test]
fn the_game_and_the_others_are_shares_of_the_whole_pc() {
    // Two processors for one second: 2e7 units. Idle for half of them.
    let before = HashMap::from([(0, process("", 0, 0)), (7, process("game", 1, 0)), (8, process("other", 1, 0)), (9, process("gone", 1, 0))]);
    let now = HashMap::from([
        (0, process("", 0, 10_000_000)),
        (7, process("game", 1, 6_000_000)),
        (8, process("other", 1, 3_000_000)),
        (9, process("new under an old id", 2, 9_000_000)),
    ]);
    let used = cpu(&before, &now, 7, 1.0, 2);
    assert_eq!((used.pc, used.game, used.others), (50.0, 30.0, 20.0));
    assert_eq!(used.top, [("other".to_owned(), 15.0)]);
}

#[test]
fn programs_of_one_name_are_summed_and_small_ones_left_out() {
    let top = largest([("a", 1.0), ("b", 1.5), ("a", 1.0), ("c", 0.1)].into_iter());
    assert_eq!(top, [("a".to_owned(), 2.0), ("b".to_owned(), 1.5)]);
}

#[test]
fn a_gpu_instance_names_its_process_and_engine() {
    assert_eq!(engine("pid_4312_luid_0x0_0x1_phys_0_eng_0_engtype_3D"), Some((4312, 0)));
    assert_eq!(engine("pid_4_luid_0x0_0x1_phys_0_eng_3_engtype_Compute 1"), Some((4, 1)));
    assert_eq!(engine("pid_4_luid_0x0_0x1_phys_0_eng_3_engtype_Copy"), None);
    assert_eq!(engine("total"), None);
}

#[test]
fn a_row_has_every_column_and_leaves_a_missing_counter_empty() {
    let counters = Counters { single: [Some(3.0), None, Some(0.5), None, None, None], ..Counters::default() };
    let line = row(1.0, &Cpu::default(), &counters, true);
    assert_eq!(line.matches('\t').count(), HEADER.matches('\t').count());
    assert!(line.starts_with("1.0\t0.0\t0.0\t0.0\t3.0\t\t0.5\t\t\t\t0.0\t0.0\t1\t-\t-"));
}

/// The live counters of this PC, two seconds.
#[cfg(windows)]
#[test]
fn the_file_fills_on_a_live_pc() {
    let dir = tempfile::tempdir().unwrap();
    super::system::start(dir.path(), std::time::Instant::now());
    std::thread::sleep(std::time::Duration::from_millis(3_500));
    let text = std::fs::read_to_string(dir.path().join("system.tsv")).unwrap();
    println!("{text}");
    let line: Vec<_> = text.lines().nth(1).unwrap().split('\t').collect();
    assert!(line[1].parse::<f64>().unwrap() > 0.0 && line[1].parse::<f64>().unwrap() <= 100.0);
}
