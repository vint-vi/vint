//! The balance rows of the objects outside the book.

use super::*;

#[test]
fn a_kind_made_and_freed_many_times_returns_to_its_start() {
    let kinds = Mutex::new(Vec::new());
    change(&kinds, "a::b::Fence", |k| k.made += 1);
    let start = read(&kinds)[0].count;
    for _ in 0..1000 {
        change(&kinds, "a::b::Fence", |k| k.made += 1);
        change(&kinds, "a::b::Fence", |k| k.freed += 1);
    }
    change(&kinds, "file", |k| k.made += 1);
    let rows = read(&kinds);
    assert_eq!(rows.len(), 2, "one row per kind, whatever the number of objects");
    assert_eq!((rows[0].name, rows[0].count, rows[0].note.as_str()), ("live.Fence", start, "made=1001 freed=1000"));
    assert_eq!((rows[1].name, rows[1].count), ("live.file", 1));
}
