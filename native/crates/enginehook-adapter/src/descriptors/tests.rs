//! The fill walk over a fake engine object, and the compiled-in site rows.

use std::sync::atomic::{AtomicUsize, Ordering};

use enginehook_seam::sitetable::SiteTable;

use super::install::{Filler, Form, ROW_COUNT, decode, facts};
use super::walk::{Builders, Layout, Record, Sink, record, shared_counts, shared_table, table_counts, walk};

#[test]
fn a_record_decodes_page_channel_and_slot() {
    assert_eq!(record(0x0003_2005), Record { page: 5, channel: 2, slot: 3 });
    assert_eq!(record(0x03FF_B7FF), Record { page: 0x7FF, channel: 4, slot: 0x3FF });
    assert_eq!(record(0x0001_1000), Record { page: 0, channel: 1, slot: 1 });
}

/// A fake fill object: the per-page tables the layout names.
struct Fake {
    obj: Vec<u8>,
    defaults: Vec<usize>,
    nodes: Vec<[usize; 8]>,
}

const DIRTY1: usize = 0x100;
const NODE1: usize = 0x200;
const NODE2: usize = 0x300;
const DIRTY3: usize = 0x400;
const NODE3: usize = 0x500;

impl Fake {
    fn new() -> Self {
        Fake { obj: vec![0; 0x600], defaults: (0..16).map(|i| 0xF000 + i * 32).collect(), nodes: vec![[0; 8]; 4] }
    }
    fn layout(&self) -> Layout {
        let defaults = self.defaults.as_ptr() as usize;
        Layout {
            dirty1: DIRTY1,
            node1: NODE1,
            node2: NODE2,
            dirty3: DIRTY3,
            node3: NODE3,
            default1: defaults,
            default2: defaults + 5 * 8,
            default3: defaults + 10 * 8,
        }
    }
    fn put_u16(&mut self, at: usize, value: u16) {
        self.obj[at..at + 2].copy_from_slice(&value.to_le_bytes());
    }
    fn put_ptr(&mut self, at: usize, value: usize) {
        self.obj[at..at + 8].copy_from_slice(&value.to_le_bytes());
    }
    fn get_u16(&self, at: usize) -> u16 {
        u16::from_le_bytes([self.obj[at], self.obj[at + 1]])
    }
}

/// The node the fake builders hand back, and the calls they saw.
static BUILT: AtomicUsize = AtomicUsize::new(0);
static CALLS: AtomicUsize = AtomicUsize::new(0);
static LAST_SIZE: AtomicUsize = AtomicUsize::new(0);

unsafe extern "system" fn build(_obj: *mut u8, _page: u64, _old: usize, size: u64) -> usize {
    CALLS.fetch_add(1, Ordering::SeqCst);
    LAST_SIZE.store(size as usize, Ordering::SeqCst);
    BUILT.load(Ordering::SeqCst)
}

#[derive(Default)]
struct Collect(Vec<(u32, usize)>);

impl Sink for Collect {
    fn push(&mut self, slot: u32, source: usize) -> Result<(), &'static str> {
        if source == 0xDEAD {
            return Err("descriptor-address-unknown");
        }
        self.0.push((slot, source));
        Ok(())
    }
}

fn stream(sections: [&[u32]; 3]) -> Vec<u8> {
    let mut bytes = vec![0u8; 0x18];
    bytes[0x0B] = sections[0].len() as u8;
    bytes[0x0D] = sections[1].len() as u8;
    bytes[0x0F] = sections[2].len() as u8;
    for rec in sections.iter().flat_map(|s| s.iter()) {
        bytes.extend_from_slice(&rec.to_le_bytes());
    }
    bytes
}

#[test]
fn the_walk_reads_nodes_builds_dirty_pages_and_uses_defaults() {
    let mut fake = Fake::new();
    // Section 1: page 1 has a node, page 2 is dirty (built), page 3 is empty.
    fake.nodes[0][3] = 0x5000; // node + 0x18
    fake.nodes[1][3] = 0x5020;
    fake.nodes[2][7] = 0x6000; // node + 0x38
    let node_a = fake.nodes[0].as_ptr() as usize;
    let node_b = fake.nodes[1].as_ptr() as usize;
    let node_c = fake.nodes[2].as_ptr() as usize;
    fake.put_ptr(NODE1 + 8, node_a);
    fake.put_u16(DIRTY1 + 4, 0x80);
    // Section 2: page 4 has a node; page 5 falls back.
    fake.put_ptr(NODE2 + 32, node_a);
    // Section 3: page 6 has a node; page 7 dirty but the builder returns null.
    fake.put_ptr(NODE3 + 48, node_c);
    fake.put_u16(DIRTY3 + 14, 0x40);
    let layout = fake.layout();
    let builders = Builders { section1: build, section3: build };
    let records = stream([
        &[0x0000_0001, 0x0001_0002, 0x0002_9003],
        &[0x0003_0004, 0x0004_1005],
        &[0x0005_0006, 0x0006_0007],
    ]);
    CALLS.store(0, Ordering::SeqCst);
    let mut sink = Collect::default();
    BUILT.store(node_b, Ordering::SeqCst);
    // The section-3 dirty page builds after section 1; both builds share the
    // fake, so section 3 reads the same node (`+0x38` = 0).
    // SAFETY: the fake object and the record stream are live local buffers of the sizes `walk`
    // reads.
    unsafe { walk(&layout, &builders, fake.obj.as_mut_ptr(), records.as_ptr(), table_counts(records.as_ptr()), &mut sink) }.unwrap();
    let defaults = &fake.defaults;
    assert_eq!(
        sink.0,
        vec![
            (0, 0x5000),        // node + 0x18
            (1, 0x5020),        // dirty page built, its node + 0x18
            (2, defaults[4]),  // no node, channel 4 (bit 15)
            (3, 0x5000),        // section 2 node
            (4, defaults[5 + 1]), // section 2 default, channel 1
            (5, 0x6000),        // section 3 node + 0x38
            (6, 0),             // section 3 built node (+0x38 of node_b)
        ]
    );
    assert_eq!(CALLS.load(Ordering::SeqCst), 2, "one build per dirty page");
    assert_eq!(fake.get_u16(DIRTY1 + 4), 0, "the dirty word is cleared");
    assert_eq!(fake.get_u16(DIRTY3 + 14), 0);
    assert_eq!(LAST_SIZE.load(Ordering::SeqCst), 0x40, "the builder gets the dirty word");
    let stored = usize::from_le_bytes(fake.obj[NODE1 + 16..NODE1 + 24].try_into().unwrap());
    assert_eq!(stored, node_b, "the built node is stored back");
}

/// A shared table's record names its stream (two tag bits aside) and its
/// table; sections 1 and 2 have two counts each, and the records follow.
#[test]
fn a_shared_tables_record_is_walked_with_its_five_counts() {
    let mut fake = Fake::new();
    fake.nodes[0][3] = 0x5000;
    let node = fake.nodes[0].as_ptr() as usize;
    fake.put_ptr(NODE1 + 8, node);
    let mut records = stream([&[0x0000_0001], &[0x0002_1005], &[0x0004_0007]]);
    records[0x0A] = 1;
    records[0x0C] = 1;
    // The second counts' records, behind their section's first.
    records.splice(0x1C..0x1C, 0x0001_0002u32.to_le_bytes());
    records.splice(0x24..0x24, 0x0003_9006u32.to_le_bytes());
    // The stream must stand on four bytes: its low bits are the tag's.
    let words: Vec<u32> = records.chunks(4).map(|b| u32::from_le_bytes(b.try_into().unwrap())).collect();
    let set = [0usize, words.as_ptr() as usize | 2, 0x7_0000];
    // SAFETY: a local record of three words.
    let (at, table) = unsafe { shared_table(set.as_ptr().cast()) };
    assert_eq!((at as usize, table), (words.as_ptr() as usize, 0x7_0000));
    // SAFETY: the local stream.
    let counts = unsafe { shared_counts(at) };
    assert_eq!(counts, [2, 2, 1]);
    let layout = fake.layout();
    let builders = Builders { section1: build, section3: build };
    let mut sink = Collect::default();
    // SAFETY: local buffers of the sizes `walk` reads; no page is dirty.
    unsafe { walk(&layout, &builders, fake.obj.as_mut_ptr(), at, counts, &mut sink) }.unwrap();
    let d = &fake.defaults;
    assert_eq!(sink.0, [(0, 0x5000), (1, d[0]), (2, d[5 + 1]), (3, d[5 + 4]), (4, d[10])]);
}

#[test]
fn a_refused_source_stops_the_walk() {
    let mut fake = Fake::new();
    fake.defaults[0] = 0xDEAD;
    let layout = fake.layout();
    let builders = Builders { section1: build, section3: build };
    let records = stream([&[0x0000_0001, 0x0001_0002], &[], &[]]);
    let mut sink = Collect::default();
    // SAFETY: as above: local buffers.
    let result = unsafe { walk(&layout, &builders, fake.obj.as_mut_ptr(), records.as_ptr(), table_counts(records.as_ptr()), &mut sink) };
    assert_eq!(result, Err("descriptor-address-unknown"));
    assert!(sink.0.is_empty());
}

#[test]
fn the_compiled_rows_name_the_contract_sites() {
    let table = SiteTable::parse(include_str!("../../sites/descriptors.toml")).unwrap();
    assert_eq!(table.by_seam(super::SEAM).count(), ROW_COUNT);
    let rows: Vec<_> = table.by_seam(super::SEAM).map(|entry| decode(entry, 0x1_4000_0000).unwrap()).collect();
    let calls: Vec<_> = rows
        .iter()
        .filter_map(|row| match row.form {
            Form::Call(filler) => Some((row.rva, filler)),
            _ => None,
        })
        .collect();
    assert_eq!(calls, vec![(0x321d3, Filler::A), (0x248c413, Filler::A), (0x248c7d3, Filler::B)]);
    let shared: Vec<_> = rows.iter().filter(|row| row.form == Form::Shared).map(|row| row.rva).collect();
    assert_eq!(shared, [0x4fd29e0], "the shared tables' writer is replaced at its entry");
    let facts = facts(&rows, 0x1_4000_0000).unwrap();
    assert_eq!(facts.layout.node1, 0x40);
    assert_eq!(facts.layout.dirty1, 0x6200);
    assert_eq!(facts.layout.node2, 0x39c0);
    assert_eq!(facts.layout.dirty3, 0x70c0);
    assert_eq!(facts.layout.node3, 0x5540);
    assert_eq!(facts.layout.default1, 0x1_475E_7540);
    assert_eq!(facts.layout.default3, 0x1_475E_7598);
    assert_eq!(facts.a.section1 as usize, 0x1_44D9_F1F0);
    assert_eq!(facts.b.section3 as usize, 0x1_44EE_CB30);
    // A table missing a row is refused whole.
    assert!(facts_of(&rows[1..]).is_err());
}

fn facts_of(rows: &[super::install::Row<'_>]) -> Result<(), enginehook_contract::refusal::Refusal> {
    facts(rows, 0).map(|_| ())
}
