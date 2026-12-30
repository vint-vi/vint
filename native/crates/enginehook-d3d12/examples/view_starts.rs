//! Does this driver take raw buffer views that start 4, 8 or 12 bytes past a
//! multiple of 16? D3D12 does not promise it; vkd3d-proton on Mesa RADV passes
//! the exact start on, and a shorter form of our programs for RADV would rely
//! on it. Loads of 1 to 4 words, the size, reads past the end, stores and
//! atomics are compared with the processor's own answer.
//!
//! `ENGINEHOOK_CARD_TEST=view_starts` runs it on the card, which must be driven by
//! RADV. Without it, on the software adapter with the starts D3D12 allows,
//! which checks the check. No argument; one submission of single groups
//! without a loop, on buffers of a few KiB. Exit code 0: OK. What it prints is
//! also in `view_starts.txt` beside the program: Proton gives it a window of
//! its own, which closes with it.
#![cfg(windows)]
#![allow(unsafe_op_in_unsafe_fn, clippy::undocumented_unsafe_blocks, clippy::pedantic)]

use enginehook_contract::test_card;
use std::mem::{ManuallyDrop, transmute_copy};
use windows::Win32::Foundation::WAIT_OBJECT_0;
use windows::Win32::Graphics::Direct3D12::*;
use windows::Win32::Graphics::Dxgi::Common::{DXGI_FORMAT_R32_TYPELESS, DXGI_SAMPLE_DESC};
use windows::Win32::System::Threading::{CreateEventW, WaitForSingleObject};
use windows::core::{Interface, Result};

const READ: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/view_starts_read.dxil"));
const CHANGE: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/view_starts_change.dxil"));

/// Words of the buffer the views lie in, the first word of a view that starts
/// at 0, and the words of a view: its end is off 16 bytes too.
const WORDS: usize = 64;
const FIRST: usize = 16;
const VIEW: usize = 25;
const BYTES: u32 = VIEW as u32 * 4;
/// Bytes read at: inside, across the end, past it, and the last a console
/// address with a constant offset is moved to.
const INSIDE: [u32; 13] = [0, 4, 8, 12, 16, 28, 48, BYTES - 16, BYTES - 12, BYTES - 8, BYTES - 4, BYTES, 0xFFFF_FF80];
/// Loads here run past 2^32, where a compiler that splits them may come round
/// to the view's first words. Reported apart: the start of a view does not change it.
const TOP: [u32; 2] = [0xFFFF_FFF4, 0xFFFF_FFFC];
/// Words of one `read` in the result, and of one `change`.
const ROW: usize = 192;
/// `(at, at_quad, at_add, at_swap)` of the two rounds of stores: all inside,
/// then each across the end or past it.
const CHANGES: [[u32; 4]; 2] = [[0, 48, 72, 96], [BYTES - 32, BYTES, BYTES + 4, 0xFFFF_FF80]];
const WAIT_MS: u32 = 10_000;

const fn before(word: usize) -> u32 {
    0x5A00_0000 + word as u32
}

/// `n` words at byte `at` of a view, as D3D12 bounds them: each on its own.
fn load(view: &[u32], at: u32, n: u64) -> impl Iterator<Item = u32> + '_ {
    (0..n).map(move |k| view.get(((u64::from(at) + 4 * k) / 4) as usize).copied().unwrap_or(0))
}

/// The 19 words of `READS` in the shader.
fn reads(view: &[u32], at: u32) -> Vec<u32> {
    let whole = [(at / 8 * 8, 2), (at / 16 * 16, 4), (at / 12 * 12, 3)];
    (1..=4).map(|n| (at, n)).chain(whole).flat_map(|(at, n)| load(view, at, n)).collect()
}

const KINDS: [&str; 19] = [
    "Load", "Load2", "Load2", "Load3", "Load3", "Load3", "Load4", "Load4", "Load4", "Load4", "whole Load2", "whole Load2",
    "whole Load4", "whole Load4", "whole Load4", "whole Load4", "whole Load3", "whole Load3", "whole Load3",
];

/// What `read` leaves in its row.
fn read_row(view: &[u32], at: u32) -> Vec<u32> {
    let mut row: Vec<u32> = (0..4).flat_map(|lane| reads(view, at.wrapping_add(4 * lane)).repeat(2)).collect();
    row.extend(reads(view, at).repeat(2));
    row.extend([BYTES; 2]);
    row
}

fn read_name(at: usize) -> String {
    if at >= 190 {
        return format!("size of the {} view", ["read-only", "writable"][at - 190]);
    }
    let lane = if at < 152 { format!("lane {}", at / 38) } else { "one address".to_owned() };
    format!("{} of the {} view, {lane}", KINDS[at % 19], ["read-only", "writable"][at / 19 % 2])
}

/// What `change` makes of the buffer whose view starts at word `first`, and
/// the values its atomics answer (none past the end, where D3D12 says nothing).
fn changed(all: &mut [u32], first: usize, [at, quad, add, swap]: [u32; 4]) -> [Option<u32>; 2] {
    let view = &mut all[first..first + VIEW];
    let words = [0xA0, 0xB0, 0xB1, 0xC0, 0xC1, 0xC2, 0xD0, 0xD1, 0xD2, 0xD3];
    let stores = words.iter().enumerate().map(|(k, v)| (at / 4 + k as u32, *v));
    for (word, value) in stores.chain((0..4).map(|k| (quad / 16 * 4 + k, 0xF0 + k))) {
        if let Some(cell) = view.get_mut(word as usize) {
            *cell = value;
        }
    }
    [(add, 5), (swap, 0)].map(|(byte, plus)| {
        let cell = view.get_mut(byte as usize / 4)?;
        let was = *cell;
        *cell = if plus == 0 { 0xE0 } else { was + plus };
        Some(was)
    })
}

unsafe fn buffer(device: &ID3D12Device, words: usize, heap: D3D12_HEAP_TYPE, fill: Option<&[u32]>) -> Result<ID3D12Resource> {
    let gpu_only = heap == D3D12_HEAP_TYPE_DEFAULT;
    let state = match heap {
        D3D12_HEAP_TYPE_UPLOAD => D3D12_RESOURCE_STATE_GENERIC_READ,
        D3D12_HEAP_TYPE_READBACK => D3D12_RESOURCE_STATE_COPY_DEST,
        _ => D3D12_RESOURCE_STATE_COMMON,
    };
    let desc = D3D12_RESOURCE_DESC {
        Dimension: D3D12_RESOURCE_DIMENSION_BUFFER,
        Width: words as u64 * 4,
        Height: 1,
        DepthOrArraySize: 1,
        MipLevels: 1,
        SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
        Layout: D3D12_TEXTURE_LAYOUT_ROW_MAJOR,
        Flags: if gpu_only { D3D12_RESOURCE_FLAG_ALLOW_UNORDERED_ACCESS } else { D3D12_RESOURCE_FLAG_NONE },
        ..Default::default()
    };
    let mut made: Option<ID3D12Resource> = None;
    let props = D3D12_HEAP_PROPERTIES { Type: heap, ..Default::default() };
    device.CreateCommittedResource(&props, D3D12_HEAP_FLAG_NONE, &desc, state, None, &mut made)?;
    let made = made.expect("a buffer");
    if let Some(fill) = fill {
        let mut to = std::ptr::null_mut();
        made.Map(0, None, Some(&mut to))?;
        to.cast::<u32>().copy_from_nonoverlapping(fill.as_ptr(), fill.len());
        made.Unmap(0, None);
    }
    Ok(made)
}

unsafe fn barrier(list: &ID3D12GraphicsCommandList, of: &ID3D12Resource, change: Option<(D3D12_RESOURCE_STATES, D3D12_RESOURCE_STATES)>) {
    // Borrowed for the call: the pointer is copied without a reference.
    let resource: ManuallyDrop<Option<ID3D12Resource>> = transmute_copy(of);
    let (kind, what) = match change {
        Some((from, to)) => {
            let transition = D3D12_RESOURCE_TRANSITION_BARRIER {
                pResource: resource,
                Subresource: D3D12_RESOURCE_BARRIER_ALL_SUBRESOURCES,
                StateBefore: from,
                StateAfter: to,
            };
            (D3D12_RESOURCE_BARRIER_TYPE_TRANSITION, D3D12_RESOURCE_BARRIER_0 { Transition: ManuallyDrop::new(transition) })
        }
        None => {
            let uav = D3D12_RESOURCE_UAV_BARRIER { pResource: resource };
            (D3D12_RESOURCE_BARRIER_TYPE_UAV, D3D12_RESOURCE_BARRIER_0 { UAV: ManuallyDrop::new(uav) })
        }
    };
    list.ResourceBarrier(&[D3D12_RESOURCE_BARRIER { Type: kind, Flags: D3D12_RESOURCE_BARRIER_FLAG_NONE, Anonymous: what }]);
}

/// The answers of the device: the rows of every `read` and `change`, then the
/// buffer after each `change`.
unsafe fn ask(device: &ID3D12Device, starts: [usize; 4]) -> Result<Vec<u32>> {
    let all: Vec<u32> = (0..WORDS).map(before).collect();
    let points = INSIDE.len() + TOP.len();
    let rows = 4 * points * ROW;
    let total = rows + 4 * CHANGES.len() * (2 + WORDS);
    let source = buffer(device, WORDS, D3D12_HEAP_TYPE_UPLOAD, Some(&all))?;
    // One buffer to read, and one for each round of stores.
    let data = buffer(device, WORDS * 9, D3D12_HEAP_TYPE_DEFAULT, None)?;
    let result = buffer(device, total, D3D12_HEAP_TYPE_DEFAULT, None)?;
    let back = buffer(device, total, D3D12_HEAP_TYPE_READBACK, None)?;

    // Views are made in a heap of the processor's and copied, as the title's.
    let heap = |flags| {
        let desc = D3D12_DESCRIPTOR_HEAP_DESC { Type: D3D12_DESCRIPTOR_HEAP_TYPE_CBV_SRV_UAV, NumDescriptors: 16, Flags: flags, NodeMask: 0 };
        device.CreateDescriptorHeap::<ID3D12DescriptorHeap>(&desc)
    };
    let (made, seen) = (heap(D3D12_DESCRIPTOR_HEAP_FLAG_NONE)?, heap(D3D12_DESCRIPTOR_HEAP_FLAG_SHADER_VISIBLE)?);
    let step = device.GetDescriptorHandleIncrementSize(D3D12_DESCRIPTOR_HEAP_TYPE_CBV_SRV_UAV) as usize;
    let slot = |i: usize| D3D12_CPU_DESCRIPTOR_HANDLE { ptr: made.GetCPUDescriptorHandleForHeapStart().ptr + i * step };
    let writable = |i, first: usize| {
        let view = D3D12_BUFFER_UAV { FirstElement: first as u64, NumElements: VIEW as u32, Flags: D3D12_BUFFER_UAV_FLAG_RAW, ..Default::default() };
        let desc = D3D12_UNORDERED_ACCESS_VIEW_DESC {
            Format: DXGI_FORMAT_R32_TYPELESS,
            ViewDimension: D3D12_UAV_DIMENSION_BUFFER,
            Anonymous: D3D12_UNORDERED_ACCESS_VIEW_DESC_0 { Buffer: view },
        };
        device.CreateUnorderedAccessView(&data, None, Some(&desc), slot(i));
    };
    for (i, start) in starts.into_iter().enumerate() {
        let view = D3D12_BUFFER_SRV {
            FirstElement: (FIRST + start) as u64,
            NumElements: VIEW as u32,
            StructureByteStride: 0,
            Flags: D3D12_BUFFER_SRV_FLAG_RAW,
        };
        let desc = D3D12_SHADER_RESOURCE_VIEW_DESC {
            Format: DXGI_FORMAT_R32_TYPELESS,
            ViewDimension: D3D12_SRV_DIMENSION_BUFFER,
            Shader4ComponentMapping: D3D12_DEFAULT_SHADER_4_COMPONENT_MAPPING,
            Anonymous: D3D12_SHADER_RESOURCE_VIEW_DESC_0 { Buffer: view },
        };
        device.CreateShaderResourceView(&source, Some(&desc), slot(i));
        writable(4 + i, FIRST + start);
        for round in 0..2 {
            writable(8 + 2 * i + round, (1 + 2 * i + round) * WORDS + FIRST + start);
        }
    }
    device.CopyDescriptorsSimple(16, seen.GetCPUDescriptorHandleForHeapStart(), slot(0), D3D12_DESCRIPTOR_HEAP_TYPE_CBV_SRV_UAV);

    let root: ID3D12RootSignature = device.CreateRootSignature(0, READ)?;
    let pipeline = |code: &[u8]| {
        let desc = D3D12_COMPUTE_PIPELINE_STATE_DESC {
            pRootSignature: transmute_copy(&root),
            CS: D3D12_SHADER_BYTECODE { pShaderBytecode: code.as_ptr().cast(), BytecodeLength: code.len() },
            ..Default::default()
        };
        device.CreateComputePipelineState::<ID3D12PipelineState>(&desc)
    };
    let (read, change) = (pipeline(READ)?, pipeline(CHANGE)?);
    let queue: ID3D12CommandQueue =
        device.CreateCommandQueue(&D3D12_COMMAND_QUEUE_DESC { Type: D3D12_COMMAND_LIST_TYPE_DIRECT, ..Default::default() })?;
    let allocator: ID3D12CommandAllocator = device.CreateCommandAllocator(D3D12_COMMAND_LIST_TYPE_DIRECT)?;
    let list: ID3D12GraphicsCommandList = device.CreateCommandList(0, D3D12_COMMAND_LIST_TYPE_DIRECT, &allocator, &read)?;

    let (common, copied, copying, writing) =
        (D3D12_RESOURCE_STATE_COMMON, D3D12_RESOURCE_STATE_COPY_DEST, D3D12_RESOURCE_STATE_COPY_SOURCE, D3D12_RESOURCE_STATE_UNORDERED_ACCESS);
    barrier(&list, &data, Some((common, copied)));
    for copy in 0..9 {
        list.CopyBufferRegion(&data, copy * WORDS as u64 * 4, &source, 0, WORDS as u64 * 4);
    }
    barrier(&list, &data, Some((copied, writing)));
    barrier(&list, &result, Some((common, writing)));
    list.SetDescriptorHeaps(&[Some(seen.clone())]);
    list.SetComputeRootSignature(&root);
    list.SetComputeRootUnorderedAccessView(1, result.GetGPUVirtualAddress());
    let run = |constants: [u32; 8]| {
        list.SetComputeRoot32BitConstants(0, 8, constants.as_ptr().cast(), 0);
        list.Dispatch(1, 1, 1);
    };
    for i in 0..4 {
        for (k, at) in INSIDE.into_iter().chain(TOP).enumerate() {
            run([i, 4 + i, ((i as usize * points + k) * ROW) as u32, at, 0, 0, 0, 0]);
        }
    }
    list.SetPipelineState(&change);
    for i in 0..4 {
        for (round, [at, quad, add, swap]) in CHANGES.into_iter().enumerate() {
            let one = 2 * i as usize + round;
            let expected = before(FIRST + starts[i as usize] + swap as usize / 4);
            run([0, 8 + one as u32, (rows + 2 * one) as u32, at, quad, add, swap, expected]);
        }
    }
    barrier(&list, &result, None);
    barrier(&list, &result, Some((writing, copying)));
    barrier(&list, &data, Some((writing, copying)));
    let answers = rows + 4 * CHANGES.len() * 2;
    list.CopyBufferRegion(&back, 0, &result, 0, answers as u64 * 4);
    list.CopyBufferRegion(&back, answers as u64 * 4, &data, WORDS as u64 * 4, WORDS as u64 * 8 * 4);
    list.Close()?;

    let fence: ID3D12Fence = device.CreateFence(0, D3D12_FENCE_FLAG_NONE)?;
    let event = CreateEventW(None, false, false, None)?;
    queue.ExecuteCommandLists(&[Some(list.cast()?)]);
    queue.Signal(&fence, 1)?;
    fence.SetEventOnCompletion(1, event)?;
    let done = WaitForSingleObject(event, WAIT_MS) == WAIT_OBJECT_0;
    device.GetDeviceRemovedReason()?;
    if !done {
        say(&format!("view_starts: FAILED, the card did not answer in {} s", WAIT_MS / 1000));
        std::process::exit(1);
    }
    let mut from = std::ptr::null_mut();
    back.Map(0, None, Some(&mut from))?;
    let words = std::slice::from_raw_parts(from.cast::<u32>(), total).to_vec();
    back.Unmap(0, None);
    Ok(words)
}

/// Differences found, the first few in words.
#[derive(Default)]
struct Found {
    count: usize,
    lines: Vec<String>,
}

impl Found {
    fn compare(&mut self, got: u32, want: u32, what: impl FnOnce() -> String) {
        if got != want {
            self.count += 1;
            if self.lines.len() < 12 {
                self.lines.push(format!("  {}: {got:#x}, not {want:#x}", what()));
            }
        }
    }
}

/// Compares the device's answers with ours: `(the check itself, the loads
/// that run past 2^32)`.
fn judge(got: &[u32], starts: [usize; 4]) -> (Found, Found) {
    let (mut found, mut top) = (Found::default(), Found::default());
    let all: Vec<u32> = (0..WORDS).map(before).collect();
    let points: Vec<u32> = INSIDE.into_iter().chain(TOP).collect();
    for (i, start) in starts.into_iter().enumerate() {
        let view = &all[FIRST + start..][..VIEW];
        for (k, &at) in points.iter().enumerate() {
            let row = &got[(i * points.len() + k) * ROW..][..ROW];
            for (word, want) in read_row(view, at).into_iter().enumerate() {
                // Lanes past the first come round by their own address there.
                let into = if k < INSIDE.len() || want != 0 { &mut found } else { &mut top };
                into.compare(row[word], want, || format!("start {}, {} at byte {at:#x}", start * 4, read_name(word)));
            }
        }
    }
    let answers = &got[4 * points.len() * ROW..];
    let (answers, buffers) = answers.split_at(4 * CHANGES.len() * 2);
    for (one, buffer) in buffers.chunks_exact(WORDS).enumerate() {
        let (start, round) = (starts[one / 2], one % 2);
        let mut want = all.clone();
        let old = changed(&mut want, FIRST + start, CHANGES[round]);
        let name = format!("start {}, stores {}", start * 4, ["inside", "across the end"][round]);
        for (word, want) in want.into_iter().enumerate() {
            found.compare(buffer[word], want, || format!("{name}: word {} of the view", word as i64 - (FIRST + start) as i64));
        }
        for (k, want) in old.into_iter().enumerate().filter_map(|(k, w)| Some((k, w?))) {
            found.compare(answers[2 * one + k], want, || format!("{name}: the answer of {}", ["InterlockedAdd", "InterlockedCompareExchange"][k]));
        }
    }
    (found, top)
}

/// The file beside the program that holds what it says.
fn report() -> Option<std::path::PathBuf> {
    Some(std::env::current_exe().ok()?.with_extension("txt"))
}

/// One line on the console and in the report.
fn say(line: &str) {
    use std::io::Write;
    println!("{line}");
    let file = report().and_then(|path| std::fs::OpenOptions::new().create(true).append(true).open(path).ok());
    if let Some(mut file) = file {
        let _ = writeln!(file, "{line}");
    }
}

fn main() {
    if let Some(old) = report() {
        let _ = std::fs::remove_file(old);
    }
    std::panic::set_hook(Box::new(|why| say(&format!("view_starts: FAILED, {why}"))));
    say("view_starts: started");
    let on_card = test_card::granted();
    let open = if on_card { test_card::card() } else { test_card::warp() };
    let name = unsafe { open.adapter().GetDesc1() }.expect("the adapter's description").Description;
    let name = String::from_utf16_lossy(&name).trim_end_matches('\0').to_owned();
    // As `AdapterInfo::radv`: other drivers are not asked for what D3D12 forbids.
    if on_card && !name.contains("(RADV ") {
        say(&format!("view_starts: not run, {name} is not driven by RADV"));
        std::process::exit(2);
    }
    let starts = if on_card { [0, 1, 2, 3] } else { [0, 4, 8, 12] };
    let bytes = starts.map(|s| s * 4);
    let got = unsafe { ask(&open.device(), starts) }.unwrap_or_else(|e| {
        say(&format!("view_starts: FAILED on {name}: {e}"));
        std::process::exit(1);
    });
    let (found, top) = judge(&got, starts);
    for line in found.lines.iter().chain(&top.lines) {
        say(line);
    }
    let note = if top.count == 0 { "answer 0 as well" } else { "come round to the first words: no part of the check, but please report it" };
    say(&format!("view_starts: loads that run past 2^32 {note}"));
    if found.count == 0 {
        say(&format!("view_starts: OK on {name}, starts {bytes:?} bytes"));
    } else {
        say(&format!("view_starts: DIFFERENT on {name}, starts {bytes:?} bytes: {} words", found.count));
        std::process::exit(1);
    }
}
