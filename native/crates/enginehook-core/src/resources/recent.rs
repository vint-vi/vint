//! The last [`RECENT_CREATES`] creates the book saw, for a failure report.
//!
//! Recording is the create path's only extra work: one `fetch_add` for the
//! create's number and eight relaxed stores into a fixed slot. No allocation,
//! no lock and no stack walk: a create is identified by what its caller
//! already holds ([`Origin`]: the seam's call site and its tag), its number
//! and its plan. The title's own frames are walked by the stop that reports a
//! failure, on the thread that failed. The record is read only when the process is already failing (a `STRICT STOP` or a
//! crash), so it trades exactness for zero cost: a slot written while it is
//! read is reported as busy, and two writers 64 creates apart on one slot can
//! mix fields of the two records (each field is still one whole value).
//!
//! A name (a refusal's, an origin's tag) is stored as one word (pointer and
//! length of its `&'static str`), so a mixed slot can never pair a pointer
//! with another name's length.

use std::panic::Location;
use std::sync::atomic::{AtomicU64, Ordering, fence};

use enginehook_contract::plan::{AccelKind, Plan, Purpose};

use super::{Key, Refusal};

/// How many creates the record keeps.
pub const RECENT_CREATES: usize = 64;

/// Who asked the book for an entry: the seam's own call site and the tag it
/// states (which engine entry the call came from; empty when the site alone
/// says it). Both are constants of the program: recording them costs the
/// moves.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Origin {
    pub(super) at: &'static Location<'static>,
    pub(super) tag: &'static str,
}

impl Origin {
    /// The caller of the `#[track_caller]` function this is called from.
    #[inline]
    #[track_caller]
    pub(super) fn here(tag: &'static str) -> Self {
        Self { at: Location::caller(), tag }
    }

    /// The origin as two words for a record slot.
    #[inline]
    pub(super) fn pack(self) -> [u64; 2] {
        [std::ptr::from_ref(self.at) as u64, pack_name(self.tag)]
    }

    /// The origin [`Origin::pack`] stored; `None` for a slot never written.
    pub(super) fn unpack([at, tag]: [u64; 2]) -> Option<Self> {
        // SAFETY: the word is stored whole, only by `pack`, from a
        // `&'static Location`; a slot never written holds 0.
        let at = unsafe { (at as usize as *const Location<'static>).as_ref() }?;
        Some(Self { at, tag: unpack_name(tag).unwrap_or("") })
    }
}

/// `enginehook-adapter/src/buffer/native.rs:265 [funnel]`.
impl std::fmt::Display for Origin {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let file = self.at.file();
        let file = file.split_once("crates").map_or(file, |(_, rest)| &rest[1..]);
        for part in file.split_inclusive('\\') {
            match part.strip_suffix('\\') {
                Some(dir) => write!(f, "{dir}/")?,
                None => f.write_str(part)?,
            }
        }
        write!(f, ":{}", self.at.line())?;
        if self.tag.is_empty() { Ok(()) } else { write!(f, " [{}]", self.tag) }
    }
}

/// What a create asked for, small enough for a fixed slot.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PlanSummary {
    /// 0 buffer, 1 texture, 2 acceleration, 3 arena.
    pub(super) kind: u8,
    pub(super) purpose: Purpose,
    /// Buffer/acceleration/arena bytes; texture `width | height << 32`.
    pub(super) size: u64,
    /// Buffer stride; texture `format | depth_or_array << 32 | mips << 48`;
    /// acceleration kind (0 bottom, 1 top, 2 arena).
    pub(super) shape: u64,
}

impl PlanSummary {
    pub fn of(plan: &Plan) -> Self {
        let purpose = plan.purpose();
        match plan {
            Plan::Buffer(b) => Self { kind: 0, purpose, size: b.size, shape: u64::from(b.stride) },
            Plan::Texture(t) => Self {
                kind: 1,
                purpose,
                size: u64::from(t.shape.width) | u64::from(t.shape.height) << 32,
                shape: u64::from(t.format)
                    | u64::from(t.shape.depth_or_array) << 32
                    | u64::from(t.shape.mips) << 48,
            },
            Plan::Acceleration(a) => Self {
                kind: 2,
                purpose,
                size: a.size,
                shape: match a.kind {
                    AccelKind::BottomLevel => 0,
                    AccelKind::TopLevel => 1,
                },
            },
            Plan::Arena(a) => Self { kind: 3, purpose, size: a.size(), shape: 0 },
        }
    }
}

/// The purpose as the report names it. A persistently mapped upload is the
/// one true CPU/GPU sharing: `shared`.
pub fn purpose_name(purpose: Purpose) -> &'static str {
    match purpose {
        Purpose::GpuOnly => "gpu-only",
        Purpose::Upload { persistent_map: false } => "upload",
        Purpose::Upload { persistent_map: true } => "upload-mapped",
        Purpose::Readback => "readback",
        Purpose::CpuOnly => "cpu-only",
    }
}

impl std::fmt::Display for PlanSummary {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let purpose = purpose_name(self.purpose);
        match self.kind {
            0 => write!(f, "buffer {:#x} bytes stride={} {purpose}", self.size, self.shape),
            1 => write!(
                f,
                "texture fmt={} {}x{}x{} mips={} {purpose}",
                self.shape as u32,
                self.size as u32,
                (self.size >> 32) as u32,
                (self.shape >> 32) as u16,
                (self.shape >> 48) as u16
            ),
            2 => {
                let kind = ["bottom", "top", "arena"].get(self.shape as usize).copied().unwrap_or("?");
                write!(f, "acceleration {kind} {:#x} bytes {purpose}", self.size)
            }
            _ => write!(f, "arena {:#x} bytes {purpose}", self.size),
        }
    }
}

/// How a recorded create ended.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Outcome {
    /// Booked under this key (generation kept to its low 31 bits).
    Booked(Key),
    /// Refused by name (`None`: a name the slot could not hold).
    Refused(Option<Refusal>),
}

/// One recorded create, newest first in [`RecentCreates::read`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct RecentCreate {
    /// The create's number since the book was made (1 = first).
    pub number: u64,
    pub plan: PlanSummary,
    /// The seam call that asked.
    pub origin: Origin,
    pub outcome: Outcome,
}

const REFUSED: u64 = 1 << 63;
const PTR_BITS: u32 = 47;

/// A `&'static str` as one word, bit 63 clear; 0 for one it cannot hold.
fn pack_name(name: &'static str) -> u64 {
    let (ptr, len) = (name.as_ptr() as u64, name.len() as u64);
    if ptr >> PTR_BITS != 0 || len >> 16 != 0 { 0 } else { len << PTR_BITS | ptr }
}

fn unpack_name(word: u64) -> Option<&'static str> {
    let ptr = word & ((1 << PTR_BITS) - 1);
    let len = (word >> PTR_BITS) & 0xffff;
    if ptr == 0 {
        return None;
    }
    // SAFETY: the word is stored whole, only from `pack_name`, from the
    // pointer and length of a `&'static str`: it names live, valid UTF-8 for
    // the process's life.
    Some(unsafe { std::str::from_utf8_unchecked(std::slice::from_raw_parts(ptr as usize as *const u8, len as usize)) })
}

fn pack_outcome(outcome: Result<Key, Refusal>) -> u64 {
    match outcome {
        Ok(key) => u64::from(key.index) | u64::from(key.generation & 0x7fff_ffff) << 32,
        Err(refusal) => REFUSED | pack_name(refusal.name()),
    }
}

fn unpack_outcome(word: u64) -> Outcome {
    if word & REFUSED == 0 {
        return Outcome::Booked(Key { index: word as u32, generation: (word >> 32) as u32 });
    }
    Outcome::Refused(unpack_name(word).map(Refusal::new))
}

#[derive(Default)]
struct Slot {
    /// `2n + 1` while create `n` is written, `2n + 2` once it is complete.
    stamp: AtomicU64,
    kind_purpose: AtomicU64,
    size: AtomicU64,
    shape: AtomicU64,
    origin: [AtomicU64; 2],
    outcome: AtomicU64,
}

/// The fixed record behind the book (one per book).
pub struct RecentCreates {
    next: AtomicU64,
    slots: [Slot; RECENT_CREATES],
}

impl Default for RecentCreates {
    fn default() -> Self {
        Self { next: AtomicU64::new(0), slots: std::array::from_fn(|_| Slot::default()) }
    }
}

pub(super) fn pack_purpose(kind: u8, purpose: Purpose) -> u64 {
    let p = match purpose {
        Purpose::GpuOnly => 0,
        Purpose::Upload { persistent_map: false } => 1,
        Purpose::Upload { persistent_map: true } => 2,
        Purpose::Readback => 3,
        Purpose::CpuOnly => 4,
    };
    u64::from(kind) << 8 | p
}

pub(super) fn unpack_purpose(word: u64) -> (u8, Purpose) {
    let purpose = match word & 0xff {
        0 => Purpose::GpuOnly,
        1 => Purpose::Upload { persistent_map: false },
        2 => Purpose::Upload { persistent_map: true },
        3 => Purpose::Readback,
        _ => Purpose::CpuOnly,
    };
    ((word >> 8) as u8, purpose)
}

impl RecentCreates {
    /// The number of the create that starts now (1 = the book's first).
    #[inline]
    pub(super) fn begin(&self) -> u64 {
        self.next.fetch_add(1, Ordering::Relaxed) + 1
    }

    /// Records how create `number` ([`Self::begin`]) ended. Lock-free and
    /// allocation-free.
    #[inline]
    pub(super) fn record(&self, number: u64, plan: &Plan, origin: Origin, outcome: Result<Key, Refusal>) {
        let n = number - 1;
        let slot = &self.slots[(n % RECENT_CREATES as u64) as usize];
        let summary = PlanSummary::of(plan);
        slot.stamp.store(2 * n + 1, Ordering::Relaxed);
        fence(Ordering::Release);
        slot.kind_purpose.store(pack_purpose(summary.kind, summary.purpose), Ordering::Relaxed);
        slot.size.store(summary.size, Ordering::Relaxed);
        slot.shape.store(summary.shape, Ordering::Relaxed);
        let [at, tag] = origin.pack();
        slot.origin[0].store(at, Ordering::Relaxed);
        slot.origin[1].store(tag, Ordering::Relaxed);
        slot.outcome.store(pack_outcome(outcome), Ordering::Relaxed);
        slot.stamp.store(2 * n + 2, Ordering::Release);
    }

    /// Creates begun so far (the next create's number minus one).
    pub fn total(&self) -> u64 {
        self.next.load(Ordering::Relaxed)
    }

    /// Calls `f` for each complete record, newest first; a create still
    /// running or a slot being written is skipped and counted. Answers the skipped count.
    pub fn read(&self, mut f: impl FnMut(RecentCreate)) -> usize {
        let next = self.next.load(Ordering::Acquire);
        let mut busy = 0;
        for back in 1..=(RECENT_CREATES as u64).min(next) {
            let n = next - back;
            let slot = &self.slots[(n % RECENT_CREATES as u64) as usize];
            let before = slot.stamp.load(Ordering::Acquire);
            let (kind, purpose) = unpack_purpose(slot.kind_purpose.load(Ordering::Relaxed));
            let size = slot.size.load(Ordering::Relaxed);
            let shape = slot.shape.load(Ordering::Relaxed);
            let origin = slot.origin.each_ref().map(|word| word.load(Ordering::Relaxed));
            let outcome = slot.outcome.load(Ordering::Relaxed);
            fence(Ordering::Acquire);
            let after = slot.stamp.load(Ordering::Relaxed);
            let whole = before == 2 * n + 2 && after == before;
            let Some(origin) = whole.then(|| Origin::unpack(origin)).flatten() else {
                busy += 1;
                continue;
            };
            f(RecentCreate {
                number: n + 1,
                plan: PlanSummary { kind, purpose, size, shape },
                origin,
                outcome: unpack_outcome(outcome),
            });
        }
        busy
    }
}
