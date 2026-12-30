//! Tests only: how the test process fails, and what the software device does
//! without any of our recording code.
//!
//! A crash in a test must end the process with its exit code and nothing else:
//! no error window on the screen of whoever uses the machine. That is asked for
//! before the first test runs, for this test binary only, and twice: the error
//! mode ends the process without a report, but Windows writes it too. Making a
//! device reads the version of a file, which sets the mode of the whole process
//! without our bit and then sets back what it found; two such reads at once can
//! leave it so. The flag of the error reports is nobody else's, and stays.

pub(crate) mod compiler;

use windows::Win32::Graphics::Direct3D12::*;
use windows::Win32::Graphics::Dxgi::Common::{DXGI_FORMAT_R8G8B8A8_UNORM, DXGI_SAMPLE_DESC};

const SEM_FAILCRITICALERRORS: u32 = 0x1;
const SEM_NOGPFAULTERRORBOX: u32 = 0x2;
const QUIET: u32 = SEM_FAILCRITICALERRORS | SEM_NOGPFAULTERRORBOX;

/// WER_FAULT_REPORTING_NO_UI.
const NO_REPORT_WINDOW: u32 = 0x20;

#[link(name = "kernel32")]
unsafe extern "system" {
    fn SetErrorMode(mode: u32) -> u32;
    fn GetErrorMode() -> u32;
    fn GetCurrentProcess() -> isize;
    fn WerSetFlags(flags: u32) -> i32;
    fn WerGetFlags(process: isize, flags: *mut u32) -> i32;
}

extern "C" fn no_error_window() {
    // SAFETY: sets flags of this process; called by the C runtime at start.
    unsafe {
        SetErrorMode(GetErrorMode() | QUIET);
        WerSetFlags(NO_REPORT_WINDOW);
    }
}

/// The C runtime calls every pointer of this section before `main`.
#[used]
#[unsafe(link_section = ".CRT$XCU")]
static AT_START: extern "C" fn() = no_error_window;

#[test]
fn a_crash_of_this_process_opens_no_window() {
    let mut flags = 0;
    // SAFETY: reads the flags of this process into our own variable.
    assert_eq!(unsafe { WerGetFlags(GetCurrentProcess(), &mut flags) }, 0);
    assert_eq!(flags & NO_REPORT_WINDOW, NO_REPORT_WINDOW);
}

const SIZE: u32 = 8;

/// Plain D3D12, none of this crate's lists or pipelines: `rounds` times, four
/// pipelines with the pixel programs of the mesh-limit tests, a list that draws
/// with each, executed on a queue of this thread's own. `one` serialises the
/// executes of all threads.
fn plain_draws(device: &ID3D12Device, rounds: u32, one: Option<&std::sync::Mutex<()>>) {
    let compile = |src: &str, entry, target| {
        crate::test_process::compiler::compile_hlsl(src, "plain-draws", entry, target, "compiler", "compile").expect("compiled")
    };
    let vs = compile(
        "[RootSignature(\"\")] float4 main(uint i : SV_VertexID) : SV_Position { return float4(i == 1 ? 3 : -1, i == 2 ? -3 : 1, 0.5, 1); }",
        "main",
        "vs_5_1",
    );
    let pixels = [1, 2, 3, 4].map(|v| {
        compile(&format!("float4 main(float4 p : SV_Position) : SV_Target {{ return float4({v}.0 / 255, 0, 0, 1); }}"), "main", "ps_5_1")
    });
    let code = |b: &[u8]| D3D12_SHADER_BYTECODE { pShaderBytecode: b.as_ptr().cast(), BytecodeLength: b.len() };
    // SAFETY: a live device, complete descriptions, and objects that outlive the
    // fence wait of the list that names them.
    unsafe {
        let root: ID3D12RootSignature = device.CreateRootSignature(0, &vs).expect("a root signature");
        let queue: ID3D12CommandQueue = device.CreateCommandQueue(&D3D12_COMMAND_QUEUE_DESC::default()).expect("a queue");
        let fence: ID3D12Fence = device.CreateFence(0, D3D12_FENCE_FLAG_NONE).expect("a fence");
        let heap: ID3D12DescriptorHeap = device
            .CreateDescriptorHeap(&D3D12_DESCRIPTOR_HEAP_DESC { Type: D3D12_DESCRIPTOR_HEAP_TYPE_RTV, NumDescriptors: 1, ..Default::default() })
            .expect("a heap");
        let rtv = heap.GetCPUDescriptorHandleForHeapStart();
        for round in 1..=u64::from(rounds) {
            let made = pixels.each_ref().map(|ps| {
                let mut desc = D3D12_GRAPHICS_PIPELINE_STATE_DESC {
                    pRootSignature: std::mem::transmute_copy(&root),
                    VS: code(&vs),
                    PS: code(ps),
                    SampleMask: u32::MAX,
                    RasterizerState: D3D12_RASTERIZER_DESC {
                        FillMode: D3D12_FILL_MODE_SOLID,
                        CullMode: D3D12_CULL_MODE_NONE,
                        DepthClipEnable: true.into(),
                        ..Default::default()
                    },
                    PrimitiveTopologyType: D3D12_PRIMITIVE_TOPOLOGY_TYPE_TRIANGLE,
                    NumRenderTargets: 1,
                    SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
                    ..Default::default()
                };
                desc.RTVFormats[0] = DXGI_FORMAT_R8G8B8A8_UNORM;
                desc.BlendState.RenderTarget[0].RenderTargetWriteMask = 0xF;
                device.CreateGraphicsPipelineState::<ID3D12PipelineState>(&desc).expect("a pipeline")
            });
            let target = crate::console::list::tests_quad_mask::texture(device);
            device.CreateRenderTargetView(&target, None, rtv);
            let allocator: ID3D12CommandAllocator = device.CreateCommandAllocator(D3D12_COMMAND_LIST_TYPE_DIRECT).expect("an allocator");
            let list: ID3D12GraphicsCommandList =
                device.CreateCommandList(0, D3D12_COMMAND_LIST_TYPE_DIRECT, &allocator, None).expect("a list");
            list.SetGraphicsRootSignature(&root);
            list.OMSetRenderTargets(1, Some(&rtv), false, None);
            list.RSSetViewports(&[D3D12_VIEWPORT { Width: SIZE as f32, Height: SIZE as f32, MaxDepth: 1.0, ..Default::default() }]);
            list.RSSetScissorRects(&[windows::Win32::Foundation::RECT { left: 0, top: 0, right: SIZE as i32, bottom: SIZE as i32 }]);
            list.IASetPrimitiveTopology(windows::Win32::Graphics::Direct3D::D3D_PRIMITIVE_TOPOLOGY_TRIANGLELIST);
            for pso in &made {
                list.SetPipelineState(pso);
                list.DrawInstanced(3, 1, 0, 0);
            }
            list.Close().expect("closed");
            {
                let _one = one.map(|one| one.lock().unwrap());
                queue.ExecuteCommandLists(&[Some(windows::core::Interface::cast(&list).expect("a list"))]);
                queue.Signal(&fence, round).expect("signal");
                while fence.GetCompletedValue() < round {
                    std::thread::yield_now();
                }
            }
        }
    }
}

fn on_threads(count: u32, one: Option<&std::sync::Mutex<()>>) {
    let device = crate::texture::gpu_detile::tests::warp_device();
    std::thread::scope(|scope| {
        for _ in 0..count {
            scope.spawn(|| plain_draws(&device, 100, one));
        }
    });
    crate::texture::gpu_detile::tests::print_debug_messages(&device);
}

#[test]
#[ignore = "a probe of the software device: may end the process inside d3d10warp"]
fn plain_draws_on_one_queue() {
    on_threads(1, None);
}

#[test]
#[ignore = "a probe of the software device: may end the process inside d3d10warp"]
fn plain_draws_on_two_queues_at_once() {
    on_threads(2, None);
}

#[test]
#[ignore = "a probe of the software device: may end the process inside d3d10warp"]
fn plain_draws_on_two_queues_in_turn() {
    on_threads(2, Some(&std::sync::Mutex::new(())));
}
