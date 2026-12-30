use windows::Win32::Graphics::Direct3D12::*;

use crate::pipeline::prepare::precreate::list::{self, Graphics, List};
use super::*;

fn state(bias: i32, clamp: f32, slope: f32) -> D3D12_RASTERIZER_DESC {
    D3D12_RASTERIZER_DESC { CullMode: D3D12_CULL_MODE_BACK, DepthBias: bias, DepthBiasClamp: clamp, SlopeScaledDepthBias: slope, ..Default::default() }
}

fn settled(mut rasterizer: D3D12_RASTERIZER_DESC, card: bool) -> (D3D12_RASTERIZER_DESC, D3D12_PIPELINE_STATE_FLAGS, Option<Bias>) {
    let mut flags = D3D12_PIPELINE_STATE_FLAG_NONE;
    let values = settle(&mut rasterizer, &mut flags, card);
    (rasterizer, flags, values)
}

#[test]
fn the_three_values_leave_the_state_and_go_to_the_object() {
    let (rasterizer, flags, values) = settled(state(1, 0.002, 1.5104), true);
    assert_eq!(rasterizer, state(0, 0.0, 0.0));
    assert_eq!(flags, D3D12_PIPELINE_STATE_FLAG_DYNAMIC_DEPTH_BIAS);
    assert_eq!(values, Some(Bias { bias: 1.0, clamp: 0.002, slope: 1.5104 }));
    // Each of the three alone is a bias; the rest of the state is not read.
    for only in [state(-3, 0.0, 0.0), state(0, 0.001, 0.0), state(0, 0.0, 0.2)] {
        let (rasterizer, flags, values) = settled(only, true);
        assert_eq!((rasterizer, flags), (state(0, 0.0, 0.0), D3D12_PIPELINE_STATE_FLAG_DYNAMIC_DEPTH_BIAS));
        assert_eq!(values.map(|v| (v.bias, v.clamp, v.slope)), Some((only.DepthBias as f32, only.DepthBiasClamp, only.SlopeScaledDepthBias)));
    }
}

#[test]
fn two_levels_of_one_shape_are_one_state() {
    let (low, low_flags, low_values) = settled(state(1, 0.002, 1.5104), true);
    let (ultra, ultra_flags, ultra_values) = settled(state(1, 0.00075, 0.5664), true);
    assert_eq!((low, low_flags), (ultra, ultra_flags));
    assert_ne!(low_values, ultra_values);
}

#[test]
fn a_pipeline_without_a_bias_and_a_card_without_the_word_keep_the_state() {
    let plain = state(0, 0.0, 0.0);
    assert_eq!(settled(plain, true), (plain, D3D12_PIPELINE_STATE_FLAG_NONE, None));
    let biased = state(1, 0.002, 1.5104);
    assert_eq!(settled(biased, false), (biased, D3D12_PIPELINE_STATE_FLAG_NONE, None));
    // An integer bias no float holds stays in the pipeline.
    let wide = state((1 << 24) + 1, 0.0, 0.0);
    assert_eq!(settled(wide, true), (wide, D3D12_PIPELINE_STATE_FLAG_NONE, None));
    // Settled once: a state that is the list's already is not asked again.
    let mut rasterizer = biased;
    let mut flags = D3D12_PIPELINE_STATE_FLAG_NONE;
    assert!(settle(&mut rasterizer, &mut flags, true).is_some());
    assert_eq!(settle(&mut rasterizer, &mut flags, true), None);
}

#[test]
fn what_the_list_was_told_is_compared_by_its_bits() {
    let zero = Bias { bias: 0.0, clamp: 0.0, slope: 1.0 };
    assert_ne!(zero, Bias { clamp: -0.0, ..zero });
    let nan = Bias { clamp: f32::NAN, ..zero };
    assert_eq!(nan, nan);
}

fn graphics(name: u8, rasterizer: D3D12_RASTERIZER_DESC) -> Record {
    let desc = D3D12_GRAPHICS_PIPELINE_STATE_DESC { RasterizerState: rasterizer, ..Default::default() };
    let base = crate::pipeline::prepare::precreate::graphics_fields(name.into(), 9, &desc, &Default::default()).unwrap();
    Record::Graphics(Box::new(Graphics { ps: Some([7; 32]), ..base }))
}

fn read(records: Vec<Record>) -> List {
    let places = vec![Default::default(); records.len()];
    list::host(List { records, places, ..List::default() })
}

fn stored() -> Vec<Record> {
    vec![
        graphics(1, state(1, 0.002, 1.5104)),
        graphics(2, state(1, 0.0015, 1.3896)),
        graphics(3, state(0, 0.0, 0.0)),
        graphics(4, state(1, 0.00075, 0.5664)),
    ]
}

#[test]
fn an_old_list_is_read_with_one_record_for_each_shape() {
    let list = with_card(true, || read(stored()));
    // The first record of the shape stays, the others are known as it; the
    // pipeline without a bias is untouched.
    let names: Vec<u128> = list.records.iter().map(Record::name).collect();
    assert_eq!(names, [1, 3]);
    assert_eq!((list.repeated, list.again.len()), (2, 2));
    let Record::Graphics(shape) = &list.records[0] else { panic!("a graphics record") };
    assert_eq!((shape.rasterizer, shape.flags), (state(0, 0.0, 0.0), D3D12_PIPELINE_STATE_FLAG_DYNAMIC_DEPTH_BIAS));
    // What a create of this card records for the shape is that record.
    let mut asked = state(1, 0.0024, 1.8125);
    let mut flags = D3D12_PIPELINE_STATE_FLAG_NONE;
    settle(&mut asked, &mut flags, true);
    let desc = D3D12_GRAPHICS_PIPELINE_STATE_DESC { RasterizerState: asked, Flags: flags, ..Default::default() };
    let own = crate::pipeline::prepare::precreate::graphics_fields(9, 9, &desc, &Default::default()).unwrap();
    let own = list::host(List {
        records: vec![Record::Graphics(Box::new(Graphics { ps: Some([7; 32]), ..own }))],
        places: vec![Default::default()],
        ..List::default()
    });
    assert_eq!(own.ids, list.ids[..1]);
}

#[test]
fn a_card_without_the_word_reads_the_list_as_it_is() {
    let list = with_card(false, || read(stored()));
    assert_eq!(list.records.len(), 4);
    assert_eq!(list.repeated, 0);
    let Record::Graphics(first) = &list.records[0] else { panic!("a graphics record") };
    assert_eq!((first.rasterizer, first.flags), (state(1, 0.002, 1.5104), D3D12_PIPELINE_STATE_FLAG_NONE));
}
