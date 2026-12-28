//! Offscreen replay for the packed light basis used by the three tiled
//! material programs. No title files or fixed hardware wave size required.
use crate::{
    host::{self, Host, transition},
    hostmem::Pool,
};
use anyhow::{Context, Result, ensure};
use windows::Win32::Graphics::{Direct3D12::*, Dxgi::Common::*};

use super::light_records::{CODE, signature};
const CONTROL: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/light_records_reference.dxil"));
const SHARED: u32 = 606_783;
const STRIDE: usize = 512 / 4;
const OUT: usize = 48 / 4;
const PREFIX: usize = 8;
const GUARD: u32 = 0xdead_beef;

#[derive(Debug, Clone, Copy)]
struct Case {
    count: usize,
    slot: u32,
    bias: u32,
}

fn cases() -> impl Iterator<Item = Case> {
    [
        (0, 1, 0),
        (1, 3, 0),
        (63, 1, 4),
        (64, 2, 12),
        (65, SHARED, 32),
        (257, 5, 8),
        (1025, 3, 16),
        // Only the synthetic replay uses a bias that is too large to be
        // valid in the live path. +20 caps, +24 and later carry separately.
        (9, 2, 0xffff_ffe8),
    ]
    .into_iter()
    .map(|(count, slot, bias)| Case { count, slot, bias })
}

fn pack(x: u16, y: u16) -> u32 {
    u32::from(x) | (u32::from(y) << 16)
}

fn input(case: Case) -> Vec<u32> {
    let start = if case.bias > 0x7fff_ffc0 {
        0
    } else {
        case.bias as usize / 4
    };
    let mut data = vec![0x7654_3210; start + STRIDE * case.count.max(1)];
    for (i, row) in data[start..].chunks_exact_mut(STRIDE).enumerate() {
        let mut seed = (i as u32).wrapping_mul(0x9e37_79b9);
        let mut next = || {
            seed ^= seed << 13;
            seed ^= seed >> 17;
            seed ^= seed << 5;
            // Keep random halves finite. The hand-picked rows cover Inf
            // and NaN, signed zeros, denormals and cancellation.
            (seed as u16) & 0xfbff
        };
        let (b, a, pair) = match i {
            0 => ([0, 0x3c00, 0], [0, 0, 0x3c00], [0x8000, 0x3c00]),
            1 => ([0x8000, 0, 0], [0, 0x8000, 0], [1, 0x8001]),
            2 => ([0x7bff, 1, 2], [0x7bff, 1, 2], [0xfbff, 0x7bff]),
            3 => ([0x8001, 2, 0], [0x8003, 1, 2], [0x3555, 0xb556]),
            4 => ([0x7c00, 0, 0], [0, 0xfc00, 0x3c00], [0x7c00, 0xfc00]),
            5 => ([0x7e00, 0, 1], [0x3c00, 0, 0], [0x7e00, 0xfe00]),
            6 => ([0x3c00, 0, 0], [0, 0xbc00, 0], [0xbc00, 0x4000]),
            _ => (
                [next(), next(), next()],
                [next(), next(), next()],
                [next(), next()],
            ),
        };
        row[5] = pack(b[0], b[1]);
        row[6] = pack(b[2], (i as u16).wrapping_mul(0x75a3) ^ 0x8402);
        row[8] = pack(a[0], a[1]);
        row[9] = pack(a[2], 0x53b5);
        row[11] = pack(pair[0], pair[1]);
    }
    data
}

fn half(bits: u32) -> f32 {
    let sign = (bits & 0x8000) << 16;
    let frac = bits & 1023;
    let value = match (bits >> 10) & 31 {
        0 => (frac as f32 / 16_777_216.).to_bits(),
        31 => 0x7f80_0000 | (frac << 13),
        e => ((e + 112) << 23) | (frac << 13),
    };
    f32::from_bits(sign | value)
}

fn cpu(case: Case, data: &[u32], i: usize) -> [u32; OUT] {
    let load = |word: usize| {
        let at = ((i * STRIDE + word) * 4) as u32;
        let offset = case.bias.checked_add(at).unwrap_or(at).min(0x7fff_ffc0);
        data.get(offset as usize / 4).copied().unwrap_or(0)
    };
    let mul = |x: f32, y: f32| if x == 0. || y == 0. { 0. } else { x * y };
    let axis = |lo: u32, hi| {
        let v = [half(lo), half(lo >> 16), half(hi)];
        let r = (v[2] * v[2] + (v[1] * v[1] + v[0] * v[0])).sqrt().recip();
        v.map(|x| mul(x, r))
    };
    let b = axis(load(5), load(6));
    let a = axis(load(8), load(9));
    let c = [0usize, 1, 2].map(|j| {
        let y = (j + 1) % 3;
        let z = (j + 2) % 3;
        mul(a[z], b[y]) - mul(a[y], b[z])
    });
    let mut out = [0; OUT];
    for (row, vector) in out.chunks_exact_mut(4).zip([b, a, c]) {
        row[..3].copy_from_slice(&vector.map(f32::to_bits));
    }
    out[3] = half(load(11)).to_bits();
    out[7] = half(load(11) >> 16).to_bits();
    out[11] = load(6);
    out
}

#[test]
fn light_records_layout() {
    for c in cases().filter(|c| c.count >= 7) {
        let data = input(c);
        let row = cpu(c, &data, 0);
        assert_eq!(row[11], 0x8402_0000);
        assert_eq!(row[3], 0x8000_0000);
        assert_eq!(row[7], 1f32.to_bits());
        if c.bias > 0x7fff_ffc0 {
            assert_eq!(row[..3], [0; 3]);
        } else {
            assert_eq!(row[..3], [0, 1f32.to_bits(), 0]);
            assert_eq!(row[4..7], [0, 0, 1f32.to_bits()]);
            assert_eq!(row[8..11], [1f32.to_bits(), 0, 0]);
        }
        let zero = cpu(c, &data, 1);
        assert_eq!(zero[..3], [0; 3]);
        assert_eq!(zero[4..7], [0; 3]);
        assert_eq!(zero[3], (1f32 / 16_777_216.).to_bits());
        assert_eq!(zero[7], zero[3] | 0x8000_0000);
        assert_eq!(cpu(c, &data, 4)[..3], [0; 3]);
        assert!(f32::from_bits(cpu(c, &data, 5)[0]).is_nan());
    }
}

#[test]
#[ignore = "requires D3D12 SM 6.6, no title files"]
fn synthetic_light_records() -> Result<()> {
    let h = host::host().context("D3D12 adapter")?;
    let root = signature(&h.device)?;
    let pso = |code| super::companion(&h.device, &root, code, "light records").context("basis PSO");
    let native = pso(CODE)?;
    let control = pso(CONTROL)?;
    for c in cases() {
        let data = input(c);
        let result = dispatch(h, &root, &native, c, &data, c.count.div_ceil(64))?;
        let expected = dispatch(h, &root, &control, c, &data, c.count)?;
        for (i, (&got, &want)) in result.iter().zip(&expected).enumerate() {
            ensure!(got == want, "{c:?} word {i} {got:08x} != scalar {want:08x}");
            if !(PREFIX..PREFIX + c.count * OUT).contains(&i) {
                ensure!(got == GUARD, "{c:?} guard word {i} overwritten");
            }
        }
        for (i, row) in result[PREFIX..].chunks_exact(OUT).take(c.count).enumerate() {
            let decoded = cpu(c, &data, i);
            for (j, (&got, want)) in row.iter().zip(decoded).enumerate() {
                if got == want {
                    continue;
                }
                // The GPU control is bit-exact. CPU sqrt+reciprocal is an
                // independent layout check with a different rsqrt rounding.
                let (x, y) = (f32::from_bits(got), f32::from_bits(want));
                ensure!(
                    (j != 11 && x.is_nan() && y.is_nan())
                        || (j % 4 != 3 && (x - y).abs() < 0.000_001),
                    "{c:?} record {i} word {j} {got:08x} != CPU {want:08x}"
                );
            }
        }
        println!("light records {c:?} matched every scalar GPU dword and guard");
    }
    Ok(())
}

fn dispatch(
    h: &Host,
    root: &ID3D12RootSignature,
    pso: &ID3D12PipelineState,
    c: Case,
    data: &[u32],
    groups: usize,
) -> Result<Vec<u32>> {
    let n = PREFIX + OUT * (c.count + 64);
    let bytes = (n * 4) as u64;
    let initial_at = (data.len() * 4) as u64;
    let (upload, mapped) = h
        .upload_buffer(Pool::Upload, initial_at + bytes)
        .context("upload")?;
    let storage = h.uav_buffer(Pool::Bind, bytes).context("record UAV")?;
    let back = h
        .read_back_buffer(Pool::ReadBack, bytes)
        .context("readback")?;
    let list = h.new_list()?;
    let l = &list.list;
    let device = &h.device;
    // SAFETY: The source SRV excludes the guard upload region. The
    // output allocation covers a partial last group plus both guards.
    // Synchronous execution keeps the heap and resources alive throughout.
    unsafe {
        let dst = mapped.cast::<u32>();
        dst.copy_from_nonoverlapping(data.as_ptr(), data.len());
        std::slice::from_raw_parts_mut(dst.add(data.len()), n).fill(GUARD);
        upload.Unmap(0, None);
        let kind = D3D12_DESCRIPTOR_HEAP_TYPE_CBV_SRV_UAV;
        let heap: ID3D12DescriptorHeap =
            device.CreateDescriptorHeap(&D3D12_DESCRIPTOR_HEAP_DESC {
                Type: kind,
                NumDescriptors: c.slot + 1,
                Flags: D3D12_DESCRIPTOR_HEAP_FLAG_SHADER_VISIBLE,
                NodeMask: 0,
            })?;
        let mut slot = heap.GetCPUDescriptorHandleForHeapStart();
        slot.ptr += (c.slot * device.GetDescriptorHandleIncrementSize(kind)) as usize;
        let raw = D3D12_SHADER_RESOURCE_VIEW_DESC {
            Format: DXGI_FORMAT_R32_TYPELESS,
            ViewDimension: D3D12_SRV_DIMENSION_BUFFER,
            Shader4ComponentMapping: D3D12_DEFAULT_SHADER_4_COMPONENT_MAPPING,
            Anonymous: D3D12_SHADER_RESOURCE_VIEW_DESC_0 {
                Buffer: D3D12_BUFFER_SRV {
                    NumElements: data.len() as u32,
                    Flags: D3D12_BUFFER_SRV_FLAG_RAW,
                    ..Default::default()
                },
            },
        };
        device.CreateShaderResourceView(&upload, Some(&raw), slot);
        let copy = D3D12_RESOURCE_STATE_COPY_DEST;
        let write = D3D12_RESOURCE_STATE_UNORDERED_ACCESS;
        l.ResourceBarrier(&[transition(&storage, D3D12_RESOURCE_STATE_COMMON, copy)]);
        l.CopyBufferRegion(&storage, 0, &upload, initial_at, bytes);
        l.ResourceBarrier(&[transition(&storage, copy, write)]);
        // Exercise the live producer wait as part of the hardware workload.
        crate::barriers::before_light_decode(&list);
        l.SetDescriptorHeaps(&[Some(heap.clone())]);
        l.SetComputeRootSignature(root);
        l.SetPipelineState(pso);
        let words = [c.slot, c.bias, c.count as u32, (PREFIX * 4) as u32];
        l.SetComputeRoot32BitConstants(0, 4, words.as_ptr().cast(), 0);
        l.SetComputeRootUnorderedAccessView(1, storage.GetGPUVirtualAddress());
        l.Dispatch(groups.max(1) as u32, 1, 1);
        l.ResourceBarrier(&[transition(
            &storage,
            write,
            D3D12_RESOURCE_STATE_COPY_SOURCE,
        )]);
        l.CopyBufferRegion(&back, 0, &storage, 0, bytes);
        list.close();
        h.execute(&[&list]);
        device.GetDeviceRemovedReason()?;
        let mut ptr = std::ptr::null_mut();
        back.Map(0, None, Some(&mut ptr))?;
        let result = std::slice::from_raw_parts(ptr.cast::<u32>(), n).to_vec();
        back.Unmap(0, Some(&D3D12_RANGE { Begin: 0, End: 0 }));
        Ok(result)
    }
}
