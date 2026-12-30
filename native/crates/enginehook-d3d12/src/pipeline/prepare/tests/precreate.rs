//! The pre-create list: format, dedup, identity, rebuilding a description
//! from an entry, and one device round trip (record, then the walk
//! pre-creates and the create hits it).

use std::path::Path;

use windows::Win32::Graphics::Direct3D12::{
    D3D12_BLEND_ONE, D3D12_COMPARISON_FUNC_LESS, D3D12_CULL_MODE_FRONT, D3D12_INPUT_CLASSIFICATION_PER_VERTEX_DATA,
    D3D12_PIPELINE_STATE_FLAG_NONE, 
};
use windows::Win32::Graphics::Dxgi::Common::{DXGI_FORMAT_D32_FLOAT, DXGI_FORMAT_R8G8B8A8_UNORM, DXGI_FORMAT_R32G32B32_FLOAT};

use super::super::make::driver_key;
use super::precreate::list::{self, Compute, Element, Graphics, Record, Root};
use super::precreate::{self, GraphicsKeys, Recorder};
use super::super::stage::stage_store::StageStore;
use super::super::stage::stages::HostStage;
use super::super::*;

fn device() -> ID3D12Device {
    enginehook_contract::test_card::warp().device()
}

// The runtime hands out one root signature object per layout on a device, and
// the object carries its blob key: each test file keeps a layout of its own, so
// a file's tests never rewrite the key another file's tests name PSOs by.
const CS_SOURCE: &str = r#"
#define RS "RootConstants(num32BitConstants=3, b0), UAV(u0)"
cbuffer C : register(b0) { uint v; };
RWByteAddressBuffer o : register(u0);
[RootSignature(RS)]
[numthreads(1, 1, 1)]
void main(uint3 i : SV_DispatchThreadID) { o.Store(i.x * 4, v + 7); }
"#;

/// A compute shader carrying its root signature, the blob and the root.
fn compute_parts(device: &ID3D12Device) -> (Vec<u8>, RootSignature) {
    let blob = crate::test_process::compiler::compile_hlsl(CS_SOURCE, "precreate-test", "main", "cs_5_1", "test-compiler", "test-compile")
        .expect("the test compute shader compiles");
    let plan = RootSignaturePlan::from_serialized(&blob).expect("the blob carries RTS0");
    let root = RootSignature::create(device, &plan).expect("the root signature");
    (blob, root)
}

fn graphics_entry() -> Graphics {
    let mut blend = D3D12_BLEND_DESC::default();
    blend.RenderTarget[0].SrcBlend = D3D12_BLEND_ONE;
    blend.RenderTarget[3].RenderTargetWriteMask = 0x0B;
    let mut rasterizer = D3D12_RASTERIZER_DESC { CullMode: D3D12_CULL_MODE_FRONT, ..Default::default() };
    rasterizer.SlopeScaledDepthBias = 1.25;
    let mut depth = D3D12_DEPTH_STENCIL_DESC { DepthFunc: D3D12_COMPARISON_FUNC_LESS, ..Default::default() };
    depth.StencilReadMask = 0xF0;
    let mut rtv_formats = [DXGI_FORMAT_UNKNOWN; 8];
    rtv_formats[0] = DXGI_FORMAT_R8G8B8A8_UNORM;
    Graphics {
        name: 0x1234_5678_9abc_def0_0fed_cba9_8765_4321,
        root: 0xAA55,
        vs: Some([1; 32]),
        ps: Some([2; 32]),
        gs: None,
        rect_list: true,
        masked: true,
        mask_early: false,
        bounds: true,
        blend,
        sample_mask: 0xFFFF_FFFF,
        rasterizer,
        depth,
        input_layout: vec![Element {
            name: b"POSITION".to_vec(),
            semantic_index: 0,
            format: DXGI_FORMAT_R32G32B32_FLOAT,
            input_slot: 1,
            aligned_byte_offset: 12,
            input_slot_class: D3D12_INPUT_CLASSIFICATION_PER_VERTEX_DATA,
            instance_data_step_rate: 0,
        }],
        strip_cut: D3D12_INDEX_BUFFER_STRIP_CUT_VALUE(0),
        topology: D3D12_PRIMITIVE_TOPOLOGY_TYPE_TRIANGLE,
        num_render_targets: 1,
        rtv_formats,
        dsv_format: DXGI_FORMAT_D32_FLOAT,
        sample_desc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
        node_mask: 0,
        flags: D3D12_PIPELINE_STATE_FLAG_NONE,
    }
}

fn mesh_entry() -> list::Mesh {
    let g = graphics_entry();
    list::Mesh {
        name: 0x0BAD_F00D,
        root: 0x55AA,
        ms: [4; 32],
        ps: Some([5; 32]),
        state: super::super::make::mesh_stream::MeshState {
            blend: g.blend,
            sample_mask: g.sample_mask,
            rasterizer: g.rasterizer,
            depth: g.depth,
            depth_bounds: true,
            num_render_targets: g.num_render_targets,
            rtv_formats: g.rtv_formats,
            dsv_format: g.dsv_format,
            sample_desc: g.sample_desc,
            topology: g.topology,
            node_mask: 0,
            flags: g.flags,
        },
        source: Some(list::MeshSource { mesh: [6; 32], pixel: Some([7; 32]), form: [true, false], mask_early: false, limit: false }),
    }
}

fn compute_entry(name: u128) -> Compute {
    // A stage key this process made (`host_key` books its source), as a
    // create's own: the writer keeps its source.
    let cs = crate::pipeline::stage::stage_key::host_key(&[name as u8; 32]);
    Compute { name, root: 9, cs, node_mask: 0, flags: D3D12_PIPELINE_STATE_FLAG_NONE }
}

#[test]
fn records_round_trip_and_a_damaged_payload_is_refused() {
    let records = [
        Record::Graphics(Box::new(graphics_entry())),
        Record::Compute(compute_entry(77)),
        Record::Root(Root { key: 5, node_mask: 1, blob: vec![1, 2, 3] }),
        Record::Mesh(Box::new(mesh_entry())),
        Record::Mesh(Box::new(list::Mesh { ps: None, ..mesh_entry() })),
        Record::Mesh(Box::new(list::Mesh { source: None, ..mesh_entry() })),
        Record::Mesh(Box::new(list::Mesh {
            source: Some(list::MeshSource { mesh: [8; 32], pixel: None, form: [false, true], mask_early: false, limit: false }),
            ..mesh_entry()
        })),
        Record::Graphics(Box::new(Graphics { bounds: false, rect_list: false, ..graphics_entry() })),
    ];
    for record in &records {
        let bytes = list::encode(record);
        let back = list::decode(&bytes).expect("an encoded record decodes");
        assert_eq!(list::encode(&back), bytes, "decode keeps every field");
        assert_eq!(back.id(), record.id());
        assert!(list::decode(&bytes[..bytes.len() - 1]).is_none(), "a short payload is refused");
        let mut long = bytes.clone();
        long.push(0);
        assert!(list::decode(&long).is_none(), "trailing bytes are refused");
    }
    assert!(list::decode(&[0xEE]).is_none(), "an unknown kind is refused");

    // A file of framed records parses back; a torn tail ends it.
    let mut file = list::header("id-1");
    for record in &records {
        file.extend_from_slice(&list::frame(&list::encode(record)));
    }
    file.extend_from_slice(&[9, 0, 0, 0, 1, 2]);
    let parsed = list::parse(&file, "id-1");
    assert!(parsed.header_ok);
    assert_eq!(parsed.records.len(), records.len());
}

#[test]
fn the_flags_survive_the_round_trip() {
    let g = graphics_entry();
    let back = |g: Graphics| match list::decode(&list::encode(&Record::Graphics(Box::new(g)))) {
        Some(Record::Graphics(g)) => (g.rect_list, g.masked, g.bounds),
        other => panic!("not a graphics record: {other:?}"),
    };
    assert_eq!(back(g.clone()), (true, true, true));
    assert_eq!(back(Graphics { rect_list: false, masked: false, ..g.clone() }), (false, false, true));
    assert_eq!(back(Graphics { bounds: false, ..g }), (true, true, false));
    let m = match list::decode(&list::encode(&Record::Mesh(Box::new(mesh_entry())))) {
        Some(Record::Mesh(m)) => m,
        other => panic!("not a mesh record: {other:?}"),
    };
    let want = mesh_entry();
    assert_eq!((m.name, m.root, m.ms, m.ps), (want.name, want.root, want.ms, want.ps));
    assert!(m.state.depth_bounds);
    assert_eq!(m.state.rasterizer.SlopeScaledDepthBias, 1.25);
    assert_eq!(m.state.blend.RenderTarget[3].RenderTargetWriteMask, 0x0B);
    assert_eq!(m.state.depth.StencilReadMask, 0xF0);
    assert_eq!(m.source, want.source, "the sources and the pixel form survive");
}

/// A list another flavour recorded names the title's own target formats: the
/// walk makes the pipeline the title's create will ask for.
#[test]
fn a_recorded_target_format_is_read_as_this_build_makes_it() {
    let mut g = graphics_entry();
    g.rtv_formats[0] = DXGI_FORMAT(86);
    let Some(Record::Graphics(back)) = list::decode(&list::encode(&Record::Graphics(Box::new(g)))) else {
        panic!("not a graphics record");
    };
    assert_eq!(back.rtv_formats[0].0, if crate::gpu_build::NVIDIA { 28 } else { 86 });
}

/// The early masked form is a record of its own: read back, refused beside a
/// depth write, and the late one an older build listed for the same state is
/// left out of what this build reads, not out of the file.
#[test]
fn an_older_lists_late_variant_is_not_taken_for_the_early_one() {
    use windows::Win32::Graphics::Direct3D12::D3D12_DEPTH_WRITE_MASK_ALL;
    let key = |n: u8| crate::pipeline::stage::stage_key::host_key(&[n; 32]);
    let writing = D3D12_DEPTH_STENCIL_DESC { DepthEnable: true.into(), DepthWriteMask: D3D12_DEPTH_WRITE_MASK_ALL, ..Default::default() };
    let graphics = |ps, mask_early, depth| {
        Record::Graphics(Box::new(Graphics { name: 0, vs: Some(key(1)), ps, mask_early, depth, ..graphics_entry() }))
    };
    let mesh = |mask_early, depth| {
        let mut m = list::Mesh { name: 0, ms: key(4), ps: Some(key(5)), ..mesh_entry() };
        m.state.depth = depth;
        m.source = Some(list::MeshSource { mesh: key(6), pixel: Some(key(7)), form: [false, true], mask_early, limit: false });
        Record::Mesh(Box::new(m))
    };
    let testing = graphics_entry().depth;
    let early = [graphics(Some(key(2)), true, testing), mesh(true, testing)];
    let late = [graphics(Some(key(2)), false, testing), mesh(false, testing)];
    let kept = [graphics(Some(key(2)), false, writing), mesh(false, writing), graphics(None, false, testing)];
    for (early, late) in early.iter().zip(&late) {
        assert_eq!(list::decode(&list::encode(early)).expect("read back").id(), early.id());
        assert_ne!(early.id(), late.id());
        assert!(list::superseded(late) && !list::superseded(early));
    }
    for broken in [graphics(Some(key(2)), true, writing), mesh(true, writing), graphics(None, true, testing)] {
        assert!(list::decode(&list::encode(&broken)).is_none(), "an early program beside a depth write is no record");
    }

    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join(list::FILE);
    let mut bytes = list::header("id");
    for record in early.iter().chain(&late).chain(&kept) {
        let sourced = list::rekey(record, crate::pipeline::stage::stage_key::source_of).expect("sourced");
        bytes.extend_from_slice(&list::frame(&list::encode(&sourced)));
    }
    std::fs::write(&path, &bytes).unwrap();
    let ids = |records: &[Record]| records.iter().map(Record::id).collect::<Vec<_>>();
    let read = list::host(list::read(&path, "id").unwrap());
    assert_eq!(ids(&read.records), [ids(&early), ids(&kept)].concat());
    assert_eq!((read.records.len(), read.repeated), (read.places.len(), 0));
    assert_eq!(list::read(&path, "id").unwrap().records.len(), 7, "the file keeps them for the older build");
}

#[test]
fn a_mesh_records_sources_are_part_of_its_recipe_and_listed_once() {
    let m = mesh_entry();
    let other = list::Mesh { source: Some(list::MeshSource { form: [false, true], ..m.source.unwrap() }), ..mesh_entry() };
    assert_ne!(Record::Mesh(Box::new(m.clone())).id(), Record::Mesh(Box::new(other.clone())).id());
    // Unknown source bits are not a record this build wrote.
    let mut bytes = list::encode(&Record::Mesh(Box::new(list::Mesh { source: None, ..mesh_entry() })));
    *bytes.last_mut().unwrap() = 2;
    assert!(list::decode(&bytes).is_none());
    // The precompile's view: each distinct source once, none for a record
    // without sources or another kind.
    let records = [
        Record::Mesh(Box::new(m.clone())),
        Record::Mesh(Box::new(list::Mesh { name: 1, ..m.clone() })),
        Record::Mesh(Box::new(other.clone())),
        Record::Mesh(Box::new(list::Mesh { source: None, ..mesh_entry() })),
        Record::Compute(compute_entry(3)),
    ];
    assert_eq!(prepare::precreate::mesh_sources(&records), vec![m.source.unwrap(), other.source.unwrap()]);
}

#[test]
fn the_precompile_reads_the_listed_mesh_sources_from_the_cache_root() {
    let dir = tempfile::tempdir().unwrap();
    assert!(prepare::precreate::listed_mesh_sources(dir.path()).is_empty(), "no list, no sources");
    let entry = Record::Mesh(Box::new(mesh_entry()));
    log_of(dir.path(), std::slice::from_ref(&entry));
    // The log holds sources; the reader answers this host's stage keys.
    let host = |k: &[u8; 32]| Some(crate::pipeline::stage::stage_key::host_key(k));
    let Some(Record::Mesh(want)) = list::rekey(&entry, host) else { unreachable!() };
    assert_eq!(prepare::precreate::listed_mesh_sources(dir.path()), vec![want.source.unwrap()]);
}

#[test]
fn a_list_of_the_previous_version_is_dropped() {
    // An `EHPSOL01` list (no bounds flag, no mesh record) is not read as
    // this version: its header does not match, and the writer starts over.
    let mut old = b"EHPSOL01".to_vec();
    old.extend_from_slice(&2u16.to_le_bytes());
    old.extend_from_slice(b"id");
    old.extend_from_slice(&list::frame(&list::encode(&Record::Compute(compute_entry(1)))));
    let parsed = list::parse(&old, "id");
    assert!(!parsed.header_ok && parsed.records.is_empty());
    assert!(list::header("id").starts_with(b"EHPSOL04"));
    // An `EHPSOL02` list (mesh records without their sources) is dropped
    // the same way, never read as this version's mesh record.
    let mut v2 = b"EHPSOL02".to_vec();
    v2.extend_from_slice(&2u16.to_le_bytes());
    v2.extend_from_slice(b"id");
    v2.extend_from_slice(&list::frame(&list::encode(&Record::Compute(compute_entry(1)))));
    let parsed = list::parse(&v2, "id");
    assert!(!parsed.header_ok && parsed.records.is_empty());
}

#[test]
fn one_list_names_the_stored_stages_of_two_hosts() {
    use super::super::stage::{stage_key::{source_key, stage_key}, translate::with_test_device};
    // A console container's stage key as the create and the precompile take
    // it (`stage_key`), under one host; the list must name the key
    // the precompile stores under any host.
    let container = b"a console container for the list".as_slice();
    // The other host: the AGS device, in the standard flavour WARP.
    let amd = crate::gpu_build::AMD_VENDOR;
    let off = (amd, false, 0, false, false);
    let on = if crate::gpu_build::AGS { (amd, true, u32::MAX, false, false) } else { (0, false, 0, false, false) };
    let key = |device| with_test_device(device, || stage_key(container, PixelForm::PLAIN));
    assert_ne!(key(off), key(on), "the host facts are part of the stage key");

    let (recorder, log) = recorder(Default::default());
    prepare::precreate::send_to(&recorder, Record::Compute(Compute { cs: key(off), ..compute_entry(1) }), false);
    recorder.flush();
    // The log keeps the source identity, no host's key.
    let raw = listed(&log);
    let Some(Record::Compute(stored)) = raw.records.first() else { panic!("one compute record") };
    assert_eq!(stored.cs, source_key(container, PixelForm::PLAIN));
    // Read under either host, it names that host's stage key.
    for device in [off, on] {
        let read = with_test_device(device, || list::host(listed(&log)));
        let Some(Record::Compute(c)) = read.records.first() else { panic!("one compute record") };
        assert_eq!(c.cs, key(device), "{device:?}");
    }
}

#[test]
fn a_record_is_one_recipe_whatever_its_name() {
    // The same pipeline recorded under two translators (two names) is one
    // record; another field is another record.
    let a = Record::Compute(compute_entry(1));
    let renamed = Record::Compute(Compute { name: 77, ..compute_entry(1) });
    assert_eq!(a.id(), renamed.id());
    assert_ne!(a.id(), Record::Compute(Compute { node_mask: 1, ..compute_entry(1) }).id());
    let g = graphics_entry();
    let g2 = Graphics { name: g.name ^ 1, ..graphics_entry() };
    assert_eq!(Record::Graphics(Box::new(g)).id(), Record::Graphics(Box::new(g2)).id());
    let m = mesh_entry();
    let m2 = list::Mesh { name: m.name ^ 1, ..mesh_entry() };
    assert_eq!(Record::Mesh(Box::new(m)).id(), Record::Mesh(Box::new(m2)).id());
}

#[test]
fn another_identity_drops_the_list() {
    let mut file = list::header("translator-a");
    file.extend_from_slice(&list::frame(&list::encode(&Record::Compute(compute_entry(1)))));
    let same = list::parse(&file, "translator-a");
    assert_eq!(same.records.len(), 1);
    let other = list::parse(&file, "translator-b");
    assert!(!other.header_ok && other.records.is_empty(), "a list of another translator is dropped");
}

#[test]
fn a_listed_recipe_compiled_again_is_named_and_not_appended() {
    use precreate::Taken;
    let mut seen = prepare::precreate::Seen::default();
    let entry = Record::Compute(compute_entry(4));
    assert_eq!(prepare::precreate::take(&mut seen, entry.id(), true), Taken::Write, "a new recipe is written, compiled or not");
    assert_eq!(prepare::precreate::take(&mut seen, entry.id(), false), Taken::Listed, "a load or held answer of a listed recipe");
    assert_eq!(prepare::precreate::take(&mut seen, entry.id(), true), Taken::ListedCompiled, "the walk did not make it");
    // The same recipe under another name (another translator's) is the same id.
    let renamed = Record::Compute(Compute { name: 99, ..compute_entry(4) });
    assert_eq!(prepare::precreate::take(&mut seen, renamed.id(), true), Taken::ListedCompiled);
}

#[test]
fn a_graphics_entry_rebuilds_the_description_it_was_recorded_from() {
    let device = device();
    let (_, root) = compute_parts(&device);
    let (vs, ps) = (vec![0x11u8; 64], vec![0x22u8; 96]);
    let g = Graphics { rect_list: false, masked: false, ..graphics_entry() };
    let names = prepare::precreate::semantic_names(&g.input_layout).unwrap();
    let elements = prepare::precreate::input_elements(&g.input_layout, &names);
    let original = prepare::precreate::graphics_desc(&root, [Some(&vs), Some(&ps), None], &elements, &g);
    let name = driver_key::graphics(&original);
    let keys = GraphicsKeys { vs: Some([1; 32]), ps: Some([2; 32]), ..Default::default() };
    let record = prepare::precreate::graphics_record(&name, &original, &keys).expect("a whole create is recorded");
    assert_eq!(record.root, driver_key::root_key(root.raw()));
    assert_ne!(record.root, 0);

    let back = match list::decode(&list::encode(&Record::Graphics(Box::new(record)))) {
        Some(Record::Graphics(g)) => g,
        other => panic!("not a graphics record: {other:?}"),
    };
    let names = prepare::precreate::semantic_names(&back.input_layout).unwrap();
    let elements = prepare::precreate::input_elements(&back.input_layout, &names);
    let rebuilt = prepare::precreate::graphics_desc(&root, [Some(&vs), Some(&ps), None], &elements, &back);
    assert_eq!(driver_key::graphics(&rebuilt), name, "the rebuilt description names the same pipeline");
    assert_eq!(back.name, name.0);

    // A depth-bounds create records the same description with the flag.
    let bounded = GraphicsKeys { bounds: true, ..keys };
    assert!(prepare::precreate::graphics_record(&name, &original, &bounded).expect("recorded").bounds);

    // A filled slot without a key is not recorded.
    let partial = GraphicsKeys { ps: None, ..keys };
    assert_eq!(prepare::precreate::graphics_record(&name, &original, &partial).err(), Some(prepare::precreate::UNRECORDED_STAGE));

    // The masked variant of a depth-only pass: the host depth pixel fills
    // the slot without a key, listed as a masked record with no pixel key.
    let depth = GraphicsKeys { ps: None, masked: true, depth_pixel: true, ..keys };
    let record = prepare::precreate::graphics_record(&name, &original, &depth).expect("a masked depth pixel is recorded");
    assert!(record.masked && record.ps.is_none());
    // Only the masked form names the depth pixel.
    let unmasked = GraphicsKeys { masked: false, ..depth };
    assert_eq!(prepare::precreate::graphics_record(&name, &original, &unmasked).err(), Some(prepare::precreate::UNRECORDED_STAGE));
}

#[test]
fn a_compute_entry_rebuilds_the_description_it_was_recorded_from() {
    let device = device();
    let (cs, root) = compute_parts(&device);
    let c = Compute { name: 0, root: driver_key::root_key(root.raw()), cs: [3; 32], node_mask: 0, flags: D3D12_PIPELINE_STATE_FLAG_NONE };
    let original = prepare::precreate::compute_desc(&root, &cs, &c);
    let name = driver_key::compute(&original);
    let record = prepare::precreate::compute_record(&name, &original, Some([3; 32])).expect("recorded");
    assert_eq!(prepare::precreate::compute_record(&name, &original, None).err(), Some(prepare::precreate::UNRECORDED_STAGE), "no stage key, no record");
    let back = match list::decode(&list::encode(&Record::Compute(record))) {
        Some(Record::Compute(c)) => c,
        other => panic!("not a compute record: {other:?}"),
    };
    assert_eq!(driver_key::compute(&prepare::precreate::compute_desc(&root, &cs, &back)), name);
}

#[test]
fn a_mesh_entry_names_the_stream_it_was_recorded_from() {
    let device = device();
    let (_, root) = compute_parts(&device);
    let (ms, ps) = (vec![0x31u8; 80], vec![0x42u8; 40]);
    let entry = mesh_entry();
    let name = super::super::make::mesh_stream::key(root.raw(), &ms, Some(&ps), &entry.state);
    let record = prepare::precreate::mesh_record(&name, root.raw(), [Some([4; 32]), Some([5; 32])], prepare::precreate::MeshPixel::Keyed, &entry.state, entry.source)
        .expect("a mesh create with both keys is recorded");
    assert_eq!(record.root, driver_key::root_key(root.raw()));
    let back = match list::decode(&list::encode(&Record::Mesh(Box::new(record)))) {
        Some(Record::Mesh(m)) => m,
        other => panic!("not a mesh record: {other:?}"),
    };
    assert_eq!(super::super::make::mesh_stream::key(root.raw(), &ms, Some(&ps), &back.state), name);
    assert_eq!(back.name, name.0);
    assert_eq!(back.source, entry.source);
    // Another state names another pipeline.
    let mut other = back.state;
    other.depth_bounds = false;
    assert_ne!(super::super::make::mesh_stream::key(root.raw(), &ms, Some(&ps), &other), name);
    // A final stage without a key (plan host DXIL) is not recorded; nor is a
    // pixel key without a pixel stage.
    assert!(prepare::precreate::mesh_record(&name, root.raw(), [None, Some([5; 32])], prepare::precreate::MeshPixel::Keyed, &entry.state, None).is_err());
    assert!(prepare::precreate::mesh_record(&name, root.raw(), [Some([4; 32]), None], prepare::precreate::MeshPixel::Keyed, &entry.state, None).is_err());
    assert!(prepare::precreate::mesh_record(&name, root.raw(), [Some([4; 32]), Some([5; 32])], prepare::precreate::MeshPixel::None, &entry.state, None).is_err());
    assert!(prepare::precreate::mesh_record(&name, root.raw(), [Some([4; 32]), None], prepare::precreate::MeshPixel::None, &entry.state, None).is_ok());
}

type Given = std::sync::Arc<std::sync::Mutex<Vec<Vec<u8>>>>;

/// The list's thread, and what it gives to the logs.
fn recorder(seen: prepare::precreate::Seen) -> (Recorder, Given) {
    let given = Given::default();
    let to = given.clone();
    (Recorder::start(seen, move |_, bytes| to.lock().unwrap().push(bytes), |_, _| {}).unwrap(), given)
}

/// What a log with just that holds.
fn listed(given: &Given) -> list::List {
    let mut list = list::List::default();
    given.lock().unwrap().iter().for_each(|bytes| list.take(0, bytes));
    list
}

/// Writes `records` into the pipeline logs under the cache `root`.
fn log_of(root: &Path, records: &[Record]) {
    let folder = super::super::stage::stage_store::folder(root);
    let (writer, _) = enginehook_cache::pipeline_logs::Writer::open(&folder, None).unwrap();
    records.iter().for_each(|record| prepare::precreate::stored::keep(&writer, record.id(), list::encode(record)));
}

fn shader_cache(root: &Path) -> StageStore {
    StageStore::open(root, 1).unwrap()
}

#[test]
fn a_recorded_compute_pso_is_pre_created_and_the_create_hits_it() {
    let device = device();
    let dir = tempfile::tempdir().unwrap();
    let (cs, root) = compute_parts(&device);
    // The stage store holds the compute stage under its key, as a create
    // that translated it leaves it (a key this process made from a source).
    let key = crate::pipeline::stage::stage_key::host_key(&[0xC7; 32]);
    let cache = shader_cache(dir.path());
    let stage = HostStage {
        stage: ShaderStage::Compute,
        dxil: std::sync::Arc::from(&cs[..]),
        samplers: std::sync::Arc::from([]),
    };
    cache.keep(&key, &stage);
    cache.flush().unwrap();

    // Run 1: the create is recorded with its root signature.
    let c = Compute { name: 0, root: driver_key::root_key(root.raw()), cs: key, node_mask: 0, flags: D3D12_PIPELINE_STATE_FLAG_NONE };
    let desc = prepare::precreate::compute_desc(&root, &cs, &c);
    let pso_name = driver_key::compute(&desc);
    let (recorder, log) = recorder(Default::default());
    {
        let blob = crate::test_process::compiler::compile_hlsl(CS_SOURCE, "precreate-test", "main", "cs_5_1", "test-compiler", "test-compile").unwrap();
        prepare::precreate::send_to(&recorder, Record::Root(Root { key: c.root, node_mask: 0, blob }), false);
        let record = prepare::precreate::compute_record(&pso_name, &desc, Some(key)).unwrap();
        prepare::precreate::send_to(&recorder, Record::Compute(record), false);
        recorder.flush();
    }

    // Run 2: the walk has the driver make the listed one.
    let mut records = list::host(listed(&log)).records;
    assert_eq!(records.len(), 2);
    let report = prepare::precreate::walk(&device, Some(&cache), &records);
    assert_eq!(report, prepare::precreate::Report { listed: 1, created: 1, ..Default::default() });

    // Another record of the same description is not made twice; one whose stage
    // is missing is skipped.
    let Record::Compute(c) = records[1].clone() else { panic!("a compute record") };
    records.push(Record::Compute(Compute { name: c.name ^ 0xFFFF, ..c.clone() }));
    records.push(Record::Compute(Compute { cs: [0xC8; 32], ..c }));
    let report = prepare::precreate::walk(&device, Some(&cache), &records);
    assert_eq!((report.listed, report.created, report.present, report.skipped), (3, 1, 1, 1));
    assert_eq!(report.skipped_by.get(prepare::precreate::SKIP_STAGE_MISSING), Some(&1), "counted for the next boot's precompile");
    assert!(!report.lost && report.unmade.is_empty());
}

/// A variant is made from its record ([`prepare::precreate::make_listed`]); one whose
/// stage or root is gone is a named refusal.
#[test]
fn a_listed_pipeline_is_made_when_asked() {
    let device = device();
    let dir = tempfile::tempdir().unwrap();
    let (cs, root) = compute_parts(&device);
    let key = crate::pipeline::stage::stage_key::host_key(&[0xD7; 32]);
    let cache = shader_cache(dir.path());
    let stage = HostStage {
        stage: ShaderStage::Compute,
        dxil: std::sync::Arc::from(&cs[..]),
        samplers: std::sync::Arc::from([]),
    };
    cache.keep(&key, &stage);
    cache.flush().unwrap();
    let c = Compute { name: 0, root: driver_key::root_key(root.raw()), cs: key, node_mask: 0, flags: D3D12_PIPELINE_STATE_FLAG_NONE };
    let roots = std::collections::HashMap::from([(c.root, RootSignature::borrowed(root.raw()))]);
    let make = |c: Compute| prepare::precreate::make_listed_from(&device, Some(&cache), &roots, &Record::Compute(c));
    assert!(make(c.clone()).is_ok());
    assert_eq!(make(Compute { cs: [0xD8; 32], ..c.clone() }).err(), Some(prepare::precreate::SKIP_STAGE_MISSING));
    assert_eq!(make(Compute { root: 1, ..c }).err(), Some(prepare::precreate::SKIP_NO_ROOT));
}

#[test]
fn the_walk_yields_to_other_programs() {
    use windows::Win32::System::Threading::{THREAD_PRIORITY_BELOW_NORMAL, THREAD_PRIORITY_NORMAL};
    assert!(prepare::precreate::WALK_PRIORITY.0 < THREAD_PRIORITY_BELOW_NORMAL.0);
    assert!(THREAD_PRIORITY_BELOW_NORMAL.0 < THREAD_PRIORITY_NORMAL.0);
}

#[test]
fn a_limited_walk_keeps_every_root_and_the_first_entries_in_walk_order() {
    let records = vec![
        Record::Compute(compute_entry(1)),
        Record::Root(Root { key: 9, node_mask: 0, blob: vec![1] }),
        Record::Compute(compute_entry(2)),
        Record::Compute(compute_entry(3)),
    ];
    let names = |records: &[Record]| -> Vec<Option<u128>> {
        records.iter().map(|r| match r {
            Record::Compute(c) => Some(c.name),
            _ => None,
        }).collect()
    };
    // Newest first: the last entries, the root kept in file order.
    assert_eq!(names(&prepare::precreate::limited(records.clone(), Some(1))), [None, Some(3)]);
    assert_eq!(names(&prepare::precreate::limited(records.clone(), Some(2))), [None, Some(2), Some(3)]);
    assert_eq!(names(&prepare::precreate::limited(records.clone(), None)).len(), 4);
    assert_eq!(names(&prepare::precreate::limited(records, Some(0))), [None]);
}
