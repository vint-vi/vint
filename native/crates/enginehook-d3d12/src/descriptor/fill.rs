//! One engine table fill as one batched `CopyDescriptors`.
//!
//! The adapter's fill seam walks the engine's record stream and hands each record's destination slot and source
//! CPU address to a [`FillBatch`]. The batch resolves the destination table to identity-heap indices once, each
//! source to a CPU-only native handle (staging heap for the placed range, the handle itself for a plain CPU
//! heap), and [`FillBatch::submit`] issues exactly one `CopyDescriptors` for the whole table, with one
//! destination a record: on the card that form is as fast a record as one long run and faster than short runs
//! (`tests_bench_hot::fill_cost_on_the_card`). Its destinations are the calling context's own; its sources may be
//! live slots, so the copy holds its thread's part of [`super::live`]. The scratch arrays are per thread: a batch
//! takes its thread's arrays once for the table and gives them back when it ends, so a record is added with no
//! thread-local access.
//!
//! The destination is written only in the visible heap: a per-draw table is
//! read by the GPU and never a copy source (the fill and copy sources are
//! node descriptors in the 3128 CPU heaps and the R1 default records).
//!
//! The title's shared tables are filled through the same batch and written by [`FillBatch::submit_shared`]: a
//! single copy of the title can store into one of them meanwhile, so it holds the lock of every slot it writes,
//! and it writes the staging heap too, as that copy does.

use std::cell::RefCell;

use enginehook_telemetry::{count, counters};
use windows::Win32::Graphics::Direct3D12::{
    D3D12_CPU_DESCRIPTOR_HANDLE, D3D12_DESCRIPTOR_HEAP_TYPE_CBV_SRV_UAV,
};

use super::heaps::{self, HeapRange};
use super::identity::{self, IdentityHeap, IdentityPlan};
use super::resolve::{self, Source, TYPE_VIEWS};
use super::view_word::{self, WordTable};

counters! {
    pub FILL_TABLES = "descriptor/fill-tables";
    pub FILL_DESCRIPTORS = "descriptor/fill-descriptors";
    pub FILL_RANGES = "descriptor/fill-dst-ranges";
    pub FILL_REFUSED = "descriptor/fill-refused";
    // The title's shared tables written, with their records as units.
    pub SHARED_TABLES = "descriptor/shared-tables";
    // Measuring build ([`same`]): every fill, with its records as units;
    pub FILL_SEEN = "descriptor/fill-seen";
    // a fill during which the title built no node (every node was clean);
    pub FILL_CLEAN = "descriptor/fill-clean";
    // a fill with the slots, sources and words of the fill before it on its
    // thread;
    pub FILL_SAME_LAST = "descriptor/fill-same-as-last";
    // of one of the 64 fills before it on its thread;
    pub FILL_SAME = "descriptor/fill-same-as-earlier";
    // the same, and the title built no node on this thread since that
    // earlier fill: the nearest this comes to "the same table again".
    pub FILL_SAME_UNBUILT = "descriptor/fill-same-unbuilt";
    // of those, the ones whose sources hold another descriptor by now: the title
    // rewrites a page's own descriptor in place.
    pub FILL_UNBUILT_CHANGED = "descriptor/fill-unbuilt-changed";
    // By content: the slots, words and descriptor bytes of one of the 64
    // fills before it, made for the same list;
    pub FILL_SAME_CONTENT = "descriptor/fill-same-content";
    // of the last of them that wrote the same slots (one kept table a layout
    // would find it);
    pub FILL_SAME_CONTENT_LAYOUT = "descriptor/fill-same-content-layout";
    // of one whose table is still bound on some root parameter (its two root
    // calls would go too).
    pub FILL_SAME_CONTENT_BOUND = "descriptor/fill-same-content-bound";
}

/// Measuring build: how many fills write what an earlier fill of their thread
/// wrote. The first counters compare sources by address, and the title rewrites
/// many of them in place, so they are an upper bound; the `content` ones compare
/// the descriptors' bytes, within one list.
#[cfg(feature = "telemetry")]
mod same {
    use std::cell::RefCell;

    use super::{
        FILL_CLEAN, FILL_SAME, FILL_SAME_CONTENT, FILL_SAME_CONTENT_BOUND, FILL_SAME_CONTENT_LAYOUT, FILL_SAME_LAST,
        FILL_SAME_UNBUILT, FILL_SEEN, FILL_UNBUILT_CHANGED, Scratch,
    };

    const KEPT: usize = 64;
    /// Root parameters of a signature, graphics then compute.
    const PARAMS: usize = 64;

    /// One fill, by hashes that are never 0.
    #[derive(Clone, Copy)]
    struct Fill {
        /// Slots, source addresses and words.
        address: u64,
        /// The thread's build count when it was made.
        builds: u64,
        /// The slots written.
        layout: u64,
        /// Slots, words and the sources' bytes.
        content: u64,
        /// The table's first index.
        table: u32,
        /// The thread's list count when it was made.
        list: u64,
    }

    const NONE: Fill = Fill { address: 0, builds: 0, layout: 0, content: 0, table: u32::MAX, list: 0 };

    struct Seen {
        ring: [Fill; KEPT],
        next: usize,
        /// Lists this thread opened so far.
        lists: u64,
        /// The first index of the table last bound on each root parameter.
        bound: [u32; 2 * PARAMS],
        /// Nodes the title built on this thread so far.
        builds: u64,
        /// The build count at the start of the fill under way.
        at_start: u64,
    }

    thread_local! {
        static SEEN: RefCell<Seen> = const { RefCell::new(Seen {
            ring: [NONE; KEPT], next: 0, lists: 0, bound: [u32::MAX; 2 * PARAMS], builds: 0, at_start: 0,
        }) };
    }

    /// The title built a node for the fill under way.
    pub fn note_build() {
        SEEN.with_borrow_mut(|seen| seen.builds += 1);
    }

    /// A list was opened on this thread: its tables start anew.
    pub fn note_list() {
        SEEN.with_borrow_mut(|seen| {
            seen.lists += 1;
            seen.bound = [u32::MAX; 2 * PARAMS];
        });
    }

    /// The table word `word` (32 bytes a slot) was bound on `root`.
    pub fn note_bound(compute: bool, root: u32, word: u32) {
        if (root as usize) < PARAMS {
            let at = usize::from(compute) * PARAMS + root as usize;
            SEEN.with_borrow_mut(|seen| seen.bound[at] = word / 32);
        }
    }

    pub(super) fn begin() {
        SEEN.with_borrow_mut(|seen| seen.at_start = seen.builds);
    }

    fn mix(hash: &mut u64, value: u64) {
        *hash = (*hash ^ value).wrapping_mul(0x0000_0100_0000_01b3).rotate_left(23);
    }

    /// The hashes of the table under way: address, layout, content.
    fn hashes(table: u32, scratch: &Scratch) -> [u64; 3] {
        let [mut address, mut layout, mut content] = [0xcbf2_9ce4_8422_2325u64; 3];
        for (source, &(index, word)) in scratch.src_starts.iter().zip(&scratch.words) {
            let slot = u64::from(index - table);
            mix(&mut address, source.ptr as u64);
            mix(&mut address, slot << 32 | u64::from(word));
            mix(&mut layout, slot);
            mix(&mut content, slot << 32 | u64::from(word));
            // SAFETY: a CPU-only heap's slot of 32 bytes (`plan_record`), read
            // for comparison only; the owner may write while we read.
            let bytes = unsafe { (source.ptr as *const [u64; 4]).read_volatile() };
            bytes.into_iter().for_each(|part| mix(&mut content, part));
        }
        for &(_, va) in &scratch.addresses {
            mix(&mut content, va);
        }
        [address | 1, layout | 1, content | 1]
    }

    pub(super) fn submitted(table: u32, scratch: &Scratch) {
        let [address, layout, content] = hashes(table, scratch);
        let records = scratch.src_starts.len() as u64;
        SEEN.with_borrow_mut(|seen| {
            enginehook_telemetry::count!(FILL_SEEN, records);
            let clean = seen.builds == seen.at_start;
            if clean {
                enginehook_telemetry::count!(FILL_CLEAN, records);
            }
            // From the newest to the oldest.
            let kept = || (1..=KEPT).map(|back| &seen.ring[(seen.next + KEPT - back) % KEPT]);
            if kept().next().is_some_and(|last| last.address == address) {
                enginehook_telemetry::count!(FILL_SAME_LAST, records);
            }
            if let Some(earlier) = kept().find(|fill| fill.address == address) {
                enginehook_telemetry::count!(FILL_SAME, records);
                if clean && earlier.builds == seen.builds {
                    enginehook_telemetry::count!(FILL_SAME_UNBUILT, records);
                    if earlier.content != content {
                        enginehook_telemetry::count!(FILL_UNBUILT_CHANGED, records);
                    }
                }
            }
            let ours = || kept().filter(|fill| fill.list == seen.lists);
            let mut same = ours().filter(|fill| fill.content == content).peekable();
            if same.peek().is_some() {
                enginehook_telemetry::count!(FILL_SAME_CONTENT, records);
                if same.any(|fill| seen.bound.contains(&fill.table)) {
                    enginehook_telemetry::count!(FILL_SAME_CONTENT_BOUND, records);
                }
            }
            if ours().find(|fill| fill.layout == layout).is_some_and(|fill| fill.content == content) {
                enginehook_telemetry::count!(FILL_SAME_CONTENT_LAYOUT, records);
            }
            seen.ring[seen.next] = Fill { address, builds: seen.builds, layout, content, table, list: seen.lists };
            seen.next = (seen.next + 1) % KEPT;
        });
    }

    #[cfg(test)]
    mod tests {
        use windows::Win32::Graphics::Direct3D12::D3D12_CPU_DESCRIPTOR_HANDLE;

        use super::{Scratch, hashes};

        /// A source rewritten in place keeps the address hash and changes the
        /// content one; the table's place changes neither.
        #[test]
        fn a_source_rewritten_in_place_is_another_content() {
            let mut slots = [[1u64, 2, 3, 4], [5, 6, 7, 8]];
            let at = |slots: &[[u64; 4]; 2], table: u32| {
                let mut scratch = Scratch::default();
                for (i, slot) in slots.iter().enumerate() {
                    scratch.src_starts.push(D3D12_CPU_DESCRIPTOR_HANDLE { ptr: slot.as_ptr() as usize });
                    scratch.words.push((table + i as u32, 9));
                }
                hashes(table, &scratch)
            };
            let first = at(&slots, 100);
            assert_eq!(first, at(&slots, 300));
            slots[1][2] = 70;
            let second = at(&slots, 100);
            assert_eq!(first[..2], second[..2]);
            assert_ne!(first[2], second[2]);
        }
    }
}

#[cfg(feature = "telemetry")]
pub use same::{note_bound, note_build, note_list};

/// The table destination is not inside the identity heap.
pub const TABLE_OUTSIDE: &str = "descriptor-table-outside-heap";
/// A written slot lies past the identity heap's end.
pub const SLOT_OUTSIDE: &str = "descriptor-slot-outside-heap";
/// The identity heap does not exist yet.
pub const NO_IDENTITY: &str = "descriptor-identity-missing";
/// More records than the `u8` section counts allow.
pub const TOO_MANY: &str = "descriptor-fill-records";

/// Records one stream can carry: a shared table's three sections have five
/// counts of at most 255 between them, a per-draw table's three.
pub const MAX_RECORDS: usize = 5 * 255;

/// The pure part of a batch: each record's destination and source handle.
#[derive(Default)]
pub struct Scratch {
    /// One destination a record.
    dst_starts: Vec<D3D12_CPU_DESCRIPTOR_HANDLE>,
    /// The destinations as runs, made only where the measuring build asks
    /// for the copy's form before ([`FillBatch::submit`]); a shared table's
    /// staging destinations ([`FillBatch::submit_shared`]).
    run_starts: Vec<D3D12_CPU_DESCRIPTOR_HANDLE>,
    run_sizes: Vec<u32>,
    src_starts: Vec<D3D12_CPU_DESCRIPTOR_HANDLE>,
    /// Each record's destination index and the view word its source carries.
    words: Vec<(u32, u32)>,
    /// The destination index and VA of each record whose word is `VIEW_RTAS`.
    addresses: Vec<(u32, u64)>,
}

impl Scratch {
    fn clear(&mut self) {
        self.dst_starts.clear();
        self.src_starts.clear();
        self.words.clear();
        self.addresses.clear();
    }

    /// The `(destination index, word)` of each record, for tests.
    pub fn words(&self) -> &[(u32, u32)] {
        &self.words
    }

    /// The destinations as runs `(start handle, length)`: a record that
    /// writes the slot after the record before it lengthens that one's run.
    pub fn runs(&self) -> impl Iterator<Item = (usize, u32)> + '_ {
        let mut at = 0;
        std::iter::from_fn(move || {
            let start = self.dst_starts.get(at)?.ptr;
            let mut length = 1;
            while self.dst_starts.get(at + length).is_some_and(|next| next.ptr == start + length * 32) {
                length += 1;
            }
            at += length;
            Some((start, length as u32))
        })
    }

    /// The source handles in record order, for tests.
    pub fn sources(&self) -> impl Iterator<Item = usize> + '_ {
        self.src_starts.iter().map(|h| h.ptr)
    }

    /// The `(destination index, VA)` of each RTAS record, for tests.
    pub fn addresses(&self) -> &[(u32, u64)] {
        &self.addresses
    }
}

/// The CPU addresses of the identity heap's two starts, device-free.
#[derive(Clone, Copy, Debug)]
pub struct Starts {
    pub visible_cpu: usize,
    pub staging_cpu: usize,
    /// The staging heap's view words (placed sources).
    pub staging_words: WordTable,
}

/// Adds one record to `scratch`: destination table index `table + slot`,
/// source engine address `source`. Device-free (the rules under test).
pub fn plan_record(
    scratch: &mut Scratch,
    plan: &IdentityPlan,
    ranges: impl resolve::Ranges,
    starts: Starts,
    table: u32,
    slot: u32,
    source: usize,
) -> Result<(), &'static str> {
    if scratch.src_starts.len() >= MAX_RECORDS {
        return Err(TOO_MANY);
    }
    let from = resolve::classify(Some(plan), ranges, source, 1)?;
    let word = view_word::word_in(from, source, 0, starts.staging_words);
    let va = view_word::carried(word, || view_word::address_in(from, source, 0, starts.staging_words))?;
    let src = match resolve::source(from, source, TYPE_VIEWS)? {
        Source::Staging(index) => starts.staging_cpu + index as usize * 32,
        Source::Native(handle) => handle,
    };
    let index = table.checked_add(slot).ok_or(SLOT_OUTSIDE)?;
    // The engine places tables anywhere in the heap, the last ones short of
    // a full 1024 slots: each written slot must be inside, not the table's span.
    if !plan.fits(index, 1) {
        return Err(plan.refusal(index, 1, SLOT_OUTSIDE));
    }
    scratch.dst_starts.push(D3D12_CPU_DESCRIPTOR_HANDLE { ptr: starts.visible_cpu + index as usize * 32 });
    scratch.src_starts.push(D3D12_CPU_DESCRIPTOR_HANDLE { ptr: src });
    scratch.words.push((index, word));
    if let Some(va) = va {
        scratch.addresses.push((index, va));
    }
    Ok(())
}

/// The table's first identity index; the slots it writes are checked one by
/// one ([`plan_record`]), since a table near the heap end is short.
pub fn table_index(plan: &IdentityPlan, table: usize) -> Result<u32, &'static str> {
    plan.index_of(table).ok_or(TABLE_OUTSIDE)
}

thread_local! {
    static SCRATCH: RefCell<Scratch> = RefCell::new(Scratch {
        dst_starts: Vec::with_capacity(MAX_RECORDS),
        run_starts: Vec::new(),
        run_sizes: Vec::new(),
        src_starts: Vec::with_capacity(MAX_RECORDS),
        words: Vec::with_capacity(MAX_RECORDS),
        addresses: Vec::new(),
    });
}

/// The registry ([`heaps::Registry`]) behind the last range one table fill
/// found a source in: the next source in that heap (the usual case: a
/// table's sources are node descriptors of one plain heap) is tested
/// against it with no registry scan. Held by one [`FillBatch`] for the
/// call only; the heap a source names stays live for the fill that reads it
/// (the engine releases no heap it is filling from), as the copy at
/// [`FillBatch::submit`] already requires.
struct LastHeap<'a>(&'a mut Option<HeapRange>);

impl resolve::Ranges for LastHeap<'_> {
    #[inline]
    fn holding(self, address: usize, count: u32) -> Option<HeapRange> {
        if let Some(range) = *self.0
            && range.holds(address, count)
        {
            return Some(range);
        }
        let found = heaps::find(address, count);
        if found.is_some() {
            *self.0 = found;
        }
        found
    }
}

/// One table fill in progress.
pub struct FillBatch {
    heap: &'static IdentityHeap,
    table: u32,
    starts: Starts,
    /// The plain heap the last source was found in ([`LastHeap`]).
    last: Option<HeapRange>,
    /// This thread's scratch, taken for the table and given back on drop.
    scratch: Scratch,
}

impl Drop for FillBatch {
    fn drop(&mut self) {
        SCRATCH.set(std::mem::take(&mut self.scratch));
    }
}

impl FillBatch {
    /// Starts the fill of the engine table at CPU address `table`.
    pub fn new(table: usize) -> Result<Self, &'static str> {
        let heap = identity::get().ok_or(NO_IDENTITY)?;
        let table = table_index(heap.plan(), table).inspect_err(|_| count!(FILL_REFUSED))?;
        // What stays behind is an empty scratch (no allocation); a second
        // batch alive on this thread would get that one and its own arrays.
        let mut scratch = SCRATCH.take();
        scratch.clear();
        #[cfg(feature = "telemetry")]
        same::begin();
        Ok(FillBatch {
            heap,
            table,
            scratch,
            last: None,
            starts: Starts {
                visible_cpu: heap.visible_cpu(0).ptr,
                staging_cpu: heap.staging_cpu(0).ptr,
                staging_words: heap.staging_words(),
            },
        })
    }

    /// Adds the record writing `slot` (0..1024) from the engine descriptor at
    /// `source`.
    #[inline]
    pub fn push(&mut self, slot: u32, source: usize) -> Result<(), &'static str> {
        crate::machine::memory::target_use::tabled(source);
        plan_record(
            &mut self.scratch,
            self.heap.plan(),
            LastHeap(&mut self.last),
            self.starts,
            self.table,
            slot,
            source,
        )
        .inspect_err(|_| count!(FILL_REFUSED))
    }

    /// Issues the one `CopyDescriptors` of the table. An empty stream copies
    /// nothing.
    pub fn submit(&mut self) -> Result<(), &'static str> {
        // One destination a record, the sizes left out (all one). The
        // measuring build can ask for the runs of before.
        let single = enginehook_telemetry::ab_on!("fill-single-destinations", true);
        if !single {
            // The two arrays are the thread's own: no allocation after the first table.
            let (mut run_starts, mut run_sizes) =
                (std::mem::take(&mut self.scratch.run_starts), std::mem::take(&mut self.scratch.run_sizes));
            run_starts.clear();
            run_sizes.clear();
            for (start, length) in self.scratch.runs() {
                run_starts.push(D3D12_CPU_DESCRIPTOR_HANDLE { ptr: start });
                run_sizes.push(length);
            }
            (self.scratch.run_starts, self.scratch.run_sizes) = (run_starts, run_sizes);
        }
        let scratch = &self.scratch;
        if scratch.src_starts.is_empty() {
            return Ok(());
        }
        #[cfg(feature = "telemetry")]
        same::submitted(self.table, scratch);
        #[cfg(feature = "telemetry")]
        super::seen_buffers::filled(self.heap, self.table, &scratch.words, &scratch.src_starts, false);
        #[cfg(feature = "diagnostics")]
        crate::measure::first_trace::filled(self.table, &scratch.addresses);
        enginehook_telemetry::count_hot!(FILL_TABLES);
        enginehook_telemetry::count_hot!(FILL_DESCRIPTORS, scratch.src_starts.len() as u64);
        enginehook_telemetry::count_hot!(FILL_RANGES, scratch.runs().count() as u64);
        // Both destinations are write-combined memory (the word buffer is
        // VRAM, the visible heap the driver's): a locked instruction after a
        // store to such memory waits until the processor has written its
        // combining buffers out, about 85 ns each time on a Zen 4. So the
        // part is taken before the first store, not between words and copy.
        let first = enginehook_telemetry::ab_on!("fill-lock-first", true);
        let mut sources = first.then(super::live::copying);
        // The view words travel with the descriptors (visible only, as
        // the destination descriptors are).
        let words = self.heap.visible_words();
        for &(index, va) in &scratch.addresses {
            words.set_address(index, va);
        }
        for &(index, word) in &scratch.words {
            words.set(index, word);
        }
        enginehook_telemetry::count_hot!(view_word::WORD_FILLED, scratch.words.len() as u64);
        if !first {
            sources = Some(super::live::copying());
        }
        let _sources = sources;
        let (destinations, sizes) = if single {
            (&scratch.dst_starts, None)
        } else {
            (&scratch.run_starts, Some(scratch.run_sizes.as_ptr()))
        };
        // SAFETY: every destination lies inside the visible heap and every
        // source is one CPU-only CBV/SRV/UAV descriptor (plan_record); the
        // totals match (one source per destination slot; null sizes mean
        // ranges of one).
        unsafe {
            self.heap.device().CopyDescriptors(
                destinations.len() as u32,
                destinations.as_ptr(),
                sizes,
                scratch.src_starts.len() as u32,
                scratch.src_starts.as_ptr(),
                None,
                D3D12_DESCRIPTOR_HEAP_TYPE_CBV_SRV_UAV,
            );
        }
        // VINT, 2026-12-30. Only the visible copy exists for per-draw tables.
        crate::ray_regeneration::views::filled(self.table, &scratch.words, &scratch.src_starts, false);
        #[cfg(feature = "shader-capture")]
        crate::measure::capture::registry::note_copy_runs(
            self.heap.device(),
            &scratch.dst_starts,
            &vec![1; scratch.dst_starts.len()],
            &scratch.src_starts,
        );
        Ok(())
    }

    /// Measuring build: how many of the batch's records are another descriptor
    /// than their staging slot holds now, and the last such slot of the table.
    /// Both sides are CPU-only heaps; what the bytes mean is the driver's.
    #[cfg(feature = "telemetry")]
    pub fn differing(&self) -> (u32, u32) {
        let read = |at: usize| {
            // SAFETY: a CPU-only heap's slot of 32 bytes (`plan_record`), read
            // for comparison only; the owner may write while we read.
            unsafe { (at as *const [u64; 4]).read_volatile() }
        };
        let records = self.scratch.src_starts.iter().zip(&self.scratch.words);
        records.fold((0, 0), |(count, last), (source, &(index, _))| {
            if read(source.ptr) == read(self.heap.staging_cpu(index).ptr) {
                (count, last)
            } else {
                (count + 1, index - self.table)
            }
        })
    }

    /// Measuring build: the table's first index in the heap.
    #[cfg(feature = "telemetry")]
    pub fn table(&self) -> u32 {
        self.table
    }

    /// Writes a table recording threads share: words and descriptors, staging
    /// and visible, under the lock of each slot written.
    ///
    /// The table was written with one copy a record, each under its slot's
    /// lock, and each unlock waited for that copy's write-combined stores
    /// ([`super::write`]). The locks are the same ones, so this excludes both
    /// another batch and a single copy into the table; they are given back
    /// after the last store, so the wait is paid once a table.
    pub fn submit_shared(&mut self) -> Result<(), &'static str> {
        let scratch = &mut self.scratch;
        if scratch.src_starts.is_empty() {
            return Ok(());
        }
        let base = self.heap.engine_cpu_start();
        let _one_writer = super::write::batch_locks(scratch.words.iter().map(|&(index, _)| base + index as usize * 32));
        #[cfg(feature = "telemetry")]
        super::seen_buffers::filled(self.heap, self.table, &scratch.words, &scratch.src_starts, true);
        // After the slot locks, as in a single copy, and before the first
        // write-combined store.
        let _sources = super::live::copying();
        for &(index, va) in &scratch.addresses {
            self.heap.set_address(index, va);
        }
        for &(index, word) in &scratch.words {
            self.heap.set_word(index, word);
        }
        enginehook_telemetry::count_hot!(view_word::WORD_FILLED, scratch.words.len() as u64);
        enginehook_telemetry::count!(SHARED_TABLES, scratch.words.len() as u64);
        scratch.run_starts.clear();
        scratch.run_starts.extend(scratch.words.iter().map(|&(index, _)| self.heap.staging_cpu(index)));
        for destinations in [&scratch.run_starts, &scratch.dst_starts] {
            // SAFETY: every destination lies inside both identity heaps and
            // every source is one CPU-only CBV/SRV/UAV descriptor
            // (plan_record); null sizes mean ranges of one.
            unsafe {
                self.heap.device().CopyDescriptors(
                    destinations.len() as u32,
                    destinations.as_ptr(),
                    None,
                    scratch.src_starts.len() as u32,
                    scratch.src_starts.as_ptr(),
                    None,
                    D3D12_DESCRIPTOR_HEAP_TYPE_CBV_SRV_UAV,
                );
            }
            if destinations.as_ptr() == scratch.dst_starts.as_ptr() {
                crate::ray_regeneration::views::filled(self.table, &scratch.words, &scratch.src_starts, true);
            }
            #[cfg(feature = "shader-capture")]
            crate::measure::capture::registry::note_copy_runs(
                self.heap.device(),
                destinations,
                &vec![1; destinations.len()],
                &scratch.src_starts,
            );
        }
        Ok(())
    }
}

#[cfg(test)]
mod scratch_tests {
    use super::{LastHeap, MAX_RECORDS, SCRATCH, Scratch};
    use crate::descriptor::heaps::{self, HeapRange};
    use crate::descriptor::resolve::Ranges;
    use crate::descriptor::view_word::WordTable;

    /// A fill finds its sources' heap once and answers the next source in it
    /// from that range; a source elsewhere is found in the registry.
    #[test]
    fn a_fill_remembers_the_heap_of_its_last_source() {
        let range = |start| HeapRange { cpu_start: start, count: 64, increment: 32, heap_type: 0, gpu_start: None, words: WordTable::NONE };
        let (a, b) = (0x7e00_0000_0000usize, 0x7e00_0001_0000usize);
        let (ia, ib) = (heaps::register(range(a)).unwrap(), heaps::register(range(b)).unwrap());
        let mut last = None;
        let found = LastHeap(&mut last).holding(a + 32, 1).expect("in the first heap");
        assert_eq!(found.cpu_start, a);
        assert_eq!(last.map(|r| r.cpu_start), Some(a));
        assert_eq!(LastHeap(&mut last).holding(a + 63 * 32, 1).map(|r| r.cpu_start), Some(a));
        assert_eq!(LastHeap(&mut last).holding(b, 1).map(|r| r.cpu_start), Some(b), "another heap: the registry");
        assert_eq!(last.map(|r| r.cpu_start), Some(b));
        assert_eq!(LastHeap(&mut last).holding(a + 64 * 32, 1), None, "past both heaps");
        assert_eq!(LastHeap(&mut last).holding(a + 16, 1), None, "off a descriptor boundary");
        assert_eq!(last.map(|r| r.cpu_start), Some(b), "a miss keeps the last heap");
        heaps::retire(ia);
        heaps::retire(ib);
    }

    /// A batch takes the thread's pre-sized arrays and gives them back: the
    /// next table gets the same capacity, and what stays behind meanwhile
    /// holds no allocation.
    #[test]
    fn the_threads_scratch_is_taken_and_given_back() {
        let mut first: Scratch = SCRATCH.take();
        assert!(first.src_starts.capacity() >= MAX_RECORDS);
        assert_eq!(SCRATCH.take().src_starts.capacity(), 0, "an empty scratch stays behind");
        first.src_starts.push(Default::default());
        SCRATCH.set(first);
        let mut again = SCRATCH.take();
        assert!(again.src_starts.capacity() >= MAX_RECORDS);
        again.clear();
        assert_eq!(again.sources().count(), 0);
        SCRATCH.set(again);
    }
}
