use enginehook_contract::plan::{BufferFlags, Purpose};

use super::decode::{self, Arm, Entry, decide_arm, decode, is_block_bind, purpose, rounded_size};
use super::lock::{LockMode, lock};
use super::record::{Record, Request, Writeback, off, req_off};
use super::*;

const UPLOAD: Purpose = Purpose::Upload {
    persistent_map: true,
};
const CAP: u16 = 8;

fn record_bytes(elem: u32, count: u16, bind: u16, flags: u16, slot: u16) -> [u8; 0x40] {
    let mut b = [0u8; 0x40];
    b[off::ELEM_SIZE..off::ELEM_SIZE + 4].copy_from_slice(&elem.to_le_bytes());
    b[off::COUNT..off::COUNT + 2].copy_from_slice(&count.to_le_bytes());
    b[off::BIND..off::BIND + 2].copy_from_slice(&bind.to_le_bytes());
    b[off::FLAGS..off::FLAGS + 2].copy_from_slice(&flags.to_le_bytes());
    b[off::SLOT..off::SLOT + 2].copy_from_slice(&slot.to_le_bytes());
    b
}

fn rec(elem: u32, count: u16, bind: u16, class: u16, slot: u16) -> Record {
    Record::parse(&record_bytes(elem, count, bind, class << 3, slot)).unwrap()
}

fn plan(r: &Record, entry: Entry) -> Result<enginehook_contract::plan::BufferPlan, Refusal> {
    decode(r, None, entry, CAP)
}

// ---- record ----

#[test]
fn record_fields_by_offset() {
    // kind 2, owned, class 3, tag 0x2C
    let flags = 2 | 4 | (3 << 3) | (0x2C << 7);
    let r = Record::parse(&record_bytes(48, 0xF005, 0x88, flags, 3)).unwrap();
    assert_eq!(r.elem_size, 48);
    assert_eq!(r.count(), 5);
    assert_eq!(r.bind, 0x88);
    assert_eq!(
        (r.kind(), r.owned(), r.alloc_class(), r.tag()),
        (2, true, 3, 0x2C)
    );
    assert_eq!(r.slot, 3);
}

#[test]
fn record_raw_pointer_matches_slice() {
    let b = record_bytes(16, 4, 8, 0, 0);
    // SAFETY: `b` has 0x40 readable bytes.
    let r = unsafe { Record::read(b.as_ptr()) };
    assert_eq!(r, Record::parse(&b).unwrap());
}

#[test]
fn truncated_record_and_request_refuse() {
    assert_eq!(Record::parse(&[0u8; 0x13]), Err(RECORD_TRUNCATED));
    assert_eq!(Request::parse(&[0u8; 0x17]), Err(RECORD_TRUNCATED));
}

#[test]
fn request_fields_by_offset() {
    let mut b = [0u8; 0x18];
    b[req_off::SRC..req_off::SRC + 8].copy_from_slice(&0x1000u64.to_le_bytes());
    b[req_off::SRC_SIZE..req_off::SRC_SIZE + 8].copy_from_slice(&64u64.to_le_bytes());
    b[req_off::BLOCK..req_off::BLOCK + 8].copy_from_slice(&7u64.to_le_bytes());
    let r = Request::parse(&b).unwrap();
    assert_eq!((r.src, r.src_size, r.block), (0x1000, 64, 7));
}

#[test]
fn writeback_stores_the_three_outputs() {
    let mut b = record_bytes(16, 1, 8, 0, 0);
    let w = Writeback::new(UPLOAD, 0xAA, 0xBB, 0xCC).unwrap();
    w.store(&mut b).unwrap();
    assert_eq!(u64::from_le_bytes(b[0x18..0x20].try_into().unwrap()), 0xCC);
    assert_eq!(u64::from_le_bytes(b[0x20..0x28].try_into().unwrap()), 0xAA);
    assert_eq!(u64::from_le_bytes(b[0x38..0x40].try_into().unwrap()), 0xBB);
    // GPU-only: backing 0.
    let g = Writeback::new(Purpose::GpuOnly, 0xAA, 0xBB, 0).unwrap();
    assert_eq!(g.backing, 0);
    // Mapped state must match the purpose; a resource is mandatory.
    assert!(Writeback::new(Purpose::GpuOnly, 1, 2, 3).is_err());
    assert!(Writeback::new(UPLOAD, 1, 2, 0).is_err());
    assert!(Writeback::new(UPLOAD, 0, 2, 3).is_err());
    assert_eq!(w.store(&mut [0u8; 0x20]), Err(RECORD_TRUNCATED));
}

// ---- decode: arm ----

#[test]
fn arm_a_state_slot() {
    // slot is 1-based; 0 wraps to 0xFFFF and is never < capacity.
    assert_eq!(decide_arm(8, 0, 0, CAP), Arm::NoDevice);
    assert_eq!(decide_arm(8, 0, 1, CAP), Arm::Device);
    assert_eq!(decide_arm(8, 0, CAP, CAP), Arm::Device);
    assert_eq!(decide_arm(8, 0, CAP + 1, CAP), Arm::NoDevice);
    assert_eq!(decide_arm(8, 0, 1, 0), Arm::NoDevice);
}

#[test]
fn arm_b_bind_and_class() {
    for class in 0..4 {
        let want = if matches!(class, 1 | 2) {
            Arm::Device
        } else {
            Arm::NoDevice
        };
        assert_eq!(
            decide_arm(0x100, class, 0, CAP),
            want,
            "0x100 class {class}"
        );
        assert_eq!(
            decide_arm(0x200, class, 0, CAP),
            want,
            "0x200 class {class}"
        );
        assert_eq!(
            decide_arm(0x300, class, 0, CAP),
            want,
            "0x300 class {class}"
        );
        assert_eq!(decide_arm(8, class, 0, CAP), Arm::NoDevice, "bind 8");
    }
    // Plain bind 0x101 is not 0x100 and has no 0x200 bit.
    assert_eq!(decide_arm(0x101, 1, 0, CAP), Arm::NoDevice);
}

#[test]
fn is_block_bind_table() {
    for bind in [8u16, 4, 0x100] {
        assert!(!is_block_bind(bind), "{bind:#x}");
    }
    for bind in [0x80u16, 0x88, 0x108] {
        assert!(is_block_bind(bind), "{bind:#x}");
    }
    // The contract's table lists bind 9 as true, but its own formula
    // (`bind & 0xFFFFFD17` is 1) gives false: the formula is implemented.
    assert!(!is_block_bind(9));
    assert!(!is_block_bind(0x209), "bind & 0x200");
    assert!(!is_block_bind(0));
}

#[test]
fn size_rounding() {
    assert_eq!(rounded_size(12, 5, 8), 60, "no rounding for bind 8");
    assert_eq!(rounded_size(12, 5, 9), 64, "bind & 3");
    assert_eq!(rounded_size(12, 5, 4), 64, "bind & 4");
    assert_eq!(rounded_size(16, 4, 9), 64, "already aligned");
    assert_eq!(rounded_size(0xFFFF_FFFF, 0xFFF, 8), 0xFFFF_FFFFu64 * 0xFFF);
    assert_eq!(rec(12, 0xF005, 8, 0, 0).count(), 5);
}

// ---- decode: the BVH compacted-size buffer ----

#[test]
fn the_bvh_site_is_the_engines_readback_arm_only() {
    // Template 8 bytes x 1, bind 0x300, class 2.
    let p = plan(&rec(8, 1, 0x300, 2, 0), Entry::Bvh).unwrap();
    assert_eq!(p.purpose, Purpose::Readback);
    assert_eq!(p.size, 8);
    assert_eq!(plan(&rec(8, 1, 0x100, 2, 0), Entry::Bvh).unwrap().purpose, Purpose::Readback);
    // Class 1 (upload) or no test-(b) bind from this site is unproved.
    assert_eq!(plan(&rec(8, 1, 0x300, 1, 0), Entry::Bvh), Err(BVH_SHAPE));
    assert_eq!(plan(&rec(8, 1, 0x88, 2, 0), Entry::Bvh), Err(BVH_SHAPE));
    // The funnel keeps refusing a readback it has no seam for.
    assert_eq!(plan(&rec(8, 1, 0x300, 2, 0), Entry::Funnel), Err(READBACK_UNPORTED));
}

// ---- decode: plan ----

#[test]
fn plan_fields() {
    let p = plan(&rec(12, 5, 0x88, 0, 0), Entry::Funnel).unwrap();
    assert_eq!(p.size, 60);
    assert_eq!(p.stride, 12);
    assert_eq!(
        p.flags,
        BufferFlags {
            unordered_access: true,
            deny_shader_resource: false
        }
    );
    let p = plan(&rec(12, 5, 8, 0, 0), Entry::Funnel).unwrap();
    assert!(!p.flags.unordered_access);
}

#[test]
fn refusals() {
    assert_eq!(plan(&rec(0, 5, 8, 0, 0), Entry::Funnel), Err(ZERO_SIZE));
    assert_eq!(
        plan(&rec(16, 0x1000, 8, 0, 0), Entry::Funnel),
        Err(ZERO_SIZE)
    );
    assert_eq!(plan(&rec(16, 1, 4, 0, 0), Entry::Funnel).map(|p| p.size), Ok(256));
    assert_eq!(decode::view_record(&rec(16, 1, 4, 0, 0)), Some(16));
    assert_eq!(decode::view_record(&rec(16, 1, 8, 0, 0)), None);
    assert_eq!(
        plan(&rec(16, 1, 0x100, 2, 0), Entry::Funnel),
        Err(READBACK_UNPORTED)
    );
    let win = Request {
        src: 0,
        src_size: 0,
        block: 1,
    };
    let r = rec(16, 1, 8, 0, 0);
    assert_eq!(
        decode(&r, Some(&win), Entry::Funnel, CAP),
        Err(ROUTE_NOT_DIRECT)
    );
    assert_eq!(
        decode(&r, Some(&win), Entry::Holder, CAP),
        Err(ROUTE_NOT_DIRECT)
    );
    let direct = Request { block: 0, ..win };
    assert!(decode(&r, Some(&direct), Entry::Funnel, CAP).is_ok());
}

#[test]
fn caller_content_is_a_gpu_only_copy() {
    // The site's own shape: elem 0x48 x 0x30, bind 8, kind 1, tag 45, no slot.
    let flags = 1 | (45 << 7);
    let r = Record::parse(&record_bytes(0x48, 0x30, 8, flags, 0)).unwrap();
    let req = Request {
        src: 0,
        src_size: 0,
        block: 0x7000,
    };
    let p = decode(&r, Some(&req), Entry::CallerContent, CAP).unwrap();
    assert_eq!(p.purpose, Purpose::GpuOnly);
    assert_eq!(p.size, 0xD80);
    assert_eq!(
        decode::content(&r, Some(&req), Entry::CallerContent),
        Some((0x7000, 0xD80))
    );
    // The same request anywhere else is still not a direct route.
    assert_eq!(
        decode(&r, Some(&req), Entry::Funnel, CAP),
        Err(ROUTE_NOT_DIRECT)
    );
    assert_eq!(decode::content(&r, Some(&req), Entry::Funnel), None);
}

#[test]
fn caller_content_refuses_any_other_shape() {
    let flags = 1 | (45 << 7);
    let r = Record::parse(&record_bytes(0x48, 0x30, 8, flags, 0)).unwrap();
    let win = Request {
        src: 0,
        src_size: 0,
        block: 0x7000,
    };
    for req in [
        None,
        Some(Request { block: 0, ..win }),
        Some(Request {
            src: 0x9000,
            src_size: 16,
            ..win
        }),
    ] {
        assert_eq!(
            decode(&r, req.as_ref(), Entry::CallerContent, CAP),
            Err(CALLER_CONTENT_SHAPE)
        );
    }
    // A UAV or a device-arm buffer is not the site's table.
    let uav = Record::parse(&record_bytes(0x48, 0x30, 0x88, flags, 0)).unwrap();
    assert_eq!(
        decode(&uav, Some(&win), Entry::CallerContent, CAP),
        Err(CALLER_CONTENT_SHAPE)
    );
    let device = Record::parse(&record_bytes(0x48, 0x30, 8, flags, 1)).unwrap();
    assert_eq!(
        decode(&device, Some(&win), Entry::CallerContent, CAP),
        Err(CALLER_CONTENT_SHAPE)
    );
}

#[test]
fn filled_content_is_a_gpu_only_buffer_with_no_content_at_the_create() {
    // The live stop: elem 0x5e98 x 4, bind 9, flags 0x161a (kind 2, class 3, tag 44), no slot.
    let r = Record::parse(&record_bytes(0x5e98, 4, 9, 0x161a, 0)).unwrap();
    let req = Request {
        src: 0,
        src_size: 0,
        block: 0x7000,
    };
    let p = decode(&r, Some(&req), Entry::FilledContent, CAP).unwrap();
    assert_eq!(p.purpose, Purpose::GpuOnly);
    assert_eq!(p.size, 0x17a60);
    // Not complete at the create: the fill end copies it.
    assert_eq!(decode::content(&r, Some(&req), Entry::FilledContent), None);
    // The record keeps the engine's block at +0x18 for the fill end.
    assert_eq!(decode::kept_backing(Some(&req), Entry::FilledContent), Some(0x7000));
    // The same request at the funnel is still the stop the run hit.
    assert_eq!(
        decode(&r, Some(&req), Entry::Funnel, CAP),
        Err(ROUTE_NOT_DIRECT)
    );
    // Without data the site makes no request: the funnel's table.
    assert_eq!(
        decode(&r, None, Entry::FilledContent, CAP),
        decode(&r, None, Entry::Funnel, CAP)
    );
    assert_eq!(decode::kept_backing(None, Entry::FilledContent), None);
}

#[test]
fn filled_content_refuses_any_other_shape() {
    let r = Record::parse(&record_bytes(0x5e98, 4, 9, 0x161a, 0)).unwrap();
    let block = Request {
        src: 0,
        src_size: 0,
        block: 0x7000,
    };
    for req in [
        Request { block: 0, ..block },
        Request {
            src: 0x9000,
            src_size: 16,
            ..block
        },
    ] {
        assert_eq!(
            decode(&r, Some(&req), Entry::FilledContent, CAP),
            Err(FILLED_CONTENT_SHAPE)
        );
    }
    let uav = Record::parse(&record_bytes(0x5e98, 4, 0x89, 0x161a, 0)).unwrap();
    assert_eq!(
        decode(&uav, Some(&block), Entry::FilledContent, CAP),
        Err(FILLED_CONTENT_SHAPE)
    );
    let device = Record::parse(&record_bytes(0x5e98, 4, 9, 0x161a, 1)).unwrap();
    assert_eq!(
        decode(&device, Some(&block), Entry::FilledContent, CAP),
        Err(FILLED_CONTENT_SHAPE)
    );
}

#[test]
fn the_float3_array_is_caller_content() {
    // Elem 12 x n, bind 9, kind 0, tag 44, no slot.
    let r = Record::parse(&record_bytes(12, 100, 9, 0x2C << 7, 0)).unwrap();
    let req = Request {
        src: 0,
        src_size: 0,
        block: 0x7000,
    };
    let p = decode(&r, Some(&req), Entry::CallerContent, CAP).unwrap();
    assert_eq!(p.purpose, Purpose::GpuOnly);
    assert_eq!(
        decode::content(&r, Some(&req), Entry::CallerContent),
        Some((0x7000, 1200))
    );
}

#[test]
fn resource_content_is_a_gpu_only_copy_that_keeps_the_cpu_block() {
    // The live shape: elem 0x734b x 4, bind 9, flags 0x1601 (kind 1, tag 44), no slot.
    let r = Record::parse(&record_bytes(0x734b, 4, 9, 0x1601, 0)).unwrap();
    let req = Request {
        src: 0,
        src_size: 0,
        block: 0x7000,
    };
    let p = decode(&r, Some(&req), Entry::ResourceContent, CAP).unwrap();
    assert_eq!(p.purpose, Purpose::GpuOnly);
    assert_eq!(p.size, 0x1cd30);
    assert_eq!(
        decode::content(&r, Some(&req), Entry::ResourceContent),
        Some((0x7000, 0x1cd2c))
    );
    assert_eq!(decode::kept_backing(Some(&req), Entry::ResourceContent), Some(0x7000));
    assert_eq!(decode::kept_backing(Some(&req), Entry::CallerContent), None);
    assert_eq!(decode::kept_backing(Some(&req), Entry::Funnel), None);
    assert_eq!(
        decode(&r, Some(&req), Entry::Funnel, CAP),
        Err(ROUTE_NOT_DIRECT)
    );
}

#[test]
fn resource_content_refuses_any_other_shape() {
    let r = Record::parse(&record_bytes(0x734b, 4, 9, 0x1601, 0)).unwrap();
    let block = Request {
        src: 0,
        src_size: 0,
        block: 0x7000,
    };
    for req in [
        None,
        Some(Request { block: 0, ..block }),
        Some(Request {
            src: 0x9000,
            src_size: 16,
            ..block
        }),
    ] {
        assert_eq!(
            decode(&r, req.as_ref(), Entry::ResourceContent, CAP),
            Err(RESOURCE_CONTENT_SHAPE)
        );
    }
    let uav = Record::parse(&record_bytes(0x734b, 4, 0x89, 0x1601, 0)).unwrap();
    assert_eq!(
        decode(&uav, Some(&block), Entry::ResourceContent, CAP),
        Err(RESOURCE_CONTENT_SHAPE)
    );
    let device = Record::parse(&record_bytes(0x734b, 4, 9, 0x1601, 1)).unwrap();
    assert_eq!(
        decode(&device, Some(&block), Entry::ResourceContent, CAP),
        Err(RESOURCE_CONTENT_SHAPE)
    );
}

#[test]
fn streamed_content_is_a_gpu_only_copy_of_either_arm() {
    // The live shape: elem 0xf58 x 2, bind 0x88, flags 0x1c80 (format 57), slot set.
    let r = Record::parse(&record_bytes(0xf58, 2, 0x88, 0x1c80, 1)).unwrap();
    let block = Request {
        src: 0,
        src_size: 0,
        block: 0x7000,
    };
    let p = decode(&r, Some(&block), Entry::StreamedContent, CAP).unwrap();
    assert_eq!(p.purpose, Purpose::GpuOnly);
    assert_eq!(p.size, 0x1eb0);
    assert!(p.flags.unordered_access);
    assert_eq!(
        decode::content(&r, Some(&block), Entry::StreamedContent),
        Some((0x7000, 0x1eb0))
    );
    assert_eq!(
        decode::kept_backing(Some(&block), Entry::StreamedContent),
        None
    );
    // The asset without a record states its bytes as the source.
    let source = Request {
        src: 0x9000,
        src_size: 0x1eb0,
        block: 0,
    };
    let p = decode(&r, Some(&source), Entry::StreamedContent, CAP).unwrap();
    assert_eq!(p.purpose, Purpose::GpuOnly);
    assert_eq!(
        decode::content(&r, Some(&source), Entry::StreamedContent),
        Some((0x9000, 0x1eb0))
    );
    // The same block anywhere else is still not a direct route.
    assert_eq!(
        decode(&r, Some(&block), Entry::Funnel, CAP),
        Err(ROUTE_NOT_DIRECT)
    );
}

#[test]
fn streamed_content_refuses_any_other_shape() {
    let r = Record::parse(&record_bytes(0xf58, 2, 0x88, 0x1c80, 1)).unwrap();
    let block = Request {
        src: 0,
        src_size: 0,
        block: 0x7000,
    };
    // No content (an asset record whose +0x18 is empty), or both arms.
    for req in [
        None,
        Some(Request { block: 0, ..block }),
        Some(Request {
            src: 0x9000,
            src_size: 16,
            ..block
        }),
    ] {
        assert_eq!(
            decode(&r, req.as_ref(), Entry::StreamedContent, CAP),
            Err(STREAMED_CONTENT_SHAPE)
        );
    }
    // Without its state slot the record is not this factory's.
    let no_slot = Record::parse(&record_bytes(0xf58, 2, 0x88, 0x1c80, 0)).unwrap();
    assert_eq!(
        decode(&no_slot, Some(&block), Entry::StreamedContent, CAP),
        Err(STREAMED_CONTENT_SHAPE)
    );
}

// ---- purpose ----

#[test]
fn purpose_table() {
    // no-device arm -> upload
    assert_eq!(
        plan(&rec(16, 1, 8, 0, 0), Entry::Funnel).unwrap().purpose,
        UPLOAD
    );
    // holder -> upload on either arm
    assert_eq!(
        plan(&rec(16, 1, 0x88, 0, 0), Entry::Holder)
            .unwrap()
            .purpose,
        UPLOAD
    );
    assert_eq!(
        plan(&rec(16, 1, 0x88, 0, 2), Entry::Holder)
            .unwrap()
            .purpose,
        UPLOAD
    );
    assert_eq!(
        plan(&rec(16, 1, 9, 0, 2), Entry::Holder).unwrap().purpose,
        UPLOAD
    );
    // device arm test (b), class 1 -> upload (also 0x200)
    assert_eq!(
        plan(&rec(16, 1, 0x100, 1, 0), Entry::Funnel)
            .unwrap()
            .purpose,
        UPLOAD
    );
    assert_eq!(
        plan(&rec(16, 1, 0x200, 1, 0), Entry::Funnel)
            .unwrap()
            .purpose,
        UPLOAD
    );
    // class 2 -> named refusal
    assert_eq!(
        plan(&rec(16, 1, 0x200, 2, 0), Entry::Funnel),
        Err(READBACK_UNPORTED)
    );
    // other device arm (state slot) -> GPU-only
    assert_eq!(
        plan(&rec(16, 1, 8, 0, 1), Entry::Funnel).unwrap().purpose,
        Purpose::GpuOnly
    );
    assert_eq!(
        plan(&rec(16, 1, 0x80, 0, 3), Entry::Funnel)
            .unwrap()
            .purpose,
        Purpose::GpuOnly
    );
    assert_eq!(
        plan(&rec(16, 1, 0x100, 0, 1), Entry::Funnel)
            .unwrap()
            .purpose,
        Purpose::GpuOnly
    );
}

#[test]
fn purpose_has_no_default_arm() {
    // Every (arm, entry, class) combination yields a defined answer; the
    // only error is the named readback refusal.
    for arm in [Arm::Device, Arm::NoDevice] {
        for entry in [Entry::Funnel, Entry::Holder] {
            for bind in [8u16, 0x88, 0x100, 0x200, 0x300] {
                for class in 0..4 {
                    match purpose(arm, entry, bind, class) {
                        Ok(_) => {}
                        Err(e) => assert_eq!(e, READBACK_UNPORTED),
                    }
                }
            }
        }
    }
}

// ---- lock ----

#[test]
fn lock_modes() {
    for (byte, mode) in [
        (1, LockMode::Read),
        (2, LockMode::Write),
        (3, LockMode::ReadWrite),
        (4, LockMode::Discard),
        (5, LockMode::NoOverwrite),
    ] {
        assert_eq!(LockMode::from_byte(byte), Ok(mode));
    }
    for byte in [0u8, 6, 0xFF] {
        assert_eq!(LockMode::from_byte(byte), Err(LOCK_UNKNOWN_MODE));
    }
}

#[test]
fn lock_upload_write_bytes() {
    for byte in [2u8, 4, 5] {
        let a = lock(byte, UPLOAD, 0x10_0000, 0x40, 256).unwrap();
        assert_eq!(a.ptr, 0x10_0040);
        assert_eq!((a.pitch, a.size, a.unmap), (0, 256, 0));
    }
}

#[test]
fn lock_refusals() {
    for byte in [1u8, 3] {
        assert_eq!(
            lock(byte, UPLOAD, 0x1000, 0, 16),
            Err(CPU_READ_OF_GPU_UPLOAD)
        );
    }
    for byte in 1..=5u8 {
        assert_eq!(
            lock(byte, Purpose::GpuOnly, 0, 0, 16),
            Err(LOCK_ON_GPU_ONLY)
        );
    }
    assert_eq!(lock(0, UPLOAD, 0x1000, 0, 16), Err(LOCK_UNKNOWN_MODE));
    assert_eq!(lock(9, Purpose::GpuOnly, 0, 0, 16), Err(LOCK_UNKNOWN_MODE));
    assert_eq!(
        lock(2, Purpose::Readback, 0x1000, 0, 16),
        Err(LOCK_PURPOSE_UNPORTED)
    );
    assert_eq!(lock(2, UPLOAD, 0, 0, 16), Err(LOCK_PURPOSE_UNPORTED));
    assert_eq!(
        lock(
            2,
            Purpose::Upload {
                persistent_map: false
            },
            0x1000,
            0,
            16
        ),
        Err(LOCK_PURPOSE_UNPORTED)
    );
    assert_eq!(lock(2, UPLOAD, usize::MAX, 1, 16), Err(LOCK_RANGE_OVERFLOW));
}

/// The meshlet-culling indirect-argument buffer: 4 x 0x8000, bind 0x90 (UAV + indirect argument), a state slot
/// (0x53 live; 3 under the test capacity). Device arm -> GPU-only with UAV, no console flag left in the plan.
#[test]
fn indirect_argument_bind_is_a_plain_gpu_only_buffer() {
    let r = rec(0x8000, 4, 0x90, 0, 3);
    let p = plan(&r, Entry::Funnel).unwrap();
    assert_eq!(p.purpose, Purpose::GpuOnly);
    assert_eq!(p.size, 0x20000);
    assert_eq!(p.stride, 0x8000);
    assert!(p.flags.unordered_access);
    assert!(!p.flags.deny_shader_resource);
    // The bit alone (no slot, no device test) stays on the engine's
    // no-device arm: the CPU-written upload buffer.
    let p = plan(&rec(16, 4, 0x18, 0, 0), Entry::Funnel).unwrap();
    assert_eq!(p.purpose, Purpose::Upload { persistent_map: true });
    assert_eq!(decode::INDIRECT_ARGUMENT_BIND, 0x10);
}

// ---- CPU-written light grid ----

/// The light grid's cell index list: stride 4, bind 0x108 | 0x80, class 1,
/// a state slot (device arm), no request: CPU-written through fenced staging
/// slots (a DEFAULT buffer, no mapping of its own).
#[test]
fn cpu_written_light_grid_is_a_staged_upload() {
    let r = rec(4, 0xFFF, 0x188, 1, 1);
    let p = plan(&r, Entry::CpuWritten).unwrap();
    assert_eq!(p.purpose, Purpose::Upload { persistent_map: false });
    assert!(p.flags.unordered_access);
    // Without the caller's statement the same record is GPU-only.
    assert_eq!(plan(&r, Entry::Funnel).unwrap().purpose, Purpose::GpuOnly);
    assert_eq!(Entry::CpuWritten.name(), "cpu-written");
}

#[test]
fn cpu_written_other_shapes_refuse_by_name() {
    let no_slot = rec(4, 16, 0x108, 1, 0);
    assert_eq!(plan(&no_slot, Entry::CpuWritten), Err(CPU_WRITTEN_SHAPE), "no-device arm");
    let class0 = rec(4, 16, 0x188, 0, 1);
    assert_eq!(plan(&class0, Entry::CpuWritten), Err(CPU_WRITTEN_SHAPE), "class 0");
    let target = rec(4, 16, 0x1A8, 1, 1);
    assert_eq!(plan(&target, Entry::CpuWritten), Err(CPU_WRITTEN_SHAPE), "render target bind");
    let r = rec(4, 16, 0x188, 1, 1);
    let source = Request { src: 0x1000, src_size: 64, block: 0 };
    assert_eq!(decode(&r, Some(&source), Entry::CpuWritten, CAP), Err(CPU_WRITTEN_SHAPE), "content at create");
    let block = Request { src: 0, src_size: 0, block: 0x2000 };
    assert_eq!(decode(&r, Some(&block), Entry::CpuWritten, CAP), Err(CPU_WRITTEN_SHAPE), "block at create");
}

/// The index list's record as the factory writes it (bind 0x108 | 0x80, class
/// 1, tag 45): `+0x08` 552960, `+0x0C` 4, flags `1 | 1 << 3 | 45 << 7` =
/// 0x1689, a state slot.
#[test]
fn the_live_light_grid_index_list_decodes_cpu_written() {
    let r = Record::parse(&record_bytes(552_960, 4, 0x188, 0x1689, 1)).unwrap();
    assert_eq!((r.alloc_class(), r.tag(), r.has_record_offset()), (1, 45, false));
    let p = plan(&r, Entry::CpuWritten).unwrap();
    assert_eq!((p.purpose, p.size), (Purpose::Upload { persistent_map: false }, 552_960 * 4));
    assert_eq!(plan(&r, Entry::Funnel).unwrap().purpose, Purpose::GpuOnly, "the generic decode");
}

/// The lock of a CPU-written buffer: a write from offset 0 inside the buffer;
/// a read, an offset or a range past the end refused by name.
#[test]
fn a_cpu_written_buffer_lock_is_a_whole_write_from_zero() {
    use super::cpu_write::{CPU_WRITE_RANGE, check};
    assert_eq!(check(2, 0, 2_211_840, 2_211_840), Ok(()), "the light grid's lock: mode 2, offset 0");
    assert_eq!(check(4, 0, 16, 64), Ok(()), "discard");
    assert_eq!(check(1, 0, 16, 64), Err(CPU_READ_OF_GPU_UPLOAD));
    assert_eq!(check(3, 0, 16, 64), Err(CPU_READ_OF_GPU_UPLOAD));
    assert_eq!(check(2, 16, 16, 64), Err(CPU_WRITE_RANGE), "offset");
    assert_eq!(check(2, 0, 65, 64), Err(CPU_WRITE_RANGE), "past the end");
    assert_eq!(check(2, 0, 0, 64), Err(CPU_WRITE_RANGE), "empty");
    assert_eq!(check(9, 0, 16, 64), Err(LOCK_UNKNOWN_MODE));
}

/// The light grid's write end: the stated extent is the writer's u32 count
/// times 4; the stub passes the grid object (`rsi`) as the second argument
/// and jumps to the hook.
#[test]
fn the_light_grid_write_end_states_its_extent_and_passes_the_object() {
    use super::cpu_write::{WRITE_END_EXTENT, write_end_stub, written_bytes};
    assert_eq!(written_bytes(1234, 4), Ok(4936));
    assert_eq!(written_bytes(0, 4), Ok(0), "an empty write");
    assert_eq!(written_bytes(552_960, 4), Ok(2_211_840), "the whole list");
    assert_eq!(written_bytes(u32::MAX, usize::MAX), Err(WRITE_END_EXTENT));
    assert_eq!(written_bytes(1, 0), Err(super::NOT_INSTALLED), "facts not published");
    let stub = write_end_stub(0x1122_3344_5566_7788);
    assert_eq!(&stub[..9], &[0x48, 0x89, 0xF2, 0xFF, 0x25, 0, 0, 0, 0], "mov rdx, rsi; jmp [rip]");
    assert_eq!(u64::from_le_bytes(stub[9..].try_into().unwrap()), 0x1122_3344_5566_7788);
}

/// The live puddle-detection slot record (live stop:
/// `flags=0x1f12 bind=0x88 elem=0x1000 count=0x1`): a GPU-only UAV buffer at
/// the readback-slots entry; the generic decode is GPU-only too, so only the
/// entry books its readback child.
#[test]
fn the_puddle_detection_slot_decodes_readback_slots() {
    let r = Record::parse(&record_bytes(0x1000, 1, 0x88, 0x1f12, 1)).unwrap();
    assert_eq!((r.kind(), r.alloc_class(), r.tag()), (2, 2, 0x3e));
    let p = plan(&r, Entry::ReadbackSlots).unwrap();
    assert_eq!((p.purpose, p.size, p.flags.unordered_access), (Purpose::GpuOnly, 0x1000, true));
    assert_eq!(Entry::ReadbackSlots.name(), "readback-slots");
    let zeroed = Request { src: 0x1000, src_size: 0x1000, block: 0 };
    assert!(decode(&r, Some(&zeroed), Entry::ReadbackSlots, CAP).is_ok(), "the builder's zeroed source");
}

#[test]
fn readback_slots_other_shapes_refuse_by_name() {
    assert_eq!(plan(&rec(16, 4, 0x88, 0, 1), Entry::ReadbackSlots), Err(READBACK_SLOTS_SHAPE), "class 0");
    assert_eq!(plan(&rec(16, 4, 0x88, 2, 0), Entry::ReadbackSlots), Err(READBACK_SLOTS_SHAPE), "no slot");
    assert_eq!(plan(&rec(16, 4, 0x08, 2, 1), Entry::ReadbackSlots), Err(READBACK_SLOTS_SHAPE), "no UAV");
    assert!(plan(&rec(16, 4, 0x88, 3, 1), Entry::ReadbackSlots).is_ok(), "class a7 | 2 with a7 = 1");
    let block = Request { src: 0, src_size: 0, block: 0x2000 };
    assert_eq!(decode(&rec(16, 4, 0x88, 2, 1), Some(&block), Entry::ReadbackSlots, CAP), Err(ROUTE_NOT_DIRECT));
}

/// The slot the write-end step stamped: `[obj+0x50]` low nibble (the step
/// stores `slot | frame << 4 | 0x80000000`), within three slots; a one-slot
/// object (flag 8) is refused by name.
#[cfg(windows)]
#[test]
fn the_written_slot_is_the_stamped_index() {
    use super::readback::{SINGLE_SLOT, SLOT_RANGE, WriteEndFacts, written_slot};
    let facts = WriteEndFacts { state_offset: 0x50, flags_offset: 0x54, single_flag: 8, slots: 3, list_offset: 0x127c8, list_open_offset: 0x12780 };
    assert_eq!(written_slot(&facts, 0x8000_1232, 2), Ok(2));
    assert_eq!(written_slot(&facts, 0x8000_1230, 0), Ok(0));
    assert_eq!(written_slot(&facts, 0x8000_1231, 1), Ok(1));
    assert_eq!(written_slot(&facts, 0x8000_1231, 8 | 2), Err(SINGLE_SLOT));
    // An index past the object's slots names no record: never wrapped onto one.
    assert_eq!(written_slot(&facts, 0x8000_1233, 0), Err(SLOT_RANGE));
    assert_eq!(written_slot(&facts, 0x8000_123F, 0), Err(SLOT_RANGE));
}

/// The write-end copy's list: the context's current list as it is; after the
/// context's submit (field null) the engine's open of the next list runs once
/// on `ctx + 0x12780` and its list is used; a null context or an open that
/// stores nothing is refused by name.
#[cfg(windows)]
#[test]
fn the_write_end_list_opens_the_next_list_after_a_submit() {
    use super::readback::{NO_LIST, WriteEndFacts, current_list};
    let facts = WriteEndFacts { state_offset: 0x50, flags_offset: 0x54, single_flag: 8, slots: 3, list_offset: 0x48, list_open_offset: 0 };
    let mut context = vec![0usize; 16];
    let base = context.as_mut_ptr() as usize;
    context[9] = 0xA11;
    // SAFETY: `base` is a live buffer readable at 0x48.
    let open = |_: usize| panic!("a current list is used as it is");
    // SAFETY: `base` is a live buffer readable at 0x48.
    assert_eq!(unsafe { current_list(&facts, base, open) }, Ok(0xA11));
    context[9] = 0;
    let mut opened = Vec::new();
    // SAFETY: as above; the stand-in open stores the next list like the engine's.
    let got = unsafe {
        current_list(&facts, base, |at| {
            opened.push(at);
            ((at + 0x48) as *mut usize).write(0xB22);
        })
    };
    assert_eq!((got, opened.as_slice()), (Ok(0xB22), [base].as_slice()));
    context[9] = 0;
    // SAFETY: as above.
    assert_eq!(unsafe { current_list(&facts, base, |_| {}) }, Err(NO_LIST));
    // SAFETY: a null context is refused before any read.
    assert_eq!(unsafe { current_list(&facts, 0, |_| panic!("no open on a null context")) }, Err(NO_LIST));
}

/// `LIST_OPEN` indexes the `list_open` callee.
#[test]
fn the_list_open_index_names_the_list_open_callee() {
    use super::hooks::{CALLEE_NAMES, LIST_OPEN, callee_index};
    assert_eq!(CALLEE_NAMES[LIST_OPEN], "list_open");
    assert_eq!(callee_index("list_open"), Some(LIST_OPEN));
}

/// The read decision of a readback buffer the title copies into: the
/// create's bytes before any copy, a copy once completed on its own queue's
/// clock, the engine's lock failure while it is in flight (never a wait).
#[cfg(windows)]
#[test]
fn a_title_copy_is_readable_only_when_its_submission_completed() {
    use super::readback::title_copy_readable;
    use enginehook_core::resources::QueueUse;
    use enginehook_d3d12::resource::readback_copy::CopyState;
    let mut done = QueueUse::default();
    done.0[0] = 40;
    done.0[1] = 7;
    let queued = |clock, value| CopyState::Queued { clock, value };
    assert_eq!(title_copy_readable(CopyState::Initial, &done), Ok(true));
    assert_eq!(title_copy_readable(queued(0, 40), &done), Ok(true));
    assert_eq!(title_copy_readable(queued(0, 41), &done), Ok(false), "in flight");
    // A compute copy is judged on its own clock, not the direct one.
    assert_eq!(title_copy_readable(queued(1, 7), &done), Ok(true));
    assert_eq!(title_copy_readable(queued(1, 8), &done), Ok(false));
    assert_eq!(title_copy_readable(queued(2, 1), &done), Ok(false));
    assert_eq!(title_copy_readable(queued(usize::MAX, 1), &done).unwrap_err().name(), "buffer-readback-copy-queue");
    assert_eq!(title_copy_readable(CopyState::Unsubmitted, &done), Ok(false), "its list is not in the queue");
    assert_eq!(title_copy_readable(CopyState::Unregistered, &done).unwrap_err().name(), "lock-purpose-unported");
}
