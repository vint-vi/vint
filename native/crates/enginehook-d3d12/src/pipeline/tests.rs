//! The pipeline plans' device-free tests: the plan checks, the named
//! refusals, the stream payload shapes, the engine object layout and the
//! translator answers. Nothing here creates a D3D12 device.

use super::*;
use windows::Win32::Graphics::Dxgi::Common::{
    DXGI_FORMAT_D32_FLOAT, DXGI_FORMAT_R8G8B8A8_UNORM,
};

const VS: &[u8] = &[1, 2, 3];
const PS: &[u8] = &[4, 5, 6];
const GS: &[u8] = &[7, 8, 9];
const CS: &[u8] = &[10, 11, 12];
const EMPTY_TARGETS: [DXGI_FORMAT; 8] = [DXGI_FORMAT_UNKNOWN; 8];

fn stage(stage: ShaderStage, bytes: &'static [u8]) -> ShaderBytecode<'static> {
    ShaderBytecode {
        stage,
        bytes,
        container: ShaderContainer::HostDxil,
    }
}

fn sample(count: u32) -> DXGI_SAMPLE_DESC {
    DXGI_SAMPLE_DESC { Count: count, Quality: 0 }
}

fn pipeline_shape(error: Error) -> &'static str {
    match error {
        Error::Unsupported { step, shape } => {
            assert_eq!(step, Step::Pipeline);
            shape
        }
        other => panic!("expected Unsupported, got {other:?}"),
    }
}

fn graphics_check(
    stages: &[ShaderBytecode<'_>],
    input_layout: &[InputElement<'_>],
    sample_desc: DXGI_SAMPLE_DESC,
    stream_output: Option<StreamOutputPlan<'_>>,
    cached_pso: Option<&[u8]>,
) -> Result<()> {
    check_graphics(
        stages,
        input_layout,
        sample_desc,
        stream_output,
        cached_pso,
        0,
        &EMPTY_TARGETS,
        DXGI_FORMAT_UNKNOWN,
        D3D12_DEPTH_STENCIL_DESC::default(),
    )
}

fn graphics_refusal(
    stages: &[ShaderBytecode<'_>],
    input_layout: &[InputElement<'_>],
    sample_desc: DXGI_SAMPLE_DESC,
    stream_output: Option<StreamOutputPlan<'_>>,
    cached_pso: Option<&[u8]>,
) -> &'static str {
    pipeline_shape(graphics_check(stages, input_layout, sample_desc, stream_output, cached_pso).unwrap_err())
}

fn graphics_refusal_with(
    stages: &[ShaderBytecode<'_>],
    sample_desc: DXGI_SAMPLE_DESC,
    num_render_targets: u32,
    render_target_formats: &[DXGI_FORMAT; 8],
    dsv_format: DXGI_FORMAT,
    depth_stencil_state: D3D12_DEPTH_STENCIL_DESC,
) -> &'static str {
    pipeline_shape(
        check_graphics(
            stages,
            &[],
            sample_desc,
            None,
            None,
            num_render_targets,
            render_target_formats,
            dsv_format,
            depth_stencil_state,
        )
        .unwrap_err(),
    )
}

fn serialized_root_blob() -> Vec<u8> {
    let mut blob = vec![0u8; 0x30];
    let total = blob.len() as u32;
    blob[0..4].copy_from_slice(b"DXBC");
    blob[0x18..0x1C].copy_from_slice(&total.to_le_bytes());
    blob[0x1C..0x20].copy_from_slice(&1u32.to_le_bytes());
    let part = 0x24usize;
    blob[0x20..0x24].copy_from_slice(&(part as u32).to_le_bytes());
    blob[part..part + 4].copy_from_slice(b"RTS0");
    blob[part + 4..part + 8].copy_from_slice(&4u32.to_le_bytes());
    blob[part + 8..part + 12].copy_from_slice(&[1, 0, 0, 0]);
    blob
}

#[test]
fn empty_root_signature_blob_is_refused_by_name() {
    let plan = RootSignaturePlan {
        blob: &[],
        console_pointer: None,
        node_mask: 0,
    };
    let error = plan.check().unwrap_err();
    match error {
        Error::Unsupported { step, shape } => {
            assert_eq!(step, Step::RootSignature);
            assert_eq!(shape, "root-signature-empty");
        }
        other => panic!("expected Unsupported, got {other:?}"),
    }
    let blob = serialized_root_blob();
    assert!(
        RootSignaturePlan {
            blob: &blob,
            console_pointer: None,
            node_mask: 0,
        }
        .check()
        .is_ok()
    );
    // Not a whole DXBC container: refused, never passed to the host.
    let foreign = [1u8, 0, 0, 0, 1, 0, 0, 0, 1, 0, 0, 0];
    assert!(
        RootSignaturePlan {
            blob: &foreign,
            console_pointer: None,
            node_mask: 0,
        }
        .check()
        .is_err()
    );
    assert!(!serialized_root_signature(&foreign));
}

/// A whole `DXBC` container with `parts` and nothing else.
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

fn translation_shape(bytes: &[u8], stage: ShaderStage) -> &'static str {
    match translate_stage(stage, bytes, PixelForm::default()) {
        Err(Error::Unsupported { step, shape }) => {
            assert_eq!(step, Step::Pipeline);
            shape
        }
        other => panic!("expected a named translation refusal, got {other:?}"),
    }
}

#[test]
fn a_translator_answer_is_a_named_refusal() {
    // The console compressed record: the title's inflate input.
    assert_eq!(
        translation_shape(&[0xE7, 0xDC, 1, 0, 2, 0, 4, 0], ShaderStage::Vertex),
        "shader-translate-compressed"
    );
    // Not a container at all.
    assert_eq!(
        translation_shape(&[0, 1, 2, 3, 4, 5, 6, 7], ShaderStage::Vertex),
        "shader-read-container"
    );
    // A whole container with no program part.
    let empty = container(&[(b"STAT", &[0, 0, 0, 0])]);
    assert_eq!(
        translation_shape(&empty, ShaderStage::Pixel),
        "shader-read-container"
    );
    assert_eq!(
        translation_shape(&[0xE7, 0xDC], ShaderStage::Compute),
        "shader-translate-compressed"
    );
}

#[test]
fn an_undecided_container_kind_is_refused_not_sniffed() {
    let unknown = ShaderContainer::Unknown;
    let cp = [ShaderBytecode {
        stage: ShaderStage::Compute,
        bytes: &[0x44, 0x58, 0x42, 0x43],
        container: unknown,
    }];
    assert_eq!(
        pipeline_shape(check_compute(cp[0], None).unwrap_err()),
        "shader-container-unknown"
    );
    let stages = [
        ShaderBytecode {
            stage: ShaderStage::Vertex,
            bytes: VS,
            container: unknown,
        },
        stage(ShaderStage::Pixel, PS),
    ];
    assert_eq!(
        graphics_refusal(&stages, &[], sample(1), None, None),
        "shader-container-unknown"
    );
}

#[test]
fn a_stage_marked_for_translation_is_not_refused_by_the_plan() {
    // The plan's own check no longer refuses a console container: the
    // translator owns that answer, and it names itself.
    let stages = [
        ShaderBytecode {
            stage: ShaderStage::Vertex,
            bytes: &[0xE7, 0xDC, 1, 0, 2, 0, 4, 0],
            container: ShaderContainer::Console,
        },
        ShaderBytecode {
            stage: ShaderStage::Pixel,
            bytes: PS,
            container: ShaderContainer::HostDxil,
        },
    ];
    assert!(
        graphics_check(&stages, &[], sample(1), None, None).is_ok(),
        "the plan accepts a console stage; the translator decides"
    );
    let compute = ShaderBytecode {
        stage: ShaderStage::Compute,
        bytes: &[0xE7, 0xDC, 1, 0, 2, 0, 4, 0],
        container: ShaderContainer::Console,
    };
    assert!(check_compute(compute, None).is_ok());
}

#[test]
fn a_valid_graphics_plan_passes_validation() {
    let stages = [
        stage(ShaderStage::Vertex, VS),
        stage(ShaderStage::Geometry, GS),
        stage(ShaderStage::Pixel, PS),
    ];
    let input = [InputElement {
        semantic_name: "POSITION",
        semantic_index: 0,
        format: DXGI_FORMAT::default(),
        input_slot: 0,
        aligned_byte_offset: 0,
        input_slot_class: D3D12_INPUT_CLASSIFICATION::default(),
        instance_data_step_rate: 0,
    }];
    assert!(
        graphics_check(&stages, &input, sample(1), None, None).is_ok(),
        "vertex, geometry and pixel are the supported graphics stages"
    );
    assert!(
        graphics_check(&stages[..1], &[], sample(1), None, None).is_ok(),
        "a vertex-only plan with no render target is accepted"
    );
}

#[test]
fn empty_shader_bytecode_is_refused() {
    let stages = [stage(ShaderStage::Vertex, &[]), stage(ShaderStage::Pixel, PS)];
    assert_eq!(
        graphics_refusal(&stages, &[], sample(1), None, None),
        "shader-bytecode-empty"
    );
    assert_eq!(
        pipeline_shape(check_compute(stage(ShaderStage::Compute, &[]), None).unwrap_err()),
        "shader-bytecode-empty"
    );
}

#[test]
fn duplicate_stage_is_refused() {
    let stages = [
        stage(ShaderStage::Vertex, VS),
        stage(ShaderStage::Pixel, PS),
        stage(ShaderStage::Vertex, VS),
    ];
    assert_eq!(
        graphics_refusal(&stages, &[], sample(1), None, None),
        "shader-stage-duplicate"
    );
}

#[test]
fn a_vertex_only_pipeline_needs_no_pixel_stage() {
    // A depth-only pass or prepass writes no render target, and D3D12
    // accepts a graphics PSO with no pixel shader.
    let vertex_only = [stage(ShaderStage::Vertex, VS)];
    assert!(
        graphics_check(&vertex_only, &[], sample(1), None, None).is_ok(),
        "a vertex-only pipeline with no render target is a valid PSO"
    );
    assert!(
        check_graphics(
            &vertex_only,
            &[],
            sample(1),
            None,
            None,
            0,
            &EMPTY_TARGETS,
            DXGI_FORMAT_D32_FLOAT,
            D3D12_DEPTH_STENCIL_DESC {
                DepthEnable: true.into(),
                ..Default::default()
            },
        )
        .is_ok(),
        "a depth-only vertex pipeline with a DSV format is valid"
    );
    // No pixel shader with a render target format named is a valid D3D12
    // pipeline (the target is not written): admitted.
    let mut target = EMPTY_TARGETS;
    target[0] = DXGI_FORMAT_R8G8B8A8_UNORM;
    assert!(
        check_graphics(&vertex_only, &[], sample(1), None, None, 1, &target, DXGI_FORMAT_UNKNOWN, D3D12_DEPTH_STENCIL_DESC::default())
            .is_ok()
    );
    // A pixel stage without a vertex stage is still missing its vertex
    // stage, and so is an empty plan.
    let pixel_only = [stage(ShaderStage::Pixel, PS)];
    assert_eq!(
        graphics_refusal(&pixel_only, &[], sample(1), None, None),
        "graphics-stage-missing"
    );
    assert_eq!(
        graphics_refusal(&[], &[], sample(1), None, None),
        "graphics-stage-missing"
    );
}

#[test]
fn stage_of_another_pipeline_kind_is_refused() {
    let graphics_with_compute = [
        stage(ShaderStage::Vertex, VS),
        stage(ShaderStage::Pixel, PS),
        stage(ShaderStage::Compute, CS),
    ];
    assert_eq!(
        graphics_refusal(&graphics_with_compute, &[], sample(1), None, None),
        "stage-not-in-pipeline"
    );
    assert_eq!(
        pipeline_shape(check_compute(stage(ShaderStage::Vertex, VS), None).unwrap_err()),
        "stage-not-in-pipeline"
    );
}

#[test]
fn unported_stages_are_refused_by_name() {
    let hull = [
        stage(ShaderStage::Vertex, VS),
        stage(ShaderStage::Hull, VS),
        stage(ShaderStage::Pixel, PS),
    ];
    assert_eq!(
        graphics_refusal(&hull, &[], sample(1), None, None),
        "shader-stage-unported"
    );
    let domain = [
        stage(ShaderStage::Vertex, VS),
        stage(ShaderStage::Domain, VS),
        stage(ShaderStage::Pixel, PS),
    ];
    assert_eq!(
        graphics_refusal(&domain, &[], sample(1), None, None),
        "shader-stage-unported"
    );
    assert_eq!(
        pipeline_shape(check_compute(stage(ShaderStage::Mesh, VS), None).unwrap_err()),
        "mesh-shader-unported"
    );
}

#[test]
fn a_mesh_pipeline_is_accepted_and_keeps_its_own_stage() {
    let mesh = [stage(ShaderStage::Mesh, VS), stage(ShaderStage::Pixel, PS)];
    assert!(
        graphics_check(&mesh, &[], sample(1), None, None).is_ok(),
        "a mesh/pixel plan is the measured console shape"
    );
    // The mesh stage is not remapped: the plan still names it.
    assert_eq!(mesh[0].stage, ShaderStage::Mesh);
    assert_eq!(mesh[1].stage, ShaderStage::Pixel);
    // A mesh pipeline has no input assembler: a layout is refused unless the
    // program's own input signature is empty (nothing reads the elements).
    let element = InputElement {
        semantic_name: "POSITION",
        semantic_index: 0,
        format: DXGI_FORMAT::default(),
        input_slot: 0,
        aligned_byte_offset: 0,
        input_slot_class: D3D12_INPUT_CLASSIFICATION::default(),
        instance_data_step_rate: 0,
    };
    assert_eq!(
        graphics_refusal(&mesh, &[element], sample(1), None, None),
        "mesh-input-layout"
    );
    let signed = |count: u32| crate::dxbc::build(&[(FourCC::ISG1, &[count.to_le_bytes(), 8u32.to_le_bytes()].concat())]);
    let (none, one) = (signed(0), signed(1));
    let empty = [stage(ShaderStage::Mesh, none.leak()), stage(ShaderStage::Pixel, PS)];
    assert!(graphics_check(&empty, &[element], sample(1), None, None).is_ok(), "no input to feed");
    let reads = [stage(ShaderStage::Mesh, one.leak()), stage(ShaderStage::Pixel, PS)];
    assert_eq!(graphics_refusal(&reads, &[element], sample(1), None, None), "mesh-input-layout");
    // No pipeline has both a mesh and a geometry stage.
    let both = [
        stage(ShaderStage::Mesh, VS),
        stage(ShaderStage::Geometry, GS),
        stage(ShaderStage::Pixel, PS),
    ];
    assert_eq!(
        graphics_refusal(&both, &[], sample(1), None, None),
        "mesh-with-geometry"
    );
}

#[test]
fn the_mesh_stream_packs_every_subobject_pointer_aligned() {
    // d3dx12's stream subobject is `alignas(void*)`: the type word, the
    // payload at its own alignment, and the whole subobject padded to 8. The
    // blend payload is 4-aligned (`0x148`), so its subobject is `0x150`
    // bytes: the runtime's walk steps to the next 8-aligned type word (a
    // `0x14C` subobject made it read padding, "Unknown Subobject Type").
    use std::mem::{align_of, offset_of, size_of};
    assert_eq!(size_of::<Sub<u32>>(), 8);
    assert_eq!(offset_of!(Sub<u32>, 1), 4);
    assert_eq!(size_of::<Sub<D3D12_BLEND_DESC>>(), 0x150);
    assert_eq!(align_of::<Sub<D3D12_BLEND_DESC>>(), 8);
    assert_eq!(offset_of!(Sub<D3D12_BLEND_DESC>, 1), 4, "a 4-aligned payload sits straight after the type word");
    // An 8-aligned payload (the root-signature pointer, the shader
    // bytecode's pointer) is padded to 8, again as d3dx12 does.
    assert_eq!(size_of::<Sub<*mut std::ffi::c_void>>(), 16);
    assert_eq!(offset_of!(Sub<*mut std::ffi::c_void>, 1), 8);
    assert_eq!(size_of::<Sub<D3D12_SHADER_BYTECODE>>(), 24);
    assert_eq!(offset_of!(Sub<D3D12_SHADER_BYTECODE>, 1), 8);
    // Every field of the mesh stream is where the walk expects it: each
    // subobject starts at the previous one's end, and the whole stream is
    // the sum of its subobjects.
    let offsets = [
        offset_of!(MeshStreamFields, root),
        offset_of!(MeshStreamFields, ms),
        offset_of!(MeshStreamFields, ps),
        offset_of!(MeshStreamFields, blend),
        offset_of!(MeshStreamFields, mask),
        offset_of!(MeshStreamFields, raster),
        offset_of!(MeshStreamFields, depth),
        offset_of!(MeshStreamFields, targets),
        offset_of!(MeshStreamFields, dsv),
        offset_of!(MeshStreamFields, samples),
        offset_of!(MeshStreamFields, topology),
        offset_of!(MeshStreamFields, node_mask),
        offset_of!(MeshStreamFields, flags),
    ];
    let sizes = [
        size_of::<Sub<*mut std::ffi::c_void>>(),
        size_of::<Sub<D3D12_SHADER_BYTECODE>>(),
        size_of::<Sub<D3D12_SHADER_BYTECODE>>(),
        size_of::<Sub<D3D12_BLEND_DESC>>(),
        size_of::<Sub<u32>>(),
        size_of::<Sub<D3D12_RASTERIZER_DESC>>(),
        size_of::<Sub<D3D12_DEPTH_STENCIL_DESC1>>(),
        size_of::<Sub<D3D12_RT_FORMAT_ARRAY>>(),
        size_of::<Sub<DXGI_FORMAT>>(),
        size_of::<Sub<DXGI_SAMPLE_DESC>>(),
        size_of::<Sub<D3D12_PRIMITIVE_TOPOLOGY_TYPE>>(),
        size_of::<Sub<u32>>(),
        size_of::<Sub<D3D12_PIPELINE_STATE_FLAGS>>(),
    ];
    for index in 1..offsets.len() {
        assert_eq!(
            offsets[index],
            offsets[index - 1] + sizes[index - 1],
            "subobject {index} does not start where the previous one ends"
        );
    }
    // The declared size is the end of the last subobject. `#[repr(C)]`
    // rounds the struct type up for its alignment, and those trailing
    // bytes are not part of the stream the device walks.
    let stream_end = offsets[offsets.len() - 1] + sizes[sizes.len() - 1];
    assert_eq!(stream_end, 608);
    assert_eq!(
        size_of::<MeshStreamFields>(),
        stream_end.next_multiple_of(8),
        "the struct type carries only alignment padding after the stream"
    );
    // The two 4-aligned payloads keep the next type word where the
    // device's walk expects it: the blend subobject is `0x150` and the
    // depth-stencil one `0x40`, each padded to 8.
    assert_eq!(
        offset_of!(MeshStreamFields, mask) - offset_of!(MeshStreamFields, blend),
        size_of::<Sub<D3D12_BLEND_DESC>>()
    );
    assert_eq!(size_of::<Sub<D3D12_DEPTH_STENCIL_DESC1>>(), 0x40);
    assert_eq!(
        offset_of!(MeshStreamFields, flags) - offset_of!(MeshStreamFields, node_mask),
        size_of::<Sub<u32>>()
    );
}

/// A mesh-shaped `DXBC` container: a `PSV0` whose mesh signature limits are
/// `(osg_limit, psg_limit)` and an `OSG1` of `rows` elements, each masking all
/// eight components. These are exactly the fields the link probe reads.
fn mesh_outputs(osg_limit: u16, psg_limit: u16, rows: usize) -> Vec<u8> {
    let mut psv0 = [0u8; 20];
    psv0[16..20]
        .copy_from_slice(&(u32::from(osg_limit) | (u32::from(psg_limit) << 16)).to_le_bytes());
    let mut osg1 = Vec::new();
    osg1.extend_from_slice(&(rows as u32).to_le_bytes());
    osg1.extend_from_slice(&8u32.to_le_bytes());
    for _ in 0..rows {
        let mut row = [0u8; 32];
        row[24] = 0xFF;
        osg1.extend_from_slice(&row);
    }
    container(&[(b"PSV0", &psv0), (b"OSG1", &osg1)])
}

fn mesh_bytecode(bytes: &[u8], container: ShaderContainer) -> ShaderBytecode<'_> {
    ShaderBytecode {
        stage: ShaderStage::Mesh,
        bytes,
        container,
    }
}

fn pixel_bytecode(bytes: &[u8], container: ShaderContainer) -> ShaderBytecode<'_> {
    ShaderBytecode {
        stage: ShaderStage::Pixel,
        bytes,
        container,
    }
}

#[test]
fn the_plan_kind_decides_the_mesh_form_not_the_bytes() {
    // One byte string, two kinds. As `HostDxil` the plan states the stage is
    // final, so not one byte is read: the old code probed it and answered
    // `mesh-link-not-dxbc`. As `Console` the same bytes go to the translator,
    // which names itself. The kind is the only difference, so the test fails
    // if the create learns the case from the payload.
    let bytes: &[u8] = &[0, 1, 2, 3, 4, 5, 6, 7];
    let final_stages = [
        mesh_bytecode(bytes, ShaderContainer::HostDxil),
        pixel_bytecode(PS, ShaderContainer::HostDxil),
    ];
    let built = MeshStages::build(&final_stages, PixelForm::default(), &crate::pipeline::make::ids::Ids::of(&final_stages, PixelForm::default())).expect("a final mesh stage is taken as it is");
    assert_eq!(built.mesh(), bytes, "the final mesh is the plan's own bytes");
    assert_eq!(built.pixel(), Some(PS), "the final pixel is the plan's own bytes");
    let console_stages = [mesh_bytecode(bytes, ShaderContainer::Console)];
    assert_eq!(
        pipeline_shape(MeshStages::build(&console_stages, PixelForm::default(), &crate::pipeline::make::ids::Ids::of(&console_stages, PixelForm::default())).unwrap_err()),
        "shader-read-container",
        "the console kind is translated, and the translator names the answer"
    );
}

#[test]
fn a_final_host_dxil_mesh_is_not_measured_for_the_link() {
    // 72 masked scalars at the title's 128 vertices and 128 primitives is past
    // the 32 KiB budget: the probe would say the program needs the link, and
    // the old code refused `mesh-host-dxil-link-unported` from these tables.
    // The plan says final, so the tables are never read.
    let over = mesh_outputs(128, 128, 9);
    let stages = [
        mesh_bytecode(&over, ShaderContainer::HostDxil),
        pixel_bytecode(PS, ShaderContainer::HostDxil),
    ];
    let built = MeshStages::build(&stages, PixelForm::default(), &crate::pipeline::make::ids::Ids::of(&stages, PixelForm::default())).expect("a final mesh stage is not measured");
    assert_eq!(built.mesh(), over.as_slice());
    assert_eq!(built.pixel(), Some(PS));
}

#[test]
fn a_final_host_dxil_pixel_is_the_link_input() {
    // The link input is the pixel's own input signature. The old linked path
    // gave `link_mesh` no pixel at all for a host-DXIL stage (`None`), which
    // linked for depth while a pixel with inputs was still bound.
    let host = pixel_bytecode(PS, ShaderContainer::HostDxil);
    let form = StageBytes::pixel(host, true, PixelForm::default()).expect("host DXIL is its own link input");
    assert_eq!(form.bytes(), PS);
    assert!(matches!(form, StageBytes::Plan(_)));
}

#[test]
fn the_stream_payloads_are_read_at_their_exact_lengths() {
    // The blend payload is exactly `D3D12_BLEND_DESC`, read whole.
    let blend = vec![0u8; 0x14C];
    assert!(blend_from_bytes(&blend[..0x148]).is_ok());
    for wrong in [0usize, 4, 0x108, 0x14C] {
        assert_eq!(
            pipeline_shape(blend_from_bytes(&blend[..wrong]).unwrap_err()),
            "blend-payload-shape",
            "a {wrong}-byte blend payload is not the struct"
        );
    }
    // The rasterizer is `0x2C`, the depth-stencil state 1 is `0x38`.
    assert!(rasterizer_from_bytes(&[0u8; 0x2C]).is_ok());
    assert_eq!(
        pipeline_shape(rasterizer_from_bytes(&[0u8; 0x2B]).unwrap_err()),
        "rasterizer-payload-shape"
    );
    assert!(depth_stencil_from_bytes(&[0u8; 0x38]).is_ok());
    assert_eq!(
        pipeline_shape(depth_stencil_from_bytes(&[0u8; 0x37]).unwrap_err()),
        "depth-stencil-payload-shape"
    );
    assert!(!depth_stencil_from_bytes(&[0u8; 0x38]).unwrap().1);
    // The depth-bounds test is carried, never cleared: the plan's
    // `depth_bounds` routes the create through the stream.
    let mut bounds = [0u8; 0x38];
    // `DepthBoundsTestEnable` is the BOOL after the stencil front and
    // back faces: `0x34` in the struct.
    bounds[0x34] = 1;
    assert!(depth_stencil_from_bytes(&bounds).unwrap().1);
}

/// The depth-bounds stream carries every description field in a walk D3D12
/// accepts: pointer-aligned subobjects, `DEPTH_STENCIL1` with the test on.
#[test]
fn the_depth_bounds_stream_is_the_whole_description() {
    let desc = D3D12_GRAPHICS_PIPELINE_STATE_DESC { SampleMask: 0xffff_ffff, NumRenderTargets: 2, ..Default::default() };
    let s = make::bounds::stream(&desc);
    let bytes = unsafe { std::slice::from_raw_parts(std::ptr::from_ref(&s).cast::<u8>(), make::bounds::STREAM_BYTES) };
    // Walk it as the runtime does: each subobject is a pointer-aligned
    // `{type, payload}` (`d3dx12.h` `alignas(void*)`), so the next type word
    // is `size_of::<Sub<T>>()` further on.
    use std::mem::size_of;
    use windows::Win32::Graphics::Dxgi::Common::{DXGI_FORMAT, DXGI_SAMPLE_DESC};
    let code = size_of::<Sub<D3D12_SHADER_BYTECODE>>();
    let sizes = [
        size_of::<Sub<*mut std::ffi::c_void>>(), code, code, code, code, code,
        size_of::<Sub<D3D12_STREAM_OUTPUT_DESC>>(), size_of::<Sub<D3D12_BLEND_DESC>>(),
        size_of::<Sub<u32>>(), size_of::<Sub<D3D12_RASTERIZER_DESC>>(),
        size_of::<Sub<D3D12_DEPTH_STENCIL_DESC1>>(), size_of::<Sub<D3D12_INPUT_LAYOUT_DESC>>(),
        size_of::<Sub<D3D12_INDEX_BUFFER_STRIP_CUT_VALUE>>(), size_of::<Sub<D3D12_PRIMITIVE_TOPOLOGY_TYPE>>(),
        size_of::<Sub<D3D12_RT_FORMAT_ARRAY>>(), size_of::<Sub<DXGI_FORMAT>>(),
        size_of::<Sub<DXGI_SAMPLE_DESC>>(), size_of::<Sub<u32>>(), size_of::<Sub<D3D12_PIPELINE_STATE_FLAGS>>(),
    ];
    let mut at = 0usize;
    let mut types = Vec::new();
    for size in sizes {
        types.push(u32::from_le_bytes(bytes[at..at + 4].try_into().unwrap()));
        at += size;
    }
    // DEPTH_STENCIL1's payload carries the test.
    let depth_at: usize = sizes[..10].iter().sum();
    let depth = depth_at + 4;
    assert_eq!(u32::from_le_bytes(bytes[depth + 0x34..depth + 0x38].try_into().unwrap()), 1);
    assert_eq!(at, make::bounds::STREAM_BYTES);
    assert_eq!(types, vec![0, 1, 2, 3, 4, 5, 7, 8, 9, 10, 21, 12, 13, 14, 15, 16, 17, 18, 20]);
}

#[test]
fn a_cached_pipeline_is_refused_with_its_slot_name() {
    let record = [0u8; 0x108];
    for (kind, name) in [
        (CachedKind::Graphics, "cached-graphics-0x108-record-schema"),
        (CachedKind::Compute, "cached-compute-0x48-record-schema"),
    ] {
        let plan = CachedPipelinePlan {
            kind,
            record: &record,
        };
        assert_eq!(pipeline_shape(plan.check().unwrap_err()), name);
    }
    let plan = CachedPipelinePlan {
        kind: CachedKind::Graphics,
        record: &[],
    };
    assert_eq!(
        pipeline_shape(plan.check().unwrap_err()),
        "cached-record-empty"
    );
}

#[test]
fn input_semantic_name_with_nul_is_refused() {
    let stages = [stage(ShaderStage::Vertex, VS), stage(ShaderStage::Pixel, PS)];
    let input = [InputElement {
        semantic_name: "PO\0SITION",
        semantic_index: 0,
        format: DXGI_FORMAT::default(),
        input_slot: 0,
        aligned_byte_offset: 0,
        input_slot_class: D3D12_INPUT_CLASSIFICATION::default(),
        instance_data_step_rate: 0,
    }];
    assert_eq!(
        graphics_refusal(&stages, &input, sample(1), None, None),
        "semantic-name-nul"
    );
}

#[test]
fn zero_sample_count_is_refused() {
    let stages = [stage(ShaderStage::Vertex, VS), stage(ShaderStage::Pixel, PS)];
    assert_eq!(
        graphics_refusal(&stages, &[], sample(0), None, None),
        "sample-count-zero"
    );
}

#[test]
fn render_target_count_is_bounded_by_eight() {
    let stages = [stage(ShaderStage::Vertex, VS), stage(ShaderStage::Pixel, PS)];
    let full = [DXGI_FORMAT_R8G8B8A8_UNORM; 8];
    assert!(
        check_graphics(
            &stages,
            &[],
            sample(1),
            None,
            None,
            8,
            &full,
            DXGI_FORMAT_UNKNOWN,
            D3D12_DEPTH_STENCIL_DESC::default(),
        )
        .is_ok(),
        "eight render targets is the D3D12 maximum and is accepted"
    );
    assert_eq!(
        graphics_refusal_with(
            &stages,
            sample(1),
            9,
            &full,
            DXGI_FORMAT_UNKNOWN,
            D3D12_DEPTH_STENCIL_DESC::default(),
        ),
        "render-targets-out-of-range"
    );
}

#[test]
fn render_target_formats_past_the_used_prefix_must_be_unknown() {
    let stages = [stage(ShaderStage::Vertex, VS), stage(ShaderStage::Pixel, PS)];
    let padded = [
        DXGI_FORMAT_R8G8B8A8_UNORM,
        DXGI_FORMAT_R8G8B8A8_UNORM,
        DXGI_FORMAT_UNKNOWN,
        DXGI_FORMAT_UNKNOWN,
        DXGI_FORMAT_UNKNOWN,
        DXGI_FORMAT_UNKNOWN,
        DXGI_FORMAT_UNKNOWN,
        DXGI_FORMAT_UNKNOWN,
    ];
    assert_eq!(
        graphics_refusal_with(
            &stages,
            sample(1),
            1,
            &padded,
            DXGI_FORMAT_UNKNOWN,
            D3D12_DEPTH_STENCIL_DESC::default(),
        ),
        "render-target-padding"
    );
    let mut clean = EMPTY_TARGETS;
    clean[0] = DXGI_FORMAT_R8G8B8A8_UNORM;
    assert!(
        check_graphics(
            &stages,
            &[],
            sample(1),
            None,
            None,
            1,
            &clean,
            DXGI_FORMAT_UNKNOWN,
            D3D12_DEPTH_STENCIL_DESC::default(),
        )
        .is_ok()
    );
}

#[test]
fn sample_count_must_be_a_defined_d3d12_count() {
    let stages = [stage(ShaderStage::Vertex, VS), stage(ShaderStage::Pixel, PS)];
    for count in [1, 2, 4, 8] {
        assert!(
            graphics_check(&stages, &[], sample(count), None, None).is_ok(),
            "sample count {count} is defined by D3D12"
        );
    }
    assert!(
        graphics_check(&stages, &[], sample(16), None, None).is_ok(),
        "sample count 16 is defined by D3D12 and is accepted"
    );
    assert_eq!(
        graphics_refusal(&stages, &[], sample(3), None, None),
        "sample-count-unsupported"
    );
}

#[test]
fn nonzero_sample_quality_is_refused() {
    let stages = [stage(ShaderStage::Vertex, VS), stage(ShaderStage::Pixel, PS)];
    let quality = DXGI_SAMPLE_DESC { Count: 4, Quality: 1 };
    assert_eq!(
        graphics_refusal(&stages, &[], quality, None, None),
        "sample-quality-nonzero"
    );
}

#[test]
fn depth_or_stencil_without_a_dsv_format_is_refused() {
    let stages = [stage(ShaderStage::Vertex, VS), stage(ShaderStage::Pixel, PS)];
    let depth_on = D3D12_DEPTH_STENCIL_DESC {
        DepthEnable: true.into(),
        ..Default::default()
    };
    assert_eq!(
        graphics_refusal_with(
            &stages,
            sample(1),
            0,
            &EMPTY_TARGETS,
            DXGI_FORMAT_UNKNOWN,
            depth_on,
        ),
        "depth-without-dsv"
    );
    let stencil_on = D3D12_DEPTH_STENCIL_DESC {
        StencilEnable: true.into(),
        ..Default::default()
    };
    assert_eq!(
        graphics_refusal_with(
            &stages,
            sample(1),
            0,
            &EMPTY_TARGETS,
            DXGI_FORMAT_UNKNOWN,
            stencil_on,
        ),
        "depth-without-dsv"
    );
    assert!(
        check_graphics(
            &stages,
            &[],
            sample(1),
            None,
            None,
            0,
            &EMPTY_TARGETS,
            DXGI_FORMAT_D32_FLOAT,
            depth_on,
        )
        .is_ok(),
        "depth enabled with a depth-stencil format is accepted"
    );
}

#[test]
fn stream_output_and_cached_pso_are_refused_not_dropped() {
    let stages = [stage(ShaderStage::Vertex, VS), stage(ShaderStage::Pixel, PS)];
    let stream = StreamOutputPlan {
        elements: &[],
        buffer_strides: &[],
        rasterized_stream: 0,
    };
    assert_eq!(
        graphics_refusal(&stages, &[], sample(1), Some(stream), None),
        "stream-output-unported"
    );
    assert_eq!(
        graphics_refusal(&stages, &[], sample(1), None, Some(PS)),
        "cached-pso-unported"
    );
    assert_eq!(
        pipeline_shape(
            check_compute(stage(ShaderStage::Compute, CS), Some(CS)).unwrap_err()
        ),
        "cached-pso-unported"
    );
}

#[test]
fn a_valid_compute_plan_passes_validation() {
    assert!(check_compute(stage(ShaderStage::Compute, CS), None).is_ok());
}

#[test]
fn a_console_geometry_stage_the_translator_refuses_is_a_named_stop() {
    // The vertex stage is host DXIL (never translated), so the only console
    // container is the geometry stage; a refusal there is the geometry name,
    // never the generic translator shape and never a PSO without the stage.
    let geometry = ShaderBytecode {
        stage: ShaderStage::Geometry,
        bytes: GS,
        container: ShaderContainer::Console,
    };
    let stages = [stage(ShaderStage::Vertex, VS), geometry, stage(ShaderStage::Pixel, PS)];
    let pixel = PixelForm::default();
    let error = match stage::translate::TranslatedStages::build(&stages, pixel, &crate::pipeline::make::ids::Ids::of(&stages, pixel)) {
        Ok(_) => panic!("a geometry container the translator refuses built"),
        Err(error) => error,
    };
    assert_eq!(pipeline_shape(error), "shader-geometry-stage-unported");
}

/// Every stream subobject is pointer-aligned (`d3dx12.h` `alignas(void*)`):
/// D3D12 steps each one by its size rounded up to 8, so a 4-aligned payload
/// whose subobject ended early made the runtime read the next type word in
/// padding ("Unknown Subobject Type", mesh PSO E_INVALIDARG).
#[test]
fn stream_subobjects_are_pointer_aligned() {
    use windows::Win32::Graphics::Direct3D12::{
        D3D12_BLEND_DESC, D3D12_DEPTH_STENCIL_DESC1, D3D12_PIPELINE_STATE_FLAGS,
        D3D12_RASTERIZER_DESC, D3D12_RT_FORMAT_ARRAY,
    };
    fn check<T>() {
        assert_eq!(std::mem::align_of::<Sub<T>>(), 8);
        assert_eq!(std::mem::size_of::<Sub<T>>() % 8, 0);
    }
    check::<D3D12_BLEND_DESC>();
    check::<D3D12_DEPTH_STENCIL_DESC1>();
    check::<D3D12_RASTERIZER_DESC>();
    check::<D3D12_RT_FORMAT_ARRAY>();
    check::<u32>();
    check::<D3D12_PIPELINE_STATE_FLAGS>();
    assert_eq!(std::mem::size_of::<Sub<D3D12_BLEND_DESC>>(), 336);
}

#[test]
fn integer_targets_lose_blending_others_keep_it() {
    use windows::Win32::Graphics::Dxgi::Common::{DXGI_FORMAT_R32_FLOAT, DXGI_FORMAT_R8_UINT};
    let mut blend = D3D12_BLEND_DESC::default();
    blend.RenderTarget[0].BlendEnable = true.into();
    super::integer_targets_unblended(&mut blend, &[DXGI_FORMAT_R32_FLOAT, DXGI_FORMAT_R8_UINT]);
    assert!(blend.IndependentBlendEnable.as_bool());
    assert!(blend.RenderTarget[0].BlendEnable.as_bool());
    assert!(!blend.RenderTarget[1].BlendEnable.as_bool());

    let mut plain = D3D12_BLEND_DESC::default();
    plain.RenderTarget[0].BlendEnable = true.into();
    super::integer_targets_unblended(&mut plain, &[DXGI_FORMAT_R32_FLOAT]);
    assert!(!plain.IndependentBlendEnable.as_bool(), "no integer target: description untouched");
}
