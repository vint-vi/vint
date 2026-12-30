use super::detile_tests::{padded_placements, pattern};
use super::*;

/// Runs every job of the split into a copy of the output, each through its
/// own window only, and answers the output.
fn split_decode(layout: &Layout, tiled: &[u8], first: u32, count: u32, placements: &[Placement], len: usize, job_bytes: usize) -> Vec<u8> {
    let subresources = layout.placed_range(tiled.len(), first, count, len, placements).unwrap();
    let mut jobs = Vec::new();
    split_jobs(&subresources, job_bytes, layout.block[1], &mut jobs);
    let mut windows: Vec<std::ops::Range<usize>> = Vec::new();
    let mut out = vec![0xEEu8; len];
    for &job in &jobs {
        let window = job_window(&subresources, placements, job).unwrap();
        // Disjoint and ascending: each job owns its bytes.
        assert!(windows.last().is_none_or(|w| w.end <= window.start), "{job:?}");
        layout.detile_job(tiled, &subresources, placements, job, &mut out[window.clone()]).unwrap();
        windows.push(window);
    }
    out
}

/// The split decode writes exactly the serial walk's bytes (and nothing
/// else) for a 2D chain, an array, a cube, a volume, BC, 64KB and linear,
/// at job sizes that band the large mips and group the tail.
#[test]
fn split_jobs_write_the_serial_bytes() {
    let shapes = [
        (Dimension::Tex2d, 300u32, 200u32, 3u32, 9u32, 4u32, 1u32, Swizzle::SW_4KB_S),
        (Dimension::Tex2d, 256, 256, 6, 9, 16, 4, Swizzle::SW_4KB_S),
        (Dimension::Tex3d, 64, 32, 16, 7, 4, 1, Swizzle::SW_4KB_S),
        (Dimension::Tex2d, 512, 256, 1, 10, 16, 4, Swizzle::SW_64KB_D),
        (Dimension::Tex2d, 1024, 512, 1, 11, 8, 4, Swizzle::SW_4KB_S),
        (Dimension::Tex2d, 100, 60, 2, 4, 4, 1, Swizzle::LINEAR),
        (Dimension::Tex2d, 512, 512, 1, 10, 4, 1, Swizzle::SW_64KB_S),
    ];
    for (dimension, width, height, depth, mips, element_bytes, block, swizzle) in shapes {
        let desc = Desc { dimension, width, height, depth, mips, element_bytes, block, samples: 1, swizzle };
        let layout = Layout::new(&desc).unwrap();
        assert!(layout.addressable(), "{desc:?}");
        let footprint = layout.linear_footprint().unwrap();
        let total = footprint.last().map_or(0, |s| s.offset + s.bytes());
        let linear = Linear { bytes: pattern(total, 11), subresources: footprint.clone() };
        let tiled = layout.tile_resource(&linear).unwrap();
        let (placements, len) = padded_placements(&footprint);
        let mut serial = vec![0xEEu8; len];
        layout.detile_into(&tiled, &mut serial, &placements).unwrap();
        for job_bytes in [1usize, 4096, 64 << 10, 1 << 30] {
            let split = split_decode(&layout, &tiled, 0, footprint.len() as u32, &placements, len, job_bytes);
            assert!(split == serial, "{desc:?} job {job_bytes}");
        }
        // A mip range of the last slice (a streamed upgrade).
        let slice = layout.host_slices() - 1;
        let (first, count) = (slice * mips + 1, mips - 1);
        let range = &footprint[first as usize..(first + count) as usize];
        let (placements, len) = padded_placements(range);
        let mut serial = vec![0xEEu8; len];
        layout.detile_mips_into(&tiled, first, count, &mut serial, &placements).unwrap();
        let split = split_decode(&layout, &tiled, first, count, &placements, len, 4096);
        assert!(split == serial, "{desc:?} mips {first}+{count}");
    }
}

/// Bands are whole tile-block rows, cover the mip once, and the groups keep
/// subresource order.
#[test]
fn split_jobs_band_large_mips_and_group_small_ones() {
    let desc = Desc { dimension: Dimension::Tex2d, width: 1024, height: 1024, depth: 1, mips: 11,
        element_bytes: 16, block: 4, samples: 1, swizzle: Swizzle::SW_4KB_S };
    let layout = Layout::new(&desc).unwrap();
    let footprint = layout.linear_footprint().unwrap();
    let mut jobs = Vec::new();
    split_jobs(&footprint, 64 << 10, layout.block[1], &mut jobs);
    let bands: Vec<_> = jobs.iter().filter(|j| j.first == 0).collect();
    assert!(bands.len() > 1);
    let mut y = 0;
    for j in &bands {
        let (y0, y1) = j.band.unwrap();
        assert_eq!(y0, y);
        assert!(y0 % layout.block[1] == 0);
        y = y1;
    }
    assert_eq!(y, footprint[0].height);
    let last = jobs.last().unwrap();
    assert_eq!(last.first + last.count, footprint.len() as u32);
}

/// Overlapping or descending placements are refused before any job runs (a
/// split decode needs disjoint windows); so is a row band of a deep mip.
#[test]
fn placed_range_refuses_overlapping_placements() {
    let desc = Desc { dimension: Dimension::Tex2d, width: 64, height: 64, depth: 2, mips: 7,
        element_bytes: 4, block: 1, samples: 1, swizzle: Swizzle::SW_4KB_S };
    let layout = Layout::new(&desc).unwrap();
    let footprint = layout.linear_footprint().unwrap();
    let (mut placements, len) = padded_placements(&footprint);
    let n = footprint.len() as u32;
    assert!(layout.placed_range(layout.size as usize, 0, n, len, &placements).is_ok());
    // The last (1x1) subresource ends 4 bytes past its offset.
    let tight = placements.last().unwrap().offset + 4;
    assert!(layout.placed_range(layout.size as usize, 0, n, tight, &placements).is_ok());
    assert_eq!(layout.placed_range(layout.size as usize, 0, n, tight - 1, &placements), Err(DetileRefusal::Footprint));
    assert_eq!(layout.placed_range(layout.size as usize, 5, 3, len, &placements[5..8]), Err(DetileRefusal::Footprint));
    placements[1].offset = placements[0].offset;
    assert_eq!(layout.placed_range(layout.size as usize, 0, n, len, &placements), Err(DetileRefusal::Footprint));
    let volume = Desc { dimension: Dimension::Tex3d, depth: 8, ..desc };
    let layout = Layout::new(&volume).unwrap();
    let footprint = layout.linear_footprint().unwrap();
    let (placements, _) = padded_placements(&footprint);
    let band = DetileJob { first: 0, count: 1, band: Some((0, 4)) };
    assert_eq!(job_window(&footprint, &placements, band), Err(DetileRefusal::Footprint));
}
