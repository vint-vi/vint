//! The native finalise: arms, record values and the slot transition.

use crate::dstorage::textures::stream::tests::{BC1_1024, XG_ARRAY, build};
use super::*;

fn layout(pair: (u64, u64)) -> LayoutRecord {
    LayoutRecord::from_bytes(&build(pair.0, pair.1))
}

fn entry_word(tag: u32, state: u32) -> u64 {
    0x1000 | u64::from(tag) | (u64::from(state) << 61)
}

/// A slot, its record and a ring entry, as the retire hands them.
struct Fixture {
    slot: [u8; 16],
    record: [u8; 0x50],
    entry: [u64; 2],
}

impl Fixture {
    fn new(tag: u32, state: u32) -> Self {
        let mut f = Self { slot: [0; 16], record: [0; 0x50], entry: [entry_word(tag, state), 0] };
        f.record[0x0C] = 0x00;
        f.record[0x0D] = 0x30; // high nibble kept by the engine (`& 0xF000`)
        f
    }

    fn run(&mut self, layout: &LayoutRecord) -> Result<(Arm, View), Refused> {
        let slot = self.slot.as_mut_ptr();
        let record = self.record.as_mut_ptr();
        let entry = self.entry.as_mut_ptr();
        // SAFETY: the fixture's own buffers, sized as the engine's.
        unsafe { complete(slot, record, entry, layout, || (0x155, 0x8)) }
    }

    fn size(&self) -> u32 {
        u32::from_le_bytes(self.record[8..12].try_into().unwrap())
    }

    fn align(&self) -> u16 {
        u16::from_le_bytes([self.record[0x0C], self.record[0x0D]])
    }
}

#[test]
fn arms_branch_like_the_engine_finalise() {
    let r = layout(BC1_1024); // 4 streams, max 2
    assert_eq!(arm(&r, 0, 1), Arm::A);
    assert_eq!(arm(&r, 0, 4), Arm::A);
    assert_eq!(arm(&r, 1, 2), Arm::B, "standalone to standalone");
    assert_eq!(arm(&r, 2, 4), Arm::B, "standalone to deep");
    assert_eq!(arm(&r, 3, 1), Arm::C, "deep to standalone");
    assert_eq!(arm(&r, 3, 4), Arm::D, "deep to deep");
}

#[test]
fn record_values_are_the_engine_completion_values() {
    let r = layout(BC1_1024);
    // Arm A outside the XG branch: the descriptor init's pair, low 12 bits.
    assert_eq!(record_values(&r, Arm::A, 1, || (0x155, 0xF008)), Ok(Some((0x155, 0x008))));
    // Arm B to a standalone state: `count[streams - state] << 12 >> 10`.
    let pages = u32::from(r.count[(r.streams() - 2) as usize]);
    assert_eq!(record_values(&r, Arm::B, 2, || unreachable!()), Ok(Some((pages * 4, BLOCK_ALIGN))));
    // Arm B to a deep state: `(+0x2C - subblock) >> 10`.
    let mut raw = build(BC1_1024.0, BC1_1024.1);
    raw[0x2C..0x30].copy_from_slice(&0x15_0000u32.to_le_bytes());
    raw[0x30..0x32].copy_from_slice(&0x1000u16.to_le_bytes());
    let sized = LayoutRecord::from_bytes(&raw);
    assert_eq!(record_values(&sized, Arm::B, 4, || unreachable!()), Ok(Some(((0x15_0000 - 0x1000) >> 10, BLOCK_ALIGN))));
    // An unsized deep block is the named refusal (zero size).
    let mut raw = build(BC1_1024.0, BC1_1024.1);
    raw[0x2C..0x32].fill(0);
    assert_eq!(record_values(&LayoutRecord::from_bytes(&raw), Arm::B, 4, || unreachable!()), Err(refused(FINALISE_SIZE, Check::ZeroSize)));
    // A subblock past the block size is the deep-size check.
    let mut raw = build(BC1_1024.0, BC1_1024.1);
    raw[0x2C..0x30].copy_from_slice(&0x800u32.to_le_bytes());
    raw[0x30..0x32].copy_from_slice(&0x1000u16.to_le_bytes());
    assert_eq!(record_values(&LayoutRecord::from_bytes(&raw), Arm::B, 4, || unreachable!()), Err(refused(FINALISE_SIZE, Check::DeepSize)));
    // Arm C: `4 * count[streams - state]`.
    let pages = u32::from(r.count[(r.streams() - 1) as usize]);
    assert_eq!(record_values(&r, Arm::C, 1, || unreachable!()), Ok(Some((pages * 4, BLOCK_ALIGN))));
    // Arm D: the engine writes no record field.
    assert_eq!(record_values(&r, Arm::D, 4, || unreachable!()), Ok(None));
    // A zero size is the named refusal.
    assert_eq!(record_values(&r, Arm::A, 1, || (0, 8)), Err(refused(FINALISE_SIZE, Check::ZeroSize)));
    // A state past the stream count names no prefix.
    assert_eq!(record_values(&r, Arm::C, 7, || unreachable!()), Err(refused(FINALISE_SIZE, Check::PrefixIndex)));
}

#[test]
fn the_xg_first_residency_takes_the_texture_create_override() {
    let r = layout(XG_ARRAY);
    assert!(stream::xg_branch(&r.desc));
    let bytes = if r.max() >= 1 { r.bytes } else { r.bytes - u32::from(r.subblock) };
    assert_eq!(record_values(&r, Arm::A, 1, || unreachable!()), Ok(Some((bytes >> 10, BLOCK_ALIGN))));
}

#[test]
fn every_arm_leaves_the_slot_resident_at_the_new_state() {
    let r = layout(BC1_1024);
    for (tag, state, want) in [(0, 1, Arm::A), (1, 2, Arm::B), (3, 1, Arm::C), (3, 4, Arm::D)] {
        let mut f = Fixture::new(tag, state);
        if want == Arm::D {
            f.record[8] = 0x40; // resident before (deep), size kept
        }
        let (arm, mip) = f.run(&r).unwrap();
        assert_eq!(arm, want);
        assert_eq!((f.slot[slot::STAGED], f.slot[slot::CLAMP]), (state as u8, state as u8), "{arm:?}");
        assert_eq!(f.slot[slot::PENDING_DOWN], 0, "{arm:?}: no +0x0B bump");
        assert_eq!(mip, View::Write(r.streams() - state), "{arm:?}");
        assert_ne!(f.size(), 0, "{arm:?}: view_update_b takes the resident arm");
        assert_eq!(f.align() & 0xF000, 0x3000, "{arm:?}: high nibble kept");
        assert_eq!(&f.record[0x18..0x20], &[0; 8], "{arm:?}: no backing");
        assert_eq!(f.entry[1], 0);
    }
}

#[test]
fn a_pending_downgrade_keeps_the_clamp() {
    let r = layout(BC1_1024);
    let mut f = Fixture::new(1, 2);
    f.slot[slot::PENDING_DOWN] = 1;
    f.slot[slot::CLAMP] = 1;
    let (_, mip) = f.run(&r).unwrap();
    assert_eq!((f.slot[slot::STAGED], f.slot[slot::CLAMP], f.slot[slot::PENDING_DOWN]), (2, 1, 1));
    assert_eq!(mip, View::Write(r.streams() - 1), "the view follows min(+0x0C, +0x0E)");
}

#[test]
fn a_block_word_or_backing_is_refused_before_any_write() {
    let r = layout(BC1_1024);
    let mut f = Fixture::new(1, 2);
    // A word the native block never writes (`residency::pack` keeps the
    // low dword non-zero); a packed key passes to the caller's release.
    f.entry[1] = 0xBEEF_0000_0000;
    assert_eq!(f.run(&r), Err(refused(FINALISE_ENTRY, Check::EntryWord)));
    assert_eq!((f.slot, f.size()), ([0; 16], 0));
    let mut f = Fixture::new(1, 2);
    f.record[0x18] = 1;
    assert_eq!(f.run(&r), Err(refused(FINALISE_BACKING, Check::Backing)));
    assert_eq!((f.slot, f.size()), ([0; 16], 0));
    // Arm D on a record never sized that still names a texture, no upgrade
    // pending (`+0x0A == 0`): the view would be the null descriptor over a
    // resident texture.
    let mut f = Fixture::new(3, 4);
    f.record[0x20] = 0x40;
    assert_eq!(f.run(&r), Err(refused(FINALISE_SIZE, Check::SizeZeroNamesTexture)));
    assert_eq!(f.slot, [0; 16]);
}

/// The live shape: a deep record (`max == 0`) with a downgrade 2 -> 1 in
/// flight when a later job's eviction ran its block: `+0x08 == 0`,
/// `+0x20 == 0`, slot `+0x0B = 1`, `+0x0C = 2`, `+0x0D = 0`, `+0x0E = 0`. The
/// engine's arm D writes `+0x0C = state`, keeps the clamp (`+0x0B != 0`) and
/// `view_update_b` takes its null-descriptor branch.
#[test]
fn arm_d_on_an_evicted_record_is_the_null_view() {
    let mut raw = build(BC1_1024.0, BC1_1024.1);
    raw[7] &= !0x07; // word1 bits 24..26: max = 0 (every state deep)
    let r = LayoutRecord::from_bytes(&raw);
    assert_eq!(r.max(), 0);
    let mut f = Fixture::new(2, 1);
    f.slot = [0x40, 0x4a, 0xba, 0x38, 0x24, 0x02, 0, 0, 0x01, 0, 0, 0x01, 0x02, 0, 0, 0];
    f.record[0x0D] = 0;
    let (arm, mip) = f.run(&r).unwrap();
    assert_eq!(arm, Arm::D);
    assert_eq!(mip, View::Write(15), "the null view's argument");
    assert_eq!((f.slot[slot::STAGED], f.slot[slot::CLAMP], f.slot[slot::PENDING_DOWN]), (1, 0, 1));
    assert_eq!((f.size(), f.align()), (0, 0), "arm D writes no record field");
    assert_eq!(&f.record[0x18..0x28], &[0; 16], "no backing, no texture");
}

/// The live shape: a deep downgrade 4 -> 1 (J1) retires after the eviction 1 ->
/// 0 (J2) and the first residency 0 -> 1 (J3) ran their blocks: `+0x08 == 0`,
/// `+0x0C == 0`, `+0x20` names J3's texture; slot `+0x0A = 1` (J3 pending),
/// `+0x0B = 1` (J2 pending), `+0x0C = 4`, `+0x0D = 1`, `+0x0E = 0`. Arm D writes
/// `+0x0C = state`, keeps the clamp and names J3's texture only if that one is
/// there already (else the view stays the eviction's null descriptor, and J3's
/// finalise names it).
#[test]
fn arm_d_after_eviction_and_first_residency_block_names_nothing_still_loading() {
    let mut raw = build(BC1_1024.0, BC1_1024.1);
    raw[7] &= !0x07; // max = 0: every state deep
    let r = LayoutRecord::from_bytes(&raw);
    let mut f = Fixture::new(4, 1);
    f.slot = [0x60, 0xac, 0x8a, 0x05, 0x4f, 0x02, 0, 0, 0x01, 0x00, 0x01, 0x01, 0x04, 0x01, 0x00, 0x00];
    f.record[0x0D] = 0;
    f.record[0x20..0x28].copy_from_slice(&0x24f_1234_5000u64.to_le_bytes()); // J3's published texture
    let (arm, view) = f.run(&r).unwrap();
    assert_eq!((arm, view), (Arm::D, View::LastIfHeld));
    assert_eq!((f.slot[slot::STAGED], f.slot[slot::CLAMP], f.slot[slot::PENDING_DOWN], f.slot[slot::PENDING_UP]), (1, 0, 1, 1));
    assert_eq!((f.size(), f.align()), (0, 0), "arm D writes no record field");
    assert_eq!(&f.record[0x20..0x28], &0x24f_1234_5000u64.to_le_bytes(), "J3's texture stays published");
    // The same record with no upgrade pending is the named refusal, before
    // any write.
    let mut f = Fixture::new(4, 1);
    f.slot = [0x60, 0xac, 0x8a, 0x05, 0x4f, 0x02, 0, 0, 0x01, 0x00, 0x00, 0x01, 0x04, 0x01, 0x00, 0x00];
    f.record[0x0D] = 0;
    f.record[0x20] = 0x40;
    let before = f.slot;
    assert_eq!(f.run(&r), Err(refused(FINALISE_SIZE, Check::SizeZeroNamesTexture)));
    assert_eq!(f.slot, before);
}

#[test]
fn every_check_has_a_distinct_name() {
    let all = [
        Check::EntryWord,
        Check::Backing,
        Check::PrefixIndex,
        Check::DeepSize,
        Check::ZeroSize,
        Check::SizeZeroNamesTexture,
        Check::SlotNotResident,
        Check::Device,
        Check::ViewOrRelease,
        Check::EmptyRelease,
    ];
    let mut names: Vec<_> = all.iter().map(|c| c.name()).collect();
    names.sort_unstable();
    names.dedup();
    assert_eq!(names.len(), all.len());
}

#[test]
fn the_view_mip_is_the_engine_formula() {
    let r = layout(BC1_1024);
    assert_eq!(view_mip(&r, 0, 3), 15);
    assert_eq!(view_mip(&r, 2, 3), r.streams() - 2);
    assert_eq!(view_mip(&r, 4, 1), r.streams() - 1);
}

#[test]
fn a_slot_left_unresident_is_the_watchdog_stop() {
    // The retire finalises only `state != 0`; a state-0 entry here would
    // leave `min(+0x0C, +0x0E) == 0` with nothing pending.
    let r = layout(BC1_1024);
    let mut f = Fixture::new(0, 0);
    assert_eq!(f.run(&r), Err(refused(SLOT_NOT_RESIDENT, Check::SlotNotResident)));
}

#[test]
fn the_unresident_stop_writes_nothing() {
    // The stop's report reads the slot and the record as the engine left
    // them: no completion value and no slot byte is written before it.
    let r = layout(BC1_1024);
    let mut f = Fixture::new(0, 0);
    f.slot[slot::STAGED] = 3;
    f.slot[slot::CLAMP] = 2;
    let (slot_before, record_before) = (f.slot, f.record);
    assert_eq!(f.run(&r), Err(refused(SLOT_NOT_RESIDENT, Check::SlotNotResident)));
    assert_eq!((f.slot, f.record), (slot_before, record_before));
    // With a downgrade pending the same entry is no stop: `+0x0E` keeps the
    // slot resident.
    let mut f = Fixture::new(0, 0);
    f.slot[slot::PENDING_DOWN] = 1;
    f.slot[slot::CLAMP] = 2;
    assert!(f.run(&r).is_ok());
    assert_eq!((f.slot[slot::STAGED], f.slot[slot::CLAMP]), (0, 2));
}

/// Every order in which up to four transitions of one texture can flush, run
/// their blocks and retire. A view never names a mip above the top of the
/// texture the record holds (`texture-residency-view-base`), and no check of
/// the finalise refuses.
#[test]
fn no_order_of_transitions_views_above_the_texture() {
    const JOBS: usize = 4;
    struct Walk {
        layout: LayoutRecord,
        states: Vec<u32>,
        views: u64,
        orders: u64,
    }
    impl Walk {
        fn check(&mut self, record: &[u8; 0x50], mip: u32, at: [usize; 3]) {
            self.views += 1;
            let held = u64::from_le_bytes(record[0x20..0x28].try_into().unwrap());
            if held != 0 && mip != 15 {
                let top = self.layout.streams() - held as u32;
                assert!(mip >= top, "mip {mip} above top {top}: {:?} at {at:?}", self.states);
            }
        }
        /// `at` = transitions flushed, run and retired so far; `slot` and
        /// `record` as they stand (`+0x20` holds the texture's state).
        fn step(&mut self, slot: [u8; 16], record: [u8; 0x50], tags: [u32; JOBS], at: [usize; 3]) {
            let [flushed, run, retired] = at;
            if retired == self.states.len() {
                self.orders += 1;
                return;
            }
            if flushed < self.states.len() {
                let (mut slot, mut tags, state) = (slot, tags, self.states[flushed]);
                let tag = u32::from(slot[0x0D]);
                tags[flushed] = tag;
                slot[0x0D] = state as u8;
                slot[slot::PENDING_UP] += u8::from(tag < state);
                slot[slot::PENDING_DOWN] += u8::from(tag > state);
                if tag > state && u32::from(slot[slot::CLAMP]) > state {
                    slot[slot::CLAMP] = state as u8;
                    let mip = view_mip(&self.layout, slot[slot::STAGED], slot[slot::CLAMP]);
                    self.check(&record, mip, at);
                }
                self.step(slot, record, tags, [flushed + 1, run, retired]);
            }
            if run < flushed {
                let mut record = record;
                record[0x20..0x28].copy_from_slice(&u64::from(self.states[run]).to_le_bytes());
                if self.states[run] == 0 {
                    record[8..12].fill(0);
                }
                self.step(slot, record, tags, [flushed, run + 1, retired]);
            }
            if retired < run {
                let (tag, state) = (tags[retired], self.states[retired]);
                let mut f = Fixture { slot, record, entry: [entry_word(tag, state), 0] };
                f.slot[slot::PENDING_UP] -= u8::from(tag < state);
                f.slot[slot::PENDING_DOWN] -= u8::from(tag > state);
                if state != 0 {
                    let layout = self.layout;
                    let (_, view) = f.run(&layout).unwrap_or_else(|e| panic!("{e:?}: {:?} at {at:?}", self.states));
                    if let View::Write(mip) = view {
                        self.check(&f.record, mip, at);
                    }
                }
                self.step(f.slot, f.record, tags, [flushed, run, retired + 1]);
            }
        }
    }
    let mut raw = build(BC1_1024.0, BC1_1024.1);
    raw[0x2C..0x30].copy_from_slice(&0x15_0000u32.to_le_bytes());
    raw[0x30..0x32].copy_from_slice(&0x1000u16.to_le_bytes());
    let layout = LayoutRecord::from_bytes(&raw);
    let targets = layout.streams() + 1;
    let mut walk = Walk { layout, states: Vec::new(), views: 0, orders: 0 };
    for code in 0..targets.pow(JOBS as u32) {
        walk.states = (0..JOBS as u32).map(|i| code / targets.pow(i) % targets).collect();
        let mut before = 0;
        if walk.states.iter().all(|&s| std::mem::replace(&mut before, s) != s) {
            let fresh = Fixture::new(0, 0);
            walk.step(fresh.slot, fresh.record, [0; JOBS], [0; 3]);
        }
    }
    println!("{} orders, {} views", walk.orders, walk.views);
    assert!(walk.orders > 0 && walk.views > 0);
}

/// The same after a first residency J1 instead of a downgrade: arm A gives the
/// record a size, so `+0x08` says nothing of the eviction; the clamp does.
#[test]
fn arm_a_after_eviction_and_first_residency_block_names_nothing_still_loading() {
    let r = layout(BC1_1024);
    let mut f = Fixture::new(0, 1);
    f.slot[slot::PENDING_UP] = 1;
    f.slot[slot::PENDING_DOWN] = 1;
    f.record[0x20] = 0x40;
    assert_eq!(f.run(&r), Ok((Arm::A, View::LastIfHeld)));
    assert_eq!((f.slot[slot::STAGED], f.slot[slot::CLAMP]), (1, 0));
    // Not emptied since: its own levels, whatever else was asked.
    let mut f = Fixture::new(0, 1);
    f.slot[slot::PENDING_UP] = 1;
    assert_eq!(f.run(&r), Ok((Arm::A, View::Write(r.streams() - 1))));
}

#[path = "tests_finalise_orders.rs"]
mod orders;
