//! The create shapes that stopped a live run (the
//! `STRICT STOP seam=create/texture` lines with the record fields), replayed
//! through today's decode: each one now decodes, so its name stays only as the
//! guard of the shapes around it.

use enginehook_contract::plan::{Purpose, UavCompanion};

use super::decode::{decode, decode_stated};
use super::record::{Record, Request, WindowRole};

/// A record as the stop line printed it (`flags` is `+0x10`, `arm="Placed"`).
fn record(format: u8, w: u16, h: u16, depth: u16, bind: u16, flags: u16, selector: u8) -> Record {
    Record { bind, flags, width: w, height: h, depth_or_array: depth, kind: 1, format, selector, mips: 1, ..Record::default() }
}

/// `texture-depth-uav-unported` x4: the output-size D32 (40, bind 0x1C8, 3840x2160 over a
/// 2560x1440 render size), the class-buffer D32S8 (bind 0x1C8), the display-size D16S8 (118,
/// bind 0xC8) and a light-depth D16 slot array under its backing row.
#[test]
fn the_depth_uav_stops_decode_onto_companions() {
    let d32 = decode(&record(20, 2560, 1440, 1, 0x1c8, 0x981, 0xff), None).unwrap();
    assert_eq!(d32.plan.flags.uav_companion, UavCompanion::Depth);
    let output = decode(&record(40, 3840, 2160, 1, 0x1c8, 0x981, 0xff), None).unwrap();
    assert_eq!(output.plan.flags.uav_companion, UavCompanion::Depth32);
    let d16s8 = decode(&record(118, 2560, 1440, 1, 0xc8, 0x981, 0xff), None).unwrap();
    assert_eq!(d16s8.plan.flags.uav_companion, UavCompanion::DepthStencil);
    let backing = Request { window: 0x2000, window_len: u64::MAX, window_role: WindowRole::Backing, ..Request::default() };
    for (w, slices) in [(768, 6), (1024, 3), (256, 6)] {
        let slot = decode(&record(55, w, w, slices, 0xc8, 0x981, 0xff), Some(&backing)).unwrap();
        assert_eq!(slot.plan.flags.uav_companion, UavCompanion::Depth16);
    }
}

/// `texture-cpu-write-unported` x6: the class-1 placed render target
/// (format 65, bind 0x128) and the Bink plane (61, bind 0x108, window under
/// the plane row). Now a GPU-only target and a persistent CPU plane.
#[test]
fn the_cpu_write_stops_decode() {
    let rt = decode(&record(65, 3840, 2160, 1, 0x128, 0x989, 0xff), None).unwrap();
    assert_eq!(rt.plan.purpose, Purpose::GpuOnly);
    let plane = Request { window: 0x2000, window_len: u64::MAX, window_role: WindowRole::PlaneMemory, ..Request::default() };
    let bink = decode(&record(61, 3840, 2160, 1, 0x108, 0x98a, 0), Some(&plane)).unwrap();
    assert_eq!(bink.plan.purpose, Purpose::Upload { persistent_map: true });
}

/// `texture-readback-unported` x1: the 1x1 class-2 placed render target with a
/// 16-byte initial texel: GPU memory with its content.
#[test]
fn the_readback_stop_decodes_as_gpu_memory() {
    let source = Request { src: 0x1000, ..Request::default() };
    let rt = decode(&record(2, 1, 1, 1, 0x128, 0x991, 0), Some(&source)).unwrap();
    assert_eq!(rt.plan.purpose, Purpose::GpuOnly);
}

/// The light grid's cell volume, whose create stopped as
/// `texture-purpose-unported`: decoded CPU-written with the UAV bind kept
/// under its row.
#[test]
fn the_light_grid_decodes_cpu_written() {
    let mut grid = record(42, 32, 32, 36, 0x188, 0x989, 0);
    grid.kind = 3;
    let decoded = decode_stated(&grid, None, true).unwrap();
    assert_eq!(decoded.plan.purpose, Purpose::Upload { persistent_map: false });
    assert!(decoded.plan.flags.unordered_access);
}

/// `alloc-invalid-resource-desc` x1: the 2560x1440 `B5G5R5A1` target with
/// unordered access (bind 0xA8, on an NVIDIA card), and the other
/// two targets of the family. The AMD flavours keep the title's format; the
/// NVIDIA one makes the stand-in and says so in the plan; the Intel one does
/// it for the shared exponent format alone, the only one its cards refuse.
#[test]
fn a_target_an_nvidia_card_refuses_is_made_in_its_stand_in() {
    let nvidia = enginehook_d3d12::gpu_build::NVIDIA;
    let intel = enginehook_d3d12::gpu_build::INTEL;
    for (format, w, h, bind, host) in
        [(86, 2560, 1440, 0xa8, 28), (86, 1024, 4096, 0x28, 28), (115, 2560, 1440, 0x28, 28), (67, 2560, 1440, 0x88, 10)]
    {
        let plan = decode(&record(format, w, h, 1, bind, 0x981, 0xff), None).unwrap().plan;
        let stands_in = nvidia || (intel && format == 67);
        let want = if stands_in { host } else { u32::from(format) };
        assert_eq!((plan.format, plan.flags.stand_in), (want, stands_in), "{format} {bind:#x}");
        assert_eq!(plan.flags.unordered_access, bind & 0x80 != 0);
        // A texture the title only samples keeps its format everywhere.
        let sampled = decode(&record(format, 64, 64, 1, 0x8, 0x981, 0xff), None).unwrap().plan;
        assert_eq!((sampled.format, sampled.flags.stand_in), (u32::from(format), false));
    }
    // Content is the title's texels: none goes into a stand-in.
    let source = Request { src: 0x1000, ..Request::default() };
    let filled = decode(&record(86, 1, 1, 1, 0x128, 0x991, 0), Some(&source));
    assert_eq!(filled.err(), nvidia.then_some(super::STAND_IN_SHAPE));
}

/// An sRGB texture with unordered access: typeless on NVIDIA, the same texels
/// (no stand-in); without unordered access it is typed everywhere.
#[test]
fn an_srgb_target_with_unordered_access_is_typeless_on_nvidia() {
    let written = decode(&record(29, 2560, 1440, 1, 0xa8, 0x981, 0xff), None).unwrap().plan;
    assert_eq!(written.format, if enginehook_d3d12::gpu_build::NVIDIA { 27 } else { 29 });
    assert!(!written.flags.stand_in);
    assert_eq!(decode(&record(29, 2560, 1440, 1, 0x28, 0x981, 0xff), None).unwrap().plan.format, 29);
}
