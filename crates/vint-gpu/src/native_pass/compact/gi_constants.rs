//! Dedicated read-only SRVs for literal constant rows. Keep the compact
//! signature available; any missing window declines this extra signature.
use super::*;
use vint_shader::emit::{self, ConstantView, ResolvedOrigin};

const N: usize = emit::CONSTANT_VIEWS;
pub(super) type Addresses = [u64; N];
static BOUND: [AtomicU64; 2] = [const { AtomicU64::new(0) }; 2];
static REFUSED: [AtomicU64; 2] = [const { AtomicU64::new(0) }; 2];
static MISSES: [[AtomicU64; N]; 2] = [const { [const { AtomicU64::new(0) }; N] }; 2];

const _: () = assert!(constants::FIRST_SRV == emit::CONSTANT_SRV as u32);
const _: () = assert!(constants::SPACE == emit::ROOT_CBV_SPACE);

pub(super) struct Program {
    views: Vec<ConstantView>,
    pub(super) root: ID3D12RootSignature,
    pub(super) pso: ID3D12PipelineState,
}

fn reads(index: usize) -> Option<&'static [constants::Reads]> {
    match index {
        0 => Some(constants::TEMPORAL),
        1 => Some(constants::MASKS),
        _ => None,
    }
}

fn views(index: usize) -> Option<Vec<ConstantView>> {
    let layout = KERNELS.get(index)?.layout;
    reads(index)?
        .iter()
        .map(|read| {
            let i = layout
                .slots()
                .position(|slot| slot == (read.table, read.entry))?;
            Some(ConstantView {
                origin: ResolvedOrigin {
                    index: (USER + i) as u32,
                    inline_slot: 606_783,
                    limit: 999_999,
                },
                end: read.end(),
            })
        })
        .collect()
}

impl Program {
    pub(super) fn create(
        device: &ID3D12Device,
        index: usize,
        samplers: &[D3D12_STATIC_SAMPLER_DESC],
        tiled: bool,
    ) -> Option<Self> {
        let code: &[u8] = match (index, tiled) {
            (0, false) => include_bytes!(concat!(env!("OUT_DIR"), "/compact_roots_temporal.dxil")),
            (0, true) => include_bytes!(concat!(
                env!("OUT_DIR"),
                "/compact_roots_tile_temporal.dxil"
            )),
            (1, false) => include_bytes!(concat!(env!("OUT_DIR"), "/compact_roots_masks.dxil")),
            (1, true) => include_bytes!(concat!(env!("OUT_DIR"), "/compact_roots_tile_masks.dxil")),
            _ => return None,
        };
        let code = super::super::direct::hustler::compact(KERNELS[index].shader, code, tiled, true);
        let views = views(index)?;
        let root = compact_root(device, KERNELS[index].layout.words(), samplers, views.len())?;
        let pso = companion(device, &root, code, KERNELS[index].shader)?;
        Some(Self { views, root, pso })
    }

    pub(super) fn resolve(
        &self,
        index: usize,
        data: &[u32],
        mut window: impl FnMut(u32) -> Option<(u64, u64)>,
    ) -> Option<Addresses> {
        use super::super::resolved::constant_addresses;
        let result = constant_addresses(&self.views, data, &mut window);
        if result.is_none() {
            // Track every rejected window, including cold optional bindings.
            let first = REFUSED[index].fetch_add(1, Relaxed) == 0;
            for (i, view) in self.views.iter().enumerate() {
                if constant_addresses(std::slice::from_ref(view), data, &mut window).is_none() {
                    MISSES[index][i].fetch_add(1, Relaxed);
                    if first {
                        let read = &reads(index).unwrap()[i];
                        tracing::info!(
                            shader = KERNELS[index].shader,
                            view = read.name,
                            bytes = view.end,
                            "native GI constant window unavailable"
                        );
                    }
                }
            }
        }
        result
    }

    pub(super) fn bind(&self, index: usize, list: &HostList, addresses: &Addresses) {
        // SAFETY: This signature has one parameter per verified live raw
        // view after the compact constants. Set *all* of them each time.
        unsafe {
            for (i, &address) in addresses[..self.views.len()].iter().enumerate() {
                list.list
                    .SetComputeRootShaderResourceView(i as u32 + 1, address);
            }
        }
        BOUND[index].fetch_add(1, Relaxed);
    }
}

pub(super) fn report() {
    for i in 0..2 {
        let missing = MISSES[i].each_ref().map(|counter| counter.load(Relaxed));
        tracing::info!(
            shader = KERNELS[i].shader,
            direct = BOUND[i].load(Relaxed),
            fallback = REFUSED[i].load(Relaxed),
            ?missing,
            "native GI constant dispatches"
        );
    }
}

#[test]
fn native_gi_constants_cover_every_literal_row_and_recheck_all_windows() {
    use super::super::resolved::constant_addresses;
    for index in 0..2 {
        let views = views(index).unwrap();
        let layout = KERNELS[index].layout;
        assert_eq!(layout.words() + 2 * views.len(), [60, 62][index]);
        let mut data = [0u32; 64];
        for (i, v) in views.iter().enumerate() {
            let r = &reads(index).unwrap()[i];
            assert_eq!(
                layout.slots().nth(v.origin.index as usize - USER),
                Some((r.table, r.entry))
            );
            assert!(r.rows.iter().all(|&row| (u32::from(row) + 1) * 16 <= v.end));
            data[v.origin.index as usize] = i as u32 + 1;
        }
        for (i, v) in views.iter().enumerate() {
            let slot = i as u32 + 1;
            let end = u64::from(v.end);
            let prove = |words: &[u32], bytes: u64| {
                constant_addresses(&views, words, |s| {
                    Some((
                        u64::from(s) << 16,
                        if s == slot || s == 606_783 {
                            bytes
                        } else {
                            4096
                        },
                    ))
                })
            };
            let initial = prove(&data, end).unwrap();
            assert_eq!(initial[i], u64::from(slot) << 16);
            assert!(prove(&data, end - 4).is_none());
            assert!(
                constant_addresses(&views, &data, |s| (s != slot).then_some((0x1000, 4096)))
                    .is_none()
            );
            let mut changed = data;
            changed[v.origin.index as usize] = 0x8000_0003;
            assert!(prove(&changed, end + 44).is_none());
            assert_eq!(
                prove(&changed, end + 48).unwrap()[i],
                (606_783u64 << 16) + 48
            );
            changed[v.origin.index as usize] = 0x87ff_f001;
            assert!(prove(&changed, u64::MAX).is_none());
        }
    }
    assert!(views(2).is_none() && views(3).is_none());
}
