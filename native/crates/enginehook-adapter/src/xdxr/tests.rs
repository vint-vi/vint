use super::decode::*;
use enginehook_contract::accel::{
    AccelDecode, AccelGeometry, AccelGeometryFlags, AccelIndex, AccelPacked, AccelQuantized, AccelTriangles,
};
use enginehook_seam::sitetable::SiteTable;

fn triangle_record(index_format: u32, vertex_format: u32, stride: u64) -> [u8; GEOMETRY_BYTES] {
    let mut r = [0u8; GEOMETRY_BYTES];
    r[0..4].copy_from_slice(&0u32.to_le_bytes()); // Type: triangles
    r[4..8].copy_from_slice(&1u32.to_le_bytes()); // Flags: (src & 2) != 0
    r[0x10..0x14].copy_from_slice(&index_format.to_le_bytes());
    r[0x14..0x18].copy_from_slice(&vertex_format.to_le_bytes());
    r[0x18..0x1C].copy_from_slice(&36u32.to_le_bytes()); // IndexCount
    r[0x1C..0x20].copy_from_slice(&24u32.to_le_bytes()); // VertexCount
    r[0x20..0x28].copy_from_slice(&0x7000_0000u64.to_le_bytes()); // IndexBuffer
    r[0x28..0x30].copy_from_slice(&0x7100_0010u64.to_le_bytes()); // VertexBuffer
    r[0x30..0x38].copy_from_slice(&stride.to_le_bytes());
    r
}

fn inputs_record(kind: u32, flags: u32, count: u32, descs: u64) -> [u8; INPUTS_BYTES] {
    let mut r = [0u8; INPUTS_BYTES];
    r[0..4].copy_from_slice(&kind.to_le_bytes());
    r[4..8].copy_from_slice(&flags.to_le_bytes());
    r[8..12].copy_from_slice(&count.to_le_bytes());
    r[16..24].copy_from_slice(&descs.to_le_bytes());
    r
}

#[test]
fn title_triangle_record_decodes_to_the_pc_geometry() {
    // The engine's plain arm: R32G32B32_FLOAT, stride 12, R16_UINT indices.
    let decoded = geometry(&triangle_record(0x39, 6, 12), Export::Build).unwrap();
    assert_eq!(decoded.transform, None);
    let AccelGeometry::Triangles(t) = decoded.geometry else {
        panic!("triangles")
    };
    assert_eq!(t.vertex_format, 6);
    assert_eq!(t.vertex_stride, 12);
    assert_eq!(t.vertex_count, 24);
    assert_eq!(t.vertex_buffer, 0x7100_0010);
    assert_eq!(
        t.index,
        Some(AccelIndex {
            buffer: 0x7000_0000,
            format: 0x39,
            count: 36
        })
    );
    assert!(t.flags.opaque);
    assert!(t.transform.is_none());
}

#[test]
fn console_only_geometry_shapes_are_refused_by_name() {
    assert_eq!(geometry(&triangle_record(0x2B, 6, 12), Export::Build), Err(INDEX_FORMAT));
    // Stride bits 16 and up would change the builder's format code.
    assert_eq!(
        geometry(&triangle_record(0x39, 6, 0x1_000C), Export::Build),
        Err(STRIDE_FLAGS)
    );
    assert_eq!(geometry(&triangle_record(0x39, 2, 12), Export::Build), Err(VERTEX_FORMAT));
    // Formats and strides the programs could not read a hit back from.
    for (format, stride) in [(6, 8), (16, 12), (16, 16), (10, 8), (34, 8)] {
        assert_eq!(geometry(&triangle_record(0x39, format, stride), Export::Build), Err(VERTEX_LAYOUT));
        assert!(geometry(&triangle_record(0x39, format, stride), Export::Prebuild).is_ok());
    }
    let mut kind = triangle_record(0x39, 6, 12);
    kind[0] = 2;
    assert_eq!(geometry(&kind, Export::Build), Err(GEOMETRY_KIND));
    let mut flags = triangle_record(0x39, 6, 12);
    flags[4] = 4;
    assert_eq!(geometry(&flags, Export::Build), Err(GEOMETRY_FLAGS));
    let mut no_ib = triangle_record(0x39, 6, 12);
    no_ib[0x20..0x28].fill(0);
    assert_eq!(geometry(&no_ib, Export::Build), Err(INDEX_NULL));
}

#[test]
fn a_transform_address_is_decoded_and_checked_against_the_record_block() {
    let mut transformed = triangle_record(0x39, 6, 12);
    transformed[8..16].copy_from_slice(&0x1_0100u64.to_le_bytes());
    let decoded = geometry(&transformed, Export::Build).unwrap();
    assert_eq!(decoded.transform, Some(0x1_0100));
    // Three records at 0x1_0040 (the prebuild record's `+0x40`): 168 bytes,
    // the transform area starts at align16(0x1_00E8) = 0x1_00F0.
    let records = 0x1_0040;
    assert_eq!(transform_slot(records, 3, 0x1_00F0), Ok(()));
    assert_eq!(transform_slot(records, 3, 0x1_00F0 + 48), Ok(()));
    assert_eq!(transform_slot(records, 3, 0x1_00F0 + 96), Ok(()));
    // Past the last slot, before the area, inside the records, off a step.
    assert_eq!(transform_slot(records, 3, 0x1_00F0 + 144), Err(GEOMETRY_TRANSFORM));
    assert_eq!(transform_slot(records, 3, 0x1_00E0), Err(GEOMETRY_TRANSFORM));
    assert_eq!(transform_slot(records, 3, 0x1_0040), Err(GEOMETRY_TRANSFORM));
    assert_eq!(transform_slot(records, 3, 0x1_00F0 + 16), Err(GEOMETRY_TRANSFORM));
    assert_eq!(transform_slot(u64::MAX - 8, 1, 0), Err(GEOMETRY_TRANSFORM));
}

#[test]
fn title_transform_bytes_are_the_pc_row_major_matrix() {
    // The engine writes rows [m0 m4 m8 m12] [m1 m5 m9 m13] [m2 m6 m10 m14]: a
    // translation (5, 6, 7) lands in the fourth column.
    let rows = [1.0f32, 0.0, 0.0, 5.0, 0.0, 1.0, 0.0, 6.0, 0.0, 0.0, 1.0, 7.0];
    let mut bytes = [0u8; TRANSFORM_BYTES];
    for (out, value) in bytes.chunks_exact_mut(4).zip(rows) {
        out.copy_from_slice(&value.to_le_bytes());
    }
    assert_eq!(transform(&bytes), rows);
}

/// The block the engine builds: two records then the transform area, read by
/// the seam's own reader into a plan geometry carrying the matrix.
#[test]
fn the_seam_reads_the_matrix_from_the_record_block() {
    #[repr(C, align(16))]
    struct Block([u8; 2 * GEOMETRY_BYTES + 16 + 2 * TRANSFORM_BYTES]);
    let mut block = Block([0; 2 * GEOMETRY_BYTES + 16 + 2 * TRANSFORM_BYTES]);
    let base = block.0.as_ptr() as u64;
    let area = (base + 2 * GEOMETRY_BYTES as u64 + 15) & !15;
    let plain = triangle_record(0x39, 6, 12);
    let mut moved = triangle_record(0x39, 6, 12);
    moved[8..16].copy_from_slice(&area.to_le_bytes());
    block.0[..GEOMETRY_BYTES].copy_from_slice(&plain);
    block.0[GEOMETRY_BYTES..2 * GEOMETRY_BYTES].copy_from_slice(&moved);
    let rows = [2.0f32, 0.0, 0.0, 1.0, 0.0, 2.0, 0.0, 2.0, 0.0, 0.0, 2.0, 3.0];
    let at = (area - base) as usize;
    for (i, value) in rows.iter().enumerate() {
        block.0[at + 4 * i..at + 4 * i + 4].copy_from_slice(&value.to_le_bytes());
    }
    let mut out = Vec::new();
    // SAFETY: two records and their transform area, alive for the call.
    unsafe { super::read_geometries(base, 2, &mut out, super::Export::Build, 0) }.unwrap();
    let transforms: Vec<_> = out
        .iter()
        .map(|g| match g {
            AccelGeometry::Triangles(t) => t.transform,
            AccelGeometry::Aabbs(_) => panic!("triangles"),
        })
        .collect();
    assert_eq!(transforms, [None, Some(rows)]);
    // An address outside the block's area stops before any read.
    let mut stray = triangle_record(0x39, 6, 12);
    stray[8..16].copy_from_slice(&(area + 4096).to_le_bytes());
    block.0[GEOMETRY_BYTES..2 * GEOMETRY_BYTES].copy_from_slice(&stray);
    out.clear();
    // SAFETY: as above; the stray address is refused, never read.
    assert_eq!(unsafe { super::read_geometries(base, 2, &mut out, super::Export::Build, 0) }, Err(GEOMETRY_TRANSFORM));
    // The prebuild writer stores -1 as a presence mark: the prebuild never reads
    // it and plans the identity.
    let mut marked = triangle_record(0x39, 6, 12);
    marked[8..16].copy_from_slice(&u64::MAX.to_le_bytes());
    block.0[GEOMETRY_BYTES..2 * GEOMETRY_BYTES].copy_from_slice(&marked);
    out.clear();
    // SAFETY: as above; the mark is never dereferenced.
    unsafe { super::read_geometries(base, 2, &mut out, super::Export::Prebuild, 0) }.unwrap();
    assert!(matches!(&out[1], AccelGeometry::Triangles(t) if t.transform == Some(super::IDENTITY)));
}

fn triangles(decoded: Decoded) -> AccelTriangles {
    match decoded.geometry {
        AccelGeometry::Triangles(t) => t,
        other => panic!("triangles, got {other:?}"),
    }
}

#[test]
fn a_packed_quantized_build_plans_the_decode_and_the_native_shape() {
    // The live shape: 0x35 indices (36 = 12 triangles), 0x10 positions, stride 8.
    let t = triangles(geometry(&triangle_record(0x35, 16, 8), Export::Build).unwrap());
    assert_eq!((t.vertex_buffer, t.vertex_format, t.vertex_stride, t.vertex_count), (0, 6, 12, 24));
    assert_eq!(t.index, Some(AccelIndex { buffer: 0, format: 0x39, count: 36 }));
    assert_eq!(
        t.decode,
        AccelDecode {
            positions: Some(AccelQuantized { vertices: 0x7100_0010, stride: 8, header: 0x70FF_FF90 }),
            indices: Some(AccelPacked { buffer: 0x7000_0000, flip: false }),
        }
    );
    // Stride bit 15 is the packed mode's winding swap (LoadTriangles).
    let t = triangles(geometry(&triangle_record(0x35, 6, 12 | 0x8000), Export::Build).unwrap());
    assert_eq!(t.decode.indices, Some(AccelPacked { buffer: 0x7000_0000, flip: true }));
    assert_eq!((t.vertex_buffer, t.vertex_stride, t.decode.positions), (0x7100_0010, 12, None));
    // A plain R16 build ignores bit 15, as LoadTriangles does.
    let t = triangles(geometry(&triangle_record(0x39, 6, 12 | 0x8000), Export::Build).unwrap());
    assert_eq!((t.vertex_stride, t.decode), (12, AccelDecode::default()));
}

#[test]
fn the_prebuild_plans_the_same_shape_without_a_decode() {
    for index in [0x35, 0x39] {
        let t = triangles(geometry(&triangle_record(index, 16, 8), Export::Prebuild).unwrap());
        assert_eq!((t.vertex_buffer, t.vertex_format, t.vertex_stride, t.vertex_count), (0x7100_0010, 6, 12, 24));
        assert_eq!(t.index, Some(AccelIndex { buffer: 0x7000_0000, format: 0x39, count: 36 }));
        assert_eq!(t.decode, AccelDecode::default());
    }
}

#[test]
fn packed_and_quantized_shapes_refuse_by_name() {
    let mut odd = triangle_record(0x35, 6, 12);
    odd[0x18..0x1C].copy_from_slice(&35u32.to_le_bytes());
    assert_eq!(geometry(&odd, Export::Build), Err(PACKED_COUNT));
    let mut no_ib = triangle_record(0x35, 6, 12);
    no_ib[0x20..0x28].fill(0);
    assert_eq!(geometry(&no_ib, Export::Build), Err(INDEX_NULL));
    let mut low = triangle_record(0, 16, 8);
    low[0x28..0x30].copy_from_slice(&0x40u64.to_le_bytes());
    assert_eq!(geometry(&low, Export::Build), Err(QUANTIZED_HEADER));
}

/// A geometry with no primitive (zero indices; zero vertices without an
/// index buffer) is an empty DXR geometry: nothing is decoded and the
/// title's addresses stay, never read by the build.
#[test]
fn an_empty_packed_quantized_geometry_plans_no_decode() {
    let mut r = triangle_record(0x35, 16, 8);
    r[0x18..0x1C].copy_from_slice(&0u32.to_le_bytes());
    let t = triangles(geometry(&r, Export::Build).unwrap());
    assert_eq!(t.decode, AccelDecode::default());
    assert_eq!((t.vertex_buffer, t.vertex_format, t.vertex_stride), (0x7100_0010, 6, 12));
    assert_eq!(t.index, Some(AccelIndex { buffer: 0x7000_0000, format: 0x39, count: 0 }));
    let mut r = triangle_record(0, 16, 8);
    r[0x1C..0x20].copy_from_slice(&0u32.to_le_bytes());
    let t = triangles(geometry(&r, Export::Build).unwrap());
    assert_eq!(t.decode, AccelDecode::default());
    assert_eq!((t.vertex_buffer, t.vertex_count, t.index), (0x7100_0010, 0, None));
}

#[test]
fn aabb_record_decodes() {
    let mut r = [0u8; GEOMETRY_BYTES];
    r[0] = 1;
    r[8..16].copy_from_slice(&3u64.to_le_bytes());
    r[0x10..0x18].copy_from_slice(&0x8000u64.to_le_bytes());
    r[0x18..0x20].copy_from_slice(&24u64.to_le_bytes());
    let AccelGeometry::Aabbs(a) = geometry(&r, Export::Build).unwrap().geometry else {
        panic!("aabbs")
    };
    assert_eq!((a.count, a.buffer, a.stride), (3, 0x8000, 24));
}

#[test]
fn inputs_decode_levels_and_flags() {
    let (level, flags) = inputs(&inputs_record(1, 4 | 2, 2, 0x5000)).unwrap();
    assert_eq!(
        level,
        Level::Bottom {
            records: 0x5000,
            count: 2
        }
    );
    assert_eq!(flags, 6);
    let (level, _) = inputs(&inputs_record(0, 8, 7, 0x9000)).unwrap();
    assert_eq!(
        level,
        Level::Top {
            instance_descs: 0x9000,
            count: 7
        }
    );
    // FAST_TRACE wins over FAST_BUILD.
    assert_eq!(inputs(&inputs_record(0, 0xC, 1, 0x9000)).unwrap().1, 4);
    assert_eq!(inputs(&inputs_record(2, 0, 1, 0x9000)), Err(INPUTS_TYPE));
    assert_eq!(inputs(&inputs_record(1, 0x40, 1, 0x9000)), Err(BUILD_FLAGS));
    assert_eq!(inputs(&inputs_record(1, 0, 1, 0)), Err(INPUTS_DESCS_NULL));
    let mut pointers = inputs_record(1, 0, 1, 0x5000);
    pointers[12] = 1;
    assert_eq!(inputs(&pointers), Err(INPUTS_LAYOUT));
}

fn entry(update: bool, postbuild: u32) -> [u8; BATCHED_DESC2_BYTES] {
    let mut r = [0u8; BATCHED_DESC2_BYTES];
    r[0..8].copy_from_slice(&0x1_0000_0100u64.to_le_bytes());
    r[8..0x20].copy_from_slice(&inputs_record(1, 1 | 4, 1, 0x5000));
    if update {
        r[0xC] |= 0x20;
        r[0x20..0x28].copy_from_slice(&0x1_0000_0100u64.to_le_bytes());
    }
    r[0x28..0x30].copy_from_slice(&0x2_0000_0200u64.to_le_bytes());
    r[0x30..0x34].copy_from_slice(&postbuild.to_le_bytes());
    if postbuild != 0 {
        r[0x38..0x40].copy_from_slice(&0x7FF0_0000u64.to_le_bytes());
    }
    r
}

#[test]
fn batched_entries_decode_and_refuse() {
    let full = batched_entry(&entry(false, 0)).unwrap();
    assert_eq!(
        (full.dest, full.source, full.scratch),
        (0x1_0000_0100, 0, 0x2_0000_0200)
    );
    assert_eq!(inputs(&full.inputs).unwrap().1, 5);
    let refit = batched_entry(&entry(true, 0)).unwrap();
    assert_eq!(refit.source, refit.dest);
    assert_eq!(inputs(&refit.inputs).unwrap().1, 0x25);
    assert_eq!(full.postbuild, None);
    // One postbuild desc on a full build: the title's stack array.
    assert_eq!(batched_entry(&entry(false, 1)).unwrap().postbuild, Some(0x7FF0_0000));
    assert_eq!(batched_entry(&entry(false, 2)), Err(POSTBUILD_COUNT));
    let mut null = entry(false, 1);
    null[0x38..0x40].fill(0);
    assert_eq!(batched_entry(&null), Err(POSTBUILD_NULL));
    assert_eq!(batched_entry(&entry(true, 1)), Err(POSTBUILD_UPDATE));
    let mut stream = entry(false, 0);
    stream[0x48] = 1;
    assert_eq!(batched_entry(&stream), Err(STREAM_DESC));
    let mut stray = entry(false, 0);
    stray[0x20] = 0x40;
    assert_eq!(batched_entry(&stray), Err(UPDATE_SOURCE));
}

/// The title's flag function, as the oracle for the host answer.
fn title_flags(cl: u8) -> u8 {
    let mut al = (cl.wrapping_mul(4)) & 8; // lea eax,[rcx*4]; and al,8
    if cl & 0x11 == 0 {
        let dl = (cl >> 2) & 2; // shr dl,2; and dl,2
        let edx = if cl & 4 == 0 { dl } else { 1 }; // cmovz edx, ecx
        al |= edx;
        return al;
    }
    let edx = if cl & 1 == 0 { al } else { 4 }; // cmovz edx, eax
    let r8 = if cl & 4 == 0 { (cl >> 2) & 2 } else { 1 }; // cmovz r8d, eax
    let r8 = r8 | edx;
    if cl & 0x10 == 0 {
        r8
    } else {
        r8.wrapping_sub(0x40)
    }
}

#[test]
fn instance_flags_match_the_title_for_every_pc_word() {
    for word in 0u8..0x20 {
        let host = pc_instance_flags(u32::from(word));
        if word & 0x10 != 0 {
            // TAPU16 (0xC0), the console builder's rebraid hint: no host bit.
            assert_eq!(title_flags(word) & 0xC0, 0xC0);
            assert_eq!(host, Ok(title_flags(word) & 0x0F), "word {word:#x}");
        } else {
            assert_eq!(host, Ok(title_flags(word)), "word {word:#x}");
            assert_eq!(title_flags(word) & !0xF, 0);
        }
    }
    assert_eq!(pc_instance_flags(0x20), Err(INSTANCE_FLAG_RANGE));
}

#[test]
fn instance_record_layout_is_the_pc_descriptor() {
    // 3x4 transform at +0, +48 = src+64 (InstanceID:24 | Mask:8), +52 = src+72 &
    // 0xFFFFFF
    // | flags << 24, +56 = src+80 (BLAS VA). Same packing as D3D12's.
    let contribution = 0x00AB_CDEF_u32;
    let flags = pc_instance_flags(0b0101).unwrap(); // opaque + cull disable
    let word = contribution & 0xFF_FFFF | u32::from(flags) << 24;
    assert_eq!(word >> 24, 5);
    assert_eq!(word & 0xFF_FFFF, contribution);
}

fn postbuild_desc(dest: u64, kind: u32) -> [u8; POSTBUILD_BYTES] {
    let mut r = [0u8; POSTBUILD_BYTES];
    r[0..8].copy_from_slice(&dest.to_le_bytes());
    r[8..12].copy_from_slice(&kind.to_le_bytes());
    // +0xC is never written by the title: not read.
    r[12..16].copy_from_slice(&0xCCCC_CCCCu32.to_le_bytes());
    r
}

#[test]
fn postbuild_desc_is_compacted_size_only() {
    assert_eq!(postbuild(&postbuild_desc(0x3_0000_0018, 0)), Ok(0x3_0000_0018));
    // SERIALIZATION (2) and CURRENT_SIZE (3), handled by the console builder,
    // are never written by the title.
    for kind in [1, 2, 3, 16] {
        assert_eq!(postbuild(&postbuild_desc(0x3_0000_0018, kind)), Err(POSTBUILD_KIND));
    }
}

#[test]
fn site_rows_name_both_postbuild_dests_and_the_geometry_reads() {
    let table = SiteTable::parse(include_str!("../../sites/rt-instance-flags.toml")).unwrap();
    assert_eq!(table.sites.len(), 33);
    let rows = super::install::rows_of(&table).unwrap();
    assert_eq!(
        rows[..3],
        [
            (0x2490412, Some(vec![0x4D, 0x03, 0x48, 0x38, 0x44, 0x8D, 0x47, 0x01])),
            (0xfe5152, Some(vec![0x4D, 0x03, 0x48, 0x38, 0x44, 0x8D, 0x47, 0x01])),
            // `mov rax, [rax+38h]; mov [rip+0x51bef6a], rax`: the scratch
            // buffer record's GPU VA becomes the builds' scratch base.
            (
                0x3261883,
                Some(vec![0x48, 0x8B, 0x40, 0x38, 0x48, 0x89, 0x05, 0x6A, 0xEF, 0x1B, 0x05])
            ),
        ]
    );
    // The 21 geometry address reads: only the displacement changes, 0x18 -> 0x38.
    let geometry = &rows[3..24];
    assert_eq!(geometry.len(), 21);
    for ((rva, new), site) in geometry.iter().zip(&table.sites[3..]) {
        let new = new.as_ref().unwrap();
        assert_eq!(Some(*rva as u64), site.rva);
        assert_eq!(new.len(), site.bytes.len());
        assert_eq!((site.bytes[3], new[3]), (0x18, 0x38));
        assert_eq!(new[..3], site.bytes[..3]);
        assert_eq!(new[4..], site.bytes[4..]);
    }
    assert!(geometry.contains(&(
        0x4ee031e,
        Some(vec![0x4D, 0x8B, 0x5B, 0x38, 0x4D, 0x89, 0x5C, 0x10, 0x10])
    )));
    // `mov r9, [r9+38h]; mov [rsp+0A0h], r9` and
    // `mov rax, [r10+38h]; mov [rsp+0A8h], rax`, source 0's +8 and +0x10.
    assert_eq!(
        geometry[19..],
        [
            (0x3269914, Some(vec![0x4D, 0x8B, 0x49, 0x38, 0x4C, 0x89, 0x8C, 0x24, 0xA0, 0, 0, 0])),
            (0x326995a, Some(vec![0x49, 0x8B, 0x42, 0x38, 0x48, 0x89, 0x84, 0x24, 0xA8, 0, 0, 0])),
        ]
    );
    assert_eq!(0x1_4326_188e_u64 + 0x051b_ef6a, 0x1_4842_07f8);
}

/// The site table with the row whose bytes are `old` rewritten to `new`
/// (window hash recomputed, so only the form checks can refuse it).
fn table_with(old: &str, new: &str, extra: Option<(&str, &str)>) -> SiteTable {
    let text = include_str!("../../sites/rt-instance-flags.toml");
    let old_hash = blake3::hash(&hex_bytes(old)).to_hex().to_string();
    let new_hash = blake3::hash(&hex_bytes(new)).to_hex().to_string();
    let mut text = text
        .replace(&format!("bytes = \"{old}\""), &format!("bytes = \"{new}\""))
        .replacen(&old_hash, &new_hash, 1);
    if let Some((from, to)) = extra {
        text = text.replacen(from, to, 1);
    }
    SiteTable::parse(&text).unwrap()
}

fn hex_bytes(hex: &str) -> Vec<u8> {
    (0..hex.len())
        .step_by(2)
        .map(|at| u8::from_str_radix(&hex[at..at + 2], 16).unwrap())
        .collect()
}

#[test]
fn a_geometry_row_of_another_shape_or_count_is_refused() {
    let vb = "4d8b401841c1ea0a";
    assert!(super::install::rows_of(&table_with(vb, vb, None)).is_ok());
    // A SIB operand (`mov r8, [rsp+18h]`): byte 3 is not the displacement.
    let sib = "4c8b442418c1ea0a";
    assert!(super::install::rows_of(&table_with(vb, sib, None)).is_err());
    // A store (`mov [r8+18h], r8`) or another displacement is not the read.
    assert!(super::install::rows_of(&table_with(vb, "4d894018c1ea0a00", None)).is_err());
    assert!(super::install::rows_of(&table_with(vb, "4d8b402041c1ea0a", None)).is_err());
    // `new` other than the record's GPU VA.
    let moved = Some(("form = \"geometry-gpu-va\"\nold = 0x18\nnew = 0x38", "form = \"geometry-gpu-va\"\nold = 0x18\nnew = 0x20"));
    assert!(super::install::rows_of(&table_with(vb, vb, moved)).is_err());
    // A missing row: the seam installs all 21 or none.
    let dropped = Some(("form = \"geometry-gpu-va\"", "form = \"none\""));
    assert!(super::install::rows_of(&table_with(vb, vb, dropped)).is_err());
}

#[test]
fn the_stride_is_the_low_15_bits_and_bit_15_the_packed_winding_flag() {
    // The engine copies the raw source u16; the console prebuild never reads the
    // stride, so the prebuild plans the low 15 bits.
    assert_eq!(stride(12 | 0x8000, Export::Prebuild), Ok((12, false)));
    assert_eq!(stride(12, Export::Prebuild), Ok((12, false)));
    // Neither writer stores bits 16 and up (zero-extended u16).
    assert_eq!(stride(0x1_000C, Export::Prebuild), Err(STRIDE_FLAGS));
    // The build: LoadTriangles reads `word & 0x7FFF` and bit 15 apart.
    assert_eq!(stride(12 | 0x8000, Export::Build), Ok((12, true)));
    assert_eq!(stride(12, Export::Build), Ok((12, false)));
    assert_eq!(stride(0x1_000C, Export::Build), Err(STRIDE_FLAGS));
    let decoded = geometry(&triangle_record(0x39, 6, 12 | 0x8000), Export::Prebuild).unwrap();
    let AccelGeometry::Triangles(t) = decoded.geometry else {
        panic!("triangles")
    };
    assert_eq!(t.vertex_stride, 12);
}

#[test]
fn a_prebuild_record_with_stride_bit_15_reaches_the_plan() {
    let record = triangle_record(0x39, 6, 12 | 0x8000);
    let mut out = Vec::new();
    // SAFETY: one record, alive for the call; no transform.
    unsafe { super::read_geometries(record.as_ptr() as u64, 1, &mut out, Export::Prebuild, 0) }
        .unwrap();
    assert!(matches!(&out[0], AccelGeometry::Triangles(t) if t.vertex_stride == 12));
    out.clear();
    // SAFETY: as above.
    unsafe { super::read_geometries(record.as_ptr() as u64, 1, &mut out, Export::Build, 0) }
        .unwrap();
    assert!(matches!(&out[0], AccelGeometry::Triangles(t) if t.vertex_stride == 12));
}

#[test]
fn a_build_entry_with_a_null_or_unaligned_scratch_is_refused_before_recording() {
    let planned = |scratch: u64| super::Planned {
        entry: Entry {
            dest: 0x2_0000_0000,
            source: 0,
            scratch,
            inputs: [0; INPUTS_BYTES],
            postbuild: None,
        },
        level: Level::Top {
            instance_descs: 0x3_0000_0000,
            count: 1,
        },
        flags: 0,
        start: 0,
        compacted_size: None,
        result: 0,
        question: 0,
    };
    let name = |scratch| {
        super::check_entry(&planned(scratch), &[], 0, 16, std::ptr::null())
            .map_err(|refusal| refusal.name())
    };
    // Entry 0's scratch is the title's base: 0 when the record's console
    // backing `+0x18` is read in place of its GPU VA.
    assert_eq!(name(0), Err("acceleration-scratch-address"));
    assert_eq!(name(0x4_0000_0080), Err("acceleration-scratch-address"));
    // Base (64 KiB-aligned committed buffer) + align256 steps.
    assert_eq!(name(0x4_0001_0300), Ok(()));
}

fn rehydrate_desc(dest: u64, source: u64, scratch: u64, flags: u32) -> [u8; REHYDRATE_DESC_BYTES] {
    let mut d = [0u8; REHYDRATE_DESC_BYTES];
    d[0..8].copy_from_slice(&dest.to_le_bytes());
    d[8..0x20].copy_from_slice(&inputs_record(1, flags, 2, 0x5000_0040));
    d[0x20..0x28].copy_from_slice(&source.to_le_bytes());
    d[0x28..0x30].copy_from_slice(&scratch.to_le_bytes());
    d
}

#[test]
fn a_rehydrate_desc_decodes_its_dest_and_the_blas_inputs() {
    let entry = rehydrate_desc(0x9000_0000, 0x5000_0100, 0, 0x14);
    let decoded = rehydrate_entry(&entry).unwrap();
    assert_eq!(decoded.dest, 0x9000_0000);
    assert_eq!(decoded.inputs, inputs_record(1, 0x14, 2, 0x5000_0040));
    let (level, flags) = super::rehydrate_level(&decoded.inputs).unwrap();
    assert_eq!(level, Level::Bottom { records: 0x5000_0040, count: 2 });
    assert_eq!(flags, 0x14, "FAST_TRACE | MINIMIZE_MEMORY as the engine writes them");
}

#[test]
fn the_title_in_place_rehydrate_and_unwritten_shapes_are_refused_by_name() {
    let in_place = rehydrate_desc(0x5000_0100, 0x5000_0100, 0, 0x14);
    assert_eq!(rehydrate_entry(&in_place), Err(REHYDRATE_IN_PLACE));
    assert_eq!(rehydrate_entry(&rehydrate_desc(0x9000_0000, 0x5000_0100, 0x100, 0x14)), Err(REHYDRATE_SCRATCH));
    assert_eq!(rehydrate_entry(&rehydrate_desc(0x9000_0000, 0, 0, 0x14)), Err(REHYDRATE_SOURCE));
    let top = inputs_record(0, 0x14, 2, 0x5000_0040);
    assert_eq!(super::rehydrate_level(&top), Err(super::REHYDRATE_LEVEL));
    let update = inputs_record(1, 0x35, 2, 0x5000_0040);
    assert_eq!(super::rehydrate_level(&update), Err(super::REHYDRATE_UPDATE));
}

#[test]
fn rehydrate_scratch_is_the_prebuild_scratch_256_aligned() {
    assert_eq!(super::scratch_bytes(0), 256);
    assert_eq!(super::scratch_bytes(1), 256);
    assert_eq!(super::scratch_bytes(256), 256);
    assert_eq!(super::scratch_bytes(257), 512);
}

#[test]
fn rehydrate_count_and_null_descs_are_refused_before_the_list_is_read() {
    let list = std::ptr::null();
    assert_eq!(
        // SAFETY: the count is refused before the list or the array is used.
        unsafe { super::rehydrate::try_rehydrate_for_test(list, 17, std::ptr::null()) },
        Err((super::REHYDRATE_COUNT, "-"))
    );
    // SAFETY: a count of 0 uses neither pointer.
    assert_eq!(unsafe { super::rehydrate::try_rehydrate_for_test(list, 0, std::ptr::null()) }, Ok(()));
    assert_eq!(
        // SAFETY: a null array is refused before it is read.
        unsafe { super::rehydrate::try_rehydrate_for_test(list, 1, std::ptr::null()) },
        Err((super::REHYDRATE_NULL, "-"))
    );
}

#[test]
fn the_destination_rows_are_the_store_and_both_ownership_queries() {
    let table = SiteTable::parse(include_str!("../../sites/rt-instance-flags.toml")).unwrap();
    let rows = super::install::rows_of(&table).unwrap();
    // Redirected calls: no bytes of their own besides the call.
    assert_eq!(rows[24..27], [(0x293695, None), (0xbfaf22, None), (0x54937d5, None)]);
    for site in &table.sites[24..27] {
        assert_eq!(site.blake3, blake3::hash(&site.bytes).to_hex().to_string(), "{}", site.name);
        site.verify().unwrap();
    }
    // `mov [r12+20h], r14`: the slot's destination store.
    assert_eq!(&table.sites[24].bytes[..], &[0x4D, 0x89, 0x74, 0x24, 0x20]);
    // `call qword [r8+0C0h]`: the allocator's ownership query.
    for site in &table.sites[25..27] {
        assert_eq!(&site.bytes[..], &[0x41, 0xFF, 0x90, 0xC0, 0x00, 0x00, 0x00]);
    }
}

#[test]
fn a_destination_row_of_another_shape_or_count_is_refused() {
    let store = "4d89742420";
    assert!(super::install::rows_of(&table_with(store, store, None)).is_ok());
    // Another register or displacement is not the slot store.
    assert!(super::install::rows_of(&table_with(store, "4d89742428", None)).is_err());
    assert!(super::install::rows_of(&table_with(store, "4d897c2420", None)).is_err());
    // A missing ownership row: both or none.
    let dropped = Some(("form = \"rehydrate-dest-owned\"", "form = \"none\""));
    assert!(super::install::rows_of(&table_with(store, store, dropped)).is_err());
}

#[test]
fn a_destination_needs_a_streamed_rehydrated_slot_with_a_record() {
    use super::rehydrate_dest::*;
    assert_eq!(dest_record(0x600, 0x5000), Ok(0x5000));
    assert_eq!(dest_record(0x400, 0x5000), Err(DEST_FLAGS));
    // Streamed without a rehydrate: the TLAS would read the console bytes.
    assert_eq!(dest_record(0x200, 0x5000), Err(DEST_PREBAKED));
    assert_eq!(dest_record(0x200, 0), Err(DEST_PREBAKED));
    assert_eq!(dest_record(0x600, 0), Err(DEST_RECORD));
    // Other flag bits (slot kind, LOD) do not change the answer.
    assert_eq!(dest_record(0xFFFF_0600 | 0x4000, 0x5000), Ok(0x5000));
}

/// The question of a prebuild: other addresses are the same one, another count,
/// format, flag or the presence of a transform is not.
#[test]
fn a_kept_answer_is_for_the_same_prebuild_question() {
    use super::rehydrate_dest::question;
    use enginehook_contract::accel::{AccelDecode, AccelGeometryFlags, AccelIndex, AccelTriangles};
    let base = AccelTriangles {
        vertex_buffer: 0x1_0000,
        vertex_stride: 12,
        vertex_count: 30,
        vertex_format: 6,
        index: Some(AccelIndex { buffer: 0x2_0000, format: 57, count: 90 }),
        transform: None,
        flags: AccelGeometryFlags::default(),
        decode: AccelDecode::default(),
    };
    let ask = |t: AccelTriangles, flags| question(&[AccelGeometry::Triangles(t)], flags);
    let asked = ask(base, 0x14);
    let index = |count, format| Some(AccelIndex { buffer: 0x2_0000, format, count });
    assert_eq!(asked, ask(AccelTriangles { vertex_buffer: 0x9_0000, ..base }, 0x14));
    let moved = AccelTriangles { transform: Some([1.0; 12]), ..base };
    assert_eq!(ask(moved, 0x14), ask(AccelTriangles { transform: Some([2.0; 12]), ..base }, 0x14));
    for other in [
        moved,
        AccelTriangles { vertex_count: 31, ..base },
        AccelTriangles { vertex_format: 10, ..base },
        AccelTriangles { index: index(93, 57), ..base },
        AccelTriangles { index: index(90, 42), ..base },
        AccelTriangles { index: None, ..base },
        AccelTriangles { flags: AccelGeometryFlags { opaque: true, ..Default::default() }, ..base },
    ] {
        assert_ne!(asked, ask(other, 0x14), "{other:?}");
    }
    assert_ne!(asked, ask(base, 0x4));
    assert_ne!(asked, question(&[AccelGeometry::Triangles(base); 2], 0x14));
}

#[test]
fn a_destination_is_booked_256_aligned_and_checked_against_the_prebuild() {
    use super::rehydrate_dest::*;
    assert_eq!(dest_bytes(1), 256);
    assert_eq!(dest_bytes(256), 256);
    assert_eq!(dest_bytes(0x2301), 0x2400);
    assert_eq!(dest_fits(0x2400, 0x2301), Ok(()));
    assert_eq!(dest_fits(0x2400, 0x2400), Ok(()));
    assert_eq!(dest_fits(0x2300, 0x2301), Err(DEST_CAPACITY));
}

#[test]
fn the_arena_geometry_rows_are_both_identity_address_calls() {
    let table = SiteTable::parse(include_str!("../../sites/rt-instance-flags.toml")).unwrap();
    let rows = super::install::rows_of(&table).unwrap();
    assert_eq!(rows[27..29], [(0x326c13e, None), (0x326c180, None)]);
    for site in &table.sites[27..29] {
        site.verify().unwrap();
        assert_eq!(site.bytes[0], 0xE8);
        // rel32 target: the title's identity step.
        let rel = i32::from_le_bytes(site.bytes[1..5].try_into().unwrap());
        let next = 0x1_4000_0000_i64 + site.rva.unwrap() as i64 + 5;
        assert_eq!(next + i64::from(rel), 0x1_4061_51a0);
    }
    // Both or none: one row dropped is refused.
    let dropped = Some(("form = \"arena-geometry-call\"", "form = \"none\""));
    assert!(super::install::rows_of(&table_with("e85d903afd", "e85d903afd", dropped)).is_err());
    // Another opcode is not the call.
    assert!(super::install::rows_of(&table_with("e85d903afd", "e95d903afd", None)).is_err());
}

#[test]
fn an_arena_geometry_address_outside_the_arena_is_refused_by_name() {
    // No regions plan registered in this test process: nothing maps.
    assert_eq!(super::arena_geometry::geometry_va(0x2_0000_0040), Err(super::arena_geometry::OUTSIDE_ARENA));
    assert_eq!(super::arena_geometry::geometry_va(0), Err(super::arena_geometry::OUTSIDE_ARENA));
}

#[test]
fn geometry_bytes_counts_vertices_indices_and_aabbs() {
    use enginehook_contract::accel::AccelAabbs;
    let mut t = triangles(geometry(&triangle_record(0x35, 16, 8), Export::Build).unwrap());
    t.vertex_count = 10;
    t.vertex_stride = 12;
    t.index = Some(AccelIndex { buffer: 0x1000, format: 57, count: 30 });
    let aabbs = AccelGeometry::Aabbs(AccelAabbs { buffer: 0x2000, stride: 24, count: 4, flags: Default::default() });
    assert_eq!(super::geometry_bytes(&[AccelGeometry::Triangles(t), aabbs]), 10 * 12 + 30 * 2 + 4 * 24);
    t.index = Some(AccelIndex { buffer: 0x1000, format: 42, count: 30 });
    assert_eq!(super::geometry_bytes(&[AccelGeometry::Triangles(t)]), 10 * 12 + 30 * 4);
}

/// The stop of a refused entry carries its addresses as hex fields, which is
/// what the book's report looks up (`refusal::addresses`).
#[test]
fn a_refused_entry_stops_with_its_addresses_in_hex() {
    use super::stop_detail::{Refused, fields};
    use enginehook_contract::refusal::{Refusal, addresses, line};
    let planned = super::Planned {
        entry: Entry { dest: 0x2_0000_0000, source: 0, scratch: 0x4_0001_0300, inputs: [0; INPUTS_BYTES], postbuild: None },
        level: Level::Bottom { records: 0x1000, count: 2 },
        flags: 4,
        start: 1,
        compacted_size: Some(0x5_0000_0040),
        result: 0,
        question: 0,
    };
    let triangles = |vertex_buffer, index: u64, source: u64| {
        AccelGeometry::Triangles(AccelTriangles {
            vertex_buffer,
            vertex_stride: 12,
            vertex_count: 3,
            vertex_format: 6,
            index: Some(AccelIndex { buffer: index, format: 57, count: 3 }),
            transform: None,
            flags: AccelGeometryFlags::default(),
            decode: AccelDecode {
                positions: (source != 0).then(|| AccelQuantized { vertices: source, stride: 8, header: source - 128 }),
                indices: None,
            },
        })
    };
    // Geometry 0 belongs to an earlier entry; this one starts at 1.
    let geometries =
        [triangles(0x9_0000_0000, 0x9_1000_0000, 0), triangles(0x6_0000_0000, 0x6_1000_0000, 0), triangles(0, 0x7_1000_0000, 0x8_0000_0080)];
    let refused = Refused::plain(Refusal::new("gpu-va-outside-resource")).at(3, &planned);
    let made = fields("build", 8, &refused, &geometries);
    let text = line("rt-native-dxr", refused.refusal, &made, std::panic::Location::caller());
    for part in [
        "export=build count=8 detail=- entry=3",
        "dest=0x200000000 scratch=0x400010300 compacted_size_dest=0x500000040",
        "vertex_buffer0=0x600000000 index_buffer0=0x610000000",
        "vertex_source1=0x800000080 index_buffer1=0x710000000 geometries=2",
    ] {
        assert!(text.contains(part), "{part}: {text}");
    }
    assert!(!text.contains("0x900000000") && !text.contains("source="), "{text}");
    let looked: Vec<u64> = addresses(&made).iter().map(|(_, v)| *v).collect();
    assert_eq!(looked.len(), 7, "{looked:x?}");
    // A refusal before the entry's geometries were read, and one with no
    // entry: no address is invented.
    assert!(line("s", refused.refusal, &fields("build", 8, &refused, &[]), std::panic::Location::caller()).contains("geometries=2"));
    assert_eq!(fields("rehydrate", 1, &Refused::plain(super::BUILD_NULL), &geometries).len(), 3);
}

#[test]
fn a_batch_of_one_level_passes_and_a_mixed_batch_is_refused() {
    let bottom = Level::Bottom { records: 0x1000, count: 2 };
    let top = Level::Top { instance_descs: 0x2000, count: 1430 };
    assert_eq!(same_level(bottom, Level::Bottom { records: 0x3000, count: 1 }), Ok(()));
    assert_eq!(same_level(top, Level::Top { instance_descs: 0x4000, count: 3 }), Ok(()));
    // A TLAS after a BLAS of the same batch would read it with no barrier
    // between them; a BLAS after a TLAS would overwrite what it read.
    assert_eq!(same_level(bottom, top), Err(MIXED_LEVELS));
    assert_eq!(same_level(top, bottom), Err(MIXED_LEVELS));
}

#[test]
fn a_build_takes_its_needs_from_the_prebuild_record_that_holds_its_geometries() {
    use super::capacity::{Needs, RECORD, record_needs};
    let mut head = [0u64; 8];
    head[..3].copy_from_slice(&[0x1000, 0x2000, 0x300]);
    head[7] = 0x9040;
    assert_eq!(record_needs(&head, 0x9040, false), Ok(Needs { result: 0x1000, scratch: 0x2000 }));
    assert_eq!(record_needs(&head, 0x9040, true), Ok(Needs { result: 0x1000, scratch: 0x300 }));
    // Another record's geometries, and a record no prebuild answered.
    assert_eq!(record_needs(&head, 0x9078, false), Err(RECORD));
    head[0] = 0;
    assert_eq!(record_needs(&head, 0x9040, false), Err(RECORD));
}

#[test]
fn a_build_larger_than_its_destination_is_refused() {
    use super::capacity::{DEST_CAPACITY, dest_fits};
    assert_eq!(dest_fits(0x1000, 0x1000, None), Ok(()));
    assert_eq!(dest_fits(0x1000, 0x1001, None), Err(DEST_CAPACITY));
    // A compacted structure updated in place, then into a smaller range.
    assert_eq!(dest_fits(0x800, 0x1000, Some(0x800)), Ok(()));
    assert_eq!(dest_fits(0x800, 0x1000, Some(0x900)), Err(DEST_CAPACITY));
}

#[test]
fn a_refit_of_a_compacted_structure_passes_and_a_full_build_into_it_does_not() {
    use super::capacity::{DEST_CAPACITY, DEST_UNKNOWN, range_fits};
    use crate::bvh_memory::UNKNOWN_NODE;
    // The original range has the prebuild result, the compacted one less.
    let (original, compacted, result) = (0x3000_0000u64, 0x3000_9000u64, 0x4_1900u64);
    let bytes = |va| match va {
        _ if va == original => Ok(result),
        _ if va == compacted => Ok(0x2_6900),
        _ => Err(UNKNOWN_NODE),
    };
    assert_eq!(range_fits(original, None, result, bytes), Ok(()));
    assert_eq!(range_fits(original, Some(original), result, bytes), Ok(()));
    assert_eq!(range_fits(compacted, Some(compacted), result, bytes), Ok(()));
    // The title never sends a full build there; it would overwrite the next
    // structure.
    assert_eq!(range_fits(compacted, None, result, bytes), Err((DEST_CAPACITY, None)));
    // From the original into the compacted range: the source's size counts.
    assert_eq!(range_fits(compacted, Some(original), result, bytes), Err((DEST_CAPACITY, None)));
    assert_eq!(
        range_fits(compacted + 0x100, Some(compacted + 0x100), result, bytes),
        Err((DEST_UNKNOWN, Some(UNKNOWN_NODE.name())))
    );
}
