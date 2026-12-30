use super::*;

fn total(table: usize, total: Total) -> u64 {
    KEPT[table].totals[total as usize].load(Relaxed)
}

/// A second fill is seen in the frame of the first and the one after, not
/// when the set comes back two frames later.
#[test]
fn a_set_that_comes_back_is_not_a_second_fill() {
    first(3, 700, 10);
    assert!(seen(3, 700, 10));
    assert!(seen(3, 700, 11));
    assert!(!seen(3, 700, 12), "the same set, two frames later");
    assert!(!seen(3, 900, 10), "the other set");
}

/// Only a list that bound the table since its first fill, and was handed over
/// after that, makes a second fill late.
#[test]
fn a_second_fill_knows_whether_a_reader_was_handed_over() {
    const TABLE: usize = 7;
    let (index, reader, other) = (5_000u32, 0x1000usize, 0x2000usize);
    executed(reader);
    first(TABLE, index, 1);
    bound(index * 32, reader);
    second(TABLE, false, (0, 0));
    assert_eq!(total(TABLE, Total::Handed), 0, "handed over before it bound the table");
    executed(other);
    second(TABLE, false, (1, 40));
    assert_eq!(total(TABLE, Total::Handed), 0, "another list");
    executed(reader);
    second(TABLE, true, (3, 41));
    assert_eq!(total(TABLE, Total::Handed), 1);
    let row = [Total::First, Total::Second, Total::Written, Total::Differs, Total::DiffersMany].map(|t| total(TABLE, t));
    assert_eq!(row, [1, 3, 1, 2, 1]);
    assert!(render().contains("7\t1\t3\t1\t0\t2\t1\t1\t41\n"));
    // The next first fill forgets the readers.
    first(TABLE, index + 64, 2);
    second(TABLE, false, (0, 0));
    assert_eq!(total(TABLE, Total::Handed), 1);
}

/// Every word of the title's tables finds its own table; another finds none.
#[test]
fn a_table_word_finds_its_table() {
    for table in 20..TABLES {
        keep((table as u32 * 1024 + 100_000) * 32, table);
    }
    for table in 20..TABLES {
        assert_eq!(table_of((table as u32 * 1024 + 100_000) * 32), Some(table));
    }
    assert_eq!(table_of(99 * 32), None);
}
