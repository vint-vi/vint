//! The title's frame pools and its instance constants pool, laid out with the
//! constants and pools 4 and 5 in card memory.
//!
//! Pool 4 holds what the title's compute programs write and its programs read;
//! the constants are written by the CPU once and read by the card in every
//! frame that draws the instance. Pool 5 holds what the CPU writes once a
//! frame and only the card reads: the title's own use of it, the lists of
//! batches the CPU culls, and the records of the batches the card culls, which
//! the title takes from pool 1 (rows `batch-pool`, `batch-records` and
//! `batch-instances`). So the title lays the pools out without these three,
//! against the R4 it really has, and each then gets its place: the pools by
//! their rows of every table, the constants through the title's own set-up.

use std::sync::OnceLock;

use enginehook_contract::refusal::{Refusal, Value, hex, stop_with};

use super::arena_census::TURNS;
use super::arena_rows::{CBV_ALIGN, SEAM_NODES};
use super::regions;

/// The frame pool the card writes.
const LISTS: usize = 4;
/// The frame pool of what the CPU writes for the card alone, and the buffers
/// it rotates through (`mov` of its turn count).
pub const BATCHES: usize = 5;
const BATCH_TURNS: usize = 2;
/// The config's 48-byte draw resource records (`+18h`), what the title still
/// puts in R4.
const RECORDS: usize = 6;
/// The config's KiB of the instance constants pool (`+1Ch`).
const CONSTANTS: usize = 7;
/// The worst-case growth of a constants request: a 256-byte block over the
/// pool's 16-byte unit. A larger factor buys nothing.
pub const MAX_SCALE: u32 = CBV_ALIGN / 16;

/// The layout came before the regions, or the rows are missing.
pub const ORDER: Refusal = Refusal::new("frame-pools-order");
/// The title asks for another pool 4 than the row's.
pub const LISTS_SIZE: Refusal = Refusal::new("frame-pools-lists-size");
/// The title's R4 is not the one the regions were made with.
pub const R4_SIZE: Refusal = Refusal::new("frame-pools-r4-size");

/// The title's configured constants pool is not the one the row's `scale` was
/// chosen for.
pub const CONSTANTS_SIZE: Refusal = Refusal::new("descriptor-constants-pool-config");
/// The title asks for another pool 5 than the row's.
pub const BATCHES_SIZE: Refusal = Refusal::new("frame-pools-batches-size");
/// The title's draw resource records do not fit what is left of R4.
pub const R4_REST: Refusal = Refusal::new("frame-pools-r4-rest");

/// `mov r8d, 1`: a call site of the allocator that takes pool 1.
pub(super) const POOL_1: [u8; 6] = [0x41, 0xB8, 1, 0, 0, 0];
/// `mov r8d, 5`.
pub(super) const POOL_5: [u8; 6] = [0x41, 0xB8, BATCHES as u8, 0, 0, 0];

/// In place of [`POOL_1`], where the title takes the record block of the batch
/// in r14: pool 5 when the card culls the batch, pool 1 when the CPU does (bit
/// 2 of its `+0A4h`, set a few lines earlier), as the CPU cull reads the block
/// back.
pub(super) const RECORDS_STUB: [u8; 23] = [
    0x41, 0xB8, BATCHES as u8, 0, 0, 0, // mov r8d, 5
    0x41, 0xF6, 0x86, 0xA4, 0, 0, 0, 4, // test byte ptr [r14+0A4h], 4
    0x74, 6, // jz the return
    0x41, 0xB8, 1, 0, 0, 0,    // mov r8d, 1
    0xC3, // ret
];

/// `mov eax, [r15+40h]; vcvtsi2ss xmm0, xmm9, rax`: the count of the batch's
/// instances, read back from its record.
pub(super) const COUNT_READ: [u8; 9] = [0x41, 0x8B, 0x47, 0x40, 0xC4, 0xE1, 0xB2, 0x2A, 0xC0];
/// In its place: the same count from where the title copied it into the
/// record. The batch is entry rbp of the list at `[rsi+r13+10h]`.
pub(super) const COUNT_STUB: [u8; 21] = [
    0x4A, 0x8B, 0x44, 0x2E, 0x10, // mov rax, [rsi+r13+10h]
    0x48, 0x8B, 0x04, 0xE8, // mov rax, [rax+rbp*8]
    0x48, 0x8B, 0x00, // mov rax, [rax]
    0x8B, 0x40, 0x08, // mov eax, [rax+8]
    0xC4, 0xE1, 0xB2, 0x2A, 0xC0, // vcvtsi2ss xmm0, xmm9, rax
    0xC3, // ret
];

fn bytes(kib: u32) -> u64 {
    u64::from(kib) << 10
}

fn whole(bytes: u64) -> bool {
    bytes != 0 && bytes.is_multiple_of(regions::GRANULE)
}

/// What the row of the layout's call says, in bytes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Parts {
    pub lists: u64,
    /// The constants pool the title configures.
    pub configured: u64,
    /// The one it gets. A request takes whole 256-byte blocks here and 16-byte
    /// units on the console, so the same requests need more bytes.
    pub constants: u64,
    /// One buffer of the pool 5 the title configures, and of the one it gets.
    pub batches_configured: u64,
    pub batches: u64,
    /// The end of R4 that the title gives to nothing.
    pub spare: u64,
}

impl Parts {
    /// `None` for an empty pool or one that is no whole granule, a `scale`
    /// outside `1..=`[`MAX_SCALE`], or a constants pool the title could not
    /// count as a positive i32.
    pub fn new(lists_kib: u32, configured_kib: u32, scale: u32) -> Option<Self> {
        let parts = Self {
            lists: bytes(lists_kib),
            configured: bytes(configured_kib),
            constants: bytes(configured_kib.checked_mul(scale)?),
            batches_configured: 0,
            batches: 0,
            spare: 0,
        };
        let ok = (1..=MAX_SCALE).contains(&scale) && whole(parts.lists) && whole(parts.configured) && parts.constants <= i32::MAX as u64;
        ok.then_some(parts)
    }

    /// The same with pool 5 of `kib` a buffer in place of `configured_kib`,
    /// and R4 `spare_kib` shorter. `None` for a pool that is empty, no whole
    /// granule or past what the allocator counts as a positive i32, or a spare
    /// end that is no whole granule.
    pub fn with_batches(self, configured_kib: u32, kib: u32, spare_kib: u32) -> Option<Self> {
        let parts = Self { batches_configured: bytes(configured_kib), batches: bytes(kib), spare: bytes(spare_kib), ..self };
        let ok = whole(parts.batches_configured) && whole(parts.batches) && parts.batches <= i32::MAX as u64;
        (ok && parts.spare.is_multiple_of(regions::GRANULE)).then_some(parts)
    }

    /// Bytes of the title's R4 it no longer lays out.
    pub fn moved(&self) -> u64 {
        self.lists + self.configured + BATCH_TURNS as u64 * self.batches_configured + self.spare
    }

    /// Bytes of card memory.
    pub fn card(&self) -> u64 {
        self.lists + self.constants + BATCH_TURNS as u64 * self.batches
    }
}

/// The title's globals and functions (rows `frame-pools`, `frame-pools-call`,
/// `frame-pools-r4` and `constants-set-up`), absolute.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Tables {
    /// Per pool the first byte of each buffer it rotates through (u64 [6][3]).
    pub starts: usize,
    /// Per pool the bytes of one buffer (u32).
    pub sizes: usize,
    /// Per pool the two cursors: from the bottom (low u32), from the top (high).
    pub cursors: usize,
    /// Per pool the offset of its first buffer from R3 (u32).
    pub offsets: usize,
    /// Per pool the start of the buffer of this frame (u64).
    pub current: usize,
    /// The bytes of R4 the layout may use (u64).
    pub r4_size: usize,
    pub layout: usize,
    /// The constants pool's base, size and bitmap, and the flag that says it is
    /// there.
    pub constants_set_up: usize,
    pub parts: Parts,
}

/// Where one pool lies.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Spot {
    /// The address the title gets.
    pub cpu: usize,
    /// Its first byte in the arena buffer.
    pub offset: u64,
}

/// The places [`regions::Layout::places`] chose.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Places {
    pub lists: Spot,
    pub constants: Spot,
    /// The first of pool 5's buffers; the second follows it.
    pub batches: Spot,
    /// The title's own R4 size, the pools that left it included.
    pub r4: u64,
    /// The bytes of it the title no longer lays out.
    pub moved: u64,
}

static PLACES: OnceLock<Places> = OnceLock::new();

/// Records the booked places, once.
pub(super) fn place(places: Places) -> Result<(), Refusal> {
    PLACES.set(places).map_err(|_| regions::SECOND)
}

type LayoutFn = unsafe extern "system" fn(*mut u32, u64, u32);
type SetUpFn = unsafe extern "system" fn(usize, u64);

/// Replaces the call.
pub extern "system" fn layout(config: *mut u32, keys: u64, count: u32) {
    let (Some(facts), Some(places)) = (regions::FACTS.get(), PLACES.get()) else {
        stop_with(SEAM_NODES, ORDER, &[]);
    };
    let tables = &facts.frame_pools;
    // SAFETY: the title's own call: its config on its stack, its globals and
    // its functions (verified rows), before any other thread uses the pools.
    let done = unsafe {
        let original: LayoutFn = std::mem::transmute(tables.layout);
        let set_up: SetUpFn = std::mem::transmute(tables.constants_set_up);
        lay_out(tables, *places, config, |config| original(config, keys, count), |at, bytes| set_up(at, bytes))
    };
    let Parts { lists, configured, constants, batches, batches_configured, .. } = tables.parts;
    if let Err((refusal, asked)) = done {
        let fields = [
            ("asked", Value::U(asked)),
            ("lists", Value::U(lists)),
            ("constants", Value::U(configured)),
            ("batches", Value::U(batches_configured)),
            ("r4", Value::U(places.r4)),
            ("lists_cpu", hex(places.lists.cpu as u64)),
        ];
        stop_with(SEAM_NODES, refusal, &fields);
    }
    enginehook_contract::elog!(boot, info, "frame pool 4: {} MiB at {:#x}, byte {:#x} of the arena", lists >> 20, places.lists.cpu, places.lists.offset);
    enginehook_contract::elog!(boot, info, "instance constants: {} MiB at {:#x}, byte {:#x} of the arena", constants >> 20, places.constants.cpu, places.constants.offset);
    enginehook_contract::elog!(
        boot,
        info,
        "frame pool 5: {BATCH_TURNS} times {} MiB at {:#x}, byte {:#x} of the arena, with the records of the batches the card culls",
        batches >> 20,
        places.batches.cpu,
        places.batches.offset
    );
}

/// Runs `original` without pools 4 and 5 and the constants pool, then enters
/// the two pools and has `set_up` make the constants pool where `places` says.
/// An error has the number the title asked for.
///
/// # Safety
/// `config` and `tables` name live title data of the shapes above that no
/// other thread uses.
pub(super) unsafe fn lay_out(
    tables: &Tables,
    places: Places,
    config: *mut u32,
    original: impl FnOnce(*mut u32),
    set_up: impl FnOnce(usize, u64),
) -> Result<(), (Refusal, u64)> {
    let parts = tables.parts;
    // SAFETY: by this function's contract; the config has a u32 of KiB per
    // pool from its first byte on, the constants' after the six frame pools
    // and one more.
    unsafe {
        let asked = [LISTS, BATCHES, CONSTANTS].map(|at| config.add(at));
        let kib = asked.map(|at| at.read());
        let expected = [(parts.lists, LISTS_SIZE), (parts.batches_configured, BATCHES_SIZE), (parts.configured, CONSTANTS_SIZE)];
        for (kib, (expected, refusal)) in kib.into_iter().zip(expected) {
            if bytes(kib) != expected {
                return Err((refusal, bytes(kib)));
            }
        }
        let r4 = tables.r4_size as *mut u64;
        let has = r4.read();
        if has != places.r4 {
            return Err((R4_SIZE, has));
        }
        // What the layout still puts there: the records, from the next whole
        // one on, to whole 128 bytes. Past it the title stops without a name.
        let rest = u64::from(config.add(RECORDS).read()) * 48;
        if (rest + 48).next_multiple_of(128) > has - places.moved {
            return Err((R4_REST, rest));
        }
        r4.write(has - places.moved);
        asked.iter().for_each(|at| at.write(0));
        original(config);
        for (at, kib) in asked.into_iter().zip(kib) {
            at.write(kib);
        }
        set_up(places.constants.cpu, parts.constants);
        enter(tables, LISTS, places.lists, parts.lists, 1);
        enter(tables, BATCHES, places.batches, parts.batches, BATCH_TURNS);
    }
    Ok(())
}

/// Writes the row of `pool` in every table: `turns` buffers of `bytes`, one
/// after the other from `spot`.
///
/// # Safety
/// As [`lay_out`].
unsafe fn enter(tables: &Tables, pool: usize, spot: Spot, bytes: u64, turns: usize) {
    // SAFETY: by this function's contract.
    unsafe {
        for turn in 0..turns {
            (tables.starts as *mut u64).add(pool * TURNS + turn).write(spot.cpu as u64 + turn as u64 * bytes);
        }
        (tables.current as *mut u64).add(pool).write(spot.cpu as u64);
        (tables.offsets as *mut u32).add(pool).write(spot.offset as u32);
        (tables.sizes as *mut u32).add(pool).write(bytes as u32);
        (tables.cursors as *mut u64).add(pool).write(bytes << 32);
    }
}
