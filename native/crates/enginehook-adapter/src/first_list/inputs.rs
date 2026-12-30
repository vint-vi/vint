//! Measuring build, trial `first-list-compare`, with the list left in its
//! place: what the list reads outside its walk, copied when the batch opens
//! and compared when the list starts. A word that differs was written in
//! between by somebody else, and a list recorded first would read the old one.
//! (The walk's own reads are compared by `rt_gather`.)
//!
//! Compared: the ray tracing globals; the records of the scenes' two lists;
//! the first bytes of every entity in them; for strands, the arrays of
//! matrices the list takes theirs from, each to its own count; the table of
//! face set-ups; the camera. Not compared: the materials' parameters and
//! which textures are resident. Strands are copied to their class's size,
//! every other entity to a fixed length, past the end of the smaller classes:
//! an offset beyond a class's own size is another object's.
//!
//! A word of an array is told by its offset in one record, not in the array.
//!
//! One batch in [`EVERY`]. The copy is made by the worker that found the list,
//! outside the queue's lock, and the list waits for it: a run with this trial
//! measures no time. `first-list-inputs.tsv`, written over once a second.

use std::collections::BTreeMap;
use std::fmt::Write as _;
use std::path::PathBuf;
use std::sync::{Mutex, MutexGuard, PoisonError};

use windows_sys::Win32::System::Diagnostics::Debug::ReadProcessMemory;
use windows_sys::Win32::System::Threading::GetCurrentProcess;

use super::Watched;

/// One batch in so many is compared.
const EVERY: u64 = 32;
const ENTITY_BYTES: usize = 0x700;
const MATRIX_BYTES: usize = 64;
const FACE_BYTES: usize = 16;
const CAMERA_BYTES: usize = 0x80;
/// Records of a list and scenes at most: more is no list.
const MOST: usize = 0x10000;
/// Offsets kept apart in the file: room for every word of every kind.
const ROWS: usize = 0x8000;

/// An entity of a strands kind, by its class and as the list reads it.
mod strands {
    /// The two kinds and the sizes of their classes.
    pub const SIZES: [(u8, usize); 2] = [(6, 832), (27, 880)];
    /// The game's body, and in it the address and count of its matrices.
    pub const BODY: usize = 544;
    pub const BODY_MATRICES: usize = 144;
    pub const BODY_COUNT: usize = 152;
    /// The frame's own matrices, the frame's before, and their count.
    pub const OWN: usize = 664;
    pub const BEFORE: usize = 672;
    pub const COUNT: usize = 552;
    /// Flags: the list reads the entity's own matrices, not the body's.
    pub const FLAGS: usize = 829;
    pub const READS_OWN: u8 = 0x10;
}

/// What a copied piece is.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(super) enum What {
    Globals,
    ListA,
    ListB,
    Entity,
    /// Strands: the frame's own matrices and the frame's before.
    OwnMatrices,
    BeforeMatrices,
    /// Strands without their own: the body's, which the list then reads.
    BodyMatrices,
    /// Strands with their own: the body's, which the list does not read.
    BodyUnread,
    Faces,
    Camera,
}

/// One piece as it was: where, and the bytes; the entity's kind, else 0; the
/// size of its records, or of the whole piece.
struct Piece {
    what: What,
    kind: u8,
    record: usize,
    at: usize,
    start: usize,
    len: usize,
}

#[derive(Default)]
struct Copied {
    /// The batch it was made in, 0 for none.
    batch: u64,
    pieces: Vec<Piece>,
    bytes: Vec<u8>,
}

#[derive(Default)]
pub(super) struct Differences {
    compared: u64,
    /// Batches whose list started before the copy was made.
    late: u64,
    /// Pieces compared, by piece and kind.
    pieces: BTreeMap<(What, u8), u64>,
    unread: u64,
    /// By piece, kind and offset in a record: how often, and the first pair
    /// of words.
    pub(super) rows: BTreeMap<(What, u8, usize), (u64, u32, u32)>,
    dropped: u64,
}

struct State {
    copied: Copied,
    now: Vec<u8>,
    differences: Differences,
}

static STATE: Mutex<Option<State>> = Mutex::new(None);

fn state() -> MutexGuard<'static, Option<State>> {
    STATE.lock().unwrap_or_else(PoisonError::into_inner)
}

fn on() -> bool {
    enginehook_telemetry::ab_on!("first-list-compare", false)
}

/// Whether `batch` is one to compare.
pub(super) fn due(batch: u64) -> bool {
    batch % EVERY == 0 && on()
}

/// Reads `into.len()` bytes at `at`; `false` where not all of them are there.
fn read(at: usize, into: &mut [u8]) -> bool {
    let mut done = 0usize;
    // SAFETY: this process's own handle and a live buffer; memory that is not
    // there makes the call fail.
    at != 0 && unsafe { ReadProcessMemory(GetCurrentProcess(), at as *const _, into.as_mut_ptr().cast(), into.len(), &mut done) } != 0 && done == into.len()
}

fn word(at: usize) -> usize {
    let mut bytes = [0; 8];
    if read(at, &mut bytes) { usize::from_le_bytes(bytes) } else { 0 }
}

fn half(at: usize) -> usize {
    let mut bytes = [0; 4];
    if read(at, &mut bytes) { u32::from_le_bytes(bytes) as usize } else { 0 }
}

impl Copied {
    /// Copies a piece; the bytes stay reachable by its `start`.
    fn take(&mut self, (what, kind): (What, u8), at: usize, len: usize, record: usize) -> Option<usize> {
        let start = self.bytes.len();
        self.bytes.resize(start + len, 0);
        if !read(at, &mut self.bytes[start..]) {
            self.bytes.truncate(start);
            return None;
        }
        self.pieces.push(Piece { what, kind, record, at, start, len });
        Some(start)
    }

    fn word(&self, at: usize) -> usize {
        usize::from_le_bytes(self.bytes[at..at + 8].try_into().unwrap_or_default())
    }

    /// Copies the matrices of the strands entity copied at `own`; `missed`
    /// counts the arrays that could not be read.
    fn matrices(&mut self, kind: u8, own: usize, missed: &mut u64) {
        let count = (self.word(own + strands::COUNT) as u32 as usize).min(MOST);
        let body = self.word(own + strands::BODY);
        let body_count = if body == 0 { 0 } else { half(body + strands::BODY_COUNT) & 0xffff };
        let reads_own = self.bytes[own + strands::FLAGS] & strands::READS_OWN != 0;
        let of_body = if reads_own { What::BodyUnread } else { What::BodyMatrices };
        // The merging kind always fills its own two arrays.
        let own_count = if reads_own || kind == strands::SIZES[1].0 { count } else { 0 };
        for (what, at, count) in [
            (What::OwnMatrices, self.word(own + strands::OWN), own_count),
            (What::BeforeMatrices, self.word(own + strands::BEFORE), own_count),
            (of_body, if body_count == 0 { 0 } else { word(body + strands::BODY_MATRICES) }, body_count),
        ] {
            if at != 0 && count != 0 {
                *missed += u64::from(self.take((what, kind), at, count * MATRIX_BYTES, MATRIX_BYTES).is_none());
            }
        }
    }
}

/// The bytes copied of an entity of `kind`.
fn entity_bytes(kind: u8) -> usize {
    strands::SIZES.iter().find(|(strands, _)| *strands == kind).map_or(ENTITY_BYTES, |(_, bytes)| *bytes)
}

/// Copies the inputs of `batch`'s list.
pub(super) fn copy(watched: &Watched, batch: u64) {
    let mut state = state();
    let State { copied, differences, .. } = state.get_or_insert_with(|| State { copied: Copied::default(), now: Vec::new(), differences: Differences::default() });
    copied.pieces.clear();
    copied.bytes.clear();
    copied.batch = batch;
    let (mut missed, mut behind) = (0u64, 0u64);
    let mut note = |found: Option<usize>| {
        missed += u64::from(found.is_none());
        found
    };
    note(copied.take((What::Globals, 0), watched.globals, watched.globals_len, watched.globals_len));
    note(copied.take((What::Camera, 0), watched.camera, CAMERA_BYTES, CAMERA_BYTES));
    let faces = half(watched.faces + 4).min(MOST);
    if faces != 0 {
        note(copied.take((What::Faces, 0), word(watched.faces + 8), faces * FACE_BYTES, FACE_BYTES));
    }
    for scene in 0..half(watched.scene_count).min(MOST) {
        let scene = watched.scenes + scene * watched.scene_stride;
        for (what, (count_at, at)) in [What::ListA, What::ListB].into_iter().zip(watched.lists) {
            let count = half(scene + count_at).min(MOST);
            if count == 0 {
                continue;
            }
            let Some(list) = note(copied.take((what, 0), word(scene + at), count * watched.list_record, watched.list_record)) else { continue };
            for record in 0..count {
                let entity = copied.word(list + record * watched.list_record);
                if entity == 0 {
                    continue;
                }
                // One byte: the three after it are other fields.
                let kind = half(entity + watched.entity_kind_at) as u8;
                let bytes = entity_bytes(kind);
                let Some(own) = note(copied.take((What::Entity, kind), entity, bytes, bytes)) else { continue };
                if bytes != ENTITY_BYTES {
                    copied.matrices(kind, own, &mut behind);
                }
            }
        }
    }
    differences.unread += missed + behind;
}

/// The list of `batch` starts: compares what was copied for it.
pub(super) fn compare(batch: u64) {
    if !due(batch) {
        return;
    }
    let mut state = state();
    let Some(State { copied, now, differences }) = state.as_mut() else { return };
    if copied.batch != batch {
        differences.late += 1;
        return;
    }
    copied.batch = 0;
    differences.compared += 1;
    for piece in &copied.pieces {
        now.resize(piece.len, 0);
        if read(piece.at, now) {
            *differences.pieces.entry((piece.what, piece.kind)).or_default() += 1;
            differ(differences, (piece.what, piece.kind), piece.record, &copied.bytes[piece.start..piece.start + piece.len], now);
        } else {
            differences.unread += 1;
        }
    }
}

/// Notes every word of `old` that `now` has changed, by its offset in a record
/// of `record` bytes.
pub(super) fn differ(differences: &mut Differences, (what, kind): (What, u8), record: usize, old: &[u8], now: &[u8]) {
    if old == now {
        return;
    }
    for (index, (old, now)) in old.chunks_exact(4).zip(now.chunks_exact(4)).enumerate() {
        if old == now {
            continue;
        }
        let of = |bytes: &[u8]| u32::from_le_bytes(bytes.try_into().unwrap_or_default());
        let key = (what, kind, index * 4 % record.max(4));
        if differences.rows.len() < ROWS || differences.rows.contains_key(&key) {
            differences.rows.entry(key).or_insert((0, of(old), of(now))).0 += 1;
        } else {
            differences.dropped += 1;
        }
    }
}

fn text(found: &Differences) -> String {
    let Differences { compared, late, pieces, unread, dropped, .. } = found;
    let all: u64 = pieces.values().sum();
    let mut out = format!("# batches compared {compared}, list started before the copy {late}, pieces compared {all}, not readable {unread}, rows left out {dropped}\n");
    for ((what, kind), pieces) in pieces {
        let _ = writeln!(out, "# {what:?} {kind}: {pieces} compared");
    }
    out.push_str("what\tkind\toffset\ttimes\tfirst_old\tfirst_new\n");
    for ((what, kind, offset), (times, old, new)) in &found.rows {
        let _ = writeln!(out, "{what:?}\t{kind}\t{offset:#x}\t{times}\t{old:#x}\t{new:#x}");
    }
    out
}

/// Starts the writer of `path`. Without the trial there is no file.
pub(super) fn start(path: PathBuf) {
    if !on() {
        return;
    }
    let spawned = std::thread::Builder::new().name("first-list-inputs".into()).spawn(move || {
        loop {
            std::thread::sleep(std::time::Duration::from_secs(1));
            let out = state().as_ref().map(|state| text(&state.differences));
            if let Some(out) = out
                && std::fs::write(&path, out).is_err()
            {
                return;
            }
        }
    });
    if let Err(error) = spawned {
        enginehook_contract::elog!(perf, warn, "the list's inputs are not written: {error}");
    }
}
