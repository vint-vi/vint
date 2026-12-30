//! The detile pool on the CPU only (no device): the split decode and the
//! split row pack write exactly the serial bytes, and the microbench of the
//! two into write-combined memory.

use enginehook_contract::texture::{Desc, Dimension, Layout, Linear, Placement, Subresource, Swizzle};

use super::detile_pool::{PARALLEL_BYTES, detile_placed, detile_split, pack_placed};

fn pattern(len: usize, seed: u64) -> Vec<u8> {
    (0..len as u64).map(|i| (i.wrapping_add(seed).wrapping_mul(0x9e37_79b9_7f4a_7c15) >> 56) as u8).collect()
}

/// `GetCopyableFootprints`-style placements: rows on 256 bytes,
/// subresources on 512.
fn placements(footprint: &[Subresource]) -> (Vec<Placement>, usize) {
    let mut at = 0usize;
    let out = footprint
        .iter()
        .map(|s| {
            let row_pitch = s.row_pitch.next_multiple_of(256);
            let p = Placement { offset: at.next_multiple_of(512), row_pitch, depth_pitch: row_pitch * s.height as usize };
            at = p.offset + p.depth_pitch * s.depth as usize;
            p
        })
        .collect();
    (out, at)
}

fn layout(dimension: Dimension, (width, height, depth, mips): (u32, u32, u32, u32), (element_bytes, block): (u32, u32), swizzle: Swizzle) -> Layout {
    Layout::new(&Desc { dimension, width, height, depth, mips, element_bytes, block, samples: 1, swizzle }).unwrap()
}

/// A console image of `layout` (tiled from a pattern).
fn image(layout: &Layout) -> (Vec<Subresource>, Vec<u8>) {
    let footprint = layout.linear_footprint().unwrap();
    let total = footprint.last().map_or(0, |s| s.offset + s.bytes());
    let linear = Linear { bytes: pattern(total, 5), subresources: footprint.clone() };
    let tiled = layout.tile_resource(&linear).unwrap();
    (footprint, tiled)
}

/// Every family the device tests cover, large enough to split (and small,
/// inline): 4KB_S RGBA8 with mips, a 64KB_D array, a BC1 cube, BC7, a
/// volume, a linear image; whole and one slice's mip range.
#[test]
fn split_decode_is_byte_identical_to_serial() {
    const RGBA8: (u32, u32) = (4, 1);
    const BC1: (u32, u32) = (8, 4);
    const BC7: (u32, u32) = (16, 4);
    let shapes = [
        layout(Dimension::Tex2d, (1024, 1024, 1, 11), RGBA8, Swizzle::SW_4KB_S),
        layout(Dimension::Tex2d, (300, 200, 1, 9), RGBA8, Swizzle::SW_4KB_S),
        layout(Dimension::Tex2d, (512, 512, 3, 10), RGBA8, Swizzle::SW_64KB_D),
        layout(Dimension::Tex2d, (1024, 1024, 6, 11), BC1, Swizzle::SW_4KB_S),
        layout(Dimension::Tex2d, (2048, 1024, 1, 12), BC7, Swizzle::SW_4KB_S),
        layout(Dimension::Tex2d, (2048, 2048, 1, 12), BC7, Swizzle::SW_64KB_S),
        layout(Dimension::Tex3d, (128, 128, 64, 8), RGBA8, Swizzle::SW_4KB_S),
        layout(Dimension::Tex2d, (1000, 600, 2, 4), RGBA8, Swizzle::LINEAR),
    ];
    for layout in &shapes {
        let (footprint, tiled) = image(layout);
        let all = footprint.len() as u32;
        let mips = layout.desc.mips;
        let slice = layout.host_slices() - 1;
        for (first, count) in [(0, all), (slice * mips, mips), (slice * mips + 1, mips - 1)] {
            let range = &footprint[first as usize..(first + count) as usize];
            let (placed, len) = placements(range);
            let mut serial = vec![0xEEu8; len];
            if first == 0 && count == all {
                layout.detile_into(&tiled, &mut serial, &placed).unwrap();
            } else {
                layout.detile_mips_into(&tiled, first, count, &mut serial, &placed).unwrap();
            }
            for (job, threshold) in [(super::detile_pool::JOB_BYTES, PARALLEL_BYTES), (4096, 0), (64 << 10, 0)] {
                let mut split = vec![0xEEu8; len];
                detile_split(layout, &tiled, first, count, &mut split, &placed, job, threshold).unwrap();
                assert!(split == serial, "{:?} {first}+{count} job {job}", layout.desc);
            }
        }
    }
}

/// Overlapping placements are refused by name before any job runs.
#[test]
fn split_decode_refuses_overlapping_placements() {
    let layout = layout(Dimension::Tex2d, (1024, 1024, 1, 11), (4, 1), Swizzle::SW_4KB_S);
    let (footprint, tiled) = image(&layout);
    let (mut placed, len) = placements(&footprint);
    placed[1].offset = placed[0].offset + 256;
    let mut out = vec![0u8; len];
    let err = detile_placed(&layout, &tiled, 0, footprint.len() as u32, &mut out, &placed).unwrap_err();
    assert_eq!(err.name(), "texture-detile-footprint");
}

/// `Decode::None`'s row pack, split, writes the serial row copy.
#[test]
fn split_pack_is_byte_identical_to_serial() {
    // RGBA8 2048x1024 with mips, then a 64x64x32 volume: tight rows.
    let mut tight = Vec::new();
    let mut at = 0usize;
    for (w, h, d) in [(2048u32, 1024u32, 1u32), (1024, 512, 1), (512, 256, 1), (1, 1, 1), (64, 64, 32), (300, 7, 1)] {
        let s = Subresource { mip: 0, slice: 0, offset: at, width: w, height: h, depth: d, row_pitch: w as usize * 4, depth_pitch: w as usize * 4 * h as usize };
        at += s.bytes();
        tight.push(s);
    }
    let bytes = pattern(at, 9);
    let (placed, len) = placements(&tight);
    let mut serial = vec![0xEEu8; len];
    for (s, p) in tight.iter().zip(&placed) {
        for z in 0..s.depth as usize {
            for y in 0..s.height as usize {
                let src = s.offset + z * s.depth_pitch + y * s.row_pitch;
                let dst = p.offset + z * p.depth_pitch + y * p.row_pitch;
                serial[dst..dst + s.row_pitch].copy_from_slice(&bytes[src..src + s.row_pitch]);
            }
        }
    }
    let mut split = vec![0xEEu8; len];
    pack_placed(&bytes, &tight, &mut split, &placed).unwrap();
    assert!(split == serial);
    let err = pack_placed(&bytes[1..], &tight, &mut split, &placed).unwrap_err();
    assert_eq!(err.name(), "texture-detile-footprint");
}

/// Write-combined memory like the upload heap's CPU view (no device).
struct Combined(*mut u8, usize);

impl Combined {
    fn new(len: usize) -> Combined {
        use windows::Win32::System::Memory::{MEM_COMMIT, MEM_RESERVE, PAGE_READWRITE, PAGE_WRITECOMBINE, VirtualAlloc};
        // SAFETY: a fresh private allocation, freed in `drop`.
        let ptr = unsafe { VirtualAlloc(None, len, MEM_COMMIT | MEM_RESERVE, PAGE_READWRITE | PAGE_WRITECOMBINE) };
        assert!(!ptr.is_null());
        Combined(ptr.cast(), len)
    }
    fn bytes(&mut self) -> &mut [u8] {
        // SAFETY: `len` committed bytes, owned by `self`.
        unsafe { std::slice::from_raw_parts_mut(self.0, self.1) }
    }
}

impl Drop for Combined {
    fn drop(&mut self) {
        use windows::Win32::System::Memory::{MEM_RELEASE, VirtualFree};
        // SAFETY: the allocation `new` made.
        let _ = unsafe { VirtualFree(self.0.cast(), 0, MEM_RELEASE) };
    }
}

/// Serial vs split decode into write-combined memory, MB/s of output:
/// `cargo test --release -p enginehook-d3d12 --lib detile_parallel_throughput -- --ignored --nocapture`.
#[test]
#[ignore = "timing; run in release"]
fn detile_parallel_throughput() {
    let cases = [
        ("BC7 4096x4096 full chain SW_4KB_S", layout(Dimension::Tex2d, (4096, 4096, 1, 13), (16, 4), Swizzle::SW_4KB_S)),
        ("RGBA8 2048x2048 SW_64KB_D", layout(Dimension::Tex2d, (2048, 2048, 1, 1), (4, 1), Swizzle::SW_64KB_D)),
        ("RGBA8 2048x2048 full chain SW_4KB_S", layout(Dimension::Tex2d, (2048, 2048, 1, 12), (4, 1), Swizzle::SW_4KB_S)),
        ("BC7 1024x1024 full chain SW_4KB_S", layout(Dimension::Tex2d, (1024, 1024, 1, 11), (16, 4), Swizzle::SW_4KB_S)),
        ("BC7 512x512 full chain SW_4KB_S", layout(Dimension::Tex2d, (512, 512, 1, 10), (16, 4), Swizzle::SW_4KB_S)),
        ("BC1 512x512 full chain SW_4KB_S", layout(Dimension::Tex2d, (512, 512, 1, 10), (8, 4), Swizzle::SW_4KB_S)),
    ];
    println!("helpers {}", super::detile_pool::pool_started().unwrap());
    for (name, layout) in &cases {
        let (footprint, tiled) = image(layout);
        let all = footprint.len() as u32;
        let (placed, len) = placements(&footprint);
        let mut out = Combined::new(len);
        let o = out.bytes();
        let bytes: usize = footprint.iter().map(Subresource::bytes).sum();
        let best = |f: &mut dyn FnMut()| {
            let mut best = f64::MAX;
            for _ in 0..12 {
                let start = std::time::Instant::now();
                f();
                best = best.min(start.elapsed().as_secs_f64());
            }
            best
        };
        let serial = best(&mut || layout.detile_into(&tiled, o, &placed).unwrap());
        let mut line = format!("{name}: {:.1} MiB serial {:.2} ms {:.0} MB/s", bytes as f64 / 1048576.0, serial * 1e3, bytes as f64 / serial / 1e6);
        for job in [128usize << 10, 256 << 10, 512 << 10, 1 << 20] {
            let t = best(&mut || detile_split(layout, &tiled, 0, all, o, &placed, job, 0).unwrap());
            line += &format!(" | job {}K {:.2} ms {:.0} MB/s", job >> 10, t * 1e3, bytes as f64 / t / 1e6);
        }
        println!("{line}");
    }
}
