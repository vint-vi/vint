//! Plan tests for `content/texture-stream`. Records are built the way the
//! engine's layout builder builds them (ordinary branch) from real `.ttpf`
//! page-table pairs of the shipped title (file named per case).

use super::*;

/// Stream byte sizes the `.ttpf` qword indexes (5 bits).
const SIZES: [u32; 32] = [
    0x0, 0x1000, 0x2000, 0x3000, 0x4000, 0x5000, 0x6000, 0x7000, 0x8000, 0xb000, 0xc000, 0x10000, 0x18000, 0x20000, 0x30000,
    0x40000, 0x80000, 0x100000, 0x200000, 0x400000, 0x16000, 0x12000, 0x50000, 0x60000, 0x90000, 0xc0000, 0x110000, 0x180000,
    0x210000, 0, 0, 0,
];

pub(crate) fn build(a1: u64, a2: u64) -> [u8; RECORD_BYTES] {
    let word0 = a1 as u32;
    let word1 = (a1 >> 32) as u32;
    let sel = word1 & 7;
    let adj = u32::from(word0 >= 0x1000_0000);
    let max = (word1 >> 24) & 7;
    let flag = word1 & 0x0800_0000 != 0;
    let xg_branch = a1 & 0x0700_0000_0000_0000 == 0 && a2 & 0x0018_0000_0000_0000 == 0;
    let kind = ((a1 >> 53) & 3) as u8;
    let array = ((a1 >> 42) & 0x7FF) as u16 + 1;
    let mut b = [0u8; RECORD_BYTES];
    b[0..4].copy_from_slice(&word0.to_le_bytes());
    b[4..8].copy_from_slice(&word1.to_le_bytes());
    let d = &mut b[8..0x16];
    d[0..2].copy_from_slice(&((a1 & 0x3FFF) as u16 + 1).to_le_bytes());
    d[2..4].copy_from_slice(&(((a1 >> 14) & 0x3FFF) as u16 + 1).to_le_bytes());
    d[4..6].copy_from_slice(&array.to_le_bytes());
    d[6] = kind;
    d[7] = ((a1 >> 35) & 0x7F) as u8;
    d[8] = 4 * u8::from(xg_branch) + 5;
    d[10] = (sel + (word0 >> 28)) as u8;
    // The engine leaves 0 for a colour format; the builder sets
    // `0x40 | xg_branch << 4` and the two `a1` bits of byte 13.
    d[12] = 0x40 | (u8::from(xg_branch) << 4);
    d[13] = ((a1 >> 48) as u8 & 0x80) | ((a1 >> 54) as u8 & 0x40);
    if xg_branch {
        xg_table(&mut b, sel, word0);
        return b;
    }
    let planes: u16 = if kind == 3 || flag { 1 } else { array };
    b[0x28..0x2A].copy_from_slice(&planes.to_le_bytes());
    let n = sel + adj;
    let sizes = [21, 26, 31, 36].map(|shift| SIZES[((a2 >> shift) & 0x1F) as usize] >> 12);
    let (mut start, mut count) = ([0u16; 4], [0u16; 4]);
    let mut run = 0u32;
    for stream in 0..n as usize {
        let slot = n as usize - 1 - stream;
        let own = sizes[stream];
        let cumulative = run + own;
        if (stream as u32) < max && !flag {
            start[slot] = 0;
            count[slot] = cumulative as u16;
        } else {
            start[slot] = run as u16;
            count[slot] = own as u16;
        }
        run = cumulative;
    }
    for s in 0..4 {
        b[0x18 + 2 * s..0x1A + 2 * s].copy_from_slice(&start[s].to_le_bytes());
        b[0x20 + 2 * s..0x22 + 2 * s].copy_from_slice(&count[s].to_le_bytes());
    }
    b
}

/// The native computer's `GetResourceTiling(first 0, 16 requested)` over the
/// descriptor's layout (tail at tile 0 of each slice, standard mips above it),
/// packed as the engine packs it (`start | width << 16 | height << 24`), the
/// mips from `sel` on merged into one entry, then the record fields.
fn xg_table(b: &mut [u8; RECORD_BYTES], sel: u32, word0: u32) {
    let mut desc = [0u8; 14];
    desc.copy_from_slice(&b[8..0x16]);
    let (shape, l) = desc_shape(&desc).expect("XG descriptor");
    let tile = 1u64 << 16;
    let total = (l.size / tile) as u32;
    let per_slice = total / shape.depth;
    let standard = l.first_tail_mip.min(shape.mips) as usize;
    let mut e = [0u32; 6];
    let mut tiles = 0u32;
    for (m, entry) in e.iter_mut().enumerate().take(standard) {
        let mip = &l.mips[m];
        let (w, h) = (mip.pitch / l.block[0], mip.rows / l.block[1]);
        tiles += (w & 0xFF) * (h & 0xFF);
        *entry = ((mip.offset / tile) as u32 & 0xFFFF) | ((w & 0xFF) << 16) | (h << 24);
    }
    if standard < shape.mips as usize {
        e[standard] = ((per_slice - tiles) & 0xFF) << 16 | 1 << 24;
    }
    let mut k = standard;
    while k as u32 > sel {
        let (lo, hi) = (e[k - 1], e[k]);
        let merged = (lo >> 16 & 0xFF) * (lo >> 24) + (hi >> 16 & 0xFF);
        e[k - 1] = (hi & 0xFFFF) | (merged & 0xFF) << 16 | 1 << 24;
        k -= 1;
    }
    let n = sel + u32::from(word0 >= 0x1000_0000);
    for j in 0..n as usize {
        let start = 16 * (e[j] & 0xFFFF) as u16;
        let count = 16 * ((e[j] >> 16 & 0xFF) * (e[j] >> 24)) as u16;
        b[0x18 + 2 * j..0x1A + 2 * j].copy_from_slice(&start.to_le_bytes());
        b[0x20 + 2 * j..0x22 + 2 * j].copy_from_slice(&count.to_le_bytes());
    }
    b[0x16..0x18].copy_from_slice(&(total as u16).to_le_bytes());
    b[0x28..0x2A].copy_from_slice(&(shape.depth as u16).to_le_bytes());
    b[0x2A..0x2C].copy_from_slice(&(16 * per_slice as u16).to_le_bytes());
    b[0x2C..0x30].copy_from_slice(&(total << 16).to_le_bytes());
}

fn record(a1: u64, a2: u64) -> (LayoutRecord, StreamTexture) {
    let r = LayoutRecord::from_bytes(&build(a1, a2));
    let t = texture(&r).expect("ported shape");
    (r, t)
}

// ttdb_interiors_0_3.ttpf: BC1 1024x1024, 9 mips, 4 streams, max 2.
pub(crate) const BC1_1024: (u64, u64) = (0x220023b60ffc3ff, 0x100106a0600000);
// ttdb_graphics.ttpf: BC7 128x1024, 8 mips, 4 streams, max 3.
pub(crate) const BC7_TALL: (u64, u64) = (0x320031350ffc07f, 0x1800d410600000);
// ttdb_maps_0_7.ttpf: BC1 1024x1024, 3 mips, 3 streams (adj 0), max 1.
const BC1_THREE: (u64, u64) = (0x120023b00ffc3ff, 0x8000835000000);

#[test]
fn record_fields_decode_at_engine_offsets() {
    let (r, t) = record(BC1_1024.0, BC1_1024.1);
    assert_eq!((r.sel(), r.adj(), r.max(), r.streams()), (3, 1, 2, 4));
    assert_eq!(r.format(), 71);
    assert_eq!((t.desc.width, t.desc.height, t.desc.mips), (1024, 1024, 9));
    assert_eq!((t.desc.element_bytes, t.desc.block), (8, 4));
    assert_eq!(t.desc.swizzle, Swizzle::SW_4KB_S);
}

#[test]
fn every_stream_ends_at_its_mip() {
    for (a1, a2) in [BC1_1024, BC7_TALL, BC1_THREE] {
        let (r, t) = record(a1, a2);
        let n = r.streams();
        for s in 0..n as usize {
            let end = (u64::from(r.start[s]) + u64::from(r.count[s])) << 12;
            let mip_end = if s == 0 { t.layout.slice_size } else { t.layout.mips[s - 1].offset };
            assert_eq!(end, mip_end, "{a1:#x} stream {s}");
        }
    }
}

#[test]
fn small_state_reads_the_standalone_prefix() {
    let (r, t) = record(BC1_1024.0, BC1_1024.1);
    // state 1 (<= max 2): stream 3 whole at image offset 0 = mips 3..8.
    let StreamPlan::Read { read, most_detailed } = plan(&r, &t, 0, 1).unwrap() else { panic!() };
    assert_eq!(most_detailed, 3);
    assert_eq!((read.stream, read.image_offset, read.file_pages), (3, 0, 0));
    assert_eq!((read.first_mip, read.last_mip), (3, 8));
    assert_eq!(read.size, t.layout.mips[2].offset);
}

#[test]
fn deep_state_reads_new_streams_only() {
    let (r, t) = record(BC1_1024.0, BC1_1024.1);
    // tag 3 (> max 2) -> state 4: stream 0 only, i.e. mip 0.
    let StreamPlan::Read { read, most_detailed } = plan(&r, &t, 3, 4).unwrap() else { panic!() };
    assert_eq!(most_detailed, 0);
    assert_eq!((read.first_mip, read.last_mip), (0, 0));
    assert_eq!(read.image_offset, t.layout.mips[0].offset);
    assert_eq!(read.size, t.layout.slice_size - t.layout.mips[0].offset);
    assert_eq!(read.file_pages, u32::from(r.start[0]));
}

#[test]
fn deep_state_from_small_reads_whole_prefix() {
    let (r, t) = record(BC1_1024.0, BC1_1024.1);
    // tag 2 (<= max) -> state 4: tag_eff 0, one read [0, slice) = every mip.
    let StreamPlan::Read { read, most_detailed } = plan(&r, &t, 2, 4).unwrap() else { panic!() };
    assert_eq!(most_detailed, 0);
    assert_eq!((read.image_offset, read.first_mip, read.last_mip), (0, 0, 8));
    assert_eq!(read.size, t.layout.slice_size);
}

#[test]
fn every_upgrade_of_real_shapes_is_whole_mips() {
    for (a1, a2) in [BC1_1024, BC7_TALL, BC1_THREE] {
        let (r, t) = record(a1, a2);
        let n = r.streams();
        for tag in 0..=n {
            for state in tag + 1..=n {
                let plan = plan(&r, &t, tag, state).unwrap_or_else(|e| panic!("{a1:#x} {tag}->{state}: {}", e.name()));
                let StreamPlan::Read { read, most_detailed } = plan else { panic!() };
                assert_eq!((most_detailed, read.first_mip), (n - state, n - state));
                assert!(read.last_mip < t.desc.mips);
            }
        }
    }
}

#[test]
fn downgrade_is_a_clamp_without_read() {
    let (r, t) = record(BC1_1024.0, BC1_1024.1);
    assert_eq!(plan(&r, &t, 4, 2).unwrap(), StreamPlan::Clamp { most_detailed: Some(2) });
    assert_eq!(plan(&r, &t, 4, 4).unwrap(), StreamPlan::Clamp { most_detailed: Some(0) });
    assert_eq!(plan(&r, &t, 1, 0).unwrap(), StreamPlan::Clamp { most_detailed: None });
}

#[test]
fn state_beyond_streams_is_refused() {
    let (r, t) = record(BC1_1024.0, BC1_1024.1);
    assert_eq!(plan(&r, &t, 0, 5), Err(STATE));
    assert_eq!(plan(&r, &t, 5, 1), Err(STATE));
}

// ttdb_graphics.ttpf: BC7 512x512, 32 slices, 10 mips, XG branch, sel 2 adj 1
// (the live stop, `selector=0x9`, `depth_or_array=32`).
pub(crate) const XG_ARRAY: (u64, u64) = (0xa07f12807fc1ff, 0x213d);
// ttdb_interiors_0_3.ttpf: BC7 1024x1024, 9 mips, XG branch, sel 3 adj 1.
pub(crate) const XG_BC7_1024: (u64, u64) = (0x20031360ffc3ff, 0x21c0);
// ttdb_graphics.ttpf: BC1 256x256, 64 slices, 9 mips, XG branch, sel 0 adj 1.
const XG_ONE_STREAM: (u64, u64) = (0xa0fe38903fc0ff, 0x6cbc);

#[test]
fn xg_branch_is_64kb_d_whatever_the_selector() {
    let (r, t) = record(XG_ARRAY.0, XG_ARRAY.1);
    assert_eq!(t.desc.swizzle, Swizzle::SW_64KB_D);
    assert_eq!((t.desc.width, t.desc.height, t.desc.depth, t.desc.mips), (512, 512, 32, 10));
    assert_eq!((r.sel(), r.adj(), r.max(), r.streams(), r.planes), (2, 1, 0, 3, 32));
    assert_eq!(u64::from(r.stride) << 12, t.layout.slice_size);
    assert_eq!(u64::from(r.bytes), t.layout.size);
    let (_, t) = record(XG_BC7_1024.0, XG_BC7_1024.1);
    assert_eq!(t.desc.swizzle, Swizzle::SW_64KB_D);
}

#[test]
fn every_xg_upgrade_is_whole_mips_of_every_slice() {
    for (a1, a2) in [XG_ARRAY, XG_BC7_1024, XG_ONE_STREAM] {
        let (r, t) = record(a1, a2);
        let n = r.streams();
        for tag in 0..=n {
            for state in tag + 1..=n {
                let plan = plan(&r, &t, tag, state).unwrap_or_else(|e| panic!("{a1:#x} {tag}->{state}: {}", e.name()));
                let StreamPlan::Read { read, most_detailed } = plan else { panic!() };
                assert_eq!((most_detailed, read.first_mip), (n - state, n - state));
                assert!(read.last_mip < t.desc.mips);
                let submits: Vec<Submit> = read.submits(&r).collect();
                let planes = u32::from(r.planes);
                let expected = if planes == 1 { 1 } else { (state - tag) * planes };
                assert_eq!(submits.len() as u32, expected, "{a1:#x} {tag}->{state}");
                assert!(read.end(&r) <= t.layout.size);
                // Every submit lands inside one slice, in the slice-0 range
                // the plan names, at that slice's pitch.
                for s in &submits {
                    let slice = s.dest / t.layout.slice_size;
                    let at = s.dest % t.layout.slice_size;
                    assert!(at >= read.image_offset && at + s.size <= read.image_offset + read.size, "{a1:#x} {s:?}");
                    assert!(slice < u64::from(t.desc.depth));
                }
            }
        }
    }
}

#[test]
fn the_live_array_upgrades_read_per_stream_then_per_slice() {
    let (r, t) = record(XG_ARRAY.0, XG_ARRAY.1);
    // 0 -> 1: stream 2 (the tail tile and the small mips), 32 slices.
    let StreamPlan::Read { read, .. } = plan(&r, &t, 0, 1).unwrap() else { panic!() };
    assert_eq!((read.first_mip, read.last_mip, read.image_offset), (2, 9, 0));
    let first: Vec<Submit> = read.submits(&r).take(2).collect();
    let size = u64::from(r.count[2]) << 12;
    assert_eq!(first[0], Submit { stream: 2, file_extra: 0, dest: 0, size });
    assert_eq!(first[1], Submit { stream: 2, file_extra: size, dest: t.layout.slice_size, size });
    // 0 -> 3: streams 2, 1, 0 in the engine's order, every mip.
    let StreamPlan::Read { read, .. } = plan(&r, &t, 0, 3).unwrap() else { panic!() };
    assert_eq!((read.first_mip, read.last_mip, read.size), (0, 9, t.layout.slice_size));
    let order: Vec<u32> = read.submits(&r).step_by(32).map(|s| s.stream).collect();
    assert_eq!(order, [2, 1, 0]);
}

#[test]
fn xg_table_off_its_layout_is_refused() {
    let mut b = build(XG_ARRAY.0, XG_ARRAY.1);
    b[0x2A] ^= 0x10; // slice stride
    assert_eq!(texture(&LayoutRecord::from_bytes(&b)), Err(XG_TABLE));
    let mut b = build(XG_ARRAY.0, XG_ARRAY.1);
    b[0x28] = 31; // planes
    assert_eq!(texture(&LayoutRecord::from_bytes(&b)), Err(XG_TABLE));
}

#[test]
fn selector_and_branch_bit_must_agree() {
    // Selector 9 without the XG bit (or 5 with it) is no word the builder writes.
    let mut b = build(BC1_1024.0, BC1_1024.1);
    b[0x08 + 8] = 9;
    assert_eq!(texture(&LayoutRecord::from_bytes(&b)), Err(LAYOUT_WORD));
    let mut b = build(XG_ARRAY.0, XG_ARRAY.1);
    b[0x08 + 8] = 5;
    assert_eq!(texture(&LayoutRecord::from_bytes(&b)), Err(LAYOUT_WORD));
    // The gate's bit 3 leaves the driver's choice: not a streamed word.
    let mut b = build(XG_ARRAY.0, XG_ARRAY.1);
    b[0x08 + 12] |= 8;
    assert_eq!(texture(&LayoutRecord::from_bytes(&b)), Err(LAYOUT_WORD));
}

#[test]
fn cube_array_and_1d_are_refused_by_name() {
    // kind 2 (cube), 6 faces, single-plane flag set (ordinary cube shape).
    let cube = (1u64 << 59) | (2u64 << 56) | (2u64 << 53) | (5u64 << 42) | (71u64 << 35) | (2u64 << 32) | (0x3F << 14) | 0x3F;
    // Its table (one 64 KiB stream, then an empty one) is no chain image.
    let r = LayoutRecord::from_bytes(&build(cube, 11 << 21));
    assert_eq!(texture(&r), Err(CUBE_TABLE));
    // Without the chain flag a cube is not ported (planes would be 6).
    let r = LayoutRecord::from_bytes(&build(cube & !(1 << 59), 11 << 21));
    assert_eq!(texture(&r), Err(CUBE_UNPORTED));
    assert_eq!(CUBE_UNPORTED.name(), "texture-stream-cube-unported");
    // An ordinary-branch array (stride 0): not ported.
    let array = (2u64 << 56) | (1u64 << 53) | (3u64 << 42) | (71u64 << 35) | (2u64 << 32) | (0x3F << 14) | 0x3F;
    let r = LayoutRecord::from_bytes(&build(array, 11 << 21));
    assert_eq!(texture(&r), Err(ARRAY_UNPORTED));
    // kind 0 (1D), height 1.
    let line = (1u64 << 56) | (71u64 << 35) | (1u64 << 32) | 0x3F;
    let r = LayoutRecord::from_bytes(&build(line, 0));
    assert_eq!(texture(&r), Err(ONE_D_UNPORTED));
}

/// The live volume: kind 3, 32x64x32, format 10 (`R16G16B16A16_FLOAT`), 1 mip
/// (`sel` 1), `max` 1, ordinary branch (selector 5, word `0x105`), no `.ttpf`
/// stream table.
const VOLUME: u64 = 31 | (63 << 14) | (1 << 32) | (10 << 35) | (31 << 42) | (3 << 53) | (1 << 56);

/// Planes 1, stride 0, `+0x2C` the backing size (here the layout's, kept below
/// `0x18001`, else rounded to 64 KiB) and one stream of its pages.
fn volume_record(a1: u64, a2: u64) -> [u8; RECORD_BYTES] {
    let mut b = build(a1, a2);
    let mut desc = [0u8; 14];
    desc.copy_from_slice(&b[8..0x16]);
    let (_, layout) = desc_shape(&desc).expect("volume descriptor");
    let backing = if layout.size < 0x18001 { layout.size } else { layout.size.next_multiple_of(0x1_0000) } as u32;
    let pages = backing.div_ceil(4096) as u16;
    b[0x2C..0x30].copy_from_slice(&backing.to_le_bytes());
    b[0x20..0x22].copy_from_slice(&pages.to_le_bytes());
    b[0x22..0x24].copy_from_slice(&pages.to_le_bytes());
    b
}

#[test]
fn the_live_volume_decodes_as_one_thick_4kb_s_texture() {
    let r = LayoutRecord::from_bytes(&volume_record(VOLUME, 0));
    assert_eq!((r.planes, r.stride, r.streams(), r.max()), (1, 0, 1, 1));
    let t = texture(&r).expect("ordinary volume");
    assert_eq!(t.format, 10);
    assert_eq!(t.desc.dimension, Dimension::Tex3d);
    assert_eq!((t.desc.width, t.desc.height, t.desc.depth, t.desc.mips), (32, 64, 32, 1));
    assert_eq!((t.desc.element_bytes, t.desc.swizzle), (8, Swizzle::SW_4KB_S));
    // Thick 4 KiB blocks of 8x8x8 elements; four 8-deep slabs of one mip.
    assert!(t.layout.thick);
    assert_eq!(t.layout.block, [8, 8, 8]);
    assert_eq!((t.layout.slices, t.layout.slice_size, t.layout.size), (4, 0x2_0000, 0x8_0000));
    assert_eq!(t.layout.host_slices(), 1);
    assert_eq!((r.bytes, r.count[0]), (0x8_0000, 128));
}

#[test]
fn a_volume_upgrade_reads_the_whole_image_once() {
    let r = LayoutRecord::from_bytes(&volume_record(VOLUME, 0));
    let t = texture(&r).unwrap();
    let StreamPlan::Read { read, most_detailed } = plan(&r, &t, 0, 1).unwrap() else { panic!("read") };
    assert_eq!(most_detailed, 0);
    assert_eq!((read.stream, read.file_pages, read.image_offset, read.size), (0, 0, 0, 0x8_0000));
    assert_eq!((read.first_mip, read.last_mip, read.planes), (0, 0, 1));
    let submits: Vec<_> = read.submits(&r).collect();
    assert_eq!(submits, [Submit { stream: 0, file_extra: 0, dest: 0, size: 0x8_0000 }]);
    assert_eq!(read.end(&r), t.layout.size);
    assert_eq!(plan(&r, &t, 1, 0), Ok(StreamPlan::Clamp { most_detailed: None }));
    // The deep path (`max` 0; `a2` bit 51 keeps the ordinary branch) reads
    // the same whole stream.
    let r = LayoutRecord::from_bytes(&volume_record(VOLUME & !(7 << 56), 1 << 51));
    assert_eq!((r.max(), r.desc[8]), (0, 5));
    let t = texture(&r).unwrap();
    let StreamPlan::Read { read, .. } = plan(&r, &t, 0, 1).unwrap() else { panic!("read") };
    assert_eq!((read.stream, read.image_offset, read.size, read.last_mip), (0, 0, 0x8_0000, 0));
}

#[test]
fn a_volume_with_mips_is_one_stream_over_every_slab() {
    // 32x32x32 RGBA8, 6 mips as `sel` 2 + `dword0 >> 28` 4: three streams,
    // refused (a volume's mips are not contiguous ranges of the image).
    let base = 31 | (31 << 14) | (28 << 35) | (31 << 42) | (3 << 53) | (1 << 56);
    let r = LayoutRecord::from_bytes(&volume_record(base | (4 << 28) | (2 << 32), 0));
    assert_eq!(r.streams(), 3);
    assert_eq!(texture(&r), Err(VOLUME_TABLE));
    // The same 6 mips as `sel` 0 + 6: one stream, every mip of every slab.
    let r = LayoutRecord::from_bytes(&volume_record(base | (6 << 28), 0));
    assert_eq!(r.streams(), 1);
    let t = texture(&r).expect("single-stream volume");
    assert_eq!(t.desc.mips, 6);
    let StreamPlan::Read { read, most_detailed } = plan(&r, &t, 0, 1).unwrap() else { panic!("read") };
    assert_eq!((read.first_mip, read.last_mip, most_detailed), (0, 5, 0));
    assert_eq!(read.size, u64::from(r.count[0]) << 12);
}

#[test]
fn a_volume_table_off_its_layout_is_refused() {
    let good = volume_record(VOLUME, 0);
    let mut b = good;
    b[0x2C..0x30].copy_from_slice(&0x7_0000u32.to_le_bytes());
    assert_eq!(texture(&LayoutRecord::from_bytes(&b)), Err(VOLUME_TABLE));
    let mut b = good;
    b[0x20..0x22].copy_from_slice(&127u16.to_le_bytes());
    let r = LayoutRecord::from_bytes(&b);
    assert_eq!(volume_table(&r, &desc_shape(&r.desc).unwrap().1), Some(("count_pages", 127, 128)));
    let mut b = good;
    b[0x18..0x1A].copy_from_slice(&1u16.to_le_bytes());
    assert_eq!(texture(&LayoutRecord::from_bytes(&b)), Err(VOLUME_TABLE));
    let mut b = good;
    b[0x28..0x2A].copy_from_slice(&32u16.to_le_bytes());
    assert_eq!(texture(&LayoutRecord::from_bytes(&b)), Err(PLANES_UNPORTED));
}

#[test]
fn an_xg_volume_is_refused_by_name() {
    let mut desc = [0u8; 14];
    desc.copy_from_slice(&volume_record(VOLUME, 0)[8..0x16]);
    desc[8] = 9;
    desc[12] |= 0x10;
    assert_eq!(desc_shape(&desc), Err(VOLUME_XG_UNPORTED));
}

#[test]
fn unknown_format_is_refused() {
    let mut b = build(BC1_1024.0, BC1_1024.1);
    b[0x08 + 7] = 1; // the console UI ramp word has no format row
    assert_eq!(texture(&LayoutRecord::from_bytes(&b)), Err(SHAPE));
}

#[test]
fn range_off_a_mip_boundary_is_refused() {
    let (_, t) = record(BC1_1024.0, BC1_1024.1);
    let m0 = t.layout.mips[0].offset;
    assert_eq!(mips_of(&t.layout, m0 + 0x1000, t.layout.slice_size), Err(PARTIAL_MIP));
    assert_eq!(mips_of(&t.layout, 0, m0 + 0x1000), Err(PARTIAL_MIP));
    assert_eq!(mips_of(&t.layout, 0, t.layout.slice_size), Ok((0, 8)));
    assert_eq!(mips_of(&t.layout, m0, m0), Err(PARTIAL_MIP));
}

#[test]
fn stream_that_does_not_start_at_zero_for_a_small_state_is_refused() {
    let mut b = build(BC1_1024.0, BC1_1024.1);
    b[0x18 + 2 * 3] = 1; // start[3] = 1 page: not the standalone prefix
    let r = LayoutRecord::from_bytes(&b);
    let t = texture(&r).unwrap();
    assert_eq!(plan(&r, &t, 0, 1), Err(STATE));
}

/// The live cube: BC7 128x128, 6 faces, 8 mips, 3 streams, `max` 3, chain flag
/// (`lighting.ttpf`).
pub(crate) const CUBE_BC7_128: (u64, u64) = (0xb401712601fc07f, 0x728c00068);

/// A cube record as the ordinary branch builds it: the `.ttpf` table per
/// stream (chain flag: never the cumulative prefix), planes 1, stride 0, and
/// `+0x2C` the backing of the descriptor's layout.
pub(crate) fn cube_record(pair: (u64, u64)) -> LayoutRecord {
    let mut b = build(pair.0, pair.1);
    let mut desc = [0u8; 14];
    desc.copy_from_slice(&b[8..0x16]);
    let (_, layout) = desc_shape(&desc).expect("cube descriptor");
    b[0x2C..0x30].copy_from_slice(&(backing_bytes(layout.size) as u32).to_le_bytes());
    LayoutRecord::from_bytes(&b)
}

#[test]
fn the_live_cube_reads_one_chain_per_state() {
    let r = cube_record(CUBE_BC7_128);
    let t = texture(&r).unwrap();
    assert_eq!(t.format, 98);
    assert_eq!((t.desc.width, t.desc.height, t.desc.depth, t.desc.mips, t.desc.element_bytes), (128, 128, 6, 8, 16));
    // Six slice-outer faces of 24 KiB: tail block, mip 1, mip 0.
    assert_eq!((t.layout.slice_size, t.layout.size, t.layout.first_tail_mip), (0x6000, 0x2_4000, 2));
    assert_eq!((r.streams(), r.max(), r.count[..3].to_vec()), (3, 3, vec![48, 12, 6]));
    // First residency at state 1: stream 2, the 32x32 cube of 6 mips.
    let StreamPlan::Read { read, .. } = plan(&r, &t, 0, 1).unwrap() else { panic!("read") };
    assert_eq!((read.stream, read.top, read.size, read.first_mip, read.last_mip), (2, 2, 0x6000, 2, 7));
    let chain = chain_layout(&t, 2).unwrap();
    assert_eq!((chain.desc.width, chain.desc.mips, chain.size), (32, 6, 0x6000));
    assert_eq!(read.submits(&r).collect::<Vec<_>>(), [Submit { stream: 2, file_extra: 0, dest: 0, size: 0x6000 }]);
    // 1 -> 3: stream 0 (the whole chain), only mips 0 and 1 are new.
    let StreamPlan::Read { read, most_detailed } = plan(&r, &t, 1, 3).unwrap() else { panic!("read") };
    assert_eq!((read.stream, read.top, read.size, read.first_mip, read.last_mip, most_detailed), (0, 0, 0x3_0000, 0, 1, 0));
    // 2 -> 3 adds mip 0 only; 3 -> 1 is a clamp.
    let StreamPlan::Read { read, .. } = plan(&r, &t, 2, 3).unwrap() else { panic!("read") };
    assert_eq!((read.first_mip, read.last_mip), (0, 0));
    assert_eq!(plan(&r, &t, 3, 1), Ok(StreamPlan::Clamp { most_detailed: Some(2) }));
}

#[test]
fn cube_tables_off_their_chains_are_refused_by_name() {
    let good = cube_record(CUBE_BC7_128);
    let mut r = good;
    r.count[1] = 13;
    assert_eq!(cube_table(&r, &texture(&good).unwrap().layout), Some(("count_pages", 1, 13)));
    let mut r = good;
    r.bytes = 0x2_4000;
    assert_eq!(texture(&r), Err(CUBE_TABLE));
    let mut r = good;
    r.word1 &= !(7 << 24);
    r.word1 |= 2 << 24;
    assert_eq!(texture(&r), Err(CUBE_TABLE));
    // The chain flag on a 2D texture, and an XG cube.
    let mut flat = build(BC1_1024.0, BC1_1024.1);
    flat[7] |= 0x08;
    assert_eq!(texture(&LayoutRecord::from_bytes(&flat)), Err(CHAIN_UNPORTED));
    let mut desc = good.desc;
    desc[8] = 9;
    desc[12] |= 0x10;
    assert_eq!(desc_shape(&desc), Err(CUBE_XG_UNPORTED));
}

