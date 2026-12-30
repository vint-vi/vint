//! The derived masked records: the same recipe the variant's own create
//! lists, only for the bases whose create builds a variant, and the mesh
//! depth pixel named by its form. No device: the records are built from
//! descriptions with fake bytecode and a root key.

use windows::Win32::Graphics::Direct3D12::{
    D3D12_BLEND_DESC, D3D12_DEPTH_STENCIL_DESC, D3D12_GRAPHICS_PIPELINE_STATE_DESC, D3D12_PIPELINE_STATE_FLAG_NONE,
    D3D12_PRIMITIVE_TOPOLOGY_TYPE_TRIANGLE, D3D12_RASTERIZER_DESC, D3D12_SHADER_BYTECODE,
};
use windows::Win32::Graphics::Dxgi::Common::{DXGI_FORMAT_D32_FLOAT, DXGI_FORMAT_R8G8B8A8_UNORM, DXGI_FORMAT_UNKNOWN, DXGI_SAMPLE_DESC};

use super::*;
use crate::pipeline::make::mesh_stream::MeshState;
use crate::pipeline::prepare::precreate::{
    GraphicsKeys, MeshPixel, fresh_derived, graphics_fields, mesh_fields,
};
use crate::pipeline::{PixelForm, ShaderBytecode, ShaderContainer};

const ROOT: u128 = 0x5EED;

fn code(bytes: &[u8]) -> D3D12_SHADER_BYTECODE {
    D3D12_SHADER_BYTECODE { pShaderBytecode: bytes.as_ptr().cast(), BytecodeLength: bytes.len() }
}

/// A 1x description with the stages `[vs, ps, gs]` (empty: no stage).
fn desc(vs: &[u8], ps: &[u8], gs: &[u8], samples: u32) -> D3D12_GRAPHICS_PIPELINE_STATE_DESC {
    let mut rtv = [DXGI_FORMAT_UNKNOWN; 8];
    rtv[0] = DXGI_FORMAT_R8G8B8A8_UNORM;
    let none = D3D12_SHADER_BYTECODE::default();
    D3D12_GRAPHICS_PIPELINE_STATE_DESC {
        VS: if vs.is_empty() { none } else { code(vs) },
        PS: if ps.is_empty() { none } else { code(ps) },
        GS: if gs.is_empty() { none } else { code(gs) },
        BlendState: D3D12_BLEND_DESC::default(),
        SampleMask: 0xFFFF_FFFF,
        RasterizerState: D3D12_RASTERIZER_DESC { DepthBias: 3, ..Default::default() },
        DepthStencilState: D3D12_DEPTH_STENCIL_DESC::default(),
        PrimitiveTopologyType: D3D12_PRIMITIVE_TOPOLOGY_TYPE_TRIANGLE,
        NumRenderTargets: 1,
        RTVFormats: rtv,
        DSVFormat: DXGI_FORMAT_D32_FLOAT,
        SampleDesc: DXGI_SAMPLE_DESC { Count: samples, Quality: 0 },
        ..Default::default()
    }
}

fn id(record: Record) -> super::super::list::Id {
    record.id()
}

#[test]
fn a_derived_graphics_variant_is_the_recipe_its_own_create_lists() {
    let (vs, ps, masked_ps, gs) = (vec![1u8; 32], vec![2u8; 48], vec![3u8; 56], vec![4u8; 24]);
    let (vk, pk, mk, gk) = ([1u8; 32], [2u8; 32], [3u8; 32], [4u8; 32]);
    for (gs, gk, rect_list, bounds) in [(&gs[..], Some(gk), false, false), (&gs[..], None, true, true), (&[][..], None, false, false)] {
        let keys = GraphicsKeys { vs: Some(vk), ps: Some(pk), gs: gk, rect_list, bounds, ..Default::default() };
        let base = graphics_fields(0x0B, ROOT, &desc(&vs, &ps, gs, 1), &keys).expect("the base is listed");
        assert!(graphics_base(&base));
        // The variant create: the same stages but the masked pixel, its key
        // given, the masked flag (`masked::create`).
        let variant_keys = GraphicsKeys { ps: Some(mk), masked: true, mask_early: true, ..keys };
        let runtime = graphics_fields(0x0C, ROOT, &desc(&vs, &masked_ps, gs, 1), &variant_keys).expect("the variant is listed");
        let derived = masked_graphics(&base, Some(mk));
        assert_eq!(id(Record::Graphics(Box::new(derived))), id(Record::Graphics(Box::new(runtime))));
    }

    // A depth-only pass: the variant's host depth pixel has no key.
    let keys = GraphicsKeys { vs: Some(vk), ..Default::default() };
    let base = graphics_fields(0x0D, ROOT, &desc(&vs, &[], &[], 1), &keys).expect("the depth pass is listed");
    let variant_keys = GraphicsKeys { masked: true, depth_pixel: true, ..keys };
    let runtime = graphics_fields(0x0E, ROOT, &desc(&vs, &masked_ps, &[], 1), &variant_keys).expect("listed");
    let derived = masked_graphics(&base, None);
    assert_eq!(id(Record::Graphics(Box::new(derived))), id(Record::Graphics(Box::new(runtime))));
}

#[test]
fn only_bases_whose_create_builds_a_variant_are_derived() {
    let (vs, ps) = (vec![1u8; 32], vec![2u8; 48]);
    let keys = GraphicsKeys { vs: Some([1; 32]), ps: Some([2; 32]), ..Default::default() };
    let base = graphics_fields(1, ROOT, &desc(&vs, &ps, &[], 1), &keys).unwrap();
    let multisampled = graphics_fields(2, ROOT, &desc(&vs, &ps, &[], 4), &keys).unwrap();
    let variant = masked_graphics(&base, Some([3; 32]));
    let mesh = mesh_base_record(Some([7; 32]), [true, false], 1);
    let masked_mesh = mesh_base_record(Some([7; 32]), [false, true], 1);
    let mesh_4x = mesh_base_record(Some([7; 32]), [false, false], 4);
    let host_mesh = Mesh { source: None, ..mesh.clone() };
    let records = [
        Record::Graphics(Box::new(base)),
        Record::Graphics(Box::new(multisampled)),
        Record::Graphics(Box::new(variant)),
        Record::Mesh(Box::new(mesh)),
        Record::Mesh(Box::new(masked_mesh)),
        Record::Mesh(Box::new(mesh_4x)),
        Record::Mesh(Box::new(host_mesh)),
    ];
    let found = bases(&records);
    assert_eq!(found.len(), 2, "{found:?}");
    assert!(matches!(found[0], Base::Graphics(g) if g.name == 1));
    match found[1] {
        // The variant's form: masked, the force flag dropped.
        Base::Mesh(m, source) => {
            assert_eq!(m.name, 0x0BAD);
            assert_eq!(source, MeshSource { mesh: [6; 32], pixel: Some([7; 32]), form: [false, true], mask_early: true, limit: false });
        }
        other => panic!("not the mesh base: {other:?}"),
    }
}

/// The variant of a base that writes depth or stencil is another recipe than
/// that of one that writes neither: they are different programs.
#[test]
fn the_early_masked_form_is_derived_only_where_nothing_is_written() {
    use windows::Win32::Graphics::Direct3D12::D3D12_DEPTH_WRITE_MASK_ALL;
    let writing = D3D12_DEPTH_STENCIL_DESC { DepthEnable: true.into(), DepthWriteMask: D3D12_DEPTH_WRITE_MASK_ALL, ..Default::default() };
    let mut mesh = mesh_base_record(Some([7; 32]), [true, false], 1);
    let early = |m: &Mesh| [mesh_base(m), limited_sources(m)[1]].map(|s| s.unwrap().mask_early);
    assert_eq!(early(&mesh), [true, true]);
    assert_eq!(limited_sources(&mesh)[0].map(|s| s.mask_early), Some(false), "the plain limited one has no mask");
    mesh.state.depth = writing;
    assert_eq!(early(&mesh), [false, false]);
    let keys = GraphicsKeys { vs: Some([1; 32]), ps: Some([2; 32]), ..Default::default() };
    let mut base = graphics_fields(1, ROOT, &desc(&[1; 32], &[2; 48], &[], 1), &keys).unwrap();
    assert!(masked_graphics(&base, Some([3; 32])).mask_early);
    base.depth = writing;
    assert!(!masked_graphics(&base, Some([3; 32])).mask_early);
}

#[test]
fn the_masked_pixel_reads_the_row_of_the_last_pre_raster_stage() {
    let keys = GraphicsKeys { vs: Some([1; 32]), ps: Some([2; 32]), ..Default::default() };
    let (vs, ps, gs) = (vec![1u8; 8], vec![2u8; 8], vec![4u8; 8]);
    let plain = graphics_fields(1, ROOT, &desc(&vs, &ps, &[], 1), &keys).unwrap();
    assert_eq!(last_pre_raster(&plain), Some([1; 32]));
    let geometry = graphics_fields(1, ROOT, &desc(&vs, &ps, &gs, 1), &GraphicsKeys { gs: Some([4; 32]), ..keys }).unwrap();
    assert_eq!(last_pre_raster(&geometry), Some([4; 32]));
    // The rect-list stage copies the vertex outputs: the vertex row.
    let rect = graphics_fields(1, ROOT, &desc(&vs, &ps, &gs, 1), &GraphicsKeys { rect_list: true, ..keys }).unwrap();
    assert_eq!(last_pre_raster(&rect), Some([1; 32]));
}

fn state(samples: u32) -> MeshState {
    let mut rtv_formats = [DXGI_FORMAT_UNKNOWN; 8];
    rtv_formats[0] = DXGI_FORMAT_R8G8B8A8_UNORM;
    MeshState {
        blend: D3D12_BLEND_DESC::default(),
        sample_mask: 0xFFFF_FFFF,
        rasterizer: D3D12_RASTERIZER_DESC::default(),
        depth: D3D12_DEPTH_STENCIL_DESC::default(),
        depth_bounds: false,
        num_render_targets: 1,
        rtv_formats,
        dsv_format: DXGI_FORMAT_D32_FLOAT,
        sample_desc: DXGI_SAMPLE_DESC { Count: samples, Quality: 0 },
        topology: D3D12_PRIMITIVE_TOPOLOGY_TYPE_TRIANGLE,
        node_mask: 0,
        flags: D3D12_PIPELINE_STATE_FLAG_NONE,
    }
}

fn mesh_base_record(pixel: Option<StageKey>, form: [bool; 2], samples: u32) -> Mesh {
    let (ps, kind) = match pixel {
        Some(_) => (Some([5; 32]), MeshPixel::Keyed),
        None => (None, MeshPixel::None),
    };
    let source = MeshSource { mesh: [6; 32], pixel, form, mask_early: false, limit: false };
    mesh_fields(0x0BAD, ROOT, [Some([4; 32]), ps], kind, &state(samples), Some(source)).expect("the base is listed")
}

#[test]
fn the_mesh_variant_takes_the_masked_form_and_the_pairs_keys() {
    let base = mesh_base_record(Some([7; 32]), [true, false], 1);
    let source = mesh_base(&base).expect("a 1x mesh base");
    assert_eq!(source.form, [false, true]);
    let keys = [Some([8; 32]), Some([9; 32])];
    let runtime = mesh_fields(0xF00D, ROOT, keys, MeshPixel::Keyed, &state(1), Some(source)).unwrap();
    let derived = variant_mesh(&base, source, keys).expect("both stages keyed");
    assert_eq!(id(Record::Mesh(Box::new(derived))), id(Record::Mesh(Box::new(runtime))));
    assert!(variant_mesh(&base, source, [Some([8; 32]), None]).is_none(), "a keyless masked pixel cannot be listed");
}

#[test]
fn a_depth_only_mesh_variant_is_listed_by_its_form() {
    let base = mesh_base_record(None, [false, false], 1);
    let source = mesh_base(&base).expect("a depth-only mesh base");
    assert_eq!(source, MeshSource { mesh: [6; 32], pixel: None, form: [false, true], mask_early: false, limit: false });
    // Its create: the host depth pixel, no pixel key, named by the form.
    let keys = [Some([8; 32]), None];
    let runtime = mesh_fields(0xF00D, ROOT, keys, MeshPixel::Depth, &state(1), Some(source)).expect("the variant is listed");
    assert!(depth_pixel(&runtime));
    let derived = variant_mesh(&base, source, keys).expect("derived");
    assert_eq!(id(Record::Mesh(Box::new(derived))), id(Record::Mesh(Box::new(runtime))));
    // Without the masked source the walk could not rebuild the pixel.
    assert_eq!(
        mesh_fields(0xF00D, ROOT, keys, MeshPixel::Depth, &state(1), None).err(),
        Some(super::super::UNRECORDED_STAGE)
    );
    assert!(!depth_pixel(&base), "a depth-only base has no pixel at all");
}

#[test]
fn the_mesh_create_names_the_depth_pixel_by_the_masked_form() {
    let mesh = vec![0x4Du8; 40];
    let pixel = crate::pipeline::variant::masked::depth_pixel(0).expect("the depth pixel emits");
    let stages = [
        ShaderBytecode { stage: ShaderStage::Mesh, bytes: &mesh, container: ShaderContainer::Console },
        ShaderBytecode { stage: ShaderStage::Pixel, bytes: &pixel, container: ShaderContainer::HostDxil },
    ];
    let masked = PixelForm { quad_mask: true, ..Default::default() };
    let source = crate::pipeline::stage::translate::mesh_source(&stages, masked).expect("listed by its form");
    assert_eq!(source.pixel, None);
    assert_eq!(source.form, [false, true]);
    // Any other host pixel is not built again.
    assert!(crate::pipeline::stage::translate::mesh_source(&stages, PixelForm::default()).is_none());
    let other = [stages[0], ShaderBytecode { bytes: &mesh, ..stages[1] }];
    assert!(crate::pipeline::stage::translate::mesh_source(&other, masked).is_none());
}

#[test]
fn the_walk_lists_only_the_derived_recipes_the_list_lacks() {
    let (vs, ps) = (vec![1u8; 32], vec![2u8; 48]);
    let keys = GraphicsKeys { vs: Some([1; 32]), ps: Some([2; 32]), ..Default::default() };
    let base = graphics_fields(1, ROOT, &desc(&vs, &ps, &[], 1), &keys).unwrap();
    let listed_variant = Graphics { name: 0x77, ..masked_graphics(&base, Some([3; 32])) };
    let listed = [Record::Graphics(Box::new(base.clone())), Record::Graphics(Box::new(listed_variant))];
    let derived = vec![
        Record::Graphics(Box::new(masked_graphics(&base, Some([3; 32])))),
        Record::Graphics(Box::new(masked_graphics(&base, Some([9; 32])))),
        Record::Graphics(Box::new(masked_graphics(&base, Some([9; 32])))),
    ];
    let fresh = fresh_derived(&listed, derived);
    assert_eq!(fresh.len(), 1, "the listed variant (another name) and the duplicate are dropped");
    assert!(matches!(&fresh[0], Record::Graphics(g) if g.ps == Some([9; 32])));
}

#[test]
fn the_marker_names_this_derivation() {
    let dir = tempfile::tempdir().unwrap();
    let store = StageStore::open(dir.path(), 1).unwrap();
    assert!(!current(&store));
    mark(&store);
    assert!(current(&store));
    store.set_note(MARKER, b"identity = another\n");
    assert!(!current(&store), "another derivation code derives again");
    mark(&store);
    unmark(&store);
    assert!(!current(&store));
}

#[test]
fn a_mesh_base_on_a_root_with_the_record_derives_its_limited_variants() {
    use super::super::list::Root;
    use crate::pipeline::variant::mesh_limit_param::{append_mesh_limit_param, tests::words};
    use windows::Win32::Graphics::Direct3D12::D3D12_ROOT_SIGNATURE_FLAG_NONE;
    let title = words(&[4], D3D12_ROOT_SIGNATURE_FLAG_NONE);
    let (host, _) = append_mesh_limit_param(&title).unwrap();
    let mesh = |samples| Record::Mesh(Box::new(mesh_base_record(Some([7; 32]), [true, false], samples)));
    let root = |blob: &[u8]| Record::Root(Root { key: ROOT, node_mask: 0, blob: blob.to_vec() });
    let forms = |records: &[Record]| -> Vec<([bool; 2], bool)> {
        bases(records).iter().map(|base| match base {
            Base::Mesh(_, source) => (source.form, source.limit),
            Base::Graphics(_) => panic!("not a mesh base"),
        }).collect()
    };
    let masked = ([false, true], false);
    // As the create: the force flag kept by the plain one, dropped by the masked one.
    assert_eq!(forms(&[mesh(1), root(&host)]), [masked, ([true, false], true), ([false, true], true)]);
    assert_eq!(forms(&[mesh(4), root(&host)]), [([true, false], true)], "no masked variant at 4x");
    assert_eq!(forms(&[mesh(1), root(&title)]), [masked], "a root without the record's address");

    // A derived record is no base of another one, and is the one its create lists.
    let base = mesh_base_record(Some([7; 32]), [true, false], 1);
    for source in limited_sources(&base).into_iter().flatten() {
        let keys = [Some([8; 32]), Some([9; 32])];
        let derived = variant_mesh(&base, source, keys).expect("both stages keyed");
        assert_eq!(limited_sources(&derived), [None, None]);
        assert_eq!(mesh_base(&derived), None);
        let runtime = mesh_fields(0xF00D, ROOT, keys, MeshPixel::Keyed, &state(1), Some(source)).unwrap();
        assert_eq!(id(Record::Mesh(Box::new(derived))), id(Record::Mesh(Box::new(runtime))));
    }
}
