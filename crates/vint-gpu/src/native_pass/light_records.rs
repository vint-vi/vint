//! Group fixed light fields of A[27] in the pixel shader of one material draw.
//! The ordinary graphics bind establishes source visibility and lifetime.
//! The caller restores the original pipeline before subsequent work.

use super::direct::Mode;
use crate::{descriptor::host::HostHeap, host::HostList, pipeline::host::Stage};
use std::sync::{
    OnceLock,
    atomic::{AtomicU64, Ordering::Relaxed},
};
use vint_shader::emit;
use windows::Win32::Graphics::Direct3D12::*;

const INPUT_BYTES: u32 = 512;
const MAX_RECORDS: u32 = 1024;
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
    if !cfg!(test) {
        return Mode::Off;
    }
    static MODE: OnceLock<Mode> = OnceLock::new();
    *MODE.get_or_init(|| match std::env::var("VINT_NATIVE_LIGHT_ROWS").as_deref() {
        Ok("3") => Mode::Native,
        Ok("4") => Mode::parse("2"),
        Ok(other) => Mode::parse(other),
        _ => Mode::Off,
    })
}

pub(crate) const VERTEX: &str = "25ebc92075b62822";

/// A cached base pipeline says nothing about the independent material
/// blobs. Visit only these rectangle pairs while warming an experiment.
pub(crate) fn needs_companions(vertex: &str, pixel: &str) -> bool {
    vertex == VERTEX && SOURCES.iter().any(|id| &id[..16] == pixel)
}

pub(crate) fn enabled() -> bool {
    rows() != Mode::Off
}

pub(super) fn grouped_layout(root: &[u8]) -> bool {
    enabled() && blake3::hash(root).to_hex().as_str() == ROOT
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
    (input(heap, [1, 16, 0], user, made, word)? == shift).then_some(true)
}

fn whole_rows(bytes: u32) -> bool {
    bytes.is_multiple_of(INPUT_BYTES) && (1..=MAX_RECORDS).contains(&(bytes / INPUT_BYTES))
}

pub(crate) struct Pass {
    index: usize,
    pub(crate) param: u32,
    material: ID3D12PipelineState,
}

fn eligible(
    shape: [u32; 3],
    user: &[u32],
    tables: &[(u8, u32)],
    word: u32,
    bias: u32,
) -> bool {
    shape == [1, 16, 0]
        && user.len() == 12
        && word < 999_999
        && matches!(bias, 0 | 4 | 8 | 12)
        && [(0, user[8]), (1, user[9])]
            .iter()
            .all(|&(key, base)| tables.iter().find(|&&(s, _)| s == key) == Some(&(key, base)))
}

/// The byte bias of the staged light view `word`, if the draw reads whole
/// records through it. An inline shared-heap offset has no proven length.
pub(crate) fn input(
    heap: &HostHeap,
    shape: [u32; 3],
    user: &[u32],
    tables: &[(u8, u32)],
    word: u32,
) -> Option<u32> {
    let bias = heap.staged_shift(word)?;
    let bytes = crate::descriptor::stage::raw_bytes(word)?;
    (whole_rows(bytes) && eligible(shape, user, tables, word, bias)).then_some(bias)
}

impl Pass {
    /// It must have exactly the original metadata. A failed pattern match
    /// leaves the ordinary PSO untouched and creates no alternate key.
    pub(crate) fn prepare(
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
        let mut control = emit::translate(input).ok()?;
        if control != translated.host {
            return None;
        }
        let hash = u64::from_str_radix(shader, 16).ok()?;
        let mut candidate = emit::with_light_rows(hash, || emit::translate(input))?.ok()?;
        let original = std::mem::take(&mut control.dxil);
        let code = std::mem::take(&mut candidate.dxil);
        if code == original || candidate != control {
            return None;
        }
        let material = make(&code)?;
        if super::audit() {
            tracing::info!(shader, param, decoded=%blake3::hash(&code), "native light record companion ready");
        }
        Some(Box::new(Self {
            index,
            param,
            material,
        }))
    }

    /// Whether to draw with the companion, given the check of this draw's view.
    pub(crate) fn select(&self, view: impl FnOnce() -> Option<u32>) -> Option<&Self> {
        if !rows().select() {
            CONTROL[self.index].fetch_add(1, Relaxed);
            return None;
        }
        if view().is_none() {
            FALLBACK[self.index].fetch_add(1, Relaxed);
            return None;
        }
        Some(self)
    }

    pub(crate) fn begin(&self, list: &HostList) {
        list.keep(&self.material);
        // SAFETY: this PS-only change preserves the original graphics ABI.
        unsafe { list.list.SetPipelineState(&self.material) };
        USED[self.index].fetch_add(1, Relaxed);
    }

    pub(crate) fn end(&self, list: &HostList, original: &ID3D12PipelineState) {
        // SAFETY: the initial bind retains the original PSO.
        unsafe { list.list.SetPipelineState(original) };
    }
}

pub(super) fn report() {
    if enabled() {
        for (i, shader) in SOURCES.iter().enumerate() {
            tracing::info!(
                shader = &shader[..16],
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
        for source in SOURCES {
            assert!(needs_companions(VERTEX, &source[..16]));
            assert!(!needs_companions("other", &source[..16]));
        }
        assert!(!needs_companions(VERTEX, "other"));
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
    fn light_record_eligibility_rejects_other_draws_and_unstaged_views() {
        let mut user = [0; 12];
        user[8..].copy_from_slice(&[240, 720, u32::MAX, 77]);
        let tables = [(0, 240), (1, 720)];
        let shape = [1, 16, 0];
        assert!(eligible(shape, &user, &tables, 489, 12));
        for wrong in [[2, 16, 0], [1, 12, 0], [1, 16, 1]] {
            assert!(!eligible(wrong, &user, &tables, 489, 12));
        }
        for (slot, bias) in [(0x80000001, 0), (999999, 0), (489, 3), (489, 16)] {
            assert!(!eligible(shape, &user, &tables, slot, bias));
        }
        assert!(!eligible(shape, &user[..11], &tables, 489, 12));
        assert!(!eligible(shape, &user, &tables[..1], 489, 12));
        user[8] += 8;
        assert!(!eligible(shape, &user, &tables, 489, 12));
    }
}
