//! The engine's table fill, decoded.
//!
//! The builders are the engine's own code (they call device slots for the
//! node's descriptor); the raw 32-byte store the filler would make is
//! replaced by the sink.

/// The engine's per-object fill layout and the three default arrays.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Layout {
    pub dirty1: usize,
    pub node1: usize,
    pub node2: usize,
    pub dirty3: usize,
    pub node3: usize,
    /// Absolute addresses of the default pointer arrays.
    pub default1: usize,
    pub default2: usize,
    pub default3: usize,
}

/// A node builder entry: `(object, page, old node, dirty word) -> node`.
pub type Builder = unsafe extern "system" fn(*mut u8, u64, usize, u64) -> usize;

/// The two builders of one filler.
#[derive(Clone, Copy)]
pub struct Builders {
    pub section1: Builder,
    pub section3: Builder,
}

/// Where a decoded record goes.
pub trait Sink {
    fn push(&mut self, slot: u32, source: usize) -> Result<(), &'static str>;
}

/// The records of each section of a per-draw table's stream.
///
/// # Safety
/// `stream` is the engine's record stream.
#[inline]
pub unsafe fn table_counts(stream: *const u8) -> [usize; 3] {
    // SAFETY: the stream's header, by this function's contract.
    unsafe { [COUNT1, COUNT2, COUNT3].map(|at| usize::from(*stream.add(at))) }
}

/// The records of each section of a shared table's stream.
///
/// # Safety
/// `stream` is the engine's record stream.
pub unsafe fn shared_counts(stream: *const u8) -> [usize; 3] {
    // SAFETY: the stream's header, by this function's contract.
    let at = |at: usize| usize::from(unsafe { *stream.add(at) });
    [at(COUNT1 - 1) + at(COUNT1), at(COUNT2 - 1) + at(COUNT2), at(COUNT3)]
}

/// A shared table's record: its stream (`[set + 8]` without the two low bits)
/// and its first slot's CPU address (`[set + 0x10]`).
///
/// # Safety
/// `set` is the engine's live record of a shared table.
pub unsafe fn shared_table(set: *const u8) -> (*const u8, usize) {
    // SAFETY: two fields of the record, by this function's contract.
    unsafe { ((read::<usize>(set as usize + 8) & !3) as *const u8, read(set as usize + 0x10)) }
}

/// The stream's section count offsets and the record array.
const COUNT1: usize = 0x0B;
const COUNT2: usize = 0x0D;
const COUNT3: usize = 0x0F;
const RECORDS: usize = 0x18;
/// Source offsets in a node.
const NODE_SOURCE: usize = 0x18;
const NODE3_SOURCE: usize = 0x38;

/// One record's fields.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Record {
    pub page: usize,
    pub channel: usize,
    pub slot: u32,
}

/// Decodes a record dword.
#[inline]
pub const fn record(rec: u32) -> Record {
    Record {
        page: (rec & 0x7FF) as usize,
        channel: if rec & 0x8000 != 0 { 4 } else { ((rec >> 12) & 3) as usize },
        slot: (rec >> 16) & 0x3FF,
    }
}

#[inline]
unsafe fn read<T: Copy>(address: usize) -> T {
    // SAFETY: by the caller's contract on `walk`.
    unsafe { (address as *const T).read_unaligned() }
}

/// The section-1/3 node of `page`, built first when its dirty word is set.
#[inline]
unsafe fn built_node(obj: *mut u8, dirty: usize, node: usize, page: usize, build: Builder) -> usize {
    let base = obj as usize;
    let dirty_at = base + dirty + 2 * page;
    let node_at = base + node + 8 * page;
    // SAFETY: the engine's own per-page tables of a live object (`walk`).
    unsafe {
        let word: u16 = read(dirty_at);
        if word != 0 {
            (dirty_at as *mut u16).write_unaligned(0);
            #[cfg(feature = "telemetry")]
            enginehook_d3d12::descriptor::fill::note_build();
            let built = build(obj, page as u64, read(node_at), u64::from(word));
            (node_at as *mut usize).write_unaligned(built);
        }
        read(node_at)
    }
}

/// Walks one record stream into `sink`, in the engine's order.
///
/// # Safety
/// `obj` is the engine's live fill object (the call site's `rcx`), `stream`
/// its record stream with `counts` records a section ([`table_counts`],
/// [`shared_counts`]), the layout and builders the verified site facts; the
/// engine guarantees the per-page tables cover every page a record names.
pub unsafe fn walk(
    layout: &Layout,
    builders: &Builders,
    obj: *mut u8,
    stream: *const u8,
    counts: [usize; 3],
    sink: &mut impl Sink,
) -> Result<(), &'static str> {
    let base = obj as usize;
    // SAFETY: as this function's contract.
    unsafe {
        let mut at = stream.add(RECORDS).cast::<u32>();
        for _ in 0..counts[0] {
            let rec = record(at.read_unaligned());
            at = at.add(1);
            let node = built_node(obj, layout.dirty1, layout.node1, rec.page, builders.section1);
            let source = if node != 0 {
                read(node + NODE_SOURCE)
            } else {
                read(layout.default1 + 8 * rec.channel)
            };
            sink.push(rec.slot, source)?;
        }
        for _ in 0..counts[1] {
            let rec = record(at.read_unaligned());
            at = at.add(1);
            let node: usize = read(base + layout.node2 + 8 * rec.page);
            let source = if node != 0 {
                read(node + NODE_SOURCE)
            } else {
                read(layout.default2 + 8 * rec.channel)
            };
            sink.push(rec.slot, source)?;
        }
        for _ in 0..counts[2] {
            let rec = record(at.read_unaligned());
            at = at.add(1);
            let node = built_node(obj, layout.dirty3, layout.node3, rec.page, builders.section3);
            let source = if node != 0 { read(node + NODE3_SOURCE) } else { read(layout.default3) };
            sink.push(rec.slot, source)?;
        }
    }
    Ok(())
}
