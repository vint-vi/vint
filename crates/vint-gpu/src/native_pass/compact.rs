//! Promote immutable descriptor words for a verified native kernel.
//! The normal bind still prepares every view, transition and lifetime.
//! No GPU buffer contents are copied or cached across commands.
mod constants;
mod gi_constants;
mod layout;

use super::{Stage, companion, direct::Mode};
use crate::host::HostList;
use crate::pipeline::host::compact_root;
use layout::{Layout, USER};
use std::sync::{
    OnceLock,
    atomic::{AtomicU64, Ordering::Relaxed},
};
use windows::Win32::Graphics::Direct3D12::*;

fn mode() -> Mode {
    if !cfg!(test) {
        return Mode::Off;
    }
    static ON: OnceLock<Mode> = OnceLock::new();
    *ON.get_or_init(|| Mode::parse(&std::env::var("VINT_NATIVE_COMPACT").unwrap_or_default()))
}

fn tile_order() -> bool {
    static TILED: OnceLock<bool> = OnceLock::new();
    cfg!(test) && *TILED.get_or_init(|| std::env::var("VINT_NATIVE_TILE_ORDER").as_deref() == Ok("1"))
}

pub(crate) fn gi_constants_enabled() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    cfg!(test) && *ON.get_or_init(|| {
        mode() != Mode::Off && std::env::var("VINT_NATIVE_GI_CONSTANTS").as_deref() == Ok("1")
    })
}

struct Kernel {
    shader: &'static str,
    layout: &'static Layout,
    code: &'static [u8],
    prefetch: Option<&'static [u8]>,
    tile: Option<&'static [u8]>,
}

static KERNELS: [Kernel; 4] = [
    Kernel {
        shader: "34fb51b8a0312e82",
        layout: &layout::TEMPORAL,
        code: include_bytes!(concat!(env!("OUT_DIR"), "/compact_temporal.dxil")),
        prefetch: None,
        tile: Some(include_bytes!(concat!(
            env!("OUT_DIR"),
            "/compact_tile_temporal.dxil"
        ))),
    },
    Kernel {
        shader: "f0c91b4d2578f5bf",
        layout: &layout::MASKS,
        code: include_bytes!(concat!(env!("OUT_DIR"), "/compact_masks.dxil")),
        prefetch: None,
        tile: Some(include_bytes!(concat!(
            env!("OUT_DIR"),
            "/compact_tile_masks.dxil"
        ))),
    },
    Kernel {
        shader: "2dc364df5d3278b8",
        layout: &layout::OPAQUE,
        code: include_bytes!(concat!(env!("OUT_DIR"), "/compact_opaque.dxil")),
        tile: None,
        prefetch: Some(include_bytes!(concat!(
            env!("OUT_DIR"),
            "/compact_prefetch_opaque.dxil"
        ))),
    },
    Kernel {
        shader: "940c2635dc1312f4",
        layout: &layout::TRANSLUCENT,
        code: include_bytes!(concat!(env!("OUT_DIR"), "/compact_translucent.dxil")),
        tile: None,
        prefetch: Some(include_bytes!(concat!(
            env!("OUT_DIR"),
            "/compact_prefetch_translucent.dxil"
        ))),
    },
];

static RECORDED: [AtomicU64; KERNELS.len()] = [const { AtomicU64::new(0) }; KERNELS.len()];
static FALLBACK: [AtomicU64; KERNELS.len()] = [const { AtomicU64::new(0) }; KERNELS.len()];
static TILED: [AtomicU64; KERNELS.len()] = [const { AtomicU64::new(0) }; KERNELS.len()];

#[derive(Debug, PartialEq, Eq)]
enum Missing {
    UserData,
    Table(u8),
    Entry(u8, u8),
    Bias(u8, u8),
}

impl Layout {
    /// Resolve the exact tables just staged by the ordinary bind. Compare
    /// both bases with the user words actually sent, even on a repeated
    /// dispatch. A partially filled block is never visible to the GPU.
    fn resolve(
        &self,
        user: Option<&[u32]>,
        made: &[(u8, u32)],
        mut word: impl FnMut(u8, u32) -> Option<u32>,
        mut shift: impl FnMut(u32) -> Option<u32>,
    ) -> Result<[u32; 64], Missing> {
        let user = user.filter(|u| u.len() == USER).ok_or(Missing::UserData)?;
        let mut values = [0; 64];
        values[..USER].copy_from_slice(user);
        let mut cursor = USER;
        for (t, indices) in self.tables.iter().enumerate() {
            let table = t as u8;
            let base = user[4 + t];
            if made.iter().find(|&&(s, _)| s == table) != Some(&(table, base)) {
                return Err(Missing::Table(table));
            }
            for &entry in *indices {
                // Eight dwords per source descriptor. Do not fold a wrapped
                // byte address into the unwrapped host table.
                let offset = u32::from(entry) * 8;
                values[cursor] = base
                    .checked_add(offset * 4)
                    .and_then(|_| word(table, offset))
                    .ok_or(Missing::Entry(table, entry))?;
                cursor += 1;
            }
        }
        for &(_, table, entry) in self.biases {
            let i = self
                .slots()
                .position(|key| key == (table, entry))
                .ok_or(Missing::Entry(table, entry))?;
            let desc = values[USER + i];
            values[cursor] = shift(desc).ok_or(Missing::Bias(table, entry))?;
            cursor += 1;
        }
        Ok(values)
    }
}

pub(crate) struct Pass {
    index: usize,
    tiled: bool,
    root: ID3D12RootSignature,
    pso: ID3D12PipelineState,
    direct: Option<gi_constants::Program>,
}

impl Pass {
    /// Called *after* the parent kernel has matched its full source, root
    /// and binding pins. An optional PSO failure leaves its route available.
    pub(super) fn prepare(
        device: &ID3D12Device,
        stage: &Stage,
        samplers: &[D3D12_STATIC_SAMPLER_DESC],
    ) -> Option<Self> {
        if mode() == Mode::Off || stage.user_data != Some((0, USER as u32)) {
            return None;
        }
        let index = KERNELS.iter().position(|k| k.shader == stage.shader.hash)?;
        let words = &stage.translated().host.user_data;
        for (index, slot) in [(4, 0), (5, 1)] {
            if !words.iter().any(|w| {
                w.root == vint_shader::RootType::Table
                    && w.index == index
                    && w.slot == slot
                    && w.dword == 0
            }) {
                return None;
            }
        }
        let prefetch = KERNELS[index].prefetch.is_some() && super::lighting::prefetch_gather();
        // Direct::select admits only 480x540x1 and 480x270x1 respectively.
        // Keep ordinary compact binding if the optional PSO is refused.
        if KERNELS[index].tile.is_some() && tile_order() {
            if let Some(pass) = Self::create(device, index, samplers, false, true) {
                return Some(pass);
            }
            tracing::warn!(
                shader = KERNELS[index].shader,
                "native tile order unavailable"
            );
        }
        Self::create(device, index, samplers, prefetch, false)
    }

    fn create(
        device: &ID3D12Device,
        index: usize,
        samplers: &[D3D12_STATIC_SAMPLER_DESC],
        prefetch: bool,
        tiled: bool,
    ) -> Option<Self> {
        let kernel = &KERNELS[index];
        let root = compact_root(device, kernel.layout.words(), samplers, 0)?;
        let code = match (prefetch, tiled) {
            (true, true) => return None,
            (false, true) => kernel.tile?,
            (true, false) => kernel.prefetch?,
            (false, false) => kernel.code,
        };
        let code = super::direct::hustler::compact(kernel.shader, code, tiled, false);
        let pso = companion(device, &root, code, kernel.shader)?;
        let direct = if kernel.tile.is_some() && gi_constants_enabled() {
            let program = gi_constants::Program::create(device, index, samplers, tiled);
            if program.is_none() {
                tracing::warn!(
                    shader = kernel.shader,
                    "native GI constant roots unavailable"
                );
            }
            program
        } else {
            None
        };
        Some(Self {
            index,
            tiled,
            root,
            pso,
            direct,
        })
    }

    /// The caller has selected the original native companion and resolved
    /// its entire ordinary root. A failure leaves all command state intact.
    pub(crate) fn resolve(
        &self,
        user: Option<&[u32]>,
        made: &[(u8, u32)],
        word: impl FnMut(u8, u32) -> Option<u32>,
        shift: impl FnMut(u32) -> Option<u32>,
        window: impl FnMut(u32) -> Option<(u64, u64)>,
    ) -> Option<Binding<'_>> {
        let kernel = &KERNELS[self.index];
        let values = match kernel.layout.resolve(user, made, word, shift) {
            Ok(values) => values,
            Err(reason) => {
                if FALLBACK[self.index].fetch_add(1, Relaxed) == 0 {
                    tracing::info!(shader = kernel.shader, ?reason, "native compact fallback");
                }
                return None;
            }
        };
        let addresses = self
            .direct
            .as_ref()
            .and_then(|p| p.resolve(self.index, &values, window));
        Some(Binding {
            pass: self,
            values,
            addresses,
        })
    }

    pub(crate) fn selected(&self) -> bool {
        mode().select()
    }

    #[cfg(feature = "bench")]
    pub(crate) fn alternating(&self) -> bool {
        mode() == Mode::Alternate
    }
}

/// The CPU resolves every entry before either the profile marker or
/// any change to the command list. Only a complete block can be bound.
pub(crate) struct Binding<'a> {
    pass: &'a Pass,
    values: [u32; 64],
    addresses: Option<gi_constants::Addresses>,
}

impl Binding<'_> {
    pub(crate) fn bind(&self, list: &HostList) {
        let pass = self.pass;
        let kernel = &KERNELS[pass.index];
        let direct = pass.direct.as_ref().zip(self.addresses.as_ref());
        let (root, pso) = direct.map_or((&pass.root, &pass.pso), |(p, _)| (&p.root, &p.pso));
        list.keep(root);
        list.keep(pso);
        // SAFETY: this list is open with the original descriptor heaps
        // already bound. The private root has one complete constants block
        // at parameter zero. The command immediately copies those words.
        unsafe {
            list.list.SetComputeRootSignature(root);
            list.list.SetComputeRoot32BitConstants(
                0,
                kernel.layout.words() as u32,
                self.values.as_ptr().cast(),
                0,
            );
            if let Some((program, addresses)) = direct {
                program.bind(pass.index, list, addresses);
            }
            list.list.SetPipelineState(pso);
        }
        RECORDED[pass.index].fetch_add(1, Relaxed);
        if pass.tiled {
            TILED[pass.index].fetch_add(1, Relaxed);
        }
    }
}

#[cfg(all(test, windows))]
impl Pass {
    /// The offscreen fixtures provide the same static sampler declarations
    /// as their native control. They have no title, shader cache or launcher.
    pub(super) fn fixture(
        device: &ID3D12Device,
        shader: &str,
        samplers: &[D3D12_STATIC_SAMPLER_DESC],
    ) -> anyhow::Result<Self> {
        Self::fixture_variant(device, shader, samplers, false)
    }

    pub(super) fn fixture_variant(
        device: &ID3D12Device,
        shader: &str,
        samplers: &[D3D12_STATIC_SAMPLER_DESC],
        prefetch: bool,
    ) -> anyhow::Result<Self> {
        use anyhow::Context;
        let i = KERNELS
            .iter()
            .position(|k| k.shader == shader)
            .context("compact fixture")?;
        Self::create(device, i, samplers, prefetch, false).context("compact fixture PSO")
    }

    pub(super) fn tile_fixture(
        device: &ID3D12Device,
        shader: &str,
        samplers: &[D3D12_STATIC_SAMPLER_DESC],
    ) -> anyhow::Result<Self> {
        use anyhow::Context;
        let i = KERNELS
            .iter()
            .position(|k| k.shader == shader)
            .context("tiled fixture")?;
        Self::create(device, i, samplers, false, true).context("tiled fixture PSO")
    }

    pub(super) fn bind_fixture(
        &self,
        list: &HostList,
        user: &[u32; USER],
        data: &[u32],
        shifts: usize,
    ) -> anyhow::Result<()> {
        self.bind_windows(list, user, data, shifts, false, |_| None)
    }

    pub(super) fn enable_fixture_windows(
        &mut self,
        device: &ID3D12Device,
        samplers: &[D3D12_STATIC_SAMPLER_DESC],
    ) -> anyhow::Result<()> {
        self.direct = Some(
            gi_constants::Program::create(device, self.index, samplers, self.tiled)
                .ok_or_else(|| anyhow::anyhow!("GI root fixture PSO"))?,
        );
        Ok(())
    }

    pub(super) fn bind_windows(
        &self,
        list: &HostList,
        user: &[u32; USER],
        data: &[u32],
        shifts: usize,
        test_missing: bool,
        mut window: impl FnMut(u32) -> Option<(u64, u64)>,
    ) -> anyhow::Result<()> {
        let mut resolve = |missing: bool| {
            self.resolve(
                Some(user),
                &[(0, user[4]), (1, user[5])],
                |table, offset| {
                    let at = (user[4 + table as usize] + offset * 4) >> 5;
                    data.get(at as usize).copied()
                },
                |desc| {
                    if desc >> 31 != 0 {
                        Some(desc << 4)
                    } else {
                        data.get(shifts + desc.min(2_097_151) as usize).copied()
                    }
                },
                |slot| if missing { None } else { window(slot) },
            )
        };
        let bound =
            resolve(false).ok_or_else(|| anyhow::anyhow!("compact fixture did not bind"))?;
        if self.direct.is_some() {
            anyhow::ensure!(
                bound.addresses.is_some(),
                "GI fixture refused a complete view"
            );
            let fallback = resolve(true).ok_or_else(|| anyhow::anyhow!("no compact fallback"))?;
            anyhow::ensure!(
                fallback.addresses.is_none(),
                "GI fixture reused stale roots"
            );
            bound.bind(list);
            fallback.bind(list);
            if test_missing && self.tiled {
                // Exercise the fallback shader too. The ordinary untiled
                // fixture covers this same case with the complete roots.
                return Ok(());
            }
        }
        bound.bind(list);
        Ok(())
    }
}

pub(super) fn report() {
    if gi_constants_enabled() {
        gi_constants::report();
    }
    if mode() != Mode::Off {
        for (i, k) in KERNELS.iter().enumerate() {
            tracing::info!(
                shader = k.shader,
                recorded = RECORDED[i].load(Relaxed),
                fallback = FALLBACK[i].load(Relaxed),
                tiled = TILED[i].load(Relaxed),
                "native compact dispatches"
            );
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn native_tile_order_preserves_every_group_and_quad() {
        // Read the permutation at group granularity. Both kernels visit
        // 16x16 pixels for each consecutive run of groups. Neither touches
        // the lane assignment within a group, even at a clamped camera edge.
        for (w, h, mask, rows) in [
            (480, 540, 3, 4),
            (480, 270, 1, 8),
            (8, 4, 3, 4),
            (4, 2, 1, 8),
        ] {
            let permute = |x: usize, y: usize| {
                let d = ((x >> 1) ^ y) & mask;
                (x ^ (d << 1), y ^ d)
            };
            let span = (mask + 1) * 2;
            let mut visited = vec![false; w * h];
            for y in 0..h {
                for x in 0..w {
                    let (a, b) = permute(x, y);
                    assert!(a < w && b < h);
                    assert_eq!(permute(a, b), (x, y));
                    assert!(!std::mem::replace(&mut visited[b * w + a], true));
                    let origin = permute(x / span * span, y);
                    assert_eq!(
                        (a * 8 / 16, b * rows / 16),
                        (origin.0 * 8 / 16, origin.1 * rows / 16)
                    );
                }
            }
            assert!(visited.into_iter().all(|x| x));
        }
        let local = |i: u32| {
            (
                (i & 1) | ((i >> 1) & 2) | ((i >> 2) & 4),
                ((i >> 1) & 1) | ((i >> 2) & 2) | ((i >> 3) & 4),
            )
        };
        for base in (0..64).step_by(4) {
            let (x, y) = local(base);
            assert_eq!((x | y) & 1, 0);
            for lane in 0..4 {
                assert_eq!(local(base + lane), (x + (lane & 1), y + (lane >> 1)));
            }
        }
        for (i, k) in KERNELS.iter().enumerate() {
            assert_eq!(k.tile.is_some(), i < 2);
            if let Some(code) = k.tile {
                assert!(code != k.code && k.prefetch.is_none());
            }
        }
    }

    #[test]
    fn native_compact_resolves_each_bind_and_preserves_user_bits() {
        for kernel in &KERNELS {
            let layout = kernel.layout;
            assert!(layout.words() <= 64 && layout.words() % 4 == 0);
            let mut last = None;
            for generation in 0..2 {
                let user = [4, 3, 2, 1, 256, 8192, generation, 0];
                let tables = [(1, 8192), (0, 256)];
                let lookup = |table: u8, offset: u32| {
                    Some(generation * 10_000 + u32::from(table) * 2048 + offset / 8)
                };
                let bias = |slot| Some(slot * 4);
                let values = layout.resolve(Some(&user), &tables, lookup, bias).unwrap();
                assert_eq!(&values[..USER], &user);
                let mut end = USER;
                for (table, entry) in layout.slots() {
                    assert_eq!(Some(values[end]), lookup(table, u32::from(entry) * 8));
                    end += 1;
                }
                for &(_, table, entry) in layout.biases {
                    assert_eq!(
                        Some(values[end]),
                        lookup(table, u32::from(entry) * 8).and_then(bias)
                    );
                    end += 1;
                }
                assert!(values[end..].iter().all(|&x| x == 0));
                if let Some(previous) = last {
                    assert_ne!(values[USER], previous);
                }
                last = Some(values[USER]);
            }
        }
    }

    #[test]
    fn native_compact_refuses_partial_stale_and_wrapped_tables() {
        let user = [0, 0, 0, 0, 256, 8192, 1, 0];
        let tables = [(0, 256), (1, 8192)];
        for kernel in &KERNELS {
            let layout = kernel.layout;
            let load = |_, offset| Some(offset);
            assert_eq!(
                layout.resolve(Some(&user[..7]), &tables, load, Some),
                Err(Missing::UserData)
            );
            assert_eq!(
                layout.resolve(Some(&user), &tables[..1], load, Some),
                Err(Missing::Table(1))
            );
            let mut stale = user;
            stale[4] += 32;
            assert_eq!(
                layout.resolve(Some(&stale), &tables, load, Some),
                Err(Missing::Table(0))
            );
            stale[4] = u32::MAX - 31;
            assert!(matches!(
                layout.resolve(Some(&stale), &[(0, stale[4]), tables[1]], load, Some),
                Err(Missing::Entry(0, _))
            ));
            for (t, i) in layout.slots() {
                let partial =
                    |table, offset| ((table, offset) != (t, u32::from(i) * 8)).then_some(1);
                assert_eq!(
                    layout.resolve(Some(&user), &tables, partial, Some),
                    Err(Missing::Entry(t, i))
                );
            }
            assert!(matches!(
                layout.resolve(Some(&user), &tables, load, |_| None),
                Err(Missing::Bias(..))
            ));
        }
    }
}
