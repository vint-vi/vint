//! `RSSetShadingRate` on a live list, on the software device only: what the
//! native list holds after each call, where our own list handling puts the rate
//! back, the refusals, and coarse draws read back.

use windows::Win32::Graphics::Direct3D12::{
    ID3D12Device, D3D12_DESCRIPTOR_HEAP_DESC, D3D12_DESCRIPTOR_HEAP_TYPE_RTV, ID3D12DescriptorHeap, D3D12_VIEWPORT,
};

use super::tests::{as_this, drop_proven, live_list};
use super::tests_quad_mask::{SIZE, draw_with, native_of, read_back, sample_mask, slot, texture};
use super::*;
use crate::pipeline::variant::masked_tests::{masked_parts, plan};
use crate::pipeline::{Pipeline, ShaderBytecode, ShaderContainer, ShaderStage};

type Rate = extern "system" fn(This, u32, *const [u32; 2]);

const R2X2: u32 = 0x5;
const R2X1: u32 = 0x4;
const R1X2: u32 = 0x1;

/// A quad mask that leaves pixel (1, 0) of each quad out.
const PARTIAL_MASK: u64 = 0xffff_ffff_0000_ffff;

fn set_rate(this: This, rate: u32) {
    // The flush always hands two combiners.
    let set: Rate = slot(console_slot::RS_SET_SHADING_RATE);
    set(this, rate, &[0, 0]);
}

fn device() -> ID3D12Device {
    crate::texture::gpu_detile::tests::warp_device()
}

#[test]
fn the_software_device_has_the_rates_the_title_uses() {
    assert!(crate::device::shades_at_rates(&device()), "the tests below prove nothing without them");
}

#[test]
fn a_rate_reaches_the_native_list_and_is_no_work_of_the_list() {
    let device = device();
    let (list, _allocator) = live_list(&device);
    let (this, console) = (as_this(list), unsafe { &*list });
    assert_eq!(console.rate.words(), (0, 0), "a list starts at 1x1");
    for rate in [R2X2, R2X2, R2X1, R1X2, 0] {
        set_rate(this, rate);
        assert_eq!(console.rate.words(), (rate, rate));
        assert_eq!(console.rate.coarse(), rate != 0);
    }
    assert!(!console.part_has_commands(0), "bind state leaves an empty list empty");
    set_rate(this, R2X2);
    super::binds::clear_state(this, std::ptr::null());
    assert_eq!(console.rate.words(), (0, 0), "the host clear is a clear of the rate");
    assert!(!console.faulted());
    unsafe { &mut *list }.close_native().expect("the recorded list closes");
    drop_proven(list);
}

#[test]
fn a_partial_quad_mask_is_drawn_at_1x1_and_the_titles_rate_comes_back() {
    let device = device();
    let (list, _allocator) = live_list(&device);
    let (this, console) = (as_this(list), unsafe { &*list });
    set_rate(this, R2X2);
    assert_eq!(sample_mask(this, PARTIAL_MASK), S_OK);
    assert_eq!(console.rate.words(), (R2X2, 0));
    // The flush sends the rate before the mask: a change under the last draw's
    // mask waits for the full one.
    set_rate(this, R2X1);
    assert_eq!(console.rate.words(), (R2X1, 0));
    assert_eq!(sample_mask(this, u64::MAX), S_OK);
    assert_eq!(console.rate.words(), (R2X1, R2X1));
    assert_eq!(sample_mask(this, PARTIAL_MASK), S_OK);
    set_rate(this, 0);
    assert_eq!(sample_mask(this, u64::MAX), S_OK);
    assert_eq!(console.rate.words(), (0, 0));
    unsafe { &mut *list }.close_native().expect("the recorded list closes");
    drop_proven(list);
}

#[test]
fn a_cut_puts_the_rate_on_the_next_native_list() {
    let device = device();
    let (list, _allocator) = live_list(&device);
    let (this, console) = (as_this(list), unsafe { &mut *list });
    set_rate(this, R2X2);
    console.cut().expect("the cut");
    assert_eq!(console.part_count(), 2);
    assert_eq!(console.rate.words(), (R2X2, R2X2));
    assert_eq!(sample_mask(this, PARTIAL_MASK), S_OK);
    console.cut().expect("a cut under a partial mask");
    assert_eq!(console.rate.words(), (R2X2, 0));
    console.close_native().expect("the recorded list closes");
    drop_proven(list);
}

#[test]
fn the_draws_counted_are_those_of_the_coarse_stretches() {
    let device = device();
    let (list, _allocator) = live_list(&device);
    let (this, console) = (as_this(list), unsafe { &*list });
    let draw = |n: u32| (0..n).for_each(|_| assert!(super::recording::count_draw(this)));
    let taken = || console.rate.take_draws(console.draws.load(Ordering::Relaxed));
    draw(3);
    assert_eq!(taken(), 0, "1x1");
    set_rate(this, R2X2);
    assert_eq!(taken(), 0, "the draws before the rate are not coarse");
    draw(2);
    assert_eq!(taken(), 2);
    assert_eq!(taken(), 0, "counted once");
    assert_eq!(sample_mask(this, PARTIAL_MASK), S_OK);
    draw(4);
    assert_eq!(taken(), 0, "a masked draw is shaded at 1x1");
    assert_eq!(sample_mask(this, u64::MAX), S_OK);
    draw(1);
    assert_eq!(taken(), 1, "the rate is back");
    unsafe { &mut *list }.close_native().expect("the recorded list closes");
    drop_proven(list);
}

/// The plain `telemetry` build counts them, not only `telemetry-full`: a zero
/// there means that no draw was coarse.
#[cfg(feature = "telemetry")]
#[test]
fn a_measuring_build_counts_every_end_of_a_coarse_stretch() {
    use super::shading_rate::{RATE_DRAWS, RATE_SETS};
    let ends: [fn(This, &mut ConsoleList); 4] = [
        |this, _| set_rate(this, 0),
        |_, console| console.cut().expect("the cut"),
        |this, _| super::binds::clear_state(this, std::ptr::null()),
        |_, _| (),
    ];
    let device = device();
    for end in ends {
        let (list, _allocator) = live_list(&device);
        let this = as_this(list);
        let (sets, draws) = (RATE_SETS.totals().events, RATE_DRAWS.totals().units);
        set_rate(this, R2X2);
        (0..5).for_each(|_| assert!(super::recording::count_draw(this)));
        end(this, unsafe { &mut *list });
        unsafe { &mut *list }.close_native().expect("the recorded list closes");
        // Other tests may add to the same totals.
        assert!(RATE_SETS.totals().events > sets);
        assert!(RATE_DRAWS.totals().units >= draws + 5);
        drop_proven(list);
    }
}

#[test]
fn a_device_without_the_rate_refuses_it_by_name_and_takes_1x1() {
    use super::shading_rate::asked;
    // The refusal itself ends the process: its decision is what is tested.
    assert_eq!(asked(0, 0, Some([0, 0])), Ok(0), "1x1 is what every device does");
    assert_eq!(asked(0, R2X2, Some([0, 0])), Err("shading-rate-unsupported"));
    assert_eq!(asked(CAP_VRS_TIER1, R2X2, Some([0, 0])), Ok(R2X2));
    assert_eq!(asked(CAP_VRS_TIER1, 0xA, None), Err("shading-rate-unsupported"), "4x4 is an optional rate");
    assert_eq!(asked(CAP_VRS_TIER1, 0, Some([1, 0])), Err("shading-rate-unsupported"), "combiners need tier 2");
    assert_eq!(asked(CAP_VRS_TIER1 | CAP_VRS_TIER2, R2X1, Some([1, 2])), Ok(0x2_0104));
    assert_eq!(asked(u8::MAX, 0x2, None), Err("shading-rate-value"));
    let device = device();
    let (list, _allocator) = live_list(&device);
    unsafe { &mut *list }.caps = 0;
    set_rate(as_this(list), 0);
    assert!(!unsafe { &*list }.faulted());
    unsafe { &mut *list }.close_native().expect("the recorded list closes");
    drop_proven(list);
}

/// One full-screen triangle whose pixel program writes its own position, drawn
/// after `calls`; the position of each pixel, in half pixels.
fn positions(device: &ID3D12Device, calls: impl FnOnce(This, *mut ConsoleList)) -> Vec<(u8, u8)> {
    let (root, _, vs, _, _) = masked_parts(device);
    let source = "float4 main(float4 p : SV_Position) : SV_Target { return float4(p.x * 2 / 255, p.y * 2 / 255, 0, 1); }";
    let ps = crate::test_process::compiler::compile_hlsl(source, "position", "main", "ps_5_1", "compiler", "compile").expect("compiled");
    let stages = [
        ShaderBytecode { stage: ShaderStage::Vertex, bytes: &vs, container: ShaderContainer::HostDxil },
        ShaderBytecode { stage: ShaderStage::Pixel, bytes: &ps, container: ShaderContainer::HostDxil },
    ];
    let pipeline = Pipeline::create_graphics(device, &plan(&root, &stages, 1)).expect("a pipeline");
    let target = texture(device);
    let heap_desc = D3D12_DESCRIPTOR_HEAP_DESC { Type: D3D12_DESCRIPTOR_HEAP_TYPE_RTV, NumDescriptors: 1, ..Default::default() };
    let heap: ID3D12DescriptorHeap = unsafe { device.CreateDescriptorHeap(&heap_desc) }.expect("a heap");
    let rtv = unsafe { heap.GetCPUDescriptorHandleForHeapStart() };
    let (list, _allocator) = live_list(device);
    unsafe {
        device.CreateRenderTargetView(&target, None, rtv);
        calls(as_this(list), list);
        // After `calls`: a cut leaves the first native list behind.
        let native = native_of(list);
        native.SetGraphicsRootSignature(root.raw());
        native.SetPipelineState(pipeline.raw());
        native.OMSetRenderTargets(1, Some(&rtv), false, None);
        native.RSSetViewports(&[D3D12_VIEWPORT { Width: SIZE as f32, Height: SIZE as f32, MaxDepth: 1.0, ..Default::default() }]);
        native.RSSetScissorRects(&[windows::Win32::Foundation::RECT { left: 0, top: 0, right: SIZE as i32, bottom: SIZE as i32 }]);
        native.IASetPrimitiveTopology(windows::Win32::Graphics::Direct3D::D3D_PRIMITIVE_TOPOLOGY_TRIANGLELIST);
        native.DrawInstanced(3, 1, 0, 0);
    }
    assert!(!unsafe { &*list }.faulted());
    let pixels = read_back(device, list, &target).iter().map(|p| (p[0], p[1])).collect();
    drop_proven(list);
    pixels
}

/// The position each pixel sees when `w` by `h` pixels are shaded at once: the
/// middle of the group.
fn middles(w: u32, h: u32) -> Vec<(u8, u8)> {
    let middle = |at: u32, size: u32| (at / size * size * 2 + size) as u8;
    (0..SIZE * SIZE).map(|n| (middle(n % SIZE, w), middle(n / SIZE, h))).collect()
}

#[test]
fn a_coarse_draw_shades_its_pixels_together() {
    let device = device();
    assert_eq!(positions(&device, |_, _| ()), middles(1, 1));
    // `D3D12_SHADING_RATE_XxY`: X pixels wide, Y high.
    for (rate, w, h) in [(0, 1, 1), (R2X2, 2, 2), (R2X1, 2, 1), (R1X2, 1, 2)] {
        assert_eq!(positions(&device, |this, _| set_rate(this, rate)), middles(w, h), "rate {rate:#x}");
    }
    assert_eq!(
        positions(&device, |this, _| {
            set_rate(this, R2X2);
            set_rate(this, 0);
        }),
        middles(1, 1),
        "set back"
    );
    // The next native list of the recording draws at the rate too.
    assert_eq!(
        positions(&device, |this, list| {
            set_rate(this, R2X2);
            unsafe { &mut *list }.cut().expect("the cut");
        }),
        middles(2, 2)
    );
}

#[test]
fn a_masked_draw_keeps_its_pixels_under_a_coarse_rate() {
    let drawn = |rate| {
        draw_with(|this, bind| {
            set_rate(this, rate);
            assert_eq!(sample_mask(this, u64::MAX), S_OK);
            bind(this);
            assert_eq!(sample_mask(this, PARTIAL_MASK), S_OK);
        })
    };
    let fine = drawn(0);
    assert!(fine.iter().any(|&on| on) && fine.iter().any(|&on| !on));
    assert_eq!(drawn(R2X2), fine);
}
