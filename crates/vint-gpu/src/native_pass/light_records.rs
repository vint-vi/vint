//! Either group fixed light fields in the pixel shader or decode the packed
//! basis once per record for one material draw. Both use the same A[27].
//! The ordinary graphics bind establishes source visibility and lifetime.
//! The caller restores the complete original state before subsequent work.

use super::{companion, direct::Mode};
use crate::{
    descriptor::host::HostHeap,
    host::{self, HostList, transition},
    pipeline::host::Stage,
};
use anyhow::{Context, Result};
use std::sync::{
    OnceLock,
    atomic::{AtomicU64, Ordering::Relaxed},
};
use vint_shader::emit;
use windows::Win32::Graphics::Direct3D12::*;

pub(super) const CODE: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/light_records.dxil"));
const INPUT_BYTES: u32 = 512;
const OUTPUT_BYTES: u32 = 48;
const MAX_RECORDS: u32 = 1024;
pub(crate) const CAPACITY: u64 = (MAX_RECORDS * OUTPUT_BYTES) as u64;
const ROOT: &str = "2cc56325d3d54e9cc5ddbe732699482f92faea018b706e78db69b958fb9e8dea";
pub(crate) const SOURCES: [&str; 6] = [
    "48e74d16cbfa45e3cba3cad8a5e8e6c4e73eae823f691ec7e7d57b80380fe528",
    "21e71a8255a23fba2ece6b3eecff4f2cc7fa9ed941c2fa2392f246041589193b",
    "e3bcc5316b65b7b0166acf64cd08e21f4040e3b19777857a765d5939173e0b8b",
    "a944b2f73276037217753d59e8ad48af6922830d7517d958085e05e84dd831eb",
    "1702071f810bed34330430cba1bbd5208c78752c241ac58133862ef043b0cb8c",
    "1cd9bc634417a9817089a0f0f76fae9179b909c2f93dd5a642da8ea1ee94b4d8",
];

static USED: [AtomicU64; SOURCES.len()] = [const { AtomicU64::new(0) }; SOURCES.len()];
static CONTROL: [AtomicU64; SOURCES.len()] = [const { AtomicU64::new(0) }; SOURCES.len()];
static FALLBACK: [AtomicU64; SOURCES.len()] = [const { AtomicU64::new(0) }; SOURCES.len()];

fn rows() -> Mode {
    static MODE: OnceLock<Mode> = OnceLock::new();
    *MODE.get_or_init(|| match std::env::var("VINT_NATIVE_LIGHT_ROWS").as_deref() {
        Ok("3") => Mode::Native,
        Ok("4") => Mode::parse("2"),
        Ok(other) => Mode::parse(other),
        _ => Mode::Off,
    })
}

fn mode() -> Mode {
    static MODE: OnceLock<Mode> = OnceLock::new();
    *MODE.get_or_init(|| {
        let direct = rows();
        if direct != Mode::Off {
            direct
        } else {
            Mode::parse(&std::env::var("VINT_NATIVE_LIGHT_RECORDS").unwrap_or_default())
        }
    })
}

pub(crate) const VERTEX: &str = "25ebc92075b62822";

/// A cached base pipeline says nothing about the independent material
/// blobs. Visit only these rectangle pairs while warming an experiment.
pub(crate) fn needs_companions(vertex: &str, pixel: &str, all_six: bool) -> bool {
    vertex == VERTEX
        && SOURCES[..if all_six { 6 } else { 3 }]
            .iter()
            .any(|id| &id[..16] == pixel)
}

pub(crate) fn grouped() -> bool {
    rows() != Mode::Off
}

pub(super) fn grouped_layout(root: &[u8]) -> bool {
    grouped() && blake3::hash(root).to_hex().as_str() == ROOT
}

/// The packet and the ordinary light-record path must refer to the same
/// staged SRV and byte bias. Retain the plain packet on an ineligible draw.
pub(super) fn use_grouped(
    heap: &HostHeap,
    user: &[u32],
    made: &[(u8, u32)],
    word: u32,
    shift: u32,
) -> Option<bool> {
    if !rows().select() {
        return Some(false);
    }
    let record = input(heap, [1, 16, 0], user, made, word)?;
    (record.bias == shift).then_some(true)
}

pub(crate) fn enabled() -> bool {
    mode() != Mode::Off
}

fn whole_rows(bytes: u32) -> bool {
    bytes.is_multiple_of(INPUT_BYTES) && (1..=MAX_RECORDS).contains(&(bytes / INPUT_BYTES))
}

pub(super) fn signature(device: &ID3D12Device) -> Result<ID3D12RootSignature> {
    let params = [
        host::root_param_constants(0, 4),
        host::root_param_descriptor(D3D12_ROOT_PARAMETER_TYPE_UAV, 0),
    ];
    let desc = D3D12_ROOT_SIGNATURE_DESC {
        NumParameters: params.len() as u32,
        pParameters: params.as_ptr(),
        Flags: D3D12_ROOT_SIGNATURE_FLAG_CBV_SRV_UAV_HEAP_DIRECTLY_INDEXED,
        ..Default::default()
    };
    // SAFETY: parameters and serialized bytes live through the corresponding calls.
    unsafe {
        let mut blob = None;
        D3D12SerializeRootSignature(&desc, D3D_ROOT_SIGNATURE_VERSION_1, &mut blob, None)?;
        let blob = blob.context("light record root")?;
        let bytes =
            std::slice::from_raw_parts(blob.GetBufferPointer().cast(), blob.GetBufferSize());
        Ok(device.CreateRootSignature(0, bytes)?)
    }
}

pub(crate) struct Pass {
    index: usize,
    pub(crate) param: u32,
    decoder: Option<(ID3D12RootSignature, ID3D12PipelineState)>,
    material: ID3D12PipelineState,
}

#[derive(Debug, PartialEq, Eq)]
pub(crate) struct Input {
    source: u32,
    bias: u32,
    count: u32,
    restore: [u32; 2],
}

fn resolve(
    shape: [u32; 3],
    user: &[u32],
    tables: &[(u8, u32)],
    word: u32,
    bias: u32,
    bytes: u32,
) -> Option<Input> {
    // A shared-heap inline offset has no proven per-view length. The staged
    // length is logical, excluding initial padding already accounted for by
    // the bias. A partial last record and all higher IDs stay on the original path.
    if shape != [1, 16, 0]
        || user.len() != 12
        || word >= 999_999
        || !matches!(bias, 0 | 4 | 8 | 12)
        || ![(0, user[8]), (1, user[9])]
            .iter()
            .all(|&(key, base)| tables.iter().find(|&&(s, _)| s == key) == Some(&(key, base)))
    {
        return None;
    }
    let count = (bytes / INPUT_BYTES).min(MAX_RECORDS);
    let end = bias.checked_add(count * INPUT_BYTES)?;
    if count == 0 || end > 0x7fff_ffc0 {
        return None;
    }
    Some(Input {
        source: word,
        bias,
        count,
        restore: [user[10], user[11]],
    })
}

pub(crate) fn input(
    heap: &HostHeap,
    shape: [u32; 3],
    user: &[u32],
    tables: &[(u8, u32)],
    word: u32,
) -> Option<Input> {
    let bias = heap.staged_shift(word)?;
    let bytes = crate::descriptor::stage::raw_bytes(word)?;
    if rows() != Mode::Off && !whole_rows(bytes) {
        return None;
    }
    resolve(shape, user, tables, word, bias, bytes)
}

impl Pass {
    /// The auxiliary PS uses only two unused DWORDs in the existing PS
    /// block. It must have exactly the original metadata. A failed pattern
    /// match leaves the ordinary PSO untouched and creates no alternate key.
    pub(crate) fn prepare(
        device: &ID3D12Device,
        signature_bytes: &[u8],
        ps: &Stage,
        input: &[u8],
        make: impl FnOnce(&[u8]) -> Option<ID3D12PipelineState>,
    ) -> Option<Box<Self>> {
        let (param, 12) = ps.user_data? else {
            return None;
        };
        let shader = ps.shader.hash.as_str();
        let index = SOURCES.iter().position(|s| &s[..16] == shader)?;
        let translated = ps.translated();
        if ps.quad
            || translated.replaced
            || blake3::hash(input).to_hex().as_str() != SOURCES[index]
            || blake3::hash(signature_bytes).to_hex().as_str() != ROOT
        {
            return None;
        }
        let direct = rows() != Mode::Off;
        if !direct && index >= 3 {
            return None;
        }
        let mut control = emit::translate(input).ok()?;
        if control != translated.host {
            return None;
        }
        let hash = u64::from_str_radix(shader, 16).ok()?;
        let translate = || emit::translate(input);
        let mut candidate = if direct {
            emit::with_light_rows(hash, translate)
        } else {
            emit::with_light_records(hash, translate)
        }?
        .ok()?;
        let original = std::mem::take(&mut control.dxil);
        let code = std::mem::take(&mut candidate.dxil);
        if code == original || candidate != control {
            return None;
        }
        let decoder = if direct {
            None
        } else {
            let root = signature(device).ok()?;
            let decode = companion(device, &root, CODE, "light records")?;
            Some((root, decode))
        };
        let material = make(&code)?;
        if super::audit() {
            tracing::info!(shader, param, direct, decoded=%blake3::hash(&code), "native light record companion ready");
        }
        Some(Box::new(Self {
            index,
            param,
            decoder,
            material,
        }))
    }

    pub(crate) fn select<'a>(
        &'a self,
        make: impl FnOnce() -> Option<Binding<'a>>,
    ) -> Option<Binding<'a>> {
        if !mode().select() {
            CONTROL[self.index].fetch_add(1, Relaxed);
            return None;
        }
        let choice = make();
        if choice.is_none() {
            FALLBACK[self.index].fetch_add(1, Relaxed);
        }
        choice
    }

    pub(crate) fn bind<'a>(
        &'a self,
        list: &HostList,
        heap: &HostHeap,
        source: Input,
        allocate: impl FnOnce() -> Option<u32>,
    ) -> Option<Binding<'a>> {
        let cache = if let Some((root, decode)) = &self.decoder {
            let output = list.light_record_buffer()?;
            let srv = allocate()?;
            if !heap.raw_at(srv, &output, 0, u64::from(source.count * OUTPUT_BYTES)) {
                return None;
            }
            Some(Cache {
                root,
                decode,
                output,
                srv,
                source,
            })
        } else {
            None
        };
        Some(Binding { pass: self, cache })
    }
}

struct Cache<'a> {
    root: &'a ID3D12RootSignature,
    decode: &'a ID3D12PipelineState,
    source: Input,
    output: ID3D12Resource,
    srv: u32,
}

pub(crate) struct Binding<'a> {
    pass: &'a Pass,
    cache: Option<Cache<'a>>,
}

impl Binding<'_> {
    pub(crate) fn decodes(&self) -> bool {
        self.cache.is_some()
    }

    pub(crate) fn begin(&self, list: &HostList) {
        let p = self.pass;
        let l = &list.list;
        let Some(cache) = &self.cache else {
            list.keep(&p.material);
            // SAFETY: this PS-only change preserves the original graphics ABI.
            unsafe { l.SetPipelineState(&p.material) };
            USED[p.index].fetch_add(1, Relaxed);
            return;
        };
        let d = &cache.source;
        let args = [d.source, d.bias, d.count, 0];
        let graphics = [cache.srv, d.count];
        crate::barriers::before_light_decode(list);
        list.keep_pair(cache.root, cache.decode);
        list.keep_pair(&cache.output, &p.material);
        // SAFETY: the input is a retained staged SRV. This list alone owns
        // the output. All allocations and pipeline creation succeeded before
        // changing state. The graphics root and the heap do not change.
        unsafe {
            l.ResourceBarrier(&[transition(
                &cache.output,
                D3D12_RESOURCE_STATE_COMMON,
                D3D12_RESOURCE_STATE_UNORDERED_ACCESS,
            )]);
            l.SetComputeRootSignature(cache.root);
            l.SetPipelineState(cache.decode);
            l.SetComputeRoot32BitConstants(0, 4, args.as_ptr().cast(), 0);
            l.SetComputeRootUnorderedAccessView(1, cache.output.GetGPUVirtualAddress());
            l.Dispatch(d.count.div_ceil(64), 1, 1);
            l.ResourceBarrier(&[transition(
                &cache.output,
                D3D12_RESOURCE_STATE_UNORDERED_ACCESS,
                D3D12_RESOURCE_STATE_PIXEL_SHADER_RESOURCE,
            )]);
            l.SetPipelineState(&p.material);
            l.SetGraphicsRoot32BitConstants(p.param, 2, graphics.as_ptr().cast(), 10);
        }
        USED[p.index].fetch_add(1, Relaxed);
    }

    pub(crate) fn end(&self, list: &HostList, original: &ID3D12PipelineState) {
        // SAFETY: the original PSO and 12-word graphics root are retained
        // by the initial bind. Each execution returns the scratch to COMMON.
        unsafe {
            let Some(cache) = &self.cache else {
                list.list.SetPipelineState(original);
                return;
            };
            list.list.SetGraphicsRoot32BitConstants(
                self.pass.param,
                2,
                cache.source.restore.as_ptr().cast(),
                10,
            );
            list.list.SetPipelineState(original);
            list.list.ResourceBarrier(&[transition(
                &cache.output,
                D3D12_RESOURCE_STATE_PIXEL_SHADER_RESOURCE,
                D3D12_RESOURCE_STATE_COMMON,
            )]);
        }
    }
}

/// Use the live begin/end sequence in the offscreen replay. Only the
/// bracketed draw, pinned PSOs and synthetic SRV slots come from the test.
#[cfg(test)]
pub(super) fn replay_command(
    list: &HostList,
    pipelines: [&ID3D12PipelineState; 2],
    decoder: (&ID3D12RootSignature, &ID3D12PipelineState),
    [source, bias, count, srv]: [u32; 4],
    draw: impl FnOnce(),
) {
    let pass = Pass {
        index: 0,
        param: 2,
        decoder: None,
        material: pipelines[1].clone(),
    };
    let binding = Binding {
        pass: &pass,
        cache: Some(Cache {
            root: decoder.0,
            decode: decoder.1,
            source: Input {
                source,
                bias,
                count,
                restore: [0; 2],
            },
            output: list.light_record_buffer().expect("replay scratch"),
            srv,
        }),
    };
    binding.begin(list);
    draw();
    binding.end(list, pipelines[0]);
}

pub(super) fn report() {
    if enabled() {
        for (i, shader) in SOURCES.iter().enumerate() {
            tracing::info!(
                shader = &shader[..16],
                direct = rows() != Mode::Off,
                native = USED[i].load(Relaxed),
                control = CONTROL[i].load(Relaxed),
                fallback = FALLBACK[i].load(Relaxed),
                "native material draws"
            );
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn material_companions_warm_only_the_expected_pairs() {
        for (i, source) in SOURCES.iter().enumerate() {
            let id = &source[..16];
            assert_eq!(needs_companions(VERTEX, id, false), i < 3);
            assert!(needs_companions(VERTEX, id, true));
            assert!(!needs_companions("other", id, true));
        }
        assert!(!needs_companions(VERTEX, "other", true));
    }

    #[test]
    fn light_rows_require_all_fields_and_a_bounded_whole_last_record() {
        for (bytes, expected) in [
            (0, false),
            (511, false),
            (512, true),
            (513, false),
            (196608, true),
            (524288, true),
            (524289, false),
            (524800, false),
            (u32::MAX, false),
        ] {
            assert_eq!(whole_rows(bytes), expected, "{bytes}");
        }
    }

    #[test]
    fn light_record_eligibility_preserves_out_of_range_and_unused_words() {
        let mut user = [0; 12];
        user[8..].copy_from_slice(&[240, 720, u32::MAX, 77]);
        let tables = [(0, 240), (1, 720)];
        let shape = [1, 16, 0];
        for (bytes, n) in [(512, 1), (1023, 1), (1024, 2), (u32::MAX, 1024)] {
            let result = resolve(shape, &user, &tables, 489, 12, bytes).unwrap();
            assert_eq!(
                result,
                Input {
                    source: 489,
                    bias: 12,
                    count: n,
                    restore: [u32::MAX, 77]
                }
            );
        }
        for wrong in [[2, 16, 0], [1, 12, 0], [1, 16, 1]] {
            assert!(resolve(wrong, &user, &tables, 489, 12, 512).is_none());
        }
        for (slot, bias, bytes) in [
            (0x80000001, 0, 1024),
            (999999, 0, 1024),
            (489, 3, 512),
            (489, 16, 512),
            (489, 0, 511),
        ] {
            assert!(resolve(shape, &user, &tables, slot, bias, bytes).is_none());
        }
        assert!(resolve(shape, &user[..11], &tables, 489, 12, 512).is_none());
        assert!(resolve(shape, &user, &tables[..1], 489, 12, 512).is_none());
        user[8] += 8;
        assert!(resolve(shape, &user, &tables, 489, 12, 512).is_none());
    }
}
