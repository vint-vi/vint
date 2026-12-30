//! The memory breakdown of the running process, appended to
//! `commit-owners.tsv` and `heap-owners.tsv` every [`EVERY`] on the reporter
//! thread, with the bytes in RAM; while the title loads also every
//! [`EVERY_EARLY`], committed bytes only. It walks the address space and reads
//! the first words of each allocation: no lock of the title's or of an OS heap
//! is held, and nothing is suspended. The OS heap's own summary walks the heap
//! under its lock, so it runs only with the address-space passes (at 40 s and
//! at stop).

use std::collections::HashMap;
use std::io::Write as _;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, PoisonError};
use std::time::{Duration, Instant};

use enginehook_adapter::{cpu_alloc_sites, cpu_heaps, descriptors, streamed_chunks};

use super::commit::{HEAD_WORDS, HEADER, Line, Physical, Whole, blocks, breakdown, line, machine, owner, tsv, video_sizes};
use super::{categories, staging, sys};
use crate::measure::heap_sites::{SAMPLED, Site};
use crate::measure::os_owners;

/// The time between two breakdowns.
pub const EVERY: Duration = Duration::from_secs(30);
/// The same until [`EARLY`]: the pipelines are made then, and the process heap
/// between two walks against the pipelines made between them is their cost.
pub const EVERY_EARLY: Duration = Duration::from_secs(5);
pub const EARLY: Duration = Duration::from_secs(60);

/// A site is listed on its own once it held this much.
const LISTED: u64 = 256 << 10;
/// Mapped files of this size or more have a row each.
const NAMED_FILE: usize = 16 << 20;
/// Allocations without an owner listed on their own, from this size on.
const NAMELESS: usize = 48;
const NAMELESS_FROM: usize = 64 << 10;
/// Places that asked for heap blocks listed on their own, for each owner.
const HEAP_PLACES: usize = 12;
/// Pages of an OS heap that its layouts do not show, listed from this size on.
const HEAP_REGION: usize = 1 << 20;
/// Places that asked for pages listed on their own.
const PLACES: usize = 32;
/// The title's CPU arenas by the order it asks for them (allocator slots 0, 2, 4 and 5 of its table).
const ARENAS: [(usize, &str); 4] = [
    (0x4940_0000, "title heap 0 (main)"),
    (0x8970_0000, "title heap 2 (128 KiB blocks)"),
    (0x2330_0000, "title heap 4"),
    (0x2540_0000, "title heap 5 (general)"),
];
/// Sizes of video allocations listed.
const VIDEO_SIZES: usize = 24;
/// The residency query rests after this many bytes.
const REST_AFTER: usize = 256 << 20;

/// The files of this run.
pub struct Files {
    commit: PathBuf,
    owners: PathBuf,
    sites: PathBuf,
    /// Held while a breakdown is written: the last one comes from another
    /// thread.
    state: Mutex<State>,
}

/// What one breakdown leaves for the next.
#[derive(Default)]
struct State {
    /// How many sites `heap-sites.tsv` names.
    named: usize,
    staging: staging::State,
    /// Allocations without an owner by base: the second they were first seen.
    born: HashMap<usize, f64>,
    objects: staging::State,
}

/// Starts the files for this run.
pub fn create(dir: &Path) -> Files {
    let files = Files {
        commit: dir.join("commit-owners.tsv"),
        owners: dir.join("heap-owners.tsv"),
        sites: dir.join("heap-sites.tsv"),
        state: Mutex::default(),
    };
    let (exe, stamp, size) = sys::own_file();
    let _ = std::fs::write(&files.commit, HEADER);
    let _ = std::fs::write(&files.owners, "t_s\tsite\tlive_blocks\tlive_bytes\tmade_bytes\tfreed_bytes\tpeak_bytes\tresident\n");
    // The names are looked up after the run, from this very file's symbols.
    let _ = enginehook_contract::privacy::write_file(&files.sites, format!("site\tstack\nexe\t{exe}|{stamp:#x}|{size:#x}\n"));
    files
}

fn append(path: &Path, body: &str) {
    if let Ok(mut file) = std::fs::OpenOptions::new().append(true).open(path) {
        let _ = file.write_all(enginehook_contract::privacy::scrub(body).as_bytes());
    }
}

/// Appends one breakdown, taken `t` seconds after start. `processes`: the
/// system process list; `asked`: with the bytes in RAM.
pub fn write(files: &Files, t: f64, threads: usize, heap_summary: bool, asked: bool, processes: &[u8]) {
    let mut state = files.state.lock().unwrap_or_else(PoisonError::into_inner);
    let started = Instant::now();
    let walk = walk(threads, heap_summary, asked, processes, (t, &mut state.born));
    let mut lines = walk.lines;
    if asked {
        let resident = |base: usize| walk.chunks.get(&base).copied().unwrap_or(0);
        lines.extend(staging::pass(&mut state.staging, staging::CONTENT, &resident));
        lines.extend(staging::pass(&mut state.objects, staging::OBJECTS, &resident));
    }
    lines.push(line("count", "walk-ms", started.elapsed().as_millis() as u64, 0));
    append(&files.commit, &tsv(t, &lines));
    append(&files.owners, &heap_rows(t, &walk.sites, &walk.site_resident, asked));
    let title = sys::title_range();
    let mut stacks = String::new();
    for (id, site) in walk.sites.iter().enumerate().skip(state.named) {
        let stack: Vec<String> = site.frames.iter().filter(|f| **f != 0).map(|f| place(*f, title)).collect();
        stacks.push_str(&format!("{id}\t{}\n", stack.join(" < ")));
    }
    state.named = walk.sites.len();
    append(&files.sites, &stacks);
}

/// `title+0x..`, `<module>+0x..` or the bare address.
fn place(address: usize, title: Option<(usize, usize)>) -> String {
    let module = sys::module_of(address);
    super::attribute(address, &super::Places { title, module: module.as_ref().map(|(base, name)| (*base, name.as_str())) })
}

/// The rows of `heap-owners.tsv`: each site that ever held [`LISTED`] bytes,
/// `small-sites` for the rest of them, `not-recorded` for the live bytes no
/// site has (what the samples of small blocks miss; `over-recorded` when they
/// overstate), and `all`, the exact sum the others add up to.
fn heap_rows(t: f64, sites: &[Site], resident: &[u64], asked: bool) -> String {
    let mut out = String::new();
    let mut row = |name: &str, blocks: u64, bytes: [u64; 4], resident: Option<u64>| {
        let resident = resident.map_or(String::new(), |r| r.to_string());
        out.push_str(&format!("{t:.0}\t{name}\t{blocks}\t{}\t{}\t{}\t{}\t{resident}\n", bytes[0], bytes[1], bytes[2], bytes[3]));
    };
    let mut rest = (0, [0u64; 4]);
    let mut recorded = [0u64; 3];
    for (id, site) in sites.iter().enumerate() {
        let bytes = [site.live_bytes, site.made_bytes, site.freed_bytes, site.peak_bytes];
        recorded.iter_mut().zip(bytes).for_each(|(sum, b)| *sum += b);
        if site.peak_bytes >= LISTED {
            row(&id.to_string(), site.live_blocks, bytes, asked.then(|| resident.get(id).copied().unwrap_or(0)));
        } else {
            rest.0 += site.live_blocks;
            rest.1.iter_mut().zip(bytes).for_each(|(sum, b)| *sum += b);
        }
    }
    row("small-sites", rest.0, rest.1, None);
    let all = crate::measure::heap_tally::totals();
    let live = all.made_bytes.saturating_sub(all.freed_bytes);
    let short = |whole: u64, part: u64| whole.saturating_sub(part);
    let exact = [live, all.made_bytes, all.freed_bytes];
    let missing = [0, 1, 2].map(|i| short(exact[i], recorded[i]));
    let over = [0, 1, 2].map(|i| short(recorded[i], exact[i]));
    row("not-recorded", 0, [missing[0], missing[1], missing[2], 0], None);
    row("over-recorded", 0, [over[0], over[1], over[2], 0], None);
    row("all", all.made.saturating_sub(all.freed), [live, all.made_bytes, all.freed_bytes, 0], None);
    out
}

/// The breakdown now (tests).
#[cfg(test)]
pub fn lines(threads: usize, heap_summary: bool, asked: bool, processes: &[u8]) -> Vec<Line> {
    walk(threads, heap_summary, asked, processes, (0.0, &mut HashMap::new())).lines
}

/// The ranges named by their asker, by the address that asked: the
/// [`PLACES`] that hold the most, `(ranges, committed, in RAM)`.
fn asker_places(
    blocks: &[super::commit::Block],
    name: &dyn Fn(&super::commit::Block) -> String,
    title: Option<(usize, usize)>,
) -> Vec<(String, (u64, u64, u64))> {
    let mut places = std::collections::BTreeMap::<String, (u64, u64, u64)>::new();
    for block in blocks.iter().filter(|b| !b.video) {
        if let Some((asker, at, ours)) = os_owners::pages(block.base) && name(block).starts_with("pages of") {
            let row = places.entry(format!("{} ({asker}){}", place(at, title), for_ours(at, ours))).or_default();
            *row = (row.0 + 1, row.1 + block.commit as u64, row.2 + block.resident);
        }
    }
    let mut places: Vec<_> = places.into_iter().collect();
    places.sort_by_key(|(_, row)| std::cmp::Reverse(row.1));
    places.truncate(PLACES);
    places
}

/// The call of ours a place served, unless it is the place itself.
fn for_ours(at: usize, ours: Option<usize>) -> String {
    ours.filter(|&ours| ours != at).map_or(String::new(), |ours| format!(" for {}", place(ours, None)))
}

/// The heap blocks no work of ours names, by the place that asked: the
/// [`HEAP_PLACES`] of each owner that hold the most.
fn heap_places() -> Vec<Line> {
    let mut listed = HashMap::<String, usize>::new();
    let mut out = Vec::new();
    for (owner, at, ours, blocks, bytes) in os_owners::heap_places() {
        let n = listed.entry(owner.clone()).or_default();
        *n += 1;
        if *n <= HEAP_PLACES {
            out.push(line("os-heap-place", format!("{} ({owner}){}", place(at, None), for_ours(at, ours)), blocks, bytes));
        }
    }
    out
}

struct Walk {
    lines: Vec<Line>,
    sites: Vec<Site>,
    /// By site id: the bytes in RAM of its blocks with their own pages.
    site_resident: Vec<u64>,
    /// By base: the bytes in RAM of the streamed chunks.
    chunks: HashMap<usize, u64>,
}

fn walk(threads: usize, heap_summary: bool, asked: bool, processes: &[u8], (t, born): (f64, &mut HashMap<usize, f64>)) -> Walk {
    use windows_sys::Win32::System::Memory::{MEM_IMAGE, MEM_PRIVATE};
    let arenas = cpu_heaps::arenas();
    let of_title: HashMap<usize, &str> = cpu_alloc_sites::named_blocks().into_iter().collect();
    let known = |base: usize| {
        if let Some(slot) = arenas.iter().position(|&(arena, _)| arena == base) {
            let size = arenas[slot].1;
            return Some(ARENAS.iter().find(|a| a.0 == size).map_or_else(|| format!("cpu-heap-arena {slot}"), |a| a.1.into()));
        }
        if descriptors::regions::holds(base) {
            return Some("descriptor-regions".into());
        }
        if cpu_alloc_sites::arena_buffer::holds(base) {
            return Some("title-arena-buffers".into());
        }
        if let Some(name) = of_title.get(&base) {
            return Some(name.to_string());
        }
        streamed_chunks::holds(base).map(|_| "streamed-chunks".to_string())
    };
    let heap = sys::process_heap();
    let mut since_rest = 0;
    // What the video pages in RAM say of themselves.
    let mut kinds = std::collections::BTreeMap::new();
    let mut held = |r: &super::Region| {
        if !asked {
            return (0, 0);
        }
        since_rest += r.size;
        if since_rest >= REST_AFTER {
            since_rest = 0;
            std::thread::sleep(Duration::from_millis(1));
        }
        sys::resident(r.base, r.size, super::commit::video(r).then_some(&mut kinds))
    };
    let (sites, own_pages, missed) = crate::measure::heap_sites::snapshot();
    let regions = sys::regions();
    let private: Vec<_> = regions.iter().filter(|(kind, _)| *kind == MEM_PRIVATE).map(|(_, r)| *r).collect();
    let blocks = blocks(&private, &mut |r| held(r).0);

    // Files and images: what they hold in RAM, by what they are. A page of an
    // image that was written is the process's own, and counts as commit.
    let title = sys::title_range();
    let own = sys::own_image().0;
    let mut mapped = std::collections::BTreeMap::<String, (u64, u64, u64)>::new();
    let mut written = 0;
    for (kind, r) in regions.iter().filter(|(kind, r)| *kind != MEM_PRIVATE && r.state == super::STATE_COMMIT) {
        let (resident, private) = held(r);
        let name = if *kind != MEM_IMAGE {
            let named = (r.size >= NAMED_FILE).then(|| sys::mapped_name(r.base).unwrap_or_else(|| "no file".into()));
            format!("mapped {}", super::clean(&named.unwrap_or_else(|| "small".into())))
        } else if title.is_some_and(|(base, size)| r.base >= base && r.base < base + size) {
            "image title".into()
        } else if r.alloc_base == own {
            "image enginehook".into()
        } else {
            "image other".into()
        };
        written += private;
        let row = mapped.entry(name).or_default();
        *row = (row.0 + 1, row.1 + r.size as u64, row.2 + resident - private);
    }
    let with = |l: Line, resident: u64| if asked { l.resident(resident) } else { l };
    let mut mapped: Vec<Line> = mapped.into_iter().map(|(name, (n, bytes, held))| with(line("mapped", name, n, bytes), held)).collect();
    if asked {
        mapped.push(line("owner", "image-and-file-pages-written", 1, written).resident(written));
    }

    let memory = sys::process_memory().unwrap_or_default();
    let whole = Whole { private: memory.private, working_set: memory.working_set };
    let site_of = |block: &super::commit::Block| {
        let at = own_pages.partition_point(|&(base, ..)| base < block.start);
        own_pages.get(at).filter(|(base, ..)| *base < block.start + block.commit).map(|&(_, _, site)| site)
    };
    // Read after the walk: a block taken since is a chunk again and says so first.
    let kept: std::collections::HashSet<usize> = streamed_chunks::kept_for_reuse().into_iter().collect();
    let layout = |block: &super::commit::Block| owner(block, heap, &known, &|base| sys::read_words::<HEAD_WORDS>(base));
    // The ranges only their askers or their content can name.
    let open: Vec<_> = blocks.iter().filter(|b| !kept.contains(&b.base) && layout(b).starts_with(super::commit::UNOWNED)).map(|b| b.base).collect();
    let ends: HashMap<usize, usize> = private.iter().map(|r| (r.alloc_base, r.base + r.size)).collect();
    let content = os_owners::Names::of(open.iter().filter(|&&base| os_owners::pages(base).is_none()).map(|&base| (base, ends[&base])));
    // A range no book of ours and no layout names is its asker's.
    let name = |block: &super::commit::Block| {
        let name = layout(block);
        if name == "heap-large-blocks" && site_of(block).is_some() {
            return "own-heap-large-blocks".into();
        }
        if !name.starts_with(super::commit::UNOWNED) {
            return name;
        }
        if kept.contains(&block.base) {
            return "streamed-chunks kept for reuse".into();
        }
        match os_owners::pages(block.base) {
            Some((asker, ..)) => format!("pages of {asker}"),
            None => content.name(block.base).unwrap_or(name),
        }
    };
    let mut lines = breakdown(&blocks, mapped, whole, asked, &name);
    lines.push(with(line("total", "private-working-set", 1, memory.private_working_set), memory.private_working_set));
    lines.extend(asker_places(&blocks, &name, title).into_iter().map(|(place, (n, bytes, held))| with(line("pages", place, n, bytes), held)));
    lines.extend(os_owners::heap().into_iter().map(|row| line("os-heap", row.name, row.blocks, row.bytes)));
    lines.extend(heap_places());
    lines.extend(os_owners::card_memory().into_iter().map(|row| line("card-kernel", row.name, row.blocks, row.bytes)));
    let gaps = os_owners::gaps();
    lines.push(line("os-heap-gaps", "blocks missed", gaps.missed, 0));
    lines.push(line("os-heap-gaps", "frees of unknown blocks", gaps.unknown_frees, 0));
    lines.push(line("os-heap-gaps", "heaps destroyed", gaps.heaps_destroyed, 0));
    lines.push(line("os-heap-gaps", "measuring tables", 1, gaps.tables));
    lines.extend(os_owners::left_out().into_iter().map(|entry| line("os-heap-gaps", format!("not led here: {entry}"), 1, 0)));
    lines.extend(video_sizes(&blocks, VIDEO_SIZES, asked));
    let mut site_resident = vec![0; sites.len()];
    for block in blocks.iter().filter(|b| !b.video && !b.guard) {
        if let Some(site) = site_of(block).and_then(|site| site_resident.get_mut(site)) {
            *site += block.resident;
        }
    }

    for block in blocks.iter().filter(|b| b.commit >= HEAP_REGION && name(b) == os_owners::HEAP_PAGES) {
        let most = content.blocks_in(block.base).map_or("no live block".into(), |(owner, bytes)| format!("{} KiB live, most of {owner}", bytes >> 10));
        lines.push(with(line("heap-region", format!("{:#x} ({most})", block.base), 1, block.commit as u64), block.resident));
    }

    // The ones no owner claims, one by one: place, protection, first words and
    // the second they were first seen are what the next name is found from.
    let mut nameless: Vec<_> = blocks.iter().filter(|b| b.commit >= NAMELESS_FROM && !b.video).collect();
    nameless.retain(|b| name(b).starts_with(super::commit::UNOWNED));
    nameless.sort_by_key(|b| std::cmp::Reverse(b.commit));
    let still: std::collections::HashSet<usize> = nameless.iter().map(|b| b.base).collect();
    born.retain(|base, _| still.contains(base));
    for block in &nameless {
        born.entry(block.base).or_insert(t);
    }
    for block in nameless.iter().take(NAMELESS) {
        let words = sys::read_words::<HEAD_WORDS>(block.start).map_or("unread".into(), |w| w.map(|w| format!("{w:x}")).join(","));
        let row = format!("{:#x} seen at {:.0} s, protection {:#x}, starts {words}", block.base, born[&block.base], block.protect);
        lines.push(with(line("nameless", row, 1, block.commit as u64), block.resident));
    }

    let (own_blocks, own_bytes) = crate::measure::heap_tally::live();
    let large: u64 = own_pages.iter().map(|b| b.1 as u64).sum();
    lines.push(line("inside", "enginehook-heap-live", own_blocks, own_bytes));
    // This much of `process-heap` is ours; the rest is the driver's, the D3D12
    // runtime's and the title's C runtime's.
    lines.push(line("inside", "process-heap-ours", own_blocks.saturating_sub(own_pages.len() as u64), own_bytes.saturating_sub(large)));
    let blocks_of_title = [
        ("title-heap-block", cpu_alloc_sites::booked_bytes()),
        ("title-audio-block", cpu_alloc_sites::audio::booked_bytes()),
        ("title-fxdb-block", cpu_alloc_sites::fxdb::booked_bytes()),
        ("title-scratch-block", cpu_alloc_sites::scratch::booked_bytes()),
        ("title-arena-buffer", cpu_alloc_sites::arena_buffer::booked_bytes()),
    ];
    lines.extend(blocks_of_title.into_iter().filter(|&(_, bytes)| bytes != 0).map(|(name, bytes)| line("inside", name, 1, bytes as u64)));
    let (local, shared) = enginehook_d3d12::machine::memory::os_memory::video();
    lines.push(line("inside", "video-usage-local", 1, local));
    lines.push(line("inside", "video-usage-shared", 1, shared));
    if heap_summary && let Some((allocated, committed)) = sys::heap_summary(heap) {
        lines.push(line("inside", "process-heap-allocated", 1, allocated));
        lines.push(line("inside", "process-heap-committed", 1, committed));
    }
    if asked && let Some(p) = sys::physical() {
        let video_held: u64 = blocks.iter().filter(|b| b.video).map(|b| b.resident).sum();
        // Less the pages counted that the working set does not list.
        let over = lines.iter().find(|l| l.name == "walked-over").and_then(|l| l.resident).unwrap_or(0);
        let compressed = categories::compression_store(processes, processes.as_ptr() as usize).unwrap_or(0);
        lines.extend(machine(&Physical {
            total: p.total,
            this: memory.working_set,
            video: shared.saturating_sub(video_held.saturating_sub(over)),
            others: categories::other_processes(processes, std::process::id()),
            compressed,
            kernel: p.kernel_paged + p.kernel_nonpaged,
            available: p.available,
        }));
    }
    // The valid video pages by kind: `sys::resident` counts one part of them.
    lines.extend(kinds.into_iter().map(|(kind, bytes)| line("inside", format!("video-pages {kind:#x}"), 1, bytes)));
    lines.push(line("count", "heap-blocks-missed", missed, 0));
    lines.push(line("count", "heap-sample", u64::from(SAMPLED), 0));
    match crate::measure::counters_dump::events(categories::PIPELINES_HELD) {
        Some(held) => lines.push(line("count", "pipelines-held", held, 0)),
        None => lines.push(line("error", "pipelines-held", 0, 0)),
    }
    lines.push(line("count", "handles", sys::handle_count(), 0));
    lines.push(line("count", "threads", threads as u64, 0));
    let chunks = blocks.iter().filter(|b| streamed_chunks::holds(b.base).is_some()).map(|b| (b.base, b.resident)).collect();
    Walk { lines, sites, site_resident, chunks }
}
