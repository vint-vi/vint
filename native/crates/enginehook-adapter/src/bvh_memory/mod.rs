//! Seam `create/bvh-memory`: the title's ray-tracing structure memory is
//! native acceleration-structure buffers in the one `ResourceBook`.
//!
//! - **Result**: every structure the title allocates (its own and the streamed
//!   ones, both levels) is a range of a structure block, a host GPU virtual
//!   address in a buffer in
//!   `D3D12_RESOURCE_STATE_RAYTRACING_ACCELERATION_STRUCTURE`
//!   (`enginehook_d3d12::resource::alloc`). There is no arena.
//! - Sizes come from the title's prebuild, which the native prebuild answers
//!   (R2), or from the compacted size read back.
//! - **Object**: GPU-only storage; the CPU never reads or writes it.
//! - **The title's arena object** stays and is not used. Its base is stored,
//!   compared with null and freed, nothing else: it is given a structure of
//!   [`ARENA_BASE_BYTES`].
//! - **Allocation**: one `Plan::Acceleration` per request, owned by the book;
//!   [`Nodes`] maps the published GPU VA (the only handle the title keeps) to
//!   the book key, like `device::keys` does for resource pointers.
//! - **Completion**: storage only; builds write it on the title's own list.
//! - **Retirement**: the title's one free is [`node_free`]. A top-level node
//!   retires behind every engine queue's issued value; a bottom-level node
//!   first outlives every top-level structure built before its free ([`held`]:
//!   the title frees by a two-frame rule, not by a GPU fence).
//! - **Failure**: `bvh-node-zero-size`, `bvh-node-device-missing`,
//!   `bvh-node-published-twice`, `bvh-node-unknown`, [`held`]'s refusals
//!   and the book's own; each is a `STRICT STOP`. Null is never answered: to
//!   the title it means "arena full", and it drops the structure.

mod capacity;
#[cfg(feature = "telemetry")]
mod gather;
mod held;
mod install;
mod instance_rows;
pub mod instances;
pub mod scene;
#[cfg(test)]
mod tests;
#[cfg(test)]
mod tests_store;

use enginehook_contract::plan::{AccelKind, AccelPlan, Plan};
use enginehook_contract::refusal::{Refusal, Value, hex, stop_with};
use enginehook_core::resources::{Backend, QueueUse, ResourceBook};
use enginehook_telemetry::count;

pub use capacity::{Covered, covering};
pub use held::{
    COPY_LEVELS, Content, INSTANCES_RANGE, INSTANCES_UNWRITTEN, INSTANCE_BYTES, Nodes, TOP_CAPACITY, TOP_NOT_A_NODE, TOP_OFFSET,
};
pub use install::{audit, install, install_table};

/// The seam every refusal of this module stops with.
pub const SEAM: &str = "create/bvh-memory";

enginehook_telemetry::counters! {
    pub NODE_REQUESTS = "bvh-memory/node-requests";
    pub NODE_APPLIED = "bvh-memory/node-applied";
    pub NODE_REFUSED = "bvh-memory/node-refused";
    pub FREE_REQUESTS = "bvh-memory/free-requests";
    pub FREE_APPLIED = "bvh-memory/free-applied";
    pub FREE_REFUSED = "bvh-memory/free-refused";
    // A freed storage node that waits for a top-level structure (units:
    // bytes), one that went to the book after the wait, and the instance
    // sources searched while one waited (units: descriptors written).
    pub FREE_HELD = "bvh-memory/free-held";
    pub HELD_RETIRED = "bvh-memory/held-retired";
    pub INSTANCES_READ = "bvh-memory/instances-read";
    // An empty scene whose top-level structure is built once more, with no
    // instances ([`scene`]).
    pub EMPTY_BUILDS = "bvh-memory/empty-builds";
    // The search of a written instance list, in the title's source records
    // (timed).
    pub INSTANCES_SCAN = "bvh-memory/instances-scan";
    // A node request and a free, whole (timed).
    pub NODE_TIME = "bvh-memory/node-time";
    pub FREE_TIME = "bvh-memory/free-time";
    // The title's own work on one scene, on the thread that records the
    // list ([`gather`]): its walk of the scene's entities, from its scene
    // test to its first instance list (timed), and its writer of one
    // instance list (timed).
    pub GATHER = "bvh-memory/title-gather";
    pub INSTANCES_WRITE = "bvh-memory/title-instances-write";
    // Per walk the entities it went through, and per instance list the
    // source records the walk left (units; `instances-read` has the
    // descriptors written of them, once per top-level structure).
    pub GATHER_ENTITIES = "bvh-memory/title-gather-entities";
    pub GATHER_SOURCES = "bvh-memory/title-gather-sources";
}

/// A node request of zero bytes (the title never asks for one).
pub const ZERO_SIZE: Refusal = Refusal::new("bvh-node-zero-size");
/// A node request before the device seam published the owner.
pub const DEVICE_MISSING: Refusal = Refusal::new("bvh-node-device-missing");
/// The book answered a GPU VA that is already published.
pub const PUBLISHED_TWICE: Refusal = Refusal::new("bvh-node-published-twice");
/// A free of an address no node request published.
pub const UNKNOWN_NODE: Refusal = Refusal::new("bvh-node-unknown");

/// The bytes one build needs, by the device's prebuild.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Needs {
    pub result: u64,
    pub scratch: u64,
}

/// The prebuild answer a streamed structure was sized by, and the question it
/// answers (`xdxr::rehydrate_dest::question`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Answer {
    pub needs: Needs,
    pub question: u64,
}

/// The object a node-alloc call site allocates (its row's `node` field).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Node {
    /// The base of the title's arena.
    ArenaBase,
    /// A top-level structure.
    TopLevel,
    /// A bottom-level structure: a quad or cube, one of the title's arena, a
    /// streamed one.
    BottomLevel,
}

impl Node {
    /// The row field value naming this node.
    pub const fn name(self) -> &'static str {
        match self {
            Node::ArenaBase => "arena",
            Node::TopLevel => "top-level",
            Node::BottomLevel => "bottom-level",
        }
    }

    /// The node named by a row field value.
    pub fn from_name(name: &str) -> Option<Self> {
        [Node::ArenaBase, Node::TopLevel, Node::BottomLevel]
            .into_iter()
            .find(|node| node.name() == name)
    }

    /// The plan kind of this node's storage.
    pub const fn kind(self) -> AccelKind {
        match self {
            Node::TopLevel => AccelKind::TopLevel,
            Node::ArenaBase | Node::BottomLevel => AccelKind::BottomLevel,
        }
    }
}

/// The process's published nodes.
static NODES: Nodes = Nodes::new();

/// Books one node of `size` bytes and publishes its GPU VA. On failure the
/// book holds nothing of this call.
pub fn alloc<B: Backend>(
    book: &ResourceBook<B>,
    nodes: &Nodes,
    node: Node,
    size: u64,
) -> Result<u64, Refusal> {
    if size == 0 {
        return Err(ZERO_SIZE);
    }
    let (key, published) = book.create(Plan::Acceleration(AccelPlan { kind: node.kind(), size }))?;
    if let Err(refusal) = nodes.insert(published.gpu_va, key, node, size) {
        let _ = book.release(key, QueueUse::NONE);
        return Err(refusal);
    }
    Ok(published.gpu_va)
}

/// The title freed the node published at `va`. A top-level node retires
/// behind every engine queue's issued value (the book reads them at
/// release); a bottom-level node does so only once no
/// top-level structure built before the free remains ([`held`]).
pub fn free<B: Backend>(book: &ResourceBook<B>, nodes: &Nodes, va: u64) -> Result<(), Refusal> {
    held::retire(book, nodes.freed(va)?)
}

/// A top-level build into `dest` from `count` instance descriptors at GPU
/// address `descs` goes on the title's list: `dest` has new content, and the
/// freed nodes no older content can name retire. Answers the scratch bytes the
/// build needs.
pub fn top_level_built<B: Backend>(
    book: &ResourceBook<B>,
    nodes: &Nodes,
    dest: u64,
    descs: u64,
    count: u32,
) -> Result<u64, Refusal> {
    let (due, scratch) = nodes.top_built(book, dest, descs, count)?;
    held::retire(book, due)?;
    Ok(scratch)
}

/// The title wrote the instance list `list` ([`instances`]).
pub fn instances_written(nodes: &Nodes, list: &instances::List<'_>) -> Result<(), Refusal> {
    nodes.written(list)
}

/// A structure copy `dest <- source` was recorded on the title's list.
pub fn structure_copied<B: Backend>(
    book: &ResourceBook<B>,
    nodes: &Nodes,
    dest: u64,
    source: u64,
) -> Result<(), Refusal> {
    held::retire(book, nodes.copied(dest, source)?)
}

/// [`top_level_built`] over the process's published nodes (the batched
/// build's top-level entries, `xdxr`).
pub(crate) fn recorded_top_level(dest: u64, descs: u64, count: u32) -> Result<u64, Refusal> {
    let owner = crate::device::owner().ok_or(DEVICE_MISSING)?;
    top_level_built(owner.book(), &NODES, dest, descs, count)
}

/// [`structure_copied`] over the process's published nodes (`xdxr` copy).
pub(crate) fn recorded_copy(dest: u64, source: u64) -> Result<(), Refusal> {
    let owner = crate::device::owner().ok_or(DEVICE_MISSING)?;
    structure_copied(owner.book(), &NODES, dest, source)
}

/// The build or copy into `dest` just booked goes on the title's list `list`:
/// noted when `dest` is a top-level node with content (diagnostics build).
#[cfg(feature = "diagnostics")]
pub(crate) fn note_built(list: enginehook_d3d12::object::This, dest: u64) {
    if NODES.content(dest).is_some_and(|content| content != Content::Never) {
        enginehook_d3d12::console::list::structure_built(list, dest);
    }
}

/// The process's top-level nodes for the failure report ([`Nodes::describe`]).
pub(crate) fn top_level_line() -> String {
    NODES.describe().unwrap_or_else(|| "busy".to_owned())
}

/// The freed structures that still wait, for the memory report.
pub(crate) fn waiting() -> enginehook_d3d12::machine::memory::memory_detail::Waiting {
    NODES.waiting()
}

/// The bytes the title allocated for the structure at `va`. Refused by name
/// when no allocation starts there.
pub(crate) fn structure_bytes(va: u64) -> Result<u64, Refusal> {
    NODES.bytes(va).ok_or(UNKNOWN_NODE)
}

/// The bytes of the bottom-level node published at `va`: `UNKNOWN_NODE` for
/// an address no node request published (or a retired one), `NOT_BOTTOM` for
/// a node of another kind. A read of the book, never a creation.
pub fn bottom_level_bytes<B: Backend>(
    book: &ResourceBook<B>,
    nodes: &Nodes,
    va: u64,
) -> Result<u64, Refusal> {
    let key = nodes.get(va).ok_or(UNKNOWN_NODE)?;
    match book.with(key, |_, plan| *plan)? {
        Plan::Acceleration(AccelPlan { kind: AccelKind::BottomLevel, size }) => Ok(size),
        _ => Err(NOT_BOTTOM),
    }
}

/// A published node of another kind where a bottom-level one was expected.
pub const NOT_BOTTOM: Refusal = Refusal::new("bvh-node-not-bottom-level");

/// Books the native BLAS of a streamed (rehydrated) structure, `size` bytes,
/// in the process's published nodes: its free is the title's own free of the
/// slot's destination. `answer` is the prebuild's that gave the size: the
/// build reads it back ([`rehydrated_answer`]).
pub(crate) fn rehydrated_alloc(size: u64, answer: Answer) -> Result<u64, Refusal> {
    let owner = crate::device::owner().ok_or(DEVICE_MISSING)?;
    let va = alloc(owner.book(), &NODES, Node::BottomLevel, size)?;
    NODES.sized(va, answer);
    Ok(va)
}

/// The answer the streamed structure at `va` was sized by.
pub(crate) fn rehydrated_answer(va: u64) -> Option<Answer> {
    NODES.answer(va)
}

/// [`bottom_level_bytes`] over the process's published nodes.
pub(crate) fn rehydrated_bytes(va: u64) -> Result<u64, Refusal> {
    let owner = crate::device::owner().ok_or(DEVICE_MISSING)?;
    bottom_level_bytes(owner.book(), &NODES, va)
}

fn counted_alloc(node: Node, size: u64) -> u64 {
    count!(NODE_REQUESTS);
    enginehook_telemetry::timed!(NODE_TIME);
    let outcome = crate::device::owner()
        .ok_or(DEVICE_MISSING)
        .and_then(|owner| alloc(owner.book(), &NODES, node, size));
    match outcome {
        Ok(va) => {
            count!(NODE_APPLIED);
            va
        }
        Err(refusal) => {
            count!(NODE_REFUSED);
            stop_with(SEAM, refusal, &[("node", Value::Name(node.name())), ("size", Value::U(size))])
        }
    }
}

/// The bytes behind the base of the title's arena: one unit, so that the base
/// is a structure of the book like any other and its free too.
pub const ARENA_BASE_BYTES: u64 = STRUCTURE_UNIT;

/// The arena's node-alloc call: `u64 node_alloc(u64 size)`. The size the title
/// sets for its arena (250, 500 or 700 MiB) limits its plan and reserves
/// nothing.
pub extern "system" fn node_alloc_arena_base(_arena: u64) -> u64 {
    counted_alloc(Node::ArenaBase, ARENA_BASE_BYTES)
}

/// The TLAS node-alloc call.
pub extern "system" fn node_alloc_top_level(size: u64) -> u64 {
    let va = counted_alloc(Node::TopLevel, size);
    #[cfg(feature = "diagnostics")]
    enginehook_d3d12::measure::first_trace::watch(&NODES);
    va
}

/// The quad/cube BLAS node-alloc call.
pub extern "system" fn node_alloc_bottom_level(size: u64) -> u64 {
    counted_alloc(Node::BottomLevel, size)
}

/// The unit the title's arena hands out, and the alignment of a structure.
pub const STRUCTURE_UNIT: u64 = 256;

/// A call of the title's node-alloc core for one structure of its arena (`rcx`
/// = bytes, `edx` = 0): `u64 node_alloc_core(u64, u8)`. The structure has
/// whole units, as the title's arena gives.
pub extern "system" fn structure_alloc(size: u64, _bank: u32) -> u64 {
    counted_alloc(Node::BottomLevel, size.next_multiple_of(STRUCTURE_UNIT))
}

/// The title's own asks its arena whether it holds the address, else goes to
/// the bank it never uses.
pub extern "system" fn node_free(va: u64) {
    if va == 0 {
        return;
    }
    count!(FREE_REQUESTS);
    enginehook_telemetry::timed!(FREE_TIME);
    let outcome = crate::device::owner().ok_or(DEVICE_MISSING).and_then(|owner| {
        // A freed bottom-level node's kept indices go with it
        // (`xdxr::static_indices`).
        crate::xdxr::static_indices::gone(va)?;
        free(owner.book(), &NODES, va)
    });
    match outcome {
        Ok(()) => count!(FREE_APPLIED),
        Err(refusal) => {
            count!(FREE_REFUSED);
            stop_with(SEAM, refusal, &[("va", hex(va))])
        }
    }
}
