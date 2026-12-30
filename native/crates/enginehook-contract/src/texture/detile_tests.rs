use super::*;

/// The element bits of the 64 KB standard swizzle, `(x, y)` per element size
/// 1, 2, 4, 8 and 16 bytes: which address bits an element's x and y fill, low
/// bit first. The 4 KB and 256 B standard modes are its low 12 and 8 bits.
const STANDARD_2D: [(u32, u32); 5] =
    [(0xAA0F, 0x55F0), (0xAA8E, 0x5570), (0xAA8C, 0x5570), (0xAAC8, 0x5530), (0xAAC0, 0x5530)];

/// Spreads the low bits of `value` over the set bits of `mask`.
fn deposit(value: u32, mask: u32) -> u32 {
    let mut out = 0;
    let mut bit = 0;
    for to in 0..32 {
        if mask >> to & 1 != 0 {
            out |= (value >> bit & 1) << to;
            bit += 1;
        }
    }
    out
}

/// A second way to the address of every element of a one-mip 2D array in the
/// standard modes: whole blocks in row order, the masks inside the block.
#[test]
fn standard_modes_follow_the_bit_masks() {
    let modes = [(Swizzle::SW_256B_S, 8u32), (Swizzle::SW_4KB_S, 12), (Swizzle::SW_64KB_S, 16)];
    for (swizzle, block_log2) in modes {
        for (log2, &(mx, my)) in STANDARD_2D.iter().enumerate() {
            let inside = (1u32 << block_log2) - 1;
            let (mx, my) = (mx & inside, my & inside);
            let (bw, bh) = (1u32 << mx.count_ones(), 1u32 << my.count_ones());
            for (width, height) in [(300, 200), (64, 64), (1, 1)] {
                let desc = Desc { dimension: Dimension::Tex2d, width, height, depth: 2, mips: 1,
                    element_bytes: 1 << log2, block: 1, samples: 1, swizzle };
                let layout = Layout::new(&desc).unwrap();
                assert_eq!(layout.block, [bw, bh, 1], "{desc:?}");
                let columns = u64::from(width.div_ceil(bw));
                let slice = columns * u64::from(height.div_ceil(bh)) << block_log2;
                assert_eq!((layout.slice_size, layout.size), (slice, slice * 2), "{desc:?}");
                for z in 0..2 {
                    for y in 0..height {
                        for x in 0..width {
                            let block = u64::from(y / bh) * columns + u64::from(x / bw);
                            let within = deposit(x % bw, mx) | deposit(y % bh, my);
                            let want = u64::from(z) * slice + (block << block_log2) + u64::from(within);
                            assert_eq!(layout.offset(0, x, y, z).unwrap(), want, "{desc:?} {x},{y},{z}");
                        }
                    }
                }
            }
        }
    }
}

/// Every element of every mip and slice has its own aligned place inside the
/// image, in every mode the walk addresses.
#[test]
fn every_element_has_its_own_place() {
    let shapes = [
        (Dimension::Tex2d, 100u32, 60u32, 3u32, 7u32),
        (Dimension::Tex2d, 128, 128, 1, 8),
        (Dimension::Tex3d, 40, 24, 12, 6),
        (Dimension::Tex1d, 200, 1, 2, 8),
    ];
    let mut checked = 0;
    for mode in MODES {
        for (dimension, width, height, depth, mips) in shapes {
            for element_bytes in [1, 2, 4, 8, 16] {
                let desc = Desc { dimension, width, height, depth, mips, element_bytes, block: 1, samples: 1, swizzle: Swizzle(mode) };
                let Ok(layout) = Layout::new(&desc) else { continue };
                if !layout.addressable() {
                    continue;
                }
                let mut taken = vec![false; (layout.size / u64::from(element_bytes)) as usize];
                for (mip, m) in layout.mips.iter().enumerate() {
                    let zs = if dimension == Dimension::Tex3d { m.depth } else { depth };
                    for (z, y, x) in (0..zs).flat_map(|z| (0..m.height).flat_map(move |y| (0..m.width).map(move |x| (z, y, x)))) {
                        let at = layout.offset(mip as u32, x, y, z).unwrap();
                        assert!(at.is_multiple_of(u64::from(element_bytes)), "{desc:?}");
                        let place = &mut taken[(at / u64::from(element_bytes)) as usize];
                        assert!(!std::mem::replace(place, true), "{desc:?} mip {mip} {x},{y},{z}");
                    }
                }
                checked += 1;
            }
        }
    }
    assert!(checked > 80, "{checked}");
}

/// Each arm of the suggestion rule, and the size at which a UAV-only 2D
/// texture leaves the 4 KB mode.
#[test]
fn the_suggestion_follows_its_rule() {
    let base = Suggest { width: 128, height: 128, block: 1, element_bytes: 4, ..sampled(Dimension::Tex2d) };
    let with = |flags| Suggest { flags, ..base };
    assert_eq!(u64::from(base.width * base.height * base.element_bytes), UAV_4KB_LIMIT);
    let cases = [
        (base, Swizzle::SW_4KB_S),
        (sampled(Dimension::Tex3d), Swizzle::SW_4KB_S),
        (sampled(Dimension::Tex1d), Swizzle::LINEAR),
        (with(ALLOW_RENDER_TARGET), Swizzle::SW_64KB_R_X),
        (with(ALLOW_RENDER_TARGET | ALLOW_UNORDERED_ACCESS), Swizzle::SW_64KB_R_X),
        (with(ALLOW_DEPTH_STENCIL), Swizzle::SW_64KB_Z_X),
        (Suggest { dimension: Dimension::Tex1d, ..with(ALLOW_DEPTH_STENCIL) }, Swizzle::SW_64KB_Z_X),
        (with(ALLOW_UNORDERED_ACCESS), Swizzle::SW_4KB_S_X),
        (Suggest { width: 129, ..with(ALLOW_UNORDERED_ACCESS) }, Swizzle::SW_64KB_R_X),
        (Suggest { samples: 4, ..with(ALLOW_UNORDERED_ACCESS) }, Swizzle::SW_64KB_R_X),
        (Suggest { dimension: Dimension::Tex3d, ..with(ALLOW_UNORDERED_ACCESS) }, Swizzle::SW_4KB_S),
    ];
    for (s, want) in cases {
        assert_eq!(suggest_swizzle(&s), want, "{s:?}");
        assert_eq!(layout_swizzle(0, &s), Some(want), "{s:?}");
    }
}

fn sampled(dimension: Dimension) -> Suggest {
    Suggest {
        dimension,
        width: 1024,
        height: 1024,
        block: 4,
        element_bytes: 16,
        samples: 1,
        flags: 0,
    }
}

/// A resource-file texture (sampled, bind 0x08, arms D/F: gate clear) with
/// any selector other than 0 gets the driver's choice: `SW_4KB_S` for 2D,
/// cube and 3D; selector 0 is linear.
#[test]
fn resource_file_textures_resolve_to_4kb_standard() {
    for kind in [1u8, 2, 3] {
        let dimension = if kind == 3 { Dimension::Tex3d } else { Dimension::Tex2d };
        for selector in [0xFFu8, 5, 9, 0x1b] {
            let b = Builder { selector, gate: false, kind, bind: 0x08, compact_flags: 0 };
            assert_eq!(builder_layout(&b), 0);
            assert_eq!(layout_swizzle(0, &sampled(dimension)), Some(Swizzle::SW_4KB_S));
        }
        let linear = Builder { selector: 0, gate: false, kind, bind: 0x08, compact_flags: 0 };
        assert_eq!(builder_layout(&linear), 0x100);
        assert_eq!(layout_swizzle(0x100, &sampled(dimension)), Some(Swizzle::LINEAR));
    }
}

/// The builder's own branches.
#[test]
fn builder_layout_follows_the_engine_branches() {
    let b = |selector, gate, kind, bind, compact_flags| {
        builder_layout(&Builder { selector, gate, kind, bind, compact_flags })
    };
    // Gate set: explicit selector, suggestion, linear, placed-at-window.
    assert_eq!(b(9, true, 1, 0x08, 0), 0x109);
    assert_eq!(b(0xFF, true, 1, 0x08, 0), 0);
    assert_eq!(b(0, true, 1, 0x08, 0), 0x100);
    assert_eq!(b(0, true, 1, 0x08, 0x10), 0x10A);
    assert_eq!(b(9, true, 1, 0x08, 0x10), 0x10A);
    // Display bit 3 stops the gate branch.
    assert_eq!(b(9, true, 1, 0x08, 0x18), 0);
    // UAV-only 2D with selector 0xFF is 256B_D whatever the gate says.
    assert_eq!(b(0xFF, false, 1, 0x80, 0), 0x102);
    assert_eq!(b(0xFF, true, 1, 0x88, 0), 0x102);
    assert_eq!(b(0xFF, true, 2, 0x80, 0), 0);
    // Gate clear: an explicit selector leaves the driver's choice.
    assert_eq!(b(9, false, 1, 0x08, 0x10), 0);
}

#[test]
fn layout_words_the_builders_never_write_are_refused() {
    let s = sampled(Dimension::Tex2d);
    for word in [1, 2, 3, 0x120, 0x200] {
        assert_eq!(layout_swizzle(word, &s), None, "{word:#x}");
    }
    assert_eq!(layout_swizzle(0x10A, &s), Some(Swizzle::SW_64KB_D));
    assert_eq!(layout_swizzle(0x102, &s), Some(Swizzle::SW_256B_D));
}

pub(super) fn pattern(len: usize, seed: u64) -> Vec<u8> {
    (0..len as u64)
        .map(|i| ((i.wrapping_add(seed)).wrapping_mul(0x9e37_79b9_7f4a_7c15) >> 56) as u8)
        .collect()
}

const MODES: [u32; 7] = [0, 1, 2, 5, 6, 9, 10];

/// tile(linear) then detile is the identity for every mode, element size,
/// mip chain, array, cube and volume the walk addresses.
#[test]
fn whole_resource_round_trip() {
    let shapes = [
        (Dimension::Tex2d, 300u32, 200u32, 3u32, 0u32),
        (Dimension::Tex2d, 128, 128, 6, 0),
        (Dimension::Tex2d, 64, 32, 1, 1),
        (Dimension::Tex3d, 40, 24, 12, 0),
        (Dimension::Tex1d, 200, 1, 2, 0),
    ];
    let mut checked = 0;
    for mode in MODES {
        for (bytes, block) in [(1, 1), (2, 1), (4, 1), (8, 1), (16, 1), (8, 4), (16, 4)] {
            for (dimension, width, height, depth, mips) in shapes {
                if block == 4 && dimension == Dimension::Tex1d {
                    continue;
                }
                let deep = if dimension == Dimension::Tex3d { depth } else { 1 };
                let mips = if mips == 0 { 32 - width.max(height).max(deep).leading_zeros() } else { mips };
                let desc = Desc {
                    dimension,
                    width,
                    height,
                    depth,
                    mips,
                    element_bytes: bytes,
                    block,
                    samples: 1,
                    swizzle: Swizzle(mode),
                };
                let Ok(layout) = Layout::new(&desc) else { continue };
                if !layout.addressable() {
                    assert!(dimension == Dimension::Tex1d && mode != 0, "{desc:?}");
                    continue;
                }
                let footprint = layout.linear_footprint().unwrap();
                let total = footprint.last().map_or(0, |s| s.offset + s.bytes());
                let linear = Linear { bytes: pattern(total, u64::from(mode)), subresources: footprint };
                let tiled = layout.tile_resource(&linear).unwrap();
                assert_eq!(layout.detile_resource(&tiled).unwrap(), linear, "{desc:?}");
                checked += 1;
            }
        }
    }
    assert!(checked > 180, "{checked}");
}

/// Subresource order is D3D12's: `mip + slice * mips`, a cube's six faces are
/// six slices, a 3D mip holds its own depth.
#[test]
fn footprint_is_d3d12_subresource_order() {
    let cube = Desc { dimension: Dimension::Tex2d, width: 64, height: 64, depth: 6, mips: 7,
        element_bytes: 8, block: 4, samples: 1, swizzle: Swizzle::SW_4KB_S };
    let f = Layout::new(&cube).unwrap().linear_footprint().unwrap();
    assert_eq!(f.len(), 42);
    assert_eq!((f[7].mip, f[7].slice, f[7].width, f[7].row_pitch), (0, 1, 16, 128));
    assert_eq!((f[6].width, f[6].height), (1, 1));
    let volume = Desc { dimension: Dimension::Tex3d, width: 32, height: 16, depth: 8, mips: 3,
        element_bytes: 4, block: 1, samples: 1, swizzle: Swizzle::SW_4KB_S };
    let f = Layout::new(&volume).unwrap().linear_footprint().unwrap();
    assert_eq!(f.iter().map(|s| (s.depth, s.depth_pitch)).collect::<Vec<_>>(),
        [(8, 2048), (4, 512), (2, 128)]);
}

#[test]
fn detile_refusals_are_named() {
    let desc = Desc { dimension: Dimension::Tex2d, width: 256, height: 256, depth: 1, mips: 9,
        element_bytes: 4, block: 1, samples: 1, swizzle: Swizzle::SW_4KB_S };
    let layout = Layout::new(&desc).unwrap();
    let short = vec![0u8; layout.size as usize - 1];
    let refused = layout.detile_resource(&short).unwrap_err();
    assert_eq!(refused, DetileRefusal::SourceSize { need: layout.size, have: layout.size - 1 });
    assert_eq!(refused.refusal().name(), "texture-detile-source-size");

    // A `*_X` mode has no address.
    let xor = Layout::new(&Desc { swizzle: Swizzle::SW_64KB_R_X, ..desc }).unwrap();
    let whole = vec![0u8; xor.size as usize];
    assert_eq!(xor.detile_resource(&whole).unwrap_err().refusal().name(), "texture-detile-unaddressable");

    // MSAA content has no walk.
    let msaa = Layout::new(&Desc { mips: 1, samples: 4, swizzle: Swizzle::SW_64KB_S, ..desc }).unwrap();
    let whole = vec![0u8; msaa.size as usize];
    assert_eq!(msaa.detile_resource(&whole).unwrap_err(), DetileRefusal::Unaddressable);
}

/// D3D12-style placements: rows padded to 256 bytes, subresources on 512.
pub(super) fn padded_placements(footprint: &[Subresource]) -> (Vec<Placement>, usize) {
    let mut at = 0usize;
    let placements = footprint
        .iter()
        .map(|s| {
            let row_pitch = s.row_pitch.next_multiple_of(256);
            let p = Placement { offset: at.next_multiple_of(512), row_pitch, depth_pitch: row_pitch * s.height as usize };
            at = p.offset + p.depth_pitch * s.depth as usize;
            p
        })
        .collect();
    (placements, at)
}

/// The placed decode writes exactly the tight image's rows at the caller's
/// padded pitches, for a 2D chain, an array, a cube, a volume and BC.
#[test]
fn detile_into_matches_the_tight_image_at_padded_pitches() {
    let shapes = [
        (Dimension::Tex2d, 300u32, 200u32, 3u32, 9u32, 4u32, 1u32, Swizzle::SW_4KB_S),
        (Dimension::Tex2d, 256, 256, 6, 9, 16, 4, Swizzle::SW_4KB_S),
        (Dimension::Tex3d, 64, 32, 16, 7, 4, 1, Swizzle::SW_4KB_S),
        (Dimension::Tex2d, 512, 256, 1, 10, 16, 4, Swizzle::SW_64KB_D),
        (Dimension::Tex2d, 100, 60, 2, 4, 4, 1, Swizzle::LINEAR),
    ];
    for (dimension, width, height, depth, mips, element_bytes, block, swizzle) in shapes {
        let desc = Desc { dimension, width, height, depth, mips, element_bytes, block, samples: 1, swizzle };
        let layout = Layout::new(&desc).unwrap();
        let footprint = layout.linear_footprint().unwrap();
        let total = footprint.last().map_or(0, |s| s.offset + s.bytes());
        let linear = Linear { bytes: pattern(total, 7), subresources: footprint.clone() };
        let tiled = layout.tile_resource(&linear).unwrap();
        let (placements, len) = padded_placements(&footprint);
        let mut out = vec![0xEEu8; len];
        layout.detile_into(&tiled, &mut out, &placements).unwrap();
        for (s, p) in footprint.iter().zip(&placements) {
            for z in 0..s.depth as usize {
                for y in 0..s.height as usize {
                    let tight = s.offset + z * s.depth_pitch + y * s.row_pitch;
                    let placed = p.offset + z * p.depth_pitch + y * p.row_pitch;
                    assert_eq!(out[placed..placed + s.row_pitch], linear.bytes[tight..tight + s.row_pitch], "{desc:?} {s:?} z{z} y{y}");
                }
            }
        }
    }
}

#[test]
fn detile_into_refuses_a_footprint_that_does_not_hold_the_layout() {
    let desc = Desc { dimension: Dimension::Tex2d, width: 64, height: 64, depth: 1, mips: 7,
        element_bytes: 4, block: 1, samples: 1, swizzle: Swizzle::SW_4KB_S };
    let layout = Layout::new(&desc).unwrap();
    let tiled = vec![0u8; layout.size as usize];
    let footprint = layout.linear_footprint().unwrap();
    let (mut placements, len) = padded_placements(&footprint);
    let mut out = vec![0u8; len];
    // The last row of the last subresource ends at its tight width.
    let (s, p) = (footprint.last().unwrap(), placements.last().unwrap());
    let end = p.offset + (s.height as usize - 1) * p.row_pitch + s.row_pitch;
    assert_eq!(layout.detile_into(&tiled, &mut out[..end], &placements), Ok(()));
    assert_eq!(layout.detile_into(&tiled, &mut out[..end - 1], &placements), Err(DetileRefusal::Footprint));
    assert_eq!(layout.detile_into(&tiled, &mut out, &placements[1..]), Err(DetileRefusal::Footprint));
    placements[0].row_pitch = 64 * 4 - 1;
    assert_eq!(layout.detile_into(&tiled, &mut out, &placements).unwrap_err().refusal().name(), "texture-detile-footprint");
}

/// A mip range decodes to the same rows as the whole decode, touches nothing
/// outside its placements, and refuses ranges past the chain or across an
/// array slice.
#[test]
fn detile_mips_into_matches_the_whole_decode_for_its_range() {
    let desc = Desc { dimension: Dimension::Tex2d, width: 1024, height: 1024, depth: 1, mips: 11,
        element_bytes: 8, block: 4, samples: 1, swizzle: Swizzle::SW_4KB_S };
    let layout = Layout::new(&desc).unwrap();
    let footprint = layout.linear_footprint().unwrap();
    let total = footprint.last().map_or(0, |s| s.offset + s.bytes());
    let linear = Linear { bytes: pattern(total, 3), subresources: footprint.clone() };
    let tiled = layout.tile_resource(&linear).unwrap();
    for (first, count) in [(0u32, 1u32), (2, 3), (5, 6), (10, 1)] {
        let range = &footprint[first as usize..(first + count) as usize];
        let (placements, len) = padded_placements(range);
        let mut out = vec![0xEEu8; len];
        layout.detile_mips_into(&tiled, first, count, &mut out, &placements).unwrap();
        for (s, p) in range.iter().zip(&placements) {
            for y in 0..s.height as usize {
                let tight = s.offset + y * s.row_pitch;
                let placed = p.offset + y * p.row_pitch;
                assert_eq!(out[placed..placed + s.row_pitch], linear.bytes[tight..tight + s.row_pitch]);
            }
        }
    }
    let (placements, len) = padded_placements(&footprint[10..]);
    let mut out = vec![0u8; len];
    assert_eq!(layout.detile_mips_into(&tiled, 10, 2, &mut out, &placements), Err(DetileRefusal::Footprint));
    assert_eq!(layout.detile_mips_into(&tiled, 9, 1, &mut out, &placements[..0]), Err(DetileRefusal::Footprint));
    // An array (the streamed BC7 512x512 x 4 `SW_64KB_D` shape): a mip
    // range of one slice decodes like the whole decode; a range that
    // crosses a slice is refused.
    let array = Layout::new(&Desc { width: 512, height: 512, depth: 4, mips: 10, element_bytes: 16,
        swizzle: Swizzle::SW_64KB_D, ..desc }).unwrap();
    let footprint = array.linear_footprint().unwrap();
    let total = footprint.last().map_or(0, |s| s.offset + s.bytes());
    let linear = Linear { bytes: pattern(total, 5), subresources: footprint.clone() };
    let tiled = array.tile_resource(&linear).unwrap();
    for (first, count) in [(10u32, 10u32), (12, 8), (39, 1), (20, 2)] {
        let range = &footprint[first as usize..(first + count) as usize];
        let (placements, len) = padded_placements(range);
        let mut out = vec![0xEEu8; len];
        array.detile_mips_into(&tiled, first, count, &mut out, &placements).unwrap();
        for (s, p) in range.iter().zip(&placements) {
            for y in 0..s.height as usize {
                let tight = s.offset + y * s.row_pitch;
                let placed = p.offset + y * p.row_pitch;
                assert_eq!(out[placed..placed + s.row_pitch], linear.bytes[tight..tight + s.row_pitch]);
            }
        }
    }
    let (placements, len) = padded_placements(&footprint[8..12]);
    let mut out = vec![0u8; len];
    assert_eq!(array.detile_mips_into(&tiled, 8, 4, &mut out, &placements), Err(DetileRefusal::Footprint));
}

/// Throughput of the import-time decode into D3D12-padded placements:
/// `cargo test --release -p enginehook-contract detile_throughput -- --ignored --nocapture`.
#[test]
#[ignore = "timing; run in release"]
fn detile_throughput() {
    let cases = [
        ("BC7 2048x2048 full chain SW_4KB_S", Desc { dimension: Dimension::Tex2d, width: 2048, height: 2048, depth: 1,
            mips: 12, element_bytes: 16, block: 4, samples: 1, swizzle: Swizzle::SW_4KB_S }),
        ("RGBA8 4096x4096 SW_64KB_D", Desc { dimension: Dimension::Tex2d, width: 4096, height: 4096, depth: 1,
            mips: 1, element_bytes: 4, block: 1, samples: 1, swizzle: Swizzle::SW_64KB_D }),
        ("RGBA8 4096x4096 full chain SW_4KB_S", Desc { dimension: Dimension::Tex2d, width: 4096, height: 4096, depth: 1,
            mips: 13, element_bytes: 4, block: 1, samples: 1, swizzle: Swizzle::SW_4KB_S }),
    ];
    for (name, desc) in cases {
        let layout = Layout::new(&desc).unwrap();
        let tiled = pattern(layout.size as usize, 3);
        let footprint = layout.linear_footprint().unwrap();
        let (placements, len) = padded_placements(&footprint);
        let bytes: usize = footprint.iter().map(Subresource::bytes).sum();
        let mut out = vec![0u8; len];
        layout.detile_into(&tiled, &mut out, &placements).unwrap();
        let runs = 20;
        let start = std::time::Instant::now();
        for _ in 0..runs {
            layout.detile_into(&tiled, &mut out, &placements).unwrap();
        }
        let secs = start.elapsed().as_secs_f64() / f64::from(runs);
        println!("{name}: {:.1} MiB in {:.3} ms = {:.0} MB/s", bytes as f64 / 1048576.0, secs * 1e3, bytes as f64 / secs / 1e6);
    }
}

/// The streamed volume (kind 3, ordinary branch `SW_4KB_S`): 32x64x32 at 8
/// bytes is thick, 8x8x8-element 4 KiB blocks, four 8-deep slabs of 128 KiB.
/// One host slice holds all 32 depth slices; the whole-image decode and the
/// mip-range decode (`first` 0, every mip: the streamed upgrade) write the
/// same tight image.
#[test]
fn streamed_volume_layout_and_decode() {
    let desc = Desc { dimension: Dimension::Tex3d, width: 32, height: 64, depth: 32, mips: 1,
        element_bytes: 8, block: 1, samples: 1, swizzle: Swizzle::SW_4KB_S };
    let layout = Layout::new(&desc).unwrap();
    assert!(layout.thick);
    assert_eq!(layout.block, [8, 8, 8]);
    assert_eq!((layout.slices, layout.slice_size, layout.size), (4, 0x2_0000, 0x8_0000));
    assert_eq!((layout.mips[0].pitch, layout.mips[0].rows, layout.mips[0].depth_pitch), (32, 64, 32));
    assert_eq!(layout.host_slices(), 1);
    let footprint = layout.linear_footprint().unwrap();
    assert_eq!(footprint.len(), 1);
    assert_eq!((footprint[0].depth, footprint[0].row_pitch, footprint[0].depth_pitch), (32, 256, 256 * 64));
    // Element (x, y, z) sits in slab z / 8 at block (x / 8, y / 8).
    let at = layout.offset(0, 9, 17, 19).unwrap();
    assert_eq!(at / layout.slice_size, 2);
    assert_eq!((at % layout.slice_size) / 4096, 2 * 4 + 1);
    let linear = Linear { bytes: pattern(footprint[0].bytes(), 11), subresources: footprint.clone() };
    let tiled = layout.tile_resource(&linear).unwrap();
    assert_eq!(layout.detile_resource(&tiled).unwrap(), linear);
    let (placements, len) = padded_placements(&footprint);
    let mut out = vec![0u8; len];
    layout.detile_mips_into(&tiled, 0, 1, &mut out, &placements).unwrap();
    let mut whole = vec![0u8; len];
    layout.detile_into(&tiled, &mut whole, &placements).unwrap();
    assert_eq!(out, whole);
}

/// The chain from mip `top` of a 2D (array) description: the extent shifted
/// by `top`, `mips - top` mips; no chain of a volume, past the last mip, or
/// of an extent the shift truncates.
#[test]
fn a_chain_shifts_the_extent_and_drops_the_top_mips() {
    let cube = Desc { dimension: Dimension::Tex2d, width: 128, height: 128, depth: 6, mips: 8,
        element_bytes: 16, block: 4, samples: 1, swizzle: Swizzle::SW_4KB_S };
    let chain = cube.chain(2).unwrap();
    assert_eq!((chain.width, chain.height, chain.depth, chain.mips), (32, 32, 6, 6));
    assert_eq!(cube.chain(0), Some(cube));
    assert_eq!(cube.chain(8), None);
    assert_eq!(Desc { width: 96, ..cube }.chain(6), None);
    assert_eq!(Desc { dimension: Dimension::Tex3d, ..cube }.chain(1), None);
    // The full cube is six slice-outer faces; the
    // chain's mip m is the full chain's mip m + top in shape.
    let full = Layout::new(&cube).unwrap();
    let reduced = Layout::new(&chain).unwrap();
    assert_eq!((full.slice_size, full.size, reduced.slice_size, reduced.size), (0x6000, 0x2_4000, 0x1000, 0x6000));
    for m in 0..6 {
        let (a, b) = (&full.mips[m + 2], &reduced.mips[m]);
        assert_eq!((a.width, a.height), (b.width, b.height));
    }
}
