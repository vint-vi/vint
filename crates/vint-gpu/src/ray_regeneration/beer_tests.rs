//! Exercise the production HLSL helpers without a title, AMD SDK or game assets.
use super::*;
use crate::host::root_param_descriptor;
use windows::Win32::Graphics::Direct3D::D3D_FEATURE_LEVEL_12_0;

fn probe() -> ID3DBlob {
    let source = concat!(
        "#define BEER_RAW 1\n#define BEER_ROUGH 1\n#define RESOLVE 1\n#define main unusedResolve\n",
        include_str!("opaque.hlsl"),
        r#"
#undef main
RWByteAddressBuffer results : register(u3);
[numthreads(1,1,1)]
void main(uint3 id : SV_DispatchThreadID) {
    float3 n = float3(0,0,1);
    float3 here = -n;
    float3 there = float3(0.01,0,-1);
    float3 close = float3(0.0003,0,-1);
    uint word = 0x83800800u + id.x; // +Z with both owner bits set
    float3 tilted = normalize(float3(0.2,0,1));
    float same = beerReuse(here,n,n,0.05,here,n,0.05,word,1.0);
    float bend = beerReuse(here,n,tilted,0.05,here,n,0.05,word,1.0);
    // The owner's own camera angle turns its ray, so keep the sky probe close.
    float sky = beerReuse(here,n,n,0.05,close,n,0.05,word,65504.0);
    float nearHit = beerReuse(here,n,n,0.05,there,n,0.05,word,0.01);
    results.Store4(0, asuint(float4(same,bend,sky,nearHit)));
    float back = beerReuse(here,n,-n,0.05,here,n,0.05,word,1.0);
    float sharp = beerOwner(1.0,65504.0,1.0,0.01).x;
    float rough = beerOwner(1.0,65504.0,1.0,0.15).x;
    float tone = beerUntone(beerTone(float3(8,2,1),2.0),2.0).x;
    results.Store4(16, asuint(float4(back,sharp,rough,tone)));
    float moving = beerPreviousZ(-10,n,0.1,float4(0.5,0.5,0.1,10.5));
    float occluded = beerPreviousZ(-10,n,0.1,float4(0.5,0.5,0.1,15));
    float edge = beerPreviousZ(-10,n,0.1,float4(1,0.5,0.1,10.5));
    float material = beerPreviousZ(-10,n,0.1,float4(0.5,0.5,0.3,10.5));
    results.Store4(32, asuint(float4(moving,occluded,edge,material)));
    results.Store4(48, asuint(float4(broadWeight(0.1),broadWeight(0.25),broadWeight(0.38),
        stableBroad(1,1,0.1,0.9,0).x)));
    results.Store4(64, asuint(float4(stableBroad(1,1,0.1,0.9,11).x,
        stableBroad(1,1,0.1,8,0).x,stableBroad(1,1,0.1,1,0).x,stableBroad(0,0,0,0,0).x)));
}
"#
    );
    compile_source(source).expect("compile Beer resolve probes")
}

#[test]
fn beer_probes_compile() {
    drop(probe());
}

#[test]
#[ignore = "requires a D3D12 device"]
fn beer_direction_parallax_and_highlight_bounds() -> WinResult<()> {
    let values = read_probe(probe())?;
    assert_eq!(values[12..15], [0.,1.,0.]);
    assert!((values[15] - 0.952).abs() < 0.001);
    assert_eq!(values[16..], [1.,1.,1.,0.]);
    verify_direction(values)?;
    Ok(())
}

#[test]
#[ignore = "requires a D3D12 device"]
fn beer_rays_reflect_about_the_packed_facet() -> WinResult<()> {
    // Head-on, the facet and the ray are the same vector. View from 45 degrees.
    let source = concat!(
        "#define BEER_RAW 1\n#define RESOLVE 1\n#define main unusedResolve\n",
        include_str!("opaque.hlsl"),
        r#"
#undef main
RWByteAddressBuffer results : register(u3);
[numthreads(1,1,1)]
void main(uint3 id : SV_DispatchThreadID) {
    float3 n = float3(0,0,1);
    float3 here = float3(2,0,-2);
    float3 there = float3(2,0.05,-2);
    uint word = 0x83800800u + id.x; // a facet along the surface normal
    float3 view = beerUnit(-here);
    results.Store4(0,asuint(float4(beerRay(here,word),0)));
    results.Store4(16,asuint(float4(beerReuse(here,view,n,0.05,here,n,0.05,word,2.0),
        beerReuse(here,view,n,0.05,there,n,0.05,word,2.0),0,0)));
    results.Store4(32,0);
    results.Store4(48,0);
    results.Store4(64,0);
}
"#
    );
    let v = read_probe(compile_source(source).unwrap())?;
    let half = std::f32::consts::FRAC_1_SQRT_2;
    assert!(v[..3].iter().zip([half, 0., half]).all(|(a, b)| (a - b).abs() < 0.001), "{v:?}");
    assert!((v[4] - 1.).abs() < 0.001, "a pixel keeps its own ray: {v:?}");
    assert!(v[5] < 0.1, "a neighbour's sharp ray misses this lobe: {v:?}");
    Ok(())
}

#[test]
#[ignore = "requires a D3D12 device"]
fn guides_account_for_roughness_and_attached_motion() -> WinResult<()> {
    let source = concat!(
        "#define RESOLVE 1\n#define main unusedResolve\n",
        include_str!("opaque.hlsl"),
        r#"
#undef main
RWByteAddressBuffer results : register(u3);
[numthreads(1,1,1)]
void main(uint3 id : SV_DispatchThreadID) {
    float one = 1 + id.x;
    results.Store4(0,asuint(float4(specularGuide(0.04,0,one).x,specularGuide(0.04,0,0.1*one).x,
        specularGuide(0.04,0.6,0.1*one).x,specularGuide(0,0.3,0.1*one).x)));
    results.Store4(16,asuint(float4(specularGuide(1,0.02,one).x,specularGuide(1,1,one).x,
        specularGuide(1,0.5,0).x,specularGuide(1,1,0).x)));
    float2 camera = 0.25*one, object = 0.5;
    results.Store4(32,asuint(float4(glassMotion(camera,object,8,8.5).x,
        glassMotion(camera,object,8,12).x,glassMotion(camera,object,8,65504).x,
        glassMotion(camera,asfloat(0x7f800000),8,8).x)));
    results.Store4(48,0);
    results.Store4(64,0);
}
"#
    );
    let v = read_probe(compile_source(source).unwrap())?;
    assert!((v[0] - 0.04).abs() < 0.02, "a mirror head-on keeps f0: {v:?}");
    assert!(v[1] > 0.3 && v[2] < 0.6 * v[1], "roughness removes the grazing peak: {v:?}");
    assert_eq!(v[3], 0.);
    assert!(v[4] > 0.95 && v[5] < 0.8 * v[4], "{v:?}");
    assert!(v.iter().all(|x| (0. ..=1.).contains(x)), "{v:?}");
    assert_eq!(v[8..12], [0.5, 0.25, 0.25, 0.25]);
    Ok(())
}

#[test]
#[ignore = "requires a D3D12 device"]
fn beer_detail_resolves_edges_without_reinjecting_speckles() -> WinResult<()> {
    let source = concat!(
        "#define BEER_DETAIL 1\n#define RESOLVE 1\n#define main unusedResolve\n",
        include_str!("opaque.hlsl"),
        r#"
#undef main
RWByteAddressBuffer results : register(u3);
[numthreads(1,1,1)]
void main(uint3 id : SV_DispatchThreadID) {
    float s = 1 + id.x;
    float dark = detailGain(0.4,s*0.25,float4(0,s,0.25,0.25),1);
    float light = detailGain(0.6,s*0.75,float4(0,s,0.75,0.75),1);
    results.Store4(0,asuint(float4(dark,light,detailAxis(0,0.5,s).x,detailAxis(0,s,s).x)));
    results.Store4(16,asuint(float4(detailGain(4,4,s,1),detailGain(0.2,0.2,s,1),
        detailGain(4,4,s,float4(1,0,1,1)),detailGain(0,0,0,1))));
    float4 g = float4(0.5,0.5,0.02,10);
    float3 n = float3(0,0,s);
    results.Store4(32,asuint(float4(detailMatch(g,n,g),detailMatch(g,n,float4(g.xyz,11)),
        detailMatch(g,n,float4(g.xy,0.1,10)),detailMatch(g,n,float4(1,0.5,g.zw)))));
    float3 water = detailLimit(float3(1.08,1.08,1.08),s,0.12,0.10);
    float3 saturated = detailLimit(float3(1.25,0.96,1),s,0.12,0.10);
    results.Store4(48,asuint(float4(detailAxis(0,750,1000).x,detailAxis(0,750,1000).y,
        water.x,dot(abs(saturated-s),DETAIL_LUMA))));
    results.Store4(64,asuint(float4(detailAxis(0,s*0.99,s).x,detailAxis(0,0.01,s).x,
        detailGain(s,s,float4(0.99,1.01,1,1),1),detailMatch(g,n,0))));
}
"#
    );
    let v = read_probe(compile_source(source).unwrap())?;
    assert_eq!(v[..6], [-0.12, 0.12, 0.5, 1., -0.12, 0.12]);
    assert_eq!(v[6..14], [0., 0., 1., 0., 0., 0., 887.5, 1.]);
    assert!((v[14] - 1.1).abs() < 1.0e-5 && v[15] <= 0.10001, "{v:?}");
    assert_eq!(v[16..], [1., 0., 0., 0.]);
    Ok(())
}

#[test]
#[ignore = "requires a D3D12 device"]
fn mask_response_is_bounded_and_rejects_stable_edges() -> WinResult<()> {
    let source = concat!(
        "#define main unusedMask\n",
        include_str!("../fsr/masks.hlsl"),
        r#"
#undef main
RWByteAddressBuffer results : register(u3);
[numthreads(1,1,1)]
void main() {
    results.Store4(0,asuint(float4(classify(0,0,10),classify(0.4,1,2))));
    results.Store4(16,asuint(float4(classify(1,0,0),classify(1,0,3))));
    results.Store4(32,0);
    results.Store4(48,0);
    results.Store4(64,0);
}
"#
    );
    let v = read_probe(compile_source(source).unwrap())?;
    assert_eq!(v[..8], [0.,0.,0.,0.,0.65,0.,0.65,0.45]);
    Ok(())
}

fn read_probe(shader: ID3DBlob) -> WinResult<[f32;20]> {
    let mut device: Option<ID3D12Device> = None;
    // SAFETY: The device, queue, command resources and bytecode stay live
    // through fence completion. Both buffers cover exactly five Store4 writes.
    let values = unsafe {
        D3D12CreateDevice(None, D3D_FEATURE_LEVEL_12_0, &mut device)?;
        let d = device.unwrap();
        let root = root_signature_from_params(
            &d,
            &[root_param_descriptor(D3D12_ROOT_PARAMETER_TYPE_UAV, 3)],
        )?;
        let pipeline: ID3D12PipelineState =
            d.CreateComputePipelineState(&D3D12_COMPUTE_PIPELINE_STATE_DESC {
                pRootSignature: std::mem::transmute_copy(&root),
                CS: D3D12_SHADER_BYTECODE {
                    pShaderBytecode: shader.GetBufferPointer(),
                    BytecodeLength: shader.GetBufferSize(),
                },
                ..Default::default()
            })?;
        let buffer = |heap, flags, state| -> WinResult<ID3D12Resource> {
            let mut resource = None;
            d.CreateCommittedResource(
                &D3D12_HEAP_PROPERTIES {
                    Type: heap,
                    CreationNodeMask: 1,
                    VisibleNodeMask: 1,
                    ..Default::default()
                },
                D3D12_HEAP_FLAG_NONE,
                &D3D12_RESOURCE_DESC {
                    Dimension: D3D12_RESOURCE_DIMENSION_BUFFER,
                    Width: 80,
                    Height: 1,
                    DepthOrArraySize: 1,
                    MipLevels: 1,
                    SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
                    Layout: D3D12_TEXTURE_LAYOUT_ROW_MAJOR,
                    Flags: flags,
                    ..Default::default()
                },
                state,
                None,
                &mut resource,
            )?;
            Ok(resource.unwrap())
        };
        let output = buffer(D3D12_HEAP_TYPE_DEFAULT, D3D12_RESOURCE_FLAG_ALLOW_UNORDERED_ACCESS, WRITE)?;
        let cpu = buffer(D3D12_HEAP_TYPE_READBACK, D3D12_RESOURCE_FLAG_NONE, D3D12_RESOURCE_STATE_COPY_DEST)?;
        let kind = D3D12_COMMAND_LIST_TYPE_DIRECT;
        let queue: ID3D12CommandQueue = d.CreateCommandQueue(&D3D12_COMMAND_QUEUE_DESC {
            Type: kind,
            ..Default::default()
        })?;
        let alloc: ID3D12CommandAllocator = d.CreateCommandAllocator(kind)?;
        let list: ID3D12GraphicsCommandList = d.CreateCommandList(0, kind, &alloc, &pipeline)?;
        list.SetComputeRootSignature(&root);
        list.SetComputeRootUnorderedAccessView(0, output.GetGPUVirtualAddress());
        list.Dispatch(1, 1, 1);
        list.ResourceBarrier(&[transition(&output, WRITE, D3D12_RESOURCE_STATE_COPY_SOURCE)]);
        list.CopyBufferRegion(&cpu, 0, &output, 0, 80);
        list.Close()?;
        let fence: ID3D12Fence = d.CreateFence(0, D3D12_FENCE_FLAG_NONE)?;
        queue.ExecuteCommandLists(&[Some(list.cast()?)]);
        queue.Signal(&fence, 1)?;
        fence.SetEventOnCompletion(1, windows::Win32::Foundation::HANDLE::default())?;
        assert_eq!(fence.GetCompletedValue(), 1);
        let mut ptr = std::ptr::null_mut();
        cpu.Map(0, None, Some(&mut ptr))?;
        let data = ptr.cast::<[f32; 20]>().read_unaligned();
        cpu.Unmap(0, Some(&D3D12_RANGE { Begin: 0, End: 0 }));
        data
    };
    Ok(values)
}

fn verify_direction(values: [f32;20]) -> WinResult<()> {
    let [same, bend, sky, near_hit, back, sharp, rough, tone, moving, occluded, edge, material, ..] = values;
    assert_eq!([moving, occluded, edge, material], [-10.5, -10., -10., -10.]);
    assert!((same - 1.).abs() < 0.001 && bend < 0.001, "{values:?}");
    assert!(sky > 0.99 && near_hit < 0.001 && back == 0., "{values:?}");
    assert!((sharp - 1.2).abs() < 0.001 && rough == 1., "{values:?}");
    assert!((tone - 8.).abs() < 0.001, "{values:?}");
    Ok(())
}
