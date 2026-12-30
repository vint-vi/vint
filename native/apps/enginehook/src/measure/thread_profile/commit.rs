//! Who owns the process's memory: every allocation of the address space put
//! under one owner, committed and resident, so the rows add up to the private
//! commit and to the working set. The pure part: the grouping, the owners and
//! the text; `commit_pass` reads the OS.

use std::collections::BTreeMap;
use std::fmt::Write as _;

use super::{Region, STATE_COMMIT, bucket};

const PAGE_GUARD: u32 = 0x100;
const PAGE_WRITECOMBINE: u32 = 0x400;

/// One allocation (`VirtualAlloc` base): its committed bytes and what its
/// pages say of it.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Block {
    pub base: usize,
    pub commit: usize,
    /// Its first committed region: the OS heap leaves a random reserved gap
    /// before a large block.
    pub start: usize,
    pub first: usize,
    /// Write-combined pages: the driver's memory of a D3D12 heap.
    pub video: bool,
    /// A guard page: a thread's stack.
    pub guard: bool,
    /// Bytes in the working set.
    pub resident: u64,
    /// The protection of its first committed region.
    pub protect: u32,
}

/// Write-combined pages: the driver's memory of a D3D12 heap.
pub fn video(region: &Region) -> bool {
    region.protect & PAGE_WRITECOMBINE != 0
}

/// The allocations of `regions` (in address order) that hold commit.
/// `resident` answers the bytes of a region in the working set.
pub fn blocks(regions: &[Region], resident: &mut dyn FnMut(&Region) -> u64) -> Vec<Block> {
    let mut out: Vec<Block> = Vec::new();
    for r in regions.iter().filter(|r| r.state == STATE_COMMIT) {
        if out.last().is_none_or(|b| b.base != r.alloc_base) {
            out.push(Block { base: r.alloc_base, start: r.base, first: r.size, protect: r.protect, ..Block::default() });
        }
        let Some(block) = out.last_mut() else { continue };
        block.commit += r.size;
        block.resident += resident(r);
        block.video |= video(r);
        block.guard |= r.protect & PAGE_GUARD != 0;
    }
    out
}

/// The first committed words of an allocation, as the OS heap writes them.
pub const HEAD_WORDS: usize = 6;

/// What the first words of an allocation say it is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Head {
    /// A segment of the OS heap with this handle.
    HeapSegment(usize),
    /// One large block the OS heap allocated on its own.
    HeapLarge,
    Other,
}

/// Reads `words` (the first of `block`) against the two layouts the OS heap
/// uses: a segment has its signature at `+0x10` and its heap at `+0x28`; a
/// large block has its committed and reserved sizes at `+0x20` and `+0x28`.
pub fn head(block: &Block, words: &[usize; HEAD_WORDS]) -> Head {
    const SEGMENT: u32 = 0xFFEE_FFEE;
    if words[2] as u32 == SEGMENT {
        Head::HeapSegment(words[5])
    } else if words[4] == block.first && words[5] >= words[4] && words[0] != 0 && words[1] != 0 {
        Head::HeapLarge
    } else {
        Head::Other
    }
}

/// The owner of `block`. `known` names a block of ours by its base; `read`
/// answers its first words.
pub fn owner(
    block: &Block,
    process_heap: usize,
    known: &dyn Fn(usize) -> Option<String>,
    read: &dyn Fn(usize) -> Option<[usize; HEAD_WORDS]>,
) -> String {
    if block.video {
        return "video-memory".into();
    }
    if let Some(name) = known(block.base) {
        return name;
    }
    if block.guard {
        return "thread-stacks".into();
    }
    match read(block.start).map_or(Head::Other, |words| head(block, &words)) {
        Head::HeapSegment(heap) if heap == process_heap => "process-heap".into(),
        Head::HeapSegment(_) => "other-heaps".into(),
        Head::HeapLarge => "heap-large-blocks".into(),
        Head::Other => format!("{UNOWNED} {}", bucket(block.commit)),
    }
}

/// One figure of the file. The `owner` rows (private memory) add up to the
/// private commit; with the `mapped` rows (files and images) they add up to
/// the working set. `inside` rows are parts of them; `total` and `count` rows
/// are the process's, `machine` rows the whole physical memory's.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Line {
    pub section: &'static str,
    pub name: String,
    pub count: u64,
    pub bytes: u64,
    /// In RAM; `None` where it was not asked.
    pub resident: Option<u64>,
}

pub fn line(section: &'static str, name: impl Into<String>, count: u64, bytes: u64) -> Line {
    Line { section, name: name.into(), count, bytes, resident: None }
}

impl Line {
    pub fn resident(self, bytes: u64) -> Self {
        Self { resident: Some(bytes), ..self }
    }
}

/// The figures the rows have to add up to.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Whole {
    pub private: u64,
    pub working_set: u64,
}

/// The owner rows of `blocks`, `mapped` as given, and the totals with what no
/// row names: `not-walked` is what the walk did not see (page tables, what
/// changed during it), `unexplained` adds the allocations without an owner.
/// `asked`: the resident bytes were read.
pub fn breakdown(blocks: &[Block], mapped: Vec<Line>, whole: Whole, asked: bool, owner: &dyn Fn(&Block) -> String) -> Vec<Line> {
    let mut owners: BTreeMap<String, (u64, u64, u64)> = BTreeMap::new();
    for block in blocks {
        let entry = owners.entry(owner(block)).or_default();
        entry.0 += 1;
        entry.1 += block.commit as u64;
        entry.2 += block.resident;
    }
    let written = mapped.iter().filter(|l| l.section == "owner");
    let walked = owners.values().map(|o| o.1).sum::<u64>() + written.map(|l| l.bytes).sum::<u64>();
    let held = owners.values().map(|o| o.2).sum::<u64>() + mapped.iter().filter_map(|l| l.resident).sum::<u64>();
    let nameless = owners.iter().filter(|(name, _)| name.starts_with(UNOWNED)).fold((0, 0), |sum, (_, o)| (sum.0 + o.1, sum.1 + o.2));
    let missing = (whole.private.saturating_sub(walked), whole.working_set.saturating_sub(held));
    let with = |l: Line, resident: u64| if asked { l.resident(resident) } else { l };
    let mut out = vec![
        with(line("total", "private", 1, whole.private), whole.working_set),
        with(line("total", "not-walked", 1, missing.0), missing.1),
        with(line("total", "unexplained", 1, missing.0 + nameless.0), missing.1 + nameless.1),
        // The rows hold more than the total: memory released during the walk.
        // Then `unexplained` says nothing.
        with(line("total", "walked-over", 1, walked.saturating_sub(whole.private)), held.saturating_sub(whole.working_set)),
    ];
    out.extend(owners.into_iter().map(|(name, (count, bytes, held))| with(line("owner", name, count, bytes), held)));
    out.extend(mapped);
    out
}

/// The video allocations by size, the `most` sizes that hold the most bytes:
/// the driver takes command memory in blocks of one size, a heap of ours has
/// its own.
pub fn video_sizes(blocks: &[Block], most: usize, asked: bool) -> Vec<Line> {
    let mut sizes: BTreeMap<usize, (u64, u64)> = BTreeMap::new();
    for block in blocks.iter().filter(|b| b.video) {
        let entry = sizes.entry(block.commit).or_default();
        *entry = (entry.0 + 1, entry.1 + block.resident);
    }
    let mut sizes: Vec<_> = sizes.into_iter().map(|(size, (count, held))| (size as u64 * count, size, count, held)).collect();
    sizes.sort_by_key(|&(bytes, ..)| std::cmp::Reverse(bytes));
    let row = |(bytes, size, count, held)| {
        let row = line("inside", format!("video-blocks {} KiB", size >> 10), count, bytes);
        if asked { row.resident(held) } else { row }
    };
    sizes.into_iter().take(most).map(row).collect()
}

/// What the name of an allocation without an owner starts with.
pub const UNOWNED: &str = "unowned";

/// The machine's physical memory, row by row up to its total; `rest` is what
/// no row names (shared pages of the others, memory the drivers hold).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Physical {
    pub total: u64,
    pub this: u64,
    /// Shared video memory the working set does not show.
    pub video: u64,
    pub others: u64,
    pub compressed: u64,
    pub kernel: u64,
    pub available: u64,
}

pub fn machine(p: &Physical) -> Vec<Line> {
    let rows = [
        ("this-process", p.this),
        ("video-shared-not-in-working-set", p.video),
        ("other-processes", p.others),
        ("compressed", p.compressed),
        ("kernel", p.kernel),
        ("available", p.available),
    ];
    let named: u64 = rows.iter().map(|r| r.1).sum();
    let mut out = vec![line("machine", "physical", 1, p.total)];
    out.extend(rows.map(|(name, bytes)| line("machine", name, 1, bytes)));
    out.push(line("machine", "rest", 1, p.total.saturating_sub(named)));
    out.push(line("machine", "named-over", 1, named.saturating_sub(p.total)));
    out
}

/// Header of `commit-owners.tsv`.
pub const HEADER: &str = "t_s\tsection\towner\tcount\tbytes\tresident\n";

pub fn tsv(t: f64, lines: &[Line]) -> String {
    let mut out = String::new();
    for l in lines {
        let resident = l.resident.map_or(String::new(), |bytes| bytes.to_string());
        let _ = writeln!(out, "{t:.0}\t{}\t{}\t{}\t{}\t{resident}", l.section, l.name, l.count, l.bytes);
    }
    out
}
