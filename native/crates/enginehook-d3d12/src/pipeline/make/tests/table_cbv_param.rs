//! Device-free tests of the table constant views a derived root signature
//! appends.

use super::table_cbv_param::table_cbv_space;
use windows::Win32::Graphics::Direct3D::ID3DBlob;
use windows::Win32::Graphics::Direct3D12::{
    D3D12_DESCRIPTOR_RANGE1, D3D12_DESCRIPTOR_RANGE_FLAG_NONE, D3D12_DESCRIPTOR_RANGE_TYPE,
    D3D12_DESCRIPTOR_RANGE_TYPE_CBV, D3D12_DESCRIPTOR_RANGE_TYPE_SAMPLER, D3D12_DESCRIPTOR_RANGE_TYPE_SRV,
    D3D12_DESCRIPTOR_RANGE_TYPE_UAV,
    D3D12SerializeVersionedRootSignature, D3D12_ROOT_SIGNATURE_DESC1, D3D12_ROOT_SIGNATURE_FLAGS,
    D3D12_VERSIONED_ROOT_SIGNATURE_DESC, D3D12_VERSIONED_ROOT_SIGNATURE_DESC_0, D3D_ROOT_SIGNATURE_VERSION_1_1,
    D3D12_ROOT_CONSTANTS,
    D3D12_ROOT_DESCRIPTOR_TABLE1, D3D12_ROOT_PARAMETER1, D3D12_ROOT_PARAMETER1_0,
    D3D12_ROOT_PARAMETER_TYPE_32BIT_CONSTANTS, D3D12_ROOT_PARAMETER_TYPE_DESCRIPTOR_TABLE,
    D3D12_SHADER_VISIBILITY_ALL, D3D12_SHADER_VISIBILITY_PIXEL,
};

use super::root_layout::{unbound_shape, Binding, Class, RootLayout, ANY_STAGE};
use super::table_cbv_param::{append, cost, plan, TableCbvParams};

fn range(kind: D3D12_DESCRIPTOR_RANGE_TYPE) -> D3D12_DESCRIPTOR_RANGE1 {
    D3D12_DESCRIPTOR_RANGE1 {
        RangeType: kind,
        NumDescriptors: 4,
        BaseShaderRegister: 0,
        RegisterSpace: 0,
        Flags: D3D12_DESCRIPTOR_RANGE_FLAG_NONE,
        OffsetInDescriptorsFromTableStart: 0,
    }
}

fn table(ranges: &[D3D12_DESCRIPTOR_RANGE1]) -> D3D12_ROOT_PARAMETER1 {
    D3D12_ROOT_PARAMETER1 {
        ParameterType: D3D12_ROOT_PARAMETER_TYPE_DESCRIPTOR_TABLE,
        Anonymous: D3D12_ROOT_PARAMETER1_0 {
            DescriptorTable: D3D12_ROOT_DESCRIPTOR_TABLE1 { NumDescriptorRanges: ranges.len() as u32, pDescriptorRanges: ranges.as_ptr() },
        },
        ShaderVisibility: D3D12_SHADER_VISIBILITY_PIXEL,
    }
}

fn constants(words: u32) -> D3D12_ROOT_PARAMETER1 {
    D3D12_ROOT_PARAMETER1 {
        ParameterType: D3D12_ROOT_PARAMETER_TYPE_32BIT_CONSTANTS,
        Anonymous: D3D12_ROOT_PARAMETER1_0 {
            Constants: D3D12_ROOT_CONSTANTS { ShaderRegister: 0, RegisterSpace: 2, Num32BitValues: words },
        },
        ShaderVisibility: D3D12_SHADER_VISIBILITY_ALL,
    }
}

#[test]
fn every_view_table_gets_one_table_of_unbounded_views_in_its_space() {
    let srv = [range(D3D12_DESCRIPTOR_RANGE_TYPE_SRV)];
    let mixed = [range(D3D12_DESCRIPTOR_RANGE_TYPE_SRV), range(D3D12_DESCRIPTOR_RANGE_TYPE_CBV)];
    let samplers = [range(D3D12_DESCRIPTOR_RANGE_TYPE_SAMPLER)];
    let title = [table(&srv), constants(2), table(&mixed), table(&samplers)];
    // The host parameters as derive leaves them: tables are one word each.
    let mut params = vec![constants(1), constants(2), constants(1), constants(1)];
    let ranges = plan(&title, &params);
    assert_eq!(ranges.len(), 2, "both view tables, with or without a CBV range; no sampler table");
    let map = append(&title, &mut params, &ranges);
    assert_eq!(map.of(0), Some(4), "an SRV-only table carries the CBV views the engine put in it");
    assert_eq!(map.of(1), None);
    assert_eq!(map.of(2), Some(5));
    assert_eq!(map.of(3), None, "a CBV range cannot point into the sampler heap");
    for (host, title_index) in [(4, 0u8), (5, 2)] {
        let added = &params[host];
        assert_eq!(added.ParameterType, D3D12_ROOT_PARAMETER_TYPE_DESCRIPTOR_TABLE);
        assert_eq!(added.ShaderVisibility, D3D12_SHADER_VISIBILITY_PIXEL, "the title table's visibility");
        // SAFETY: the table arm, pointing into `ranges`.
        let ranges = unsafe {
            let table = added.Anonymous.DescriptorTable;
            std::slice::from_raw_parts(table.pDescriptorRanges, table.NumDescriptorRanges as usize)
        };
        let classes = [D3D12_DESCRIPTOR_RANGE_TYPE_CBV, D3D12_DESCRIPTOR_RANGE_TYPE_SRV, D3D12_DESCRIPTOR_RANGE_TYPE_UAV];
        assert!(ranges.iter().map(|r| r.RangeType).eq(classes), "one range for each class of view");
        for r in ranges {
            assert_eq!((r.NumDescriptors, r.BaseShaderRegister, r.RegisterSpace), (u32::MAX, 0, table_cbv_space(title_index)));
            assert_eq!(r.OffsetInDescriptorsFromTableStart, 0, "entry `e` is descriptor `e` of the title's table");
        }
    }
    assert_eq!(cost(&params), 1 + 2 + 1 + 1 + 2);
}

#[test]
fn a_signature_without_room_gets_none() {
    let cbv = [range(D3D12_DESCRIPTOR_RANGE_TYPE_CBV)];
    let title = [table(&cbv)];
    // 62 + the table word: one DWORD left, kept for the quad mask.
    let params = vec![constants(1), constants(62)];
    assert!(plan(&title, &params).is_empty());
    let room = vec![constants(1), constants(61)];
    assert_eq!(plan(&title, &room).len(), 1);
    assert_eq!(TableCbvParams::EMPTY.of(0), None);
    assert_eq!(TableCbvParams::EMPTY.of(500), None);
}

/// The AMD extension table, in the flavour that has one: a parameter of one
/// DWORD before the appended tables.
const EXTENSION: u32 = cfg!(feature = "amd") as u32;

/// The finished host signature (derive, then the quad mask) of `title`.
fn host_layout(title: &[D3D12_ROOT_PARAMETER1]) -> (RootLayout, TableCbvParams) {
    let blob = serialize(title);
    let (derived, _, tables) = super::super::derive_root_signature(&blob).expect("derived");
    let (host, _) = super::super::append_mask_param(&derived).expect("mask");
    (RootLayout::from_blob(&host).expect("layout"), tables)
}

fn serialize(parameters: &[D3D12_ROOT_PARAMETER1]) -> Vec<u8> {
    let desc = D3D12_VERSIONED_ROOT_SIGNATURE_DESC {
        Version: D3D_ROOT_SIGNATURE_VERSION_1_1,
        Anonymous: D3D12_VERSIONED_ROOT_SIGNATURE_DESC_0 {
            Desc_1_1: D3D12_ROOT_SIGNATURE_DESC1 {
                NumParameters: parameters.len() as u32,
                pParameters: parameters.as_ptr(),
                NumStaticSamplers: 0,
                pStaticSamplers: std::ptr::null(),
                Flags: D3D12_ROOT_SIGNATURE_FLAGS(0),
            },
        },
    };
    let mut blob: Option<ID3DBlob> = None;
    // SAFETY: the description and its arrays live for the call.
    unsafe { D3D12SerializeVersionedRootSignature(&desc, &mut blob, None) }.expect("serialize");
    let blob = blob.expect("blob");
    // SAFETY: the blob's buffer of its own size.
    unsafe { std::slice::from_raw_parts(blob.GetBufferPointer().cast::<u8>(), blob.GetBufferSize()) }.to_vec()
}

/// The first boot refusal (`9ce85457...`, compute): title table 0 declares a
/// CBV range, table 1 only SRV ranges, and the stage reads entry 8 of table
/// 1 as a constant view (`b8` in space `0x101`). Before, only table 0 got an
/// appended table and the stage was refused as `table-cbv-root-signature-full`
/// in a 6-DWORD signature; now both tables carry their constant views.
#[test]
fn a_constant_view_of_an_srv_only_table_is_carried() {
    let cbv = [range(D3D12_DESCRIPTOR_RANGE_TYPE_CBV)];
    let srv = [range(D3D12_DESCRIPTOR_RANGE_TYPE_SRV)];
    let title = [table(&cbv), table(&srv)];
    let (layout, tables) = host_layout(&title);
    let read = Binding { class: Class::Cbv, space: table_cbv_space(1), register: 8 };
    assert!(layout.covers(read, ANY_STAGE));
    assert!(layout.covers(Binding { space: table_cbv_space(0), ..read }, ANY_STAGE));
    // The serialized signature carries its read-only and written views too.
    assert!(layout.covers(Binding { class: Class::Srv, ..read }, ANY_STAGE));
    assert!(layout.covers(Binding { class: Class::Uav, ..read }, ANY_STAGE));
    assert_eq!((tables.of(0), tables.of(1)), (Some(3 + EXTENSION), Some(4 + EXTENSION)), "after the table words, the view words and the AMD extension table");
    // Two table words, the view words, the AMD extension table, two
    // appended tables, the quad mask.
    assert_eq!(layout.dwords, 1 + 1 + 2 + EXTENSION + 1 + 1 + 1);
}

#[test]
fn an_uncarried_table_constant_view_is_named_for_its_cause() {
    let cbv = [range(D3D12_DESCRIPTOR_RANGE_TYPE_CBV)];
    let samplers = [range(D3D12_DESCRIPTOR_RANGE_TYPE_SAMPLER)];
    let read = |param| Binding { class: Class::Cbv, space: table_cbv_space(param), register: 8 };
    // Room left: a sampler table or a constants parameter cannot carry one.
    let (layout, _) = host_layout(&[table(&cbv), table(&samplers), constants(4)]);
    assert!(!layout.covers(read(1), ANY_STAGE));
    assert_eq!(unbound_shape(read(1), &layout), "table-cbv-param-not-a-view-table");
    assert_eq!(unbound_shape(read(2), &layout), "table-cbv-param-not-a-view-table");
    assert_eq!(unbound_shape(read(7), &layout), "table-cbv-param-not-a-view-table");
    // No DWORD left: 57 (58 without the extension table) + 2 table words + 2 view words + the AMD extension
    // table = 62, one DWORD for the first table's constant views, the last
    // for the quad mask.
    let other = [D3D12_DESCRIPTOR_RANGE1 { RegisterSpace: 1, ..cbv[0] }];
    let (full, tables) = host_layout(&[constants(58 - EXTENSION), table(&cbv), table(&other)]);
    assert_eq!(full.dwords, 64);
    assert_eq!((tables.of(1), tables.of(2)), (Some(4 + EXTENSION), None));
    assert!(full.covers(read(1), ANY_STAGE));
    assert_eq!(unbound_shape(read(2), &full), "table-cbv-root-signature-full");
    assert_eq!(unbound_shape(Binding { class: Class::Srv, ..read(2) }, &full), "table-cbv-root-signature-full");
    assert_eq!(unbound_shape(read(0), &full), "table-cbv-param-not-a-view-table", "a constants parameter, even when full");
}
