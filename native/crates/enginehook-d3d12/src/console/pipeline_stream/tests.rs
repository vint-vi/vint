use super::*;
use crate::error::Error;

// The console `0xDCE7` container magic, little endian, then a size pair.
const VS: &[u8] = &[0xE7, 0xDC, 1, 0, 2, 0, 4, 0];
// A translated blob: the desktop DXBC magic.
const PS: &[u8] = &[0x44, 0x58, 0x42, 0x43, 1, 0, 2, 0, 9];


/// A whole `DXBC` container with exactly `parts`.
fn container(parts: &[(&[u8; 4], &[u8])]) -> Vec<u8> {
    let table = 0x20;
    let mut offset = table + 4 * parts.len();
    let mut out = vec![0u8; offset];
    out[0..4].copy_from_slice(b"DXBC");
    out[0x1C..0x20].copy_from_slice(&(parts.len() as u32).to_le_bytes());
    for (index, (fourcc, data)) in parts.iter().enumerate() {
        out[table + 4 * index..table + 4 * index + 4]
            .copy_from_slice(&(offset as u32).to_le_bytes());
        let mut part = vec![0u8; 8 + data.len()];
        part[0..4].copy_from_slice(*fourcc);
        part[4..8].copy_from_slice(&(data.len() as u32).to_le_bytes());
        part[8..].copy_from_slice(data);
        out.extend_from_slice(&part);
        offset += part.len();
    }
    let total = out.len() as u32;
    out[0x18..0x1C].copy_from_slice(&total.to_le_bytes());
    out
}

fn put_u32(stream: &mut [u8], at: usize, value: u32) {
    stream[at..at + 4].copy_from_slice(&value.to_le_bytes());
}

fn put_u64(stream: &mut [u8], at: usize, value: u64) {
    stream[at..at + 8].copy_from_slice(&value.to_le_bytes());
}

fn put_stage(stream: &mut [u8], at: usize, kind: u32, pointer: u64, len: u64) {
    put_u32(stream, at, kind);
    put_u64(stream, at + 8, pointer);
    put_u64(stream, at + 16, len);
}

/// The measured stream: the vertex and pixel bytecode, the empty
/// depth-stencil, hull and geometry slots, blend, sample mask, rasterizer,
/// depth-stencil state, sample description, input layout, topology, one RT
/// format and the DS format.
fn minimal_stream() -> Vec<u8> {
    let mut s = vec![0u8; GRAPHICS_STREAM_BYTES];
    put_u32(&mut s, 0x000, 0);
    put_u64(&mut s, 0x008, 0x1_0000);
    put_stage(&mut s, 0x010, 1, 0x2_0000, VS.len() as u64);
    put_stage(&mut s, 0x028, 2, 0x3_0000, PS.len() as u64);
    put_stage(&mut s, 0x040, 3, 0, 0);
    put_stage(&mut s, 0x058, 4, 0, 0);
    put_stage(&mut s, 0x070, 5, 0, 0);
    put_u32(&mut s, 0x088, 8);
    // Blend: AlphaToCoverage off, IndependentBlend on, target 0 blends and
    // writes all channels.
    s[0x08C + 4] = 1;
    s[0x08C + 0x0C] = 1;
    s[0x08C + 0x0D] = 1;
    s[0x08C + 0x1D] = 0x0F;
    put_u32(&mut s, 0x1D8, 9);
    put_u32(&mut s, 0x1DC, 0xFFFF_FFFF);
    put_u32(&mut s, 0x1E0, 10);
    s[0x1E4] = 3; // FillMode
    s[0x1E5] = 2; // CullMode
    put_u32(&mut s, 0x210, 21);
    s[0x214] = 1; // DepthEnable
    s[0x218] = 4; // DepthFunc LESS
    put_u32(&mut s, 0x250, 17);
    put_u32(&mut s, 0x254, 1);
    put_u32(&mut s, 0x258, 0);
    put_u32(&mut s, 0x260, 12);
    put_u64(&mut s, 0x268, 0x4_0000);
    put_u32(&mut s, 0x270, 1);
    put_u32(&mut s, 0x278, 14);
    put_u32(&mut s, 0x27C, 3); // triangle list class
    put_u32(&mut s, 0x280, 15);
    put_u32(&mut s, 0x284, 28); // R8G8B8A8_UNORM
    put_u32(&mut s, 0x2A4, 1);
    put_u32(&mut s, 0x2A8, 16);
    put_u32(&mut s, 0x2AC, 40); // R32_FLOAT depth
    s
}

fn layout() -> [InputElement<'static>; 1] {
    [InputElement {
        semantic_name: "POSITION",
        semantic_index: 0,
        format: windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT(28),
        input_slot: 0,
        aligned_byte_offset: 0,
        input_slot_class: windows::Win32::Graphics::Direct3D12::D3D12_INPUT_CLASSIFICATION(0),
        instance_data_step_rate: 0,
    }]
}

fn decode(stream: &[u8], with_layout: bool) -> std::result::Result<(), PipelineRefusal> {
    let stages = [
        (ShaderStage::Vertex, VS as &[u8]),
        (ShaderStage::Pixel, PS as &[u8]),
    ];
    let input = layout();
    let input = if with_layout { &input[..] } else { &[][..] };
    decode_graphics_stream(stream, &stages, input).map(|_| ())
}

fn shape(refusal: PipelineRefusal) -> &'static str {
    let error: Error = refusal.into();
    match error {
        Error::Unsupported { step, shape } => {
            assert_eq!(step, Step::Pipeline);
            shape
        }
        other => panic!("expected Unsupported, got {other:?}"),
    }
}

#[test]
fn a_minimal_stream_decodes_every_field() {
    let stream = minimal_stream();
    let stages = [
        (ShaderStage::Vertex, VS as &[u8]),
        (ShaderStage::Pixel, PS as &[u8]),
    ];
    let input = layout();
    let decoded = decode_graphics_stream(&stream, &stages, &input).expect("valid stream");
    assert_eq!(decoded.root_pointer, 0x1_0000);
    assert_eq!(decoded.stages.len(), 2);
    assert_eq!(decoded.stages[0].stage, ShaderStage::Vertex);
    assert_eq!(decoded.stages[0].bytes, VS);
    assert_eq!(decoded.stages[1].stage, ShaderStage::Pixel);
    assert_eq!(decoded.input_layout, input.to_vec());
    assert_eq!(decoded.blend_payload.len(), BLEND_BYTES);
    assert_eq!(decoded.blend_payload[4], 1, "independent blend");
    assert_eq!(decoded.sample_mask, 0xFFFF_FFFF);
    assert_eq!(decoded.rasterizer[0], 3, "fill mode");
    assert_eq!(decoded.rasterizer[1], 2, "cull mode");
    assert_eq!(decoded.depth_stencil[0], 1, "depth enable");
    assert_eq!(decoded.depth_stencil[4], 4, "depth func");
    assert_eq!((decoded.sample_count, decoded.sample_quality), (1, 0));
    assert_eq!(decoded.topology, 3);
    assert_eq!(decoded.render_target_formats[0], 28);
    assert_eq!(decoded.render_target_formats[1..], [0; 7]);
    assert_eq!(decoded.num_render_targets, 1);
    assert_eq!(decoded.dsv_format, 40);
}

#[test]
fn plan_stages_and_formats_map_through_the_one_table() {
    let stream = minimal_stream();
    let stages = [
        (ShaderStage::Vertex, VS as &[u8]),
        (ShaderStage::Pixel, PS as &[u8]),
    ];
    let input = layout();
    let decoded = decode_graphics_stream(&stream, &stages, &input).unwrap();
    let plan = decoded.plan_stages();
    assert_eq!(plan[0].stage, ShaderStage::Vertex);
    assert!(
        plan[0].needs_translation(),
        "a console stream stage is the translator's input"
    );
    let (formats, dsv) = decoded.host_formats().unwrap();
    assert_eq!(formats[0], 28);
    assert_eq!(dsv, 40);
    assert_eq!(decoded.root_pointer, 0x1_0000);
}

#[test]
fn the_size_table_sums_to_the_measured_stream() {
    const OUTLINE: [(u32, usize); 16] = [
        (0, 0x000),
        (1, 0x010),
        (2, 0x028),
        (3, 0x040),
        (4, 0x058),
        (5, 0x070),
        (8, 0x088),
        (9, 0x1D8),
        (10, 0x1E0),
        (21, 0x210),
        (17, 0x250),
        (12, 0x260),
        (14, 0x278),
        (15, 0x280),
        (16, 0x2A8),
        // The end of the last subobject is the stream size.
        (u32::MAX, 0x2B0),
    ];
    for pair in OUTLINE.windows(2) {
        let (kind, start) = pair[0];
        let (_, next) = pair[1];
        assert_eq!(
            subobject_size(kind),
            Some(next - start),
            "type {kind} at {start:#x} does not end where the next begins"
        );
        assert_eq!(measured_offset(kind), Some(start));
    }
}

#[test]
fn truncated_streams_are_refused() {
    let stream = minimal_stream();
    for len in [0, 4, 8, 0x100, GRAPHICS_STREAM_BYTES - 1] {
        assert_eq!(
            shape(decode(&stream[..len], true).unwrap_err()),
            "stream-truncated"
        );
    }
    let mut oversize = stream.clone();
    oversize.push(0);
    assert_eq!(
        shape(decode(&oversize, true).unwrap_err()),
        "stream-oversize"
    );
}

#[test]
fn a_misplaced_subobject_is_refused() {
    // Keep every type word but move the geometry slot one dword later: the
    // walk finds the expected number at the wrong offset.
    let mut stream = minimal_stream();
    put_u32(&mut stream, 0x070, 99);
    assert_eq!(
        shape(decode(&stream, true).unwrap_err()),
        "subobject-unknown"
    );
    let mut stream = minimal_stream();
    // The sample-mask number at the geometry slot: a number the map places,
    // but not here.
    put_u32(&mut stream, 0x070, 9);
    assert_eq!(
        shape(decode(&stream, true).unwrap_err()),
        "subobject-misplaced"
    );
}

#[test]
fn unknown_and_console_only_subobjects_are_named() {
    let mut stream = minimal_stream();
    put_u32(&mut stream, 0x058, 23);
    assert_eq!(
        shape(decode(&stream, true).unwrap_err()),
        "amplification-shader-unported"
    );

    let mut stream = minimal_stream();
    put_u32(&mut stream, 0x010, 6);
    assert_eq!(
        shape(decode(&stream, true).unwrap_err()),
        "subobject-unknown"
    );

    // Every number the measured stream does not carry, at any of its slots,
    // is refused and keeps its number.
    for kind in [6, 7, 11, 13, 18, 19, 20, 22, 25, u32::MAX] {
        for at in [0x010, 0x088, 0x2A8] {
            let mut stream = minimal_stream();
            put_u32(&mut stream, at, kind);
            assert_eq!(decode(&stream, true).unwrap_err(), PipelineRefusal::Subobject(kind));
        }
    }
}

#[test]
fn a_mesh_stream_decodes_as_a_mesh_stage() {
    // The mesh stage replaces the vertex stage in the same slot.
    let mut stream = minimal_stream();
    put_u32(&mut stream, 0x010, 24);
    let stages = [
        (ShaderStage::Mesh, VS as &[u8]),
        (ShaderStage::Pixel, PS as &[u8]),
    ];
    let input = layout();
    let decoded =
        decode_graphics_stream(&stream, &stages, &input).expect("a mesh/pixel stream decodes");
    assert_eq!(decoded.stages[0].stage, ShaderStage::Mesh);
    assert_eq!(
        decoded.stages[1].stage,
        ShaderStage::Pixel,
        "the mesh stage is never remapped onto the vertex stage"
    );
    // Amplification has no host stage, so the number stays a refusal.
    let mut amplified = minimal_stream();
    put_u32(&mut amplified, 0x058, 23);
    assert_eq!(
        shape(decode(&amplified, true).unwrap_err()),
        "amplification-shader-unported"
    );
    // A mesh stream with a geometry stage is not a host pipeline shape.
    let both = [
        (ShaderStage::Mesh, VS as &[u8]),
        (ShaderStage::Geometry, VS as &[u8]),
        (ShaderStage::Pixel, PS as &[u8]),
    ];
    let mut geometry = minimal_stream();
    put_u32(&mut geometry, 0x010, 24);
    put_stage(&mut geometry, 0x070, 5, 0x5_0000, VS.len() as u64);
    assert_eq!(
        shape(decode_graphics_stream(&geometry, &both, &input).unwrap_err()),
        "mesh-with-geometry"
    );
}

#[test]
fn the_blend_payload_is_the_whole_desktop_struct() {
    // The payload at `+0x8C` is `0x148` bytes, exactly
    // `D3D12_BLEND_DESC`: two header `BOOL`s and eight `0x28`-byte
    // targets. It is read whole; `0x108` is the D3D11 size, not this.
    // The console's own subobject is 0x150: type word, pad, then the
    // 0x148 payload at `+0x8C`, so the next type word sits at `+0x1D8`.
    // The payload itself is the whole desktop struct.
    assert_eq!(subobject_size(8), Some(0x150));
    let mut stream = minimal_stream();
    // Mark the last blend byte: it is part of the desktop struct, so it
    // must reach the plan.
    stream[0x08C + BLEND_BYTES - 1] = 0xAA;
    let stages = [
        (ShaderStage::Vertex, VS as &[u8]),
        (ShaderStage::Pixel, PS as &[u8]),
    ];
    let input = layout();
    let decoded = decode_graphics_stream(&stream, &stages, &input)
        .expect("the measured blend layout decodes");
    assert_eq!(decoded.blend_payload.len(), BLEND_BYTES);
    assert_eq!(decoded.blend_payload[4], 1, "independent blend");
    assert_eq!(decoded.blend_payload[0x0D], 1, "target 0 blend enable");
    assert_eq!(
        decoded.blend_payload[BLEND_BYTES - 1],
        0xAA,
        "the payload is read whole: the last byte is part of the state"
    );
}

#[test]
fn a_stream_without_a_root_pointer_is_named() {
    let mut stream = minimal_stream();
    put_u64(&mut stream, 0x008, 0);
    assert_eq!(
        shape(decode(&stream, true).unwrap_err()),
        "root-signature-missing"
    );
    let stream = minimal_stream();
    let stages = [
        (ShaderStage::Vertex, VS as &[u8]),
        (ShaderStage::Pixel, PS as &[u8]),
    ];
    let input = layout();
    // The decode carries the pointer; resolving it to a host object is the
    // adapter's job, and a zero pointer is the one named refusal here.
    let decoded = decode_graphics_stream(&stream, &stages, &input).unwrap();
    assert_eq!(decoded.root_pointer, 0x1_0000);
}

#[test]
fn a_layout_that_disagrees_with_the_stream_is_named() {
    let stream = minimal_stream();
    assert_eq!(
        shape(decode(&stream, false).unwrap_err()),
        "input-layout-count"
    );
    // A stream with no layout pointer at all cannot supply the elements the
    // count names.
    let mut empty = minimal_stream();
    put_u64(&mut empty, 0x268, 0);
    assert_eq!(
        shape(decode(&empty, false).unwrap_err()),
        "input-layout-missing"
    );
    let mut none = minimal_stream();
    put_u64(&mut none, 0x268, 0);
    put_u32(&mut none, 0x270, 0);
    assert!(decode(&none, false).is_ok(), "a stream with no layout");
}

#[test]
fn a_stage_that_disagrees_with_the_stream_is_named() {
    let stream = minimal_stream();
    let wrong_size = [
        (ShaderStage::Vertex, &[1u8, 2][..]),
        (ShaderStage::Pixel, PS),
    ];
    let input = layout();
    assert_eq!(
        shape(decode_graphics_stream(&stream, &wrong_size, &input).unwrap_err()),
        "shader-size-mismatch"
    );
    let missing = [(ShaderStage::Vertex, VS)];
    assert_eq!(
        shape(decode_graphics_stream(&stream, &missing, &input).unwrap_err()),
        "shader-unresolved"
    );
    let extra = [
        (ShaderStage::Vertex, VS),
        (ShaderStage::Pixel, PS),
        (ShaderStage::Geometry, VS),
    ];
    assert_eq!(
        shape(decode_graphics_stream(&stream, &extra, &input).unwrap_err()),
        "shader-stage-unlisted"
    );
}

#[test]
fn empty_and_unknown_formats_are_named() {
    let mut stream = minimal_stream();
    put_u32(&mut stream, 0x284, 0xFFFF);
    let stages = [
        (ShaderStage::Vertex, VS as &[u8]),
        (ShaderStage::Pixel, PS as &[u8]),
    ];
    let input = layout();
    let decoded = decode_graphics_stream(&stream, &stages, &input).unwrap();
    assert_eq!(shape(decoded.host_formats().unwrap_err()), "format-unknown");
}

#[test]
fn dsv_unknown_means_no_depth_target() {
    let mut stream = minimal_stream();
    put_u32(&mut stream, 0x2AC, 0);
    let stages = [
        (ShaderStage::Vertex, VS as &[u8]),
        (ShaderStage::Pixel, PS as &[u8]),
    ];
    let input = layout();
    let decoded = decode_graphics_stream(&stream, &stages, &input).unwrap();
    assert_eq!(decoded.host_formats().unwrap().1, 0);
}

#[test]
fn the_container_kind_is_the_seam_fact_not_the_payload() {
    // A console stage slot is console whatever its bytes are: a blob that
    // happens to carry a `DXIL` part is still translated.
    let mut stream = minimal_stream();
    let dxil = container(&[(b"DXIL", &[1, 2, 3, 4])]);
    let stages = [
        (ShaderStage::Vertex, dxil.as_slice()),
        (ShaderStage::Pixel, PS as &[u8]),
    ];
    // The stream must name the size the adapter resolved.
    put_stage(&mut stream, 0x010, 1, 0x2_0000, dxil.len() as u64);
    let input = layout();
    let decoded = decode_graphics_stream(&stream, &stages, &input).unwrap();
    let plan = decoded.plan_stages();
    assert_eq!(
        plan[0].container,
        ShaderContainer::Console,
        "a DXIL part inside a console slot does not make it host bytecode"
    );
    assert!(plan[0].needs_translation());
    // A stage a plan already holds as host DXIL is not translated twice.
    let host = ShaderBytecode {
        stage: ShaderStage::Pixel,
        bytes: PS,
        container: ShaderContainer::HostDxil,
    };
    assert!(!host.needs_translation());
    // The console record's magic is still a decoding fact the decoder can
    // report.
    assert_eq!(console_record_magic(), CONSOLE_SHADER_MAGIC);
}

#[test]
fn console_topology_types_without_a_host_type_are_refused_by_name() {
    // The host knows 0..=4 only (19 is decoded as a rectangle list, below).
    for value in [7, 32] {
        let mut stream = minimal_stream();
        put_u32(&mut stream, 0x27C, value);
        assert_eq!(shape(decode(&stream, true).unwrap_err()), "topology-unknown", "type {value}");
    }
}

#[test]
fn a_rectangle_list_stream_is_host_triangles_with_the_rectangle_fact() {
    let mut stream = minimal_stream();
    put_u32(&mut stream, 0x27C, 19);
    let stages = [(ShaderStage::Vertex, VS as &[u8]), (ShaderStage::Pixel, PS as &[u8])];
    let input = layout();
    let decoded = decode_graphics_stream(&stream, &stages, &input).unwrap();
    assert_eq!((decoded.topology, decoded.rect_list), (3, true));
    put_u32(&mut stream, 0x27C, 3);
    let decoded = decode_graphics_stream(&stream, &stages, &input).unwrap();
    assert_eq!((decoded.topology, decoded.rect_list), (3, false));
}

#[test]
fn list_topologies_map_to_host_values_and_console_extensions_are_named() {
    assert_eq!(host_primitive_topology(4), Ok(4));
    assert_eq!(host_primitive_topology(5), Ok(5));
    assert_eq!(host_primitive_topology(17), Ok(4));
    assert_eq!(host_primitive_topology(18), Err("list-topology-lineloop-unported"));
    assert_eq!(host_primitive_topology(19), Err("list-topology-quadlist-unported"));
    for value in [6, 16, 22, 26, 65] {
        assert_eq!(host_primitive_topology(value), Err("list-topology-unknown"), "{value}");
    }
}

#[test]
fn a_render_target_gap_inside_the_count_is_unknown_not_refused() {
    // The builder's count is the highest non-zero format slot plus one, so
    // slot 0 may be empty below a bound slot 1.
    let mut stream = minimal_stream();
    put_u32(&mut stream, 0x284, 0);
    put_u32(&mut stream, 0x288, 28);
    put_u32(&mut stream, 0x2A4, 2);
    let stages = [
        (ShaderStage::Vertex, VS as &[u8]),
        (ShaderStage::Pixel, PS as &[u8]),
    ];
    let input = layout();
    let decoded = decode_graphics_stream(&stream, &stages, &input).unwrap();
    let (formats, _) = decoded.host_formats().unwrap();
    assert_eq!(formats[0], 0);
    assert_eq!(formats[1], 28);
}

#[test]
fn a_render_target_slot_takes_the_format_its_targets_are_made_in() {
    let mut stream = minimal_stream();
    put_u32(&mut stream, 0x284, 86);
    put_u32(&mut stream, 0x288, 115);
    put_u32(&mut stream, 0x2A4, 2);
    let stages = [(ShaderStage::Vertex, VS as &[u8]), (ShaderStage::Pixel, PS as &[u8])];
    let input = layout();
    let decoded = decode_graphics_stream(&stream, &stages, &input).unwrap();
    let (formats, _) = decoded.host_formats().unwrap();
    let want = if crate::gpu_build::NVIDIA { [28, 28] } else { [86, 115] };
    assert_eq!(formats[..2], want);
}

#[test]
fn an_amplification_word_in_the_hull_slot_is_named_by_the_pointer_read() {
    let mut stream = minimal_stream();
    put_u32(&mut stream, 0x010, 24);
    put_u32(&mut stream, 0x058, 23);
    assert_eq!(
        stream_pointers(&stream).unwrap_err().shape(),
        "amplification-shader-unported"
    );
}

/// The stream builder's tables: colour log2, coverage quality, per MSAA index
/// 1..=17.
const BUILDER_LOG2: [u32; 17] = [1, 2, 3, 4, 0, 0, 1, 1, 2, 0, 1, 2, 3, 1, 2, 3, 4];
const BUILDER_QUALITY: [u32; 17] = [1, 2, 3, 4, 2, 3, 2, 3, 3, 4, 4, 4, 4, 1, 2, 3, 4];

#[test]
fn every_builder_msaa_index_is_ported_or_named() {
    for (index, (&log2, &quality)) in BUILDER_LOG2.iter().zip(&BUILDER_QUALITY).enumerate() {
        let count = 1 << log2;
        let mut stream = minimal_stream();
        put_u32(&mut stream, 0x254, count);
        put_u32(&mut stream, 0x258, quality);
        let stages = [(ShaderStage::Vertex, VS as &[u8]), (ShaderStage::Pixel, PS as &[u8])];
        let input = layout();
        let result = decode_graphics_stream(&stream, &stages, &input);
        if quality == log2 {
            let decoded = result.expect("plain MSAA mode decodes");
            assert_eq!((decoded.sample_count, decoded.sample_quality), (count, 0), "index {}", index + 1);
        } else {
            assert_eq!(
                result.err().map(|r| r.shape()),
                Some("sample-coverage-eqaa-unported"),
                "index {}",
                index + 1
            );
        }
    }
}

#[test]
fn a_sample_quality_below_the_colour_count_is_unknown() {
    let mut stream = minimal_stream();
    put_u32(&mut stream, 0x254, 4);
    put_u32(&mut stream, 0x258, 1);
    let stages = [(ShaderStage::Vertex, VS as &[u8]), (ShaderStage::Pixel, PS as &[u8])];
    let input = layout();
    let result = decode_graphics_stream(&stream, &stages, &input);
    assert_eq!(result.err().map(|r| r.shape()), Some("sample-quality-unknown"));
}

#[test]
fn a_sample_count_outside_the_host_set_is_refused() {
    let mut stream = minimal_stream();
    put_u32(&mut stream, 0x254, 3);
    let stages = [(ShaderStage::Vertex, VS as &[u8]), (ShaderStage::Pixel, PS as &[u8])];
    let input = layout();
    let result = decode_graphics_stream(&stream, &stages, &input);
    assert_eq!(result.err().map(|r| r.shape()), Some("sample-count-unsupported"));
}
