//! The quad-mask root constant and the masked pipeline variant.

use super::super::*;
use enginehook_decompiler::engine::layout::QUAD_MASK_SPACE;
use windows::Win32::Graphics::Direct3D12::{
    D3D12_BLEND_DESC, D3D12_DEPTH_STENCIL_DESC, D3D12_DESCRIPTOR_RANGE1, D3D12_DESCRIPTOR_RANGE_FLAG_NONE,
    D3D12_DESCRIPTOR_RANGE_TYPE_SRV, D3D12_FILL_MODE_SOLID, D3D12_CULL_MODE_NONE,
    D3D12_INDEX_BUFFER_STRIP_CUT_VALUE_DISABLED, D3D12_PIPELINE_STATE_FLAG_NONE,
    D3D12_PRIMITIVE_TOPOLOGY_TYPE_TRIANGLE, D3D12_RASTERIZER_DESC, D3D12_ROOT_CONSTANTS,
    D3D12_ROOT_DESCRIPTOR1, D3D12_ROOT_DESCRIPTOR_FLAG_NONE, D3D12_ROOT_DESCRIPTOR_TABLE1,
    D3D12_ROOT_PARAMETER1, D3D12_ROOT_PARAMETER1_0, D3D12_ROOT_PARAMETER_TYPE_32BIT_CONSTANTS,
    D3D12_ROOT_PARAMETER_TYPE_CBV, D3D12_ROOT_PARAMETER_TYPE_DESCRIPTOR_TABLE,
    D3D12_ROOT_SIGNATURE_DESC1, D3D12_ROOT_SIGNATURE_FLAGS, D3D12_ROOT_SIGNATURE_FLAG_LOCAL_ROOT_SIGNATURE,
    D3D12_ROOT_SIGNATURE_FLAG_NONE, D3D12_SHADER_VISIBILITY_ALL, D3D12_SHADER_VISIBILITY_PIXEL,
    D3D12_VERSIONED_ROOT_SIGNATURE_DESC,
    D3D12_VERSIONED_ROOT_SIGNATURE_DESC_0, D3D_ROOT_SIGNATURE_VERSION_1_1,
    D3D12CreateVersionedRootSignatureDeserializer, ID3D12VersionedRootSignatureDeserializer,
};
use windows::Win32::Graphics::Dxgi::Common::{DXGI_FORMAT_D32_FLOAT, DXGI_FORMAT_R8G8B8A8_UNORM, DXGI_FORMAT_UNKNOWN, DXGI_SAMPLE_DESC};

fn cbv(register: u32, space: u32) -> D3D12_ROOT_PARAMETER1 {
    D3D12_ROOT_PARAMETER1 {
        ParameterType: D3D12_ROOT_PARAMETER_TYPE_CBV,
        Anonymous: D3D12_ROOT_PARAMETER1_0 {
            Descriptor: D3D12_ROOT_DESCRIPTOR1 { ShaderRegister: register, RegisterSpace: space, Flags: D3D12_ROOT_DESCRIPTOR_FLAG_NONE },
        },
        ShaderVisibility: D3D12_SHADER_VISIBILITY_ALL,
    }
}

fn constants(count: u32, space: u32) -> D3D12_ROOT_PARAMETER1 {
    D3D12_ROOT_PARAMETER1 {
        ParameterType: D3D12_ROOT_PARAMETER_TYPE_32BIT_CONSTANTS,
        Anonymous: D3D12_ROOT_PARAMETER1_0 {
            Constants: D3D12_ROOT_CONSTANTS { ShaderRegister: 1, RegisterSpace: space, Num32BitValues: count },
        },
        ShaderVisibility: D3D12_SHADER_VISIBILITY_ALL,
    }
}

fn blob(params: &[D3D12_ROOT_PARAMETER1], flags: D3D12_ROOT_SIGNATURE_FLAGS) -> Vec<u8> {
    let desc = D3D12_VERSIONED_ROOT_SIGNATURE_DESC {
        Version: D3D_ROOT_SIGNATURE_VERSION_1_1,
        Anonymous: D3D12_VERSIONED_ROOT_SIGNATURE_DESC_0 {
            Desc_1_1: D3D12_ROOT_SIGNATURE_DESC1 {
                NumParameters: params.len() as u32,
                pParameters: params.as_ptr(),
                NumStaticSamplers: 0,
                pStaticSamplers: std::ptr::null(),
                Flags: flags,
            },
        },
    };
    serialize_versioned_root_signature(&desc).expect("a serialized root signature")
}

/// The parameters of a serialized 1.1 signature.
fn params_of(bytes: &[u8]) -> Vec<D3D12_ROOT_PARAMETER1> {
    let mut raw = std::ptr::null_mut();
    unsafe {
        D3D12CreateVersionedRootSignatureDeserializer(
            bytes.as_ptr().cast(),
            bytes.len(),
            &ID3D12VersionedRootSignatureDeserializer::IID,
            &mut raw,
        )
    }
    .expect("deserialize");
    let d = unsafe { ID3D12VersionedRootSignatureDeserializer::from_raw(raw) };
    let desc = unsafe { &*d.GetUnconvertedRootSignatureDesc() };
    let d11 = unsafe { desc.Anonymous.Desc_1_1 };
    unsafe { std::slice::from_raw_parts(d11.pParameters, d11.NumParameters as usize) }.to_vec()
}

#[test]
fn the_mask_constant_is_appended_after_the_engines_parameters() {
    let range = [D3D12_DESCRIPTOR_RANGE1 {
        RangeType: D3D12_DESCRIPTOR_RANGE_TYPE_SRV,
        NumDescriptors: 4,
        BaseShaderRegister: 0,
        RegisterSpace: 0,
        Flags: D3D12_DESCRIPTOR_RANGE_FLAG_NONE,
        OffsetInDescriptorsFromTableStart: 0,
    }];
    let table = D3D12_ROOT_PARAMETER1 {
        ParameterType: D3D12_ROOT_PARAMETER_TYPE_DESCRIPTOR_TABLE,
        Anonymous: D3D12_ROOT_PARAMETER1_0 {
            DescriptorTable: D3D12_ROOT_DESCRIPTOR_TABLE1 { NumDescriptorRanges: 1, pDescriptorRanges: range.as_ptr() },
        },
        ShaderVisibility: D3D12_SHADER_VISIBILITY_ALL,
    };
    let engine = [cbv(0, 0), table, constants(3, 0)];
    let (out, index) = append_mask_param(&blob(&engine, D3D12_ROOT_SIGNATURE_FLAG_NONE)).expect("appended");
    assert_eq!(index, 3, "the old parameter count");
    let params = params_of(&out);
    assert_eq!(params.len(), 4);
    // The engine's parameters keep their index and shape.
    assert_eq!(params[0].ParameterType, D3D12_ROOT_PARAMETER_TYPE_CBV);
    assert_eq!(params[1].ParameterType, D3D12_ROOT_PARAMETER_TYPE_DESCRIPTOR_TABLE);
    assert_eq!(unsafe { params[2].Anonymous.Constants.Num32BitValues }, 3);
    let mask = unsafe { params[3].Anonymous.Constants };
    assert_eq!(params[3].ParameterType, D3D12_ROOT_PARAMETER_TYPE_32BIT_CONSTANTS);
    assert_eq!((mask.ShaderRegister, mask.RegisterSpace, mask.Num32BitValues), (0, QUAD_MASK_SPACE, 1));
    // The NVIDIA flavour's vertex and mesh programs read it too.
    let seen = if crate::gpu_build::NVIDIA { D3D12_SHADER_VISIBILITY_ALL } else { D3D12_SHADER_VISIBILITY_PIXEL };
    assert_eq!(params[3].ShaderVisibility, seen);
}

#[test]
fn a_local_or_full_signature_carries_no_mask_constant() {
    let local = blob(&[cbv(0, 0)], D3D12_ROOT_SIGNATURE_FLAG_LOCAL_ROOT_SIGNATURE);
    assert_eq!(append_mask_param(&local).expect("local"), (local.clone(), NO_MASK_PARAM));
    // 62 constants and one root CBV: 64 DWORDs, nothing left.
    let full = blob(&[constants(62, 0), cbv(0, 0)], D3D12_ROOT_SIGNATURE_FLAG_NONE);
    assert_eq!(append_mask_param(&full).expect("full"), (full.clone(), NO_MASK_PARAM));
    // One DWORD left: appended.
    let room = blob(&[constants(61, 0), cbv(0, 0)], D3D12_ROOT_SIGNATURE_FLAG_NONE);
    assert_eq!(append_mask_param(&room).expect("room").1, 2);
}

#[test]
fn a_signature_that_binds_the_mask_space_is_refused_by_name() {
    let taken = blob(&[cbv(0, 0), cbv(0, QUAD_MASK_SPACE)], D3D12_ROOT_SIGNATURE_FLAG_NONE);
    match append_mask_param(&taken) {
        Err(Error::Unsupported { shape, .. }) => assert_eq!(shape, "root-signature-mask-space-taken"),
        other => panic!("expected the named refusal, got {:?}", other.map(|(_, i)| i)),
    }
}

pub(crate) fn device() -> ID3D12Device {
    enginehook_contract::test_card::warp().device()
}

pub(crate) const MASKED_PS: &str = r"
cbuffer Mask : register(b0, space57344) { uint mask; };
float4 ps_main(float4 pos : SV_Position) : SV_Target {
    uint place = (uint(pos.x) & 1) | ((uint(pos.y) & 1) << 1);
    if (((mask >> place) & 1) == 0) discard;
    return float4(1, 1, 1, 1);
}";

/// The plain pixel program: every pixel, no mask read.
pub(crate) const PLAIN_PS: &str = r"
float4 ps_main(float4 pos : SV_Position) : SV_Target { return float4(1, 1, 1, 1); }";

pub(crate) const VS: &str = r"
float4 vs_main(uint id : SV_VertexID) : SV_Position {
    float2 uv = float2((id << 1) & 2, id & 2);
    return float4(uv * float2(2, -2) + float2(-1, 1), 0, 1);
}";

/// A root signature with the engine's one root CBV and the appended mask,
/// and the stages of a full-screen draw (host DXBC): vertex, masked pixel,
/// plain pixel.
pub(crate) fn masked_parts(device: &ID3D12Device) -> (RootSignature, u32, Vec<u8>, Vec<u8>, Vec<u8>) {
    let (bytes, index) = append_mask_param(&blob(&[cbv(0, 0)], D3D12_ROOT_SIGNATURE_FLAG_NONE)).expect("appended");
    let plan = RootSignaturePlan { blob: &bytes, console_pointer: None, node_mask: 0 };
    let root = RootSignature::create(device, &plan).expect("root signature");
    let compile = |src, entry, target| {
        crate::test_process::compiler::compile_hlsl(src, "masked-test", entry, target, "compiler", "compile").expect("compiled")
    };
    (
        root,
        index,
        compile(VS, "vs_main", "vs_5_1"),
        compile(MASKED_PS, "ps_main", "ps_5_1"),
        compile(PLAIN_PS, "ps_main", "ps_5_1"),
    )
}

pub(crate) fn plan<'a>(root: &'a RootSignature, stages: &'a [ShaderBytecode<'a>], samples: u32) -> GraphicsPipelinePlan<'a> {
    let mut formats = [DXGI_FORMAT_UNKNOWN; 8];
    formats[0] = DXGI_FORMAT_R8G8B8A8_UNORM;
    let mut blend_state = D3D12_BLEND_DESC::default();
    blend_state.RenderTarget[0].RenderTargetWriteMask = 0xF;
    GraphicsPipelinePlan {
        root_signature: root,
        stages,
        input_layout: &[],
        blend_state,
        sample_mask: u32::MAX,
        rasterizer_state: D3D12_RASTERIZER_DESC {
            FillMode: D3D12_FILL_MODE_SOLID,
            CullMode: D3D12_CULL_MODE_NONE,
            DepthClipEnable: true.into(),
            ..Default::default()
        },
        depth_stencil_state: D3D12_DEPTH_STENCIL_DESC::default(),
        strip_cut_value: D3D12_INDEX_BUFFER_STRIP_CUT_VALUE_DISABLED,
        topology: D3D12_PRIMITIVE_TOPOLOGY_TYPE_TRIANGLE,
        num_render_targets: 1,
        render_target_formats: formats,
        dsv_format: DXGI_FORMAT_UNKNOWN,
        sample_desc: DXGI_SAMPLE_DESC { Count: samples, Quality: 0 },
        node_mask: 0,
        flags: D3D12_PIPELINE_STATE_FLAG_NONE,
        stream_output: None,
        cached_pso: None,
        pixel: PixelForm::default(),
        rect_list: false,
        depth_bounds: false,
    }
}

#[test]
fn the_base_object_holds_its_built_masked_variant() {
    let device = device();
    let (root, _, vs, ps, _) = masked_parts(&device);
    let stages = [
        ShaderBytecode { stage: ShaderStage::Vertex, bytes: &vs, container: ShaderContainer::HostDxil },
        ShaderBytecode { stage: ShaderStage::Pixel, bytes: &ps, container: ShaderContainer::HostDxil },
    ];
    let plan = plan(&root, &stages, 1);
    let base = Pipeline::create_graphics(&device, &plan).expect("base");
    let object = PipelineObject::graphics(base, true, MaskedVariant::from_host_stages(&device, &plan));
    assert!(object.force_z_order());
    assert!(object.masked().created(), "built with its base");
    let first = object.masked().ready().expect("there").expect("variant").expect("graphics") as *const _;
    let again = object.masked().ready().expect("there").expect("variant").expect("graphics") as *const _;
    assert_eq!(first, again, "the same PSO, held by the base object");
    assert_ne!(first, object.host() as *const _, "a distinct pipeline");
}

/// A variant that must be built exists when the create that asks for it goes
/// on: the title draws with a pipeline only after its create returned, so no
/// masked draw waits for a compile.
#[test]
fn a_masked_variant_is_there_before_its_base_is_answered() {
    let device = crate::texture::gpu_detile::tests::warp_device();
    let (root, _, _, _, _) = masked_parts(&device);
    let vs = position_only_vs();
    let stages = [ShaderBytecode { stage: ShaderStage::Vertex, bytes: &vs, container: ShaderContainer::HostDxil }];
    let plan = GraphicsPipelinePlan { num_render_targets: 0, render_target_formats: Default::default(), dsv_format: DXGI_FORMAT_D32_FLOAT, ..plan(&root, &stages, 1) };
    let variant = MaskedVariant::spawn(&device, &plan, None, |error, _| panic!("{error:?}"));
    assert!(variant.created(), "built, not left to a draw");
}

/// Only a pipeline that writes neither depth nor stencil keeps the early test
/// in its masked form, and the two forms share no key.
#[test]
fn a_masked_pipeline_that_writes_depth_or_stencil_never_takes_the_early_program() {
    use windows::Win32::Graphics::Direct3D12::{
        D3D12_DEPTH_STENCILOP_DESC, D3D12_DEPTH_WRITE_MASK_ALL, D3D12_DEPTH_WRITE_MASK_ZERO, D3D12_STENCIL_OP_KEEP, D3D12_STENCIL_OP_REPLACE,
    };
    let keep = D3D12_DEPTH_STENCILOP_DESC {
        StencilFailOp: D3D12_STENCIL_OP_KEEP,
        StencilDepthFailOp: D3D12_STENCIL_OP_KEEP,
        StencilPassOp: D3D12_STENCIL_OP_KEEP,
        ..Default::default()
    };
    let replace = [
        D3D12_DEPTH_STENCILOP_DESC { StencilFailOp: D3D12_STENCIL_OP_REPLACE, ..keep },
        D3D12_DEPTH_STENCILOP_DESC { StencilDepthFailOp: D3D12_STENCIL_OP_REPLACE, ..keep },
        D3D12_DEPTH_STENCILOP_DESC { StencilPassOp: D3D12_STENCIL_OP_REPLACE, ..keep },
    ];
    let test = D3D12_DEPTH_STENCIL_DESC {
        DepthEnable: true.into(),
        DepthWriteMask: D3D12_DEPTH_WRITE_MASK_ZERO,
        StencilEnable: true.into(),
        StencilWriteMask: 0xFF,
        FrontFace: keep,
        BackFace: keep,
        ..Default::default()
    };
    let mut writing = vec![D3D12_DEPTH_STENCIL_DESC { DepthWriteMask: D3D12_DEPTH_WRITE_MASK_ALL, StencilEnable: false.into(), ..test }];
    for face in replace {
        writing.push(D3D12_DEPTH_STENCIL_DESC { FrontFace: face, ..test });
        writing.push(D3D12_DEPTH_STENCIL_DESC { BackFace: face, ..test });
    }
    let testing = [
        D3D12_DEPTH_STENCIL_DESC::default(),
        test,
        D3D12_DEPTH_STENCIL_DESC { FrontFace: replace[2], BackFace: replace[0], StencilWriteMask: 0, ..test },
        D3D12_DEPTH_STENCIL_DESC { FrontFace: replace[2], StencilEnable: false.into(), ..test },
        // A disabled depth test writes nothing.
        D3D12_DEPTH_STENCIL_DESC { DepthEnable: false.into(), DepthWriteMask: D3D12_DEPTH_WRITE_MASK_ALL, ..test },
    ];
    let device = device();
    let (root, ..) = masked_parts(&device);
    let console = |stage, bytes| ShaderBytecode { stage, bytes, container: ShaderContainer::Console };
    let stages = [console(ShaderStage::Vertex, &[1u8; 8]), console(ShaderStage::Pixel, &[2u8; 8])];
    let base = |depth_stencil_state| GraphicsPipelinePlan { depth_stencil_state, dsv_format: DXGI_FORMAT_D32_FLOAT, ..plan(&root, &stages, 1) };
    let key = |form: PixelForm| crate::pipeline::stage::stage_key::stage_key(&[2u8; 8], form);
    let late = PixelForm { quad_mask: true, ..Default::default() };
    let early = PixelForm { mask_early: true, ..late };
    assert_ne!(key(late), key(early));
    let name = |plan: &GraphicsPipelinePlan<'_>| super::super::make::recipe::graphics(plan, &super::super::make::ids::Ids::of(plan.stages, plan.pixel)).map(|name| name.key);
    for state in testing {
        let base = base(state);
        assert!(name(&base).is_some());
        assert_eq!(variant::masked::masked_form(&base), early, "{state:?}");
        assert_ne!(
            name(&GraphicsPipelinePlan { pixel: late, ..base }),
            name(&GraphicsPipelinePlan { pixel: early, ..base })
        );
        let depth_only = GraphicsPipelinePlan { stages: &stages[..1], ..base };
        assert_eq!(variant::masked::masked_form(&depth_only), late, "the host depth pixel has one form");
    }
    for state in writing {
        let base = base(state);
        assert_eq!(variant::masked::masked_form(&base), late, "{state:?}");
        match (GraphicsPipelinePlan { pixel: early, ..base }).check() {
            Err(Error::Unsupported { shape, .. }) => assert_eq!(shape, variant::masked::EARLY_WRITES),
            other => panic!("not refused: {other:?}"),
        }
    }
    let unmasked = GraphicsPipelinePlan { pixel: PixelForm { mask_early: true, ..Default::default() }, ..base(test) };
    assert!(unmasked.check().is_err(), "the early form is a masked one");
}

/// The variant's stages decoded from the base plan, without a device.
#[test]
fn the_variant_sources_are_decoded_from_the_base_plan() {
    use super::masked::Source;
    let (vs, ps, gs) = ([1u8; 8], [2u8; 8], [3u8; 8]);
    let console = |stage, bytes| ShaderBytecode { stage, bytes, container: ShaderContainer::Console };
    let host = |stage, bytes| ShaderBytecode { stage, bytes, container: ShaderContainer::HostDxil };
    let key = |bytes: &[u8]| crate::pipeline::stage::stage_key::stage_key(bytes, PixelForm::PLAIN);

    // Console vertex and pixel: the stored vertex, the pixel in masked form.
    let s = variant::masked::sources(&[console(ShaderStage::Vertex, &vs), console(ShaderStage::Pixel, &ps)], 1).expect("1x");
    assert!(!s.mesh);
    assert_eq!(
        s.stages,
        vec![
            (ShaderStage::Vertex, Source::Stored(key(&vs)), ShaderContainer::HostDxil),
            (ShaderStage::Pixel, Source::MaskedPixel(&ps), ShaderContainer::HostDxil),
        ]
    );

    // A depth-only pass gains the depth pixel; host DXIL is kept as is.
    let s = variant::masked::sources(&[host(ShaderStage::Vertex, &vs), console(ShaderStage::Geometry, &gs)], 1).expect("1x");
    assert_eq!(
        s.stages,
        vec![
            (ShaderStage::Vertex, Source::Bytes(&vs), ShaderContainer::HostDxil),
            (ShaderStage::Geometry, Source::Stored(key(&gs)), ShaderContainer::HostDxil),
            (ShaderStage::Pixel, Source::DepthPixel, ShaderContainer::HostDxil),
        ]
    );

    // A mesh pipeline keeps the plan's sources and containers for the mesh
    // create; a depth-only mesh pass gains the depth pixel too.
    let s = variant::masked::sources(&[console(ShaderStage::Mesh, &vs), console(ShaderStage::Pixel, &ps)], 1).expect("1x");
    assert!(s.mesh);
    assert_eq!(
        s.stages,
        vec![
            (ShaderStage::Mesh, Source::Bytes(&vs), ShaderContainer::Console),
            (ShaderStage::Pixel, Source::Bytes(&ps), ShaderContainer::Console),
        ]
    );
    let s = variant::masked::sources(&[host(ShaderStage::Mesh, &vs)], 1).expect("1x");
    assert_eq!(s.stages.last(), Some(&(ShaderStage::Pixel, Source::DepthPixel, ShaderContainer::HostDxil)));
}

/// The shapes the variant cannot take keep their names (decided without a
/// device: no build is attempted for them).
#[test]
fn a_shape_the_mask_cannot_take_is_named_at_decode() {
    let (vs, ps) = ([1u8; 8], [2u8; 8]);
    let console = |stage, bytes| ShaderBytecode { stage, bytes, container: ShaderContainer::Console };
    let host = |stage, bytes| ShaderBytecode { stage, bytes, container: ShaderContainer::HostDxil };
    let unknown = |stage, bytes| ShaderBytecode { stage, bytes, container: ShaderContainer::Unknown };
    let cases: [(&[ShaderBytecode<'_>], u32, &str); 7] = [
        (&[console(ShaderStage::Vertex, &vs), console(ShaderStage::Pixel, &ps)], 4, "sample-mask-multisampled"),
        (&[host(ShaderStage::Vertex, &vs)], 4, "sample-mask-multisampled"),
        (&[host(ShaderStage::Vertex, &vs), host(ShaderStage::Pixel, &ps)], 1, "sample-mask-host-pixel"),
        (&[console(ShaderStage::Mesh, &vs), console(ShaderStage::Pixel, &ps)], 4, "sample-mask-multisampled"),
        (&[console(ShaderStage::Mesh, &vs)], 4, "sample-mask-multisampled"),
        (&[console(ShaderStage::Mesh, &vs), host(ShaderStage::Pixel, &ps)], 1, "sample-mask-host-pixel"),
        (&[unknown(ShaderStage::Vertex, &vs), console(ShaderStage::Pixel, &ps)], 1, "shader-container-unknown"),
    ];
    for (stages, samples, name) in cases {
        assert_eq!(variant::masked::sources(stages, samples).err(), Some(name));
    }
    assert_eq!(MaskedVariant::none().ready().map(|p| p.map(|p| p.is_none())), Some(Ok(true)));
}

#[test]
fn a_refused_shape_keeps_its_name_and_the_base_create_goes_on() {
    let device = device();
    let (root, _, vs, ps, _) = masked_parts(&device);
    let host = |stage, bytes| ShaderBytecode { stage, bytes, container: ShaderContainer::HostDxil };
    let stages = [host(ShaderStage::Vertex, &vs), host(ShaderStage::Pixel, &ps)];
    let variant = MaskedVariant::build(&device, &plan(&root, &stages, 1)).expect("a refused shape is no build failure");
    assert!(!variant.created());
    assert_eq!(variant.ready().and_then(|ready| ready.err()), Some("sample-mask-host-pixel"));
    let variant = MaskedVariant::build(&device, &plan(&root, &stages[..1], 4)).expect("multisampled");
    assert_eq!(variant.ready().and_then(|ready| ready.err()), Some("sample-mask-multisampled"));
    assert_eq!(variant.samples(), 4);
}

/// A variant that cannot be built fails the base create under its own name:
/// nothing is deferred to the first masked draw.
#[test]
fn a_variant_that_fails_to_build_fails_the_create_by_name() {
    let device = device();
    let (root, _, vs, ps, _) = masked_parts(&device);
    let console = |stage, bytes| ShaderBytecode { stage, bytes, container: ShaderContainer::Console };
    let host = |stage, bytes| ShaderBytecode { stage, bytes, container: ShaderContainer::HostDxil };
    let named = |stages: &[ShaderBytecode<'_>]| match MaskedVariant::build(&device, &plan(&root, stages, 1)) {
        Err(Error::Unsupported { shape, .. }) => shape,
        other => panic!("expected a named refusal, got {other:?}"),
    };
    // A console vertex stage the base create never stored.
    assert_eq!(named(&[console(ShaderStage::Vertex, &vs), console(ShaderStage::Pixel, &ps)]), "sample-mask-stage-missing");
    // A DXBC vertex stage has no `OSG1`: no position row for the masked pixel.
    assert_eq!(named(&[host(ShaderStage::Vertex, &vs), console(ShaderStage::Pixel, &ps)]), "sample-mask-position-row");
    assert_eq!(named(&[host(ShaderStage::Vertex, &vs)]), "sample-mask-position-row");
    // A mesh pair whose sources are no console programs: the translator's name.
    let error = named(&[console(ShaderStage::Mesh, &vs), console(ShaderStage::Pixel, &ps)]);
    assert!(error.starts_with("shader-read"), "{error}");
}

#[test]
fn the_pixel_shader_scope_carries_the_force_flag_to_the_create() {
    assert_eq!(pixel_shader_force(), None);
    assert_eq!(with_pixel_shader(true, pixel_shader_force), Some(true));
    assert_eq!(with_pixel_shader(false, || with_pixel_shader(true, pixel_shader_force)), Some(true));
    assert_eq!(pixel_shader_force(), None, "the scope ends with the decision");
}

/// A DXIL vertex stage with nothing but `SV_Position` (row 0), built without a
/// device.
fn position_only_vs() -> Vec<u8> {
    use enginehook_decompiler::clean::*;
    use enginehook_decompiler::engine::{self, Samplers};
    struct NoSampler;
    impl Samplers for NoSampler {
        fn slot(&self, _: &Sampler, _: bool) -> std::result::Result<u32, &'static str> {
            unreachable!("it samples nothing")
        }
    }
    let position = Parameter {
        semantic: Semantic::Position,
        index: 0,
        ty: Ty::of(Scalar::F32, 4),
        interpolation: Interpolation::Smooth { perspective: false, at: At::Center },
        place: Some(Place { row: 0, column: 0 }),
    };
    let program = Clean {
        stage: Stage::Vertex,
        interface: Interface { inputs: vec![], outputs: vec![position], primitives: vec![] },
        wave: 64,
        float: FloatMode::default(),
        helpers: false,
        helpers_count: false,
        root: vec![],
        resources: vec![],
        group_bytes: 0,
        joins: vec![],
        values: vec![],
        accesses: vec![],
        bodies: vec![vec![]],
        main: Body(0),
        routed: 0,
        turned: Default::default(),
    };
    engine::write(&program, stage::translator::card(None), &NoSampler, &mut Default::default()).expect("a vertex stage").dxil
}

/// A depth-only pass (no pixel stage) gains the host's masked depth pixel at
/// the vertex stage's position row: one variant PSO, built with its base.
#[test]
fn a_depth_only_pipeline_draws_masked_through_the_host_depth_pixel() {
    let device = device();
    let (root, _, _, _, _) = masked_parts(&device);
    let vs = position_only_vs();
    let stages = [ShaderBytecode { stage: ShaderStage::Vertex, bytes: &vs, container: ShaderContainer::HostDxil }];
    let mut plan = plan(&root, &stages, 1);
    plan.num_render_targets = 0;
    plan.render_target_formats = [DXGI_FORMAT_UNKNOWN; 8];
    let variant = MaskedVariant::build(&device, &plan).expect("a depth-only pass builds");
    assert!(variant.created(), "built with its base");
}

/// The depth pixel is built once per position row and shared; a row past the
/// 32 output registers is refused by name. The walk rebuilds a listed depth
/// pixel from the pre-raster stage alone.
#[test]
fn the_depth_pixel_is_built_once_per_row_and_rebuilt_from_the_pre_raster_stage() {
    let a = variant::masked::depth_pixel(2).expect("row 2");
    let b = variant::masked::depth_pixel(2).expect("row 2 again");
    assert!(std::sync::Arc::ptr_eq(&a, &b));
    assert_ne!(*a, *variant::masked::depth_pixel(0).expect("row 0"));
    assert_eq!(variant::masked::depth_pixel(32).err(), Some("sample-mask-position-row"));
    let vs = position_only_vs();
    assert!(std::sync::Arc::ptr_eq(&variant::masked::depth_pixel_after(&vs).expect("row 0"), &variant::masked::depth_pixel(0).expect("row 0")));
    // A DXBC program has no `OSG1`: no row.
    assert_eq!(variant::masked::depth_pixel_after(b"DXBC").err(), Some(variant::masked::POSITION_ROW));
}

#[test]
fn the_last_pre_raster_stage_is_the_title_geometry_else_the_vertex() {
    use ShaderStage::{Geometry, Pixel, Vertex};
    assert_eq!(variant::masked::last_pre_raster([Vertex, Pixel].into_iter(), false), Some(0));
    assert_eq!(variant::masked::last_pre_raster([Vertex, Geometry, Pixel].into_iter(), false), Some(1));
    // A rectangle list's host geometry stage copies the vertex outputs.
    assert_eq!(variant::masked::last_pre_raster([Vertex, Geometry].into_iter(), true), Some(0));
    assert_eq!(variant::masked::last_pre_raster([Pixel].into_iter(), false), None);
}
