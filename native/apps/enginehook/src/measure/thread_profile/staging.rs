//! Whether the title reads streamed chunks kept in RAM once they are loaded,
//! by store: the GPU content (class B) and the engine's own objects (class A). Between two full walks a small sample of them rests out
//! of the working set; a page back in it was touched meanwhile. Nothing is
//! protected, so a read of the title's or of the kernel's costs one soft
//! fault and never fails. Who reads is the chunk probe's answer;
//! this says how much of it.

use std::collections::{BTreeMap, HashSet};

use enginehook_adapter::streamed_chunks::{Class, RamBlock};

use super::commit::{Line, line};

/// The most ranges of one store in a sample, and the most bytes of one block.
const RANGES: usize = 16;
const LONGEST: usize = 256 << 10;
const PAGE: usize = super::RESIDENT_PAGE;

/// What a pass walks: the chunk class and the sections of its rows.
#[derive(Clone, Copy, Debug)]
pub struct Walked {
    class: Class,
    held: &'static str,
    touched: &'static str,
}

/// The GPU objects' source bytes.
pub const CONTENT: Walked = Walked { class: Class::Staging, held: "staging", touched: "staging-touched" };
/// The engine's own objects.
pub const OBJECTS: Walked = Walked { class: Class::Objects, held: "objects", touched: "objects-touched" };

/// A resting range of a block.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Rest {
    pub block: RamBlock,
    pub at: usize,
    pub bytes: usize,
}

/// What is carried from one full walk to the next.
#[derive(Default)]
pub struct State {
    round: usize,
    /// Every block of the last walk, by base and generation: one that was
    /// there then has been loaded and uploaded since.
    seen: HashSet<(usize, u64)>,
    resting: Vec<Rest>,
}

/// Up to [`RANGES`] ranges per store, spread over its settled blocks; `round`
/// moves the start and the part of a longer block.
pub fn pick(blocks: &[RamBlock], settled: &dyn Fn(&RamBlock) -> bool, round: usize) -> Vec<Rest> {
    let mut stores = BTreeMap::<String, Vec<RamBlock>>::new();
    for block in blocks.iter().filter(|b| b.bytes >= PAGE && settled(b)) {
        stores.entry(store_name(block)).or_default().push(*block);
    }
    let mut out = Vec::new();
    for held in stores.values() {
        let taken = held.len().min(RANGES);
        for n in 0..taken {
            let block = held[(n * held.len() / taken + round) % held.len()];
            let parts = block.bytes.div_ceil(LONGEST);
            let offset = (round + n) % parts * LONGEST;
            out.push(Rest { block, at: block.base + offset, bytes: (block.bytes - offset).min(LONGEST) & !(PAGE - 1) });
        }
    }
    out.retain(|r| r.bytes != 0);
    out
}

/// The rows of a sample: per store the ranges touched, the bytes that rested
/// and the bytes touched. A block given back meanwhile says nothing.
pub fn judge(section: &'static str, resting: &[Rest], live: &HashSet<(usize, u64)>, touched: &mut dyn FnMut(usize, usize) -> u64) -> Vec<Line> {
    let mut rows = BTreeMap::<String, (u64, u64, u64)>::new();
    for rest in resting.iter().filter(|r| live.contains(&(r.block.base, r.block.generation))) {
        let bytes = touched(rest.at, rest.bytes);
        let row = rows.entry(store_name(&rest.block)).or_default();
        *row = (row.0 + u64::from(bytes != 0), row.1 + rest.bytes as u64, row.2 + bytes);
    }
    rows.into_iter().map(|(store, (n, slept, bytes))| line(section, store, n, slept).resident(bytes)).collect()
}

/// `title+0x<store vtable>`, with the file type once a map of it was asked:
/// the report knows the names. The slab's blocks belong to no one store.
fn store_name(block: &RamBlock) -> String {
    match (block.slab, block.store, block.file_type) {
        (true, ..) => "small-chunks".into(),
        (_, 0, _) => "no-store".into(),
        (_, store, Some(file_type)) => format!("title+{store:#x} type {file_type:#04x}"),
        (_, store, None) => format!("title+{store:#x}"),
    }
}

/// The rows of this full walk: every store's blocks, committed and in RAM,
/// and what was touched of the last sample. Then starts the next one.
pub fn pass(state: &mut State, walked: Walked, resident: &dyn Fn(usize) -> u64) -> Vec<Line> {
    let blocks = enginehook_adapter::streamed_chunks::ram_blocks(walked.class);
    let live: HashSet<_> = blocks.iter().map(|b| (b.base, b.generation)).collect();
    let mut rows = judge(walked.touched, &state.resting, &live, &mut |at, bytes| super::sys::resident(at, bytes, None).0);
    let mut stores = BTreeMap::<String, (u64, u64, u64)>::new();
    for block in &blocks {
        let row = stores.entry(store_name(block)).or_default();
        *row = (row.0 + 1, row.1 + block.bytes as u64, row.2 + resident(block.base));
    }
    rows.extend(stores.into_iter().map(|(store, (n, bytes, held))| line(walked.held, store, n, bytes).resident(held)));
    state.round += 1;
    state.resting = pick(&blocks, &|b| state.seen.contains(&(b.base, b.generation)), state.round);
    for rest in &state.resting {
        super::sys::rest(rest.at, rest.bytes);
    }
    state.seen = live;
    rows
}

#[cfg(test)]
mod tests {
    use super::*;

    fn block(base: usize, bytes: usize, store: usize) -> RamBlock {
        RamBlock { base, bytes, store, file_type: None, slab: false, generation: base as u64 + 1 }
    }

    #[test]
    fn a_sample_is_small_spread_and_inside_its_blocks() {
        let blocks: Vec<_> = (1..=100).map(|n| block(n << 24, if n % 2 == 0 { 3 << 20 } else { 0x5000 }, n % 3)).collect();
        for round in 0..20 {
            let got = pick(&blocks, &|b| b.store != 2, round);
            assert_eq!(got.len(), 2 * RANGES);
            for r in &got {
                assert!(r.block.store != 2 && r.bytes != 0 && r.bytes <= LONGEST && r.at % PAGE == 0);
                assert!(r.at >= r.block.base && r.at + r.bytes <= r.block.base + r.block.bytes);
            }
        }
        // Later rounds rest other parts of a long block.
        let one = [block(0x100_0000, 1 << 20, 7)];
        let at: HashSet<_> = (0..4).map(|round| pick(&one, &|_| true, round)[0].at).collect();
        assert_eq!(at.len(), 4);
        assert!(pick(&one, &|_| false, 0).is_empty());
    }

    #[test]
    fn a_block_given_back_says_nothing() {
        let rest = |b: RamBlock| Rest { block: b, at: b.base, bytes: b.bytes };
        let (kept, gone) = (block(0x10000, 0x4000, 0x61), block(0x20000, 0x4000, 0x61));
        let rows = judge(CONTENT.touched, &[rest(kept), rest(gone)], &HashSet::from([(kept.base, kept.generation)]), &mut |_, _| 0x1000);
        assert_eq!(rows, [line("staging-touched", "title+0x61", 1, 0x4000).resident(0x1000)]);
    }

    #[test]
    fn a_block_is_named_by_its_store_and_type() {
        let plain = block(0x10000, 0x1000, 0x61);
        assert_eq!(store_name(&plain), "title+0x61");
        assert_eq!(store_name(&RamBlock { file_type: Some(0x0B), ..plain }), "title+0x61 type 0x0b");
        assert_eq!(store_name(&RamBlock { slab: true, ..plain }), "small-chunks");
        assert_eq!(store_name(&RamBlock { store: 0, ..plain }), "no-store");
    }

    /// The method, on this process: rested pages leave the working set, the
    /// content stays, and only what is read comes back.
    #[test]
    fn only_a_touched_page_comes_back() {
        const SIZE: usize = 4 << 20;
        use super::super::sys;
        use windows_sys::Win32::System::Memory::{MEM_COMMIT, MEM_RELEASE, MEM_RESERVE, PAGE_READWRITE, VirtualAlloc, VirtualFree};
        // SAFETY: a block of this test's own, used within its size and freed once.
        unsafe {
            let base = VirtualAlloc(std::ptr::null(), SIZE, MEM_RESERVE | MEM_COMMIT, PAGE_READWRITE).cast::<u8>();
            assert!(!base.is_null());
            base.write_bytes(0x5A, SIZE);
            assert_eq!(sys::resident(base as usize, SIZE, None).0, SIZE as u64);
            sys::rest(base as usize, SIZE);
            assert_eq!(sys::resident(base as usize, SIZE, None).0, 0);
            assert_eq!(base.add(0x3_0010).read_volatile(), 0x5A);
            let back = sys::resident(base as usize, SIZE, None).0;
            assert!((PAGE as u64..=16 * PAGE as u64).contains(&back), "{back:#x}");
            VirtualFree(base.cast(), 0, MEM_RELEASE);
        }
    }
}
