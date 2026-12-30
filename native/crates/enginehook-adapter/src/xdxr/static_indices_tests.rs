//! The kept index buffers on a fake book: made at an updatable full build,
//! read by refits, shared by a compaction copy, retired by every later
//! writer of the address; refusals by name.

use std::sync::Mutex;
use std::sync::atomic::{AtomicU64, Ordering};

use enginehook_contract::accel::{
    AccelDecode, AccelGeometry, AccelGeometryFlags, AccelIndex, AccelPacked, AccelTriangles,
};
use enginehook_contract::plan::{Dst, Plan, Published, Purpose};
use enginehook_contract::refusal::Refusal;
use enginehook_core::resources::{Backend, QueueUse, ResourceBook};

use super::*;

#[derive(Default)]
struct Fake {
    next: AtomicU64,
    plans: Mutex<Vec<Plan>>,
}

impl Backend for Fake {
    type Host = u64;

    fn create_view(&self, _: &u64, _: &Plan, _: u64) -> Result<(u64, Published), Refusal> {
        Err(Refusal::new("fake-view"))
    }

    fn create(&self, plan: &Plan) -> Result<(u64, Published), Refusal> {
        self.plans.lock().unwrap().push(*plan);
        let va = 0x2_0000_0000 + 0x1_0000 * self.next.fetch_add(1, Ordering::SeqCst);
        Ok((va, Published { resource: va as usize + 8, gpu_va: va, mapped: 0 }))
    }

    fn upload(&self, _: &u64, _: &Plan, _: &[u8], _: Dst) -> Result<u64, Refusal> {
        Err(Refusal::new("fake-no-upload"))
    }

    fn load(&self, _: &u64, _: &Plan, _: &enginehook_core::resources::Load) -> Result<enginehook_core::resources::Proof, Refusal> {
        Err(Refusal::new("fake-no-load"))
    }

    fn completed(&self) -> enginehook_core::resources::Proof {
        enginehook_core::resources::Proof::copy(u64::MAX)
    }

    fn queue_issued(&self) -> QueueUse {
        QueueUse::NONE
    }

    fn queue_completed(&self) -> QueueUse {
        QueueUse([u64::MAX; enginehook_core::resources::QUEUE_CLOCKS])
    }

    fn queue_retired(&self) -> QueueUse {
        self.queue_completed()
    }

    fn measure(&self, _: &u64, _: &Plan) -> enginehook_core::resources::Measure {
        enginehook_core::resources::Measure { bytes: 0, mapped_len: 0, gpu_len: 0 }
    }

    fn destroy(&self, _: Vec<u64>) {}
}

const R16_UINT: u32 = 0x39;
const DEST: u64 = 0x10_0000;

/// A triangle geometry; `packed` gives it meshlet-packed indices.
fn geometry(triangles: u32, packed: Option<bool>) -> AccelGeometry {
    AccelGeometry::Triangles(AccelTriangles {
        vertex_buffer: 0x5000,
        vertex_stride: 12,
        vertex_count: 64,
        vertex_format: 6,
        index: Some(AccelIndex {
            buffer: if packed.is_some() { 0 } else { 0x7000 },
            format: R16_UINT,
            count: 3 * triangles,
        }),
        transform: None,
        flags: AccelGeometryFlags::default(),
        decode: AccelDecode {
            positions: None,
            indices: packed.map(|flip| AccelPacked { buffer: 0x9000, flip }),
        },
    })
}

fn index_buffer(geometry: &AccelGeometry) -> (u64, bool) {
    let AccelGeometry::Triangles(t) = geometry else { panic!("triangles") };
    (t.index.unwrap().buffer, t.decode.indices.is_some())
}

#[test]
fn an_updatable_full_build_keeps_its_indices_and_a_refit_reads_them() {
    let book = ResourceBook::new(Fake::default());
    let children = Children::default();
    let built = [geometry(5, Some(false)), geometry(4, None), geometry(301, Some(true))];
    let mut out = Vec::new();
    children.built(&book, DEST, 1, true, &built, 7, &mut out).unwrap();
    // One GPU-only UAV buffer: two packed geometries, 256-aligned slots.
    let plans = book.backend().plans.lock().unwrap().clone();
    let [Plan::Buffer(plan)] = plans.as_slice() else { panic!("one buffer plan") };
    assert_eq!(plan.purpose, Purpose::GpuOnly);
    assert!(plan.flags.unordered_access);
    assert_eq!(plan.size, 256 + index_output_bytes(301).next_multiple_of(256));
    assert_eq!(out.len(), 2);
    assert_eq!((out[0].geometry, out[1].geometry), (7, 9));
    assert_eq!(out[1].at - out[0].at, 256);
    // The refit decodes nothing: its packed geometries name the kept slots.
    let mut refit = built;
    assert_eq!(children.refit(DEST, DEST, &mut refit), Ok(2));
    assert_eq!(index_buffer(&refit[0]), (out[0].at, false));
    assert_eq!(index_buffer(&refit[1]), (0x7000, false));
    assert_eq!(index_buffer(&refit[2]), (out[1].at, false));
}

#[test]
fn a_build_that_cannot_be_refit_keeps_nothing() {
    let book = ResourceBook::new(Fake::default());
    let children = Children::default();
    let mut out = Vec::new();
    children.built(&book, DEST, 1, false, &[geometry(5, Some(false))], 0, &mut out).unwrap();
    children.built(&book, DEST + 0x1000, 1, true, &[geometry(5, None)], 0, &mut out).unwrap();
    assert!(out.is_empty());
    assert_eq!(children.len(), 0);
    assert!(book.backend().plans.lock().unwrap().is_empty());
}

#[test]
fn refits_refuse_by_name_without_matching_kept_indices() {
    let book = ResourceBook::new(Fake::default());
    let children = Children::default();
    let mut refit = [geometry(5, Some(false))];
    assert_eq!(children.refit(DEST, DEST, &mut refit), Err(MISSING));
    assert_eq!(children.refit(DEST + 0x100, DEST, &mut refit), Err(NOT_IN_PLACE));
    // A refit without packed indices needs nothing.
    assert_eq!(children.refit(DEST, DEST, &mut [geometry(5, None)]), Ok(0));
    let mut out = Vec::new();
    children.built(&book, DEST, 1, true, &[geometry(5, Some(false))], 0, &mut out).unwrap();
    for mut other in [
        vec![geometry(6, Some(false))],
        vec![geometry(5, Some(true))],
        vec![geometry(5, Some(false)), geometry(5, Some(false))],
        vec![geometry(5, None), geometry(5, Some(false))],
    ] {
        assert_eq!(children.refit(DEST, DEST, &mut other), Err(MISMATCH));
    }
}

#[test]
fn every_later_writer_of_the_address_retires_the_kept_buffer() {
    let book = ResourceBook::new(Fake::default());
    let children = Children::default();
    let mut out = Vec::new();
    let packed = [geometry(5, Some(false))];
    // A new full build at the same address replaces the buffer.
    children.built(&book, DEST, 1, true, &packed, 0, &mut out).unwrap();
    let first = children.resource_at(DEST).unwrap();
    children.built(&book, DEST, 1, true, &packed, 0, &mut out).unwrap();
    assert_ne!(children.resource_at(DEST), Some(first));
    assert_eq!(children.len(), 1);
    assert_eq!(book.collect(), 1, "the replaced buffer retired");
    // A full build whose extent covers another structure's address.
    children.built(&book, DEST + 0x400, 1, true, &packed, 0, &mut out).unwrap();
    children.built(&book, DEST, 0x800, false, &packed, 0, &mut out).unwrap();
    assert_eq!(children.len(), 0);
    assert_eq!(book.collect(), 2);
    // A rehydrate or a node free of the address.
    children.built(&book, DEST, 1, true, &packed, 0, &mut out).unwrap();
    children.gone(&book, DEST).unwrap();
    assert_eq!(children.len(), 0);
    assert_eq!(children.refit(DEST, DEST, &mut packed.clone()), Err(MISSING));
}

#[test]
fn a_compaction_copy_shares_the_kept_buffer_until_both_addresses_are_gone() {
    let book = ResourceBook::new(Fake::default());
    let children = Children::default();
    let mut out = Vec::new();
    let packed = [geometry(5, Some(false))];
    children.built(&book, DEST, 1, true, &packed, 0, &mut out).unwrap();
    let copy = DEST + 0x10_0000;
    children.copied(&book, copy, DEST).unwrap();
    assert_eq!(children.resource_at(copy), children.resource_at(DEST));
    children.gone(&book, DEST).unwrap();
    assert_eq!(book.collect(), 0, "the copy still names it");
    assert_eq!(children.refit(copy, copy, &mut packed.clone()), Ok(1));
    children.gone(&book, copy).unwrap();
    assert_eq!(book.collect(), 1);
    // A copy from a structure without kept indices clears the destination.
    children.built(&book, copy, 1, true, &packed, 0, &mut out).unwrap();
    children.copied(&book, copy, DEST).unwrap();
    assert_eq!(children.resource_at(copy), None);
}
