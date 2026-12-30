use enginehook_seam::sitetable::{Field, SiteTable};

use super::install::{Fact, decode, ring};
use super::*;

const ROWS: &str = include_str!("../../sites/group-ahead.toml");

fn table() -> SiteTable {
    SiteTable::parse(ROWS).expect("the rows parse")
}

fn row(name: &str) -> usize {
    table().sites.iter().position(|site| site.name == name).unwrap()
}

#[test]
fn the_rows_decode_to_the_ring_and_a_row_naming_other_facts_is_refused() {
    let table = table();
    assert!(table.verify_sites().is_empty());
    let rows: Vec<_> = table.sites.iter().map(|site| decode(site).expect("decodes")).collect();
    assert_eq!(rows[0].fact, Fact::Context { rva: 0x75D_F298 });
    let found = ring(&rows, 0x1_0000_0000).unwrap();
    let context = 0x1_075D_F298;
    assert_eq!((found.records, found.read, found.count), (context + 0x10, context + 0x1B2C, context + 0x1B30));
    // The records end where the ring's own words begin.
    assert!(found.records + found.places as usize * found.record_size <= found.read);
    assert_eq!(ring(&rows[1..], 0).err().map(|r| r.name()), Some("group-ahead-site-row"));
    for (name, key, value) in [
        ("context", "context_rva", 0x75D_F2A0),
        ("records", "records_at", 0x18),
        ("index", "read_at", 0x1B28),
        ("index", "places", 0x61),
        ("record", "record_size", 0x50),
        ("record", "queue_at", 8),
        ("record", "entries_at", 0x18),
        ("record", "room_at", 0x1C),
        ("record", "first_at", 0x20),
        ("record", "entry_count_at", 0x18),
        ("count", "count_at", 0x1B34),
        ("walk", "entry_size", 0x48),
        ("walk", "flag_at", 0x20),
        ("list", "list_at", 0x10),
    ] {
        let mut table = table.clone();
        table.sites[row(name)].fields.insert(key.into(), Field::Int(value));
        assert_eq!(decode(&table.sites[row(name)]).err().map(|r| r.name()), Some("group-ahead-site-row"), "{name}.{key}");
    }
    let mut table = table.clone();
    table.sites[0].fields.insert("form".into(), Field::Str("ring".into()));
    assert!(decode(&table.sites[0]).is_err());
}

const QUEUE: usize = 0x1000;
const OTHER: usize = 0x2000;
const ROOM: usize = 0x100;

/// A ring as the title lays it out, by the product's own rows.
struct Fake {
    context: Vec<u64>,
    /// One array of entries for each record used.
    entries: Vec<Vec<u64>>,
    ring: Ring,
}

impl Fake {
    fn new() -> Self {
        let table = table();
        let rows: Vec<_> = table.sites.iter().map(|site| decode(site).unwrap()).collect();
        let Fact::Context { rva } = rows[0].fact else { unreachable!() };
        let context = vec![0u64; 0x1B40 / 8];
        let ring = ring(&rows, (context.as_ptr() as usize).wrapping_sub(rva)).unwrap();
        Fake { context, entries: Vec::new(), ring }
    }

    fn word(&mut self, at: usize, value: u32) {
        assert!(at + 4 <= self.context.len() * 8);
        // SAFETY: inside the context.
        unsafe { self.context.as_mut_ptr().cast::<u8>().add(at).cast::<u32>().write(value) };
    }

    /// Fills `place`: entries from `first` on, each a kind, a flag and a list.
    fn packet(&mut self, place: usize, queue: usize, first: usize, all: &[(u8, u8, usize)]) {
        let mut entries = vec![0u64; ROOM * 0x50 / 8];
        for (n, (kind, flag, list)) in all.iter().enumerate() {
            let at = (first + n) % ROOM * 0x50 / 8;
            entries[at] = u64::from(*kind);
            entries[at + 1] = *list as u64;
            entries[at + 5] = u64::from(*flag);
        }
        let at = 0x10 + place * 0x48;
        self.context[at / 8] = queue as u64;
        self.context[at / 8 + 2] = entries.as_ptr() as u64;
        self.word(at + 0x18, ROOM as u32);
        self.word(at + 0x1C, first as u32);
        self.word(at + 0x20, all.len() as u32);
        self.entries.push(entries);
    }

    fn at(&mut self, read: u32, count: u32) {
        self.word(0x1B2C, read);
        self.word(0x1B30, count);
    }

    fn look(&self, lists: &[usize]) -> Look {
        let lists: Vec<This> = lists.iter().map(|list| *list as This).collect();
        // SAFETY: the ring built here.
        unsafe { self.ring.look(QUEUE, &lists) }
    }
}

fn next(lists: &[usize]) -> Look {
    Look::Next(NextGroup::new(&lists.iter().map(|list| *list as This).collect::<Vec<_>>()).unwrap())
}

/// The group in work at `read`, `behind` at the next place.
fn fake(read: u32, behind: &[(u8, u8, usize)]) -> Fake {
    let mut fake = Fake::new();
    fake.packet(read as usize, QUEUE, 0, &[(0, 1, 8), (0, 0, 16)]);
    fake.packet((read as usize + 1) % 0x60, QUEUE, 0, behind);
    fake.at(read, 1);
    fake
}

#[test]
fn the_next_group_is_read_where_it_stands() {
    let mut ring = fake(3, &[(0, 0, 24)]);
    assert_eq!(ring.look(&[8, 16]), next(&[24]));
    ring.at(3, 94);
    assert_eq!(ring.look(&[8, 16]), next(&[24]));
    assert_eq!(fake(0x5F, &[(0, 0, 24), (0, 0, 32)]).look(&[8, 16]), next(&[24, 32]), "the ring goes round");
    // The entries go round in their array too.
    let mut ring = fake(0, &[]);
    ring.packet(1, QUEUE, ROOM - 1, &[(0, 0, 24), (0, 0, 32), (0, 0, 40)]);
    assert_eq!(ring.look(&[8, 16]), next(&[24, 32, 40]));
}

#[test]
fn nothing_is_read_past_an_empty_ring_or_one_nearly_full() {
    let mut ring = fake(3, &[(0, 0, 24)]);
    ring.at(3, 0);
    assert_eq!(ring.look(&[8, 16]), Look::None);
    ring.at(3, 95);
    assert_eq!(ring.look(&[8, 16]), Look::Other, "the place in work may be filled again");
    ring.at(0x60, 1);
    assert_eq!(ring.look(&[8, 16]), Look::Other);
}

/// A call that is not all its packet has left to submit.
#[test]
fn a_call_with_more_behind_it_in_its_packet_takes_nothing() {
    let mut ring = fake(3, &[(0, 0, 24)]);
    for lists in [&[8][..], &[16], &[16, 8], &[8, 16, 24], &[40]] {
        assert_eq!(ring.look(lists), Look::NotLast, "{lists:?}");
    }
    for own in [[(0, 0, 8), (0, 1, 16)], [(0, 0, 8), (1, 0, 16)], [(3, 0, 8), (0, 0, 16)]] {
        ring.packet(3, QUEUE, 0, &own);
        assert_eq!(ring.look(&[8, 16]), Look::NotLast, "{own:?}");
    }
    ring.packet(3, OTHER, 0, &[(0, 0, 8), (0, 0, 16)]);
    assert_eq!(ring.look(&[8, 16]), Look::NotLast);
}

#[test]
fn a_next_packet_that_is_no_plain_group_of_the_queue_is_left() {
    let five: Vec<_> = (0..5).map(|n| (0, 0, 24 + 8 * n)).collect();
    for behind in [&[(2, 0, 24)][..], &[(1, 0, 24)], &[(3, 0, 24)], &[(0, 1, 24)], &[(0, 0, 24), (0, 1, 32)], &five, &[]] {
        assert_eq!(fake(3, behind).look(&[8, 16]), Look::Other, "{behind:?}");
    }
    let mut ring = fake(3, &[]);
    ring.packet(4, OTHER, 0, &[(0, 0, 24)]);
    assert_eq!(ring.look(&[8, 16]), Look::Other, "a compute queue's");
    ring.packet(4, 0, 0, &[]);
    assert_eq!(ring.look(&[8, 16]), Look::Other, "the thread's end");
}
