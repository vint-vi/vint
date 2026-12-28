//! Test harness for the checked probe layouts.
//! t252 space1 is a one-entry SRV table. t253 space1 is a root SRV.
use super::*;
use crate::{
    barriers,
    host::{self, Host},
    hostmem::Pool,
};
use windows::Win32::Graphics::{Direct3D12::*, Dxgi::Common::*};

pub(super) struct Replay {
    host: &'static Host,
    root: ID3D12RootSignature,
    native: ID3D12PipelineState,
    control: Option<ID3D12PipelineState>,
}

pub(in crate::native_pass) fn synthetic_root(
    device: &ID3D12Device,
    samplers: &[D3D12_STATIC_SAMPLER_DESC],
) -> Result<ID3D12RootSignature> {
    let range = D3D12_DESCRIPTOR_RANGE {
        RangeType: D3D12_DESCRIPTOR_RANGE_TYPE_SRV,
        NumDescriptors: 1,
        BaseShaderRegister: 252,
        RegisterSpace: 1,
        OffsetInDescriptorsFromTableStart: 0,
    };
    let params = [
        host::root_param_constants(0, 8),
        D3D12_ROOT_PARAMETER {
            ParameterType: D3D12_ROOT_PARAMETER_TYPE_DESCRIPTOR_TABLE,
            Anonymous: D3D12_ROOT_PARAMETER_0 {
                DescriptorTable: D3D12_ROOT_DESCRIPTOR_TABLE {
                    NumDescriptorRanges: 1,
                    pDescriptorRanges: &range,
                },
            },
            ShaderVisibility: D3D12_SHADER_VISIBILITY_ALL,
        },
        D3D12_ROOT_PARAMETER {
            ParameterType: D3D12_ROOT_PARAMETER_TYPE_SRV,
            Anonymous: D3D12_ROOT_PARAMETER_0 {
                Descriptor: D3D12_ROOT_DESCRIPTOR {
                    ShaderRegister: 253,
                    RegisterSpace: 1,
                },
            },
            ShaderVisibility: D3D12_SHADER_VISIBILITY_ALL,
        },
    ];
    let desc = D3D12_ROOT_SIGNATURE_DESC {
        NumParameters: params.len() as u32,
        NumStaticSamplers: samplers.len() as u32,
        pStaticSamplers: samplers.as_ptr(),
        pParameters: params.as_ptr(),
        Flags: D3D12_ROOT_SIGNATURE_FLAG_CBV_SRV_UAV_HEAP_DIRECTLY_INDEXED,
        ..Default::default()
    };
    // SAFETY: range and params remain live through serialization and the
    // serialized signature is consumed before its backing blob is dropped.
    unsafe {
        let mut blob = None;
        D3D12SerializeRootSignature(&desc, D3D_ROOT_SIGNATURE_VERSION_1, &mut blob, None)?;
        let blob = blob.context("no root signature")?;
        let bytes =
            std::slice::from_raw_parts(blob.GetBufferPointer().cast(), blob.GetBufferSize());
        Ok(device.CreateRootSignature(0, bytes)?)
    }
}

const TABLE: usize = 128;
const BIASES: usize = 256;
const LAYOUT: usize = 272;
const SETTINGS: usize = LAYOUT + 512;
const SCREEN: usize = SETTINGS + 512;
const HISTORY: usize = SCREEN + 512;
const SCORES: usize = HISTORY + (RECORDS + 4) * 3;

struct Case {
    // Raw input probes, packed output, layered clear, histogram and scratch
    // used only by the translated ray generator. Lengths in dwords.
    regions: [usize; 6],
    initial: Vec<u32>,
    input: Vec<u32>,
    constants: Vec<u32>,
}

impl Case {
    fn new(case: &Inputs) -> Self {
        let n = case.records.len();
        let mut input = vec![0u32; SCORES + (n * 3).next_multiple_of(4)];
        input[..BIASES].fill(1);
        input[TABLE + 16] = 2;
        input[TABLE + 4] = 3;
        input[TABLE + 5] = 13;
        for record in input[HISTORY..SCORES].chunks_exact_mut(3) {
            record[1] = (-1.0f32).to_bits();
        }
        input[TABLE + 10..TABLE + 15].copy_from_slice(&[5, 6, 9, 7, 8]);
        for slot in [12, 50, TABLE + 2, TABLE + 3] {
            input[slot] = 10;
        }
        for slot in [
            53,
            56,
            65,
            70,
            73,
            78,
            80,
            86,
            95,
            108,
            113,
            116,
            TABLE + 6,
            TABLE + 7,
            TABLE + 8,
        ] {
            input[slot] = 11;
        }
        for slot in [58, 61] {
            input[slot] = 12;
        }
        for slot in [1, 5, 8] {
            input[BIASES + slot] = 4 * BIAS as u32;
        }
        input[LAYOUT + BIAS + 1796 / 4..][..3].copy_from_slice(&[case.pitch as u32, 1, 1]);
        input[SETTINGS + 40 / 4] = case.seed;
        input[SETTINGS + 72 / 4] = case.divisor;
        input[SETTINGS + 144 / 4..][..2].copy_from_slice(&[WIDTH as u32, HEIGHT as u32]);
        input[SETTINGS + 440 / 4] = case.floor;
        input[SETTINGS + 444 / 4] = case.offset.to_bits();
        input[SETTINGS + 500 / 4] = case.layers;
        input[SCREEN + 68 / 4..][..4]
            .copy_from_slice(&[3840.0f32, 2160., 1. / 3840., 1. / 2160.].map(f32::to_bits));
        for (i, score) in case.scores.iter().enumerate() {
            input[SCORES + 3 * i..][..3].copy_from_slice(&score.map(f32::to_bits));
        }
        let packed = (BIAS + 3 * n).next_multiple_of(4);
        let rays = packed + 4 * (n + 1);
        let histogram = rays + 4 * 128 * case.pitch * (case.layers.min(4096) as usize + 1);
        let scratch = histogram + BIAS + GRID + 4;
        let end = scratch + n * 128 * 4;
        let mut initial = vec![POISON; end];
        initial[BIAS..BIAS + 3 * n].copy_from_slice(case.records.as_flattened());
        initial[histogram + BIAS..][..GRID].fill(7);
        Self {
            regions: [0, packed, rays, histogram, scratch, end],
            initial,
            input,
            constants: vec![4, 0, 0, 0, 0, TABLE as u32 * 32, 0, 0],
        }
    }

    // The pinned second root has 28 b0 dwords. Resolve the same descriptor
    // and byte shift the shader would read when promotion is unavailable.
    fn promote(&mut self, words: &[vint_shader::emit::UserData]) -> Result<()> {
        use vint_shader::{RootType::Other, emit::*};
        let mut enabled = false;
        let mut entries = 0;
        for word in words {
            let Other(kind) = word.root else { continue };
            let value = match kind {
                USER_TABLE_ACTIVE => {
                    enabled = true;
                    1
                }
                USER_TABLE_ENTRY | USER_TABLE_SHIFT => {
                    ensure!(word.slot < 2 && word.dword % 8 == 0 && word.dword / 8 < TABLE as u32);
                    let index = word.slot as usize * TABLE + word.dword as usize / 8;
                    let view = self.input[index];
                    ensure!((1..=13).contains(&view));
                    if kind == USER_TABLE_ENTRY {
                        entries += 1;
                        view
                    } else {
                        self.input[BIASES + view as usize]
                    }
                }
                _ => continue,
            };
            ensure!((7..28).contains(&word.index));
            self.constants[word.index as usize] = value;
        }
        ensure!(enabled && entries > 0);
        Ok(())
    }
}

impl Replay {
    pub(super) fn new(private: Option<(&[u8], &[u8])>) -> Result<Self> {
        let host = host::host().context("D3D12 adapter")?;
        let device = &host.device;
        let root = if let Some((signature, _)) = private {
            // SAFETY: checked signature bytes live through creation.
            unsafe { device.CreateRootSignature(0, signature)? }
        } else {
            synthetic_root(device, &[])?
        };
        let create = |code: &[u8]| {
            super::super::companion(device, &root, code, "probe replay").context("compute PSO")
        };
        let native = create(NATIVE)?;
        let control = private.map(|(_, code)| create(code)).transpose()?;
        Ok(Self {
            host,
            root,
            native,
            control,
        })
    }

    pub(super) fn compare_placed(
        &self,
        placed: &[u8],
        input: &Inputs,
        promoted: Option<&[vint_shader::emit::UserData]>,
    ) -> Result<()> {
        let alt = super::super::companion(
            &self.host.device,
            &self.root,
            placed,
            "AMD placement replay",
        )
        .context("placed PSO")?;
        let mut case = Case::new(input);
        if promoted.is_some() {
            case.constants.resize(28, 0);
        }
        let reference = self.control.as_ref().context("control PSO")?;
        let original = self.dispatch(&case, reference, input.records.len())?;
        let compare = |case: &Case, pso: &ID3D12PipelineState, label: &str| -> Result<()> {
            let actual = self.dispatch(case, pso, input.records.len())?;
            if let Some(i) = original.iter().zip(&actual).position(|(a, b)| a != b) {
                anyhow::bail!("{label} word {i}: {:#x} vs {:#x}", original[i], actual[i]);
            }
            eprintln!("{label} matched all {} words", actual.len());
            Ok(())
        };
        compare(&case, &alt, "AMD placement with table reads")?;
        if let Some(words) = promoted {
            case.promote(words)?;
            compare(&case, reference, "specialisation with promoted entries")?;
            compare(&case, &alt, "AMD placement with promoted entries")?;
        }
        Ok(())
    }

    pub(super) fn check(&self, input: &Inputs) -> Result<()> {
        let case = Case::new(input);
        let [_, packed, rays, histogram, scratch, _] = case.regions;
        let mut expected = case.initial.clone();
        for i in 0..input.records.len() {
            for layer in 0..input.layers.min(4096) as usize {
                let start = rays + 512 * (i + layer * input.pitch);
                expected[start..start + 512].fill(0xffff);
            }
            if let Some((bin, count)) = input.expected(i) {
                expected[packed + 4 * i..][..4].fill((bin as u32) << 8 | count);
                expected[histogram + BIAS + bin] += count;
            }
        }
        let native = self.dispatch(&case, &self.native, input.records.len())?;
        for (i, (&a, &e)) in native.iter().zip(&expected).enumerate() {
            ensure!(a == e, "native output at word {i}: {a:#x} expected {e:#x}");
        }
        if let Some(pso) = &self.control {
            let original = self.dispatch(&case, pso, input.records.len())?;
            // The control also traces per-lane ray payloads and may modify
            // active probe records. Compare only the stage's shared outputs.
            for i in (packed..rays).chain(histogram..scratch) {
                ensure!(
                    original[i] == native[i],
                    "control output at word {i}: {:#x} expected {:#x}",
                    original[i],
                    native[i]
                );
            }
            if (0..input.records.len()).all(|i| input.expected(i).is_none()) {
                ensure!(original == native, "inactive probe differs from control");
            }
        }
        Ok(())
    }

    fn dispatch(&self, case: &Case, pso: &ID3D12PipelineState, groups: usize) -> Result<Vec<u32>> {
        let h = self.host;
        let device = &h.device;
        let offset = (4 * case.input.len()) as u64;
        let bytes = (4 * case.initial.len()) as u64;
        let (upload, ptr) = h
            .upload_buffer(Pool::Upload, offset + bytes)
            .context("probe upload")?;
        let storage = h.uav_buffer(Pool::Bind, bytes).context("probe UAV")?;
        let back = h
            .read_back_buffer(Pool::ReadBack, bytes)
            .context("probe readback")?;
        let list = h.new_list()?;
        let l = &list.list;
        // SAFETY: All descriptor ranges below are disjoint slices of the
        // uploaded arrays, with 16-byte aligned starts for typed UAVs.
        // The heap, signature and resources outlive synchronous execution.
        unsafe {
            let base = ptr.cast::<u32>();
            base.copy_from_nonoverlapping(case.input.as_ptr(), case.input.len());
            base.add(case.input.len())
                .copy_from_nonoverlapping(case.initial.as_ptr(), case.initial.len());
            upload.Unmap(0, None);
            let kind = D3D12_DESCRIPTOR_HEAP_TYPE_CBV_SRV_UAV;
            let heap: ID3D12DescriptorHeap =
                device.CreateDescriptorHeap(&D3D12_DESCRIPTOR_HEAP_DESC {
                    Type: kind,
                    NumDescriptors: 14,
                    Flags: D3D12_DESCRIPTOR_HEAP_FLAG_SHADER_VISIBLE,
                    NodeMask: 0,
                })?;
            let start = heap.GetCPUDescriptorHandleForHeapStart().ptr;
            let stride = device.GetDescriptorHandleIncrementSize(kind) as usize;
            let at = |i| D3D12_CPU_DESCRIPTOR_HANDLE {
                ptr: start + stride * i,
            };
            for (i, (first, len)) in [
                (0, BIASES),
                (LAYOUT, 512),
                (SETTINGS, 512),
                (SCREEN, 512),
                (SCORES, case.input.len() - SCORES),
                (HISTORY, SCORES - HISTORY),
            ]
            .into_iter()
            .enumerate()
            {
                let desc = D3D12_SHADER_RESOURCE_VIEW_DESC {
                    Format: DXGI_FORMAT_R32_TYPELESS,
                    ViewDimension: D3D12_SRV_DIMENSION_BUFFER,
                    Shader4ComponentMapping: D3D12_DEFAULT_SHADER_4_COMPONENT_MAPPING,
                    Anonymous: D3D12_SHADER_RESOURCE_VIEW_DESC_0 {
                        Buffer: D3D12_BUFFER_SRV {
                            FirstElement: first as u64,
                            NumElements: len as u32,
                            Flags: D3D12_BUFFER_SRV_FLAG_RAW,
                            ..Default::default()
                        },
                    },
                };
                device.CreateShaderResourceView(
                    &upload,
                    Some(&desc),
                    at(if first == HISTORY { 13 } else { i }),
                );
            }
            for (i, pair) in case.regions.windows(2).enumerate() {
                let raw = matches!(i, 0 | 3);
                let words = if raw { 1 } else { 4 };
                let desc = D3D12_UNORDERED_ACCESS_VIEW_DESC {
                    Format: if raw {
                        DXGI_FORMAT_R32_TYPELESS
                    } else {
                        DXGI_FORMAT_R32G32B32A32_FLOAT
                    },
                    ViewDimension: D3D12_UAV_DIMENSION_BUFFER,
                    Anonymous: D3D12_UNORDERED_ACCESS_VIEW_DESC_0 {
                        Buffer: D3D12_BUFFER_UAV {
                            FirstElement: (pair[0] / words) as u64,
                            NumElements: ((pair[1] - pair[0]) / words) as u32,
                            Flags: if raw {
                                D3D12_BUFFER_UAV_FLAG_RAW
                            } else {
                                D3D12_BUFFER_UAV_FLAG_NONE
                            },
                            ..Default::default()
                        },
                    },
                };
                device.CreateUnorderedAccessView(&storage, None, Some(&desc), at(i + 5));
            }
            // Synthetic null scene samples for the ordinary control.
            for i in 10..=12 {
                let mut desc = D3D12_SHADER_RESOURCE_VIEW_DESC {
                    Format: if i == 12 {
                        DXGI_FORMAT_R32G32B32A32_UINT
                    } else {
                        DXGI_FORMAT_R32G32B32A32_FLOAT
                    },
                    Shader4ComponentMapping: D3D12_DEFAULT_SHADER_4_COMPONENT_MAPPING,
                    ..Default::default()
                };
                if i == 10 {
                    desc.ViewDimension = D3D12_SRV_DIMENSION_BUFFER;
                    desc.Anonymous.Buffer = D3D12_BUFFER_SRV {
                        NumElements: 1,
                        ..Default::default()
                    };
                } else {
                    desc.ViewDimension = D3D12_SRV_DIMENSION_TEXTURE2D;
                    desc.Anonymous.Texture2D = D3D12_TEX2D_SRV {
                        MipLevels: 1,
                        ..Default::default()
                    };
                }
                device.CreateShaderResourceView(None, Some(&desc), at(i));
            }
            l.CopyBufferRegion(&storage, 0, &upload, offset, bytes);
            barriers::wait(&list, barriers::Wait::CopyAfter);
            l.SetDescriptorHeaps(&[Some(heap.clone())]);
            l.SetComputeRootSignature(&self.root);
            l.SetPipelineState(pso);
            l.SetComputeRoot32BitConstants(
                0,
                case.constants.len() as u32,
                case.constants.as_ptr().cast(),
                0,
            );
            l.SetComputeRootDescriptorTable(1, heap.GetGPUDescriptorHandleForHeapStart());
            l.SetComputeRootShaderResourceView(
                2,
                upload.GetGPUVirtualAddress() + 4 * BIASES as u64,
            );
            l.Dispatch(groups as u32, 1, 1);
            barriers::wait(&list, barriers::Wait::CopyBefore);
            l.CopyBufferRegion(&back, 0, &storage, 0, bytes);
            list.close();
            h.execute(&[&list]);
            device.GetDeviceRemovedReason()?;
            let mut mapped = std::ptr::null_mut();
            back.Map(0, None, Some(&mut mapped))?;
            let actual =
                std::slice::from_raw_parts(mapped.cast::<u32>(), case.initial.len()).to_vec();
            back.Unmap(0, Some(&D3D12_RANGE { Begin: 0, End: 0 }));
            Ok(actual)
        }
    }
}
