//! Host textures for the textures the title places, cut from heaps that
//! stay.
//!
//! A committed texture is an allocation of the graphics kernel's on
//! Microsoft's runtime, and the title places textures by the thousand a
//! second while it streams: a capture of a drive had 171,774 of them in
//! 150 s at 0.31 ms each on the title's render thread, 72% of the time of
//! its long frames. A texture placed in a heap that
//! is there already asks the kernel for nothing.
//!
//! The heaps and their pieces are D3D12 Memory Allocator's (`d3d12ma/`,
//! built by `build.rs`), behind the functions here: heaps of [`BLOCK`]
//! bytes (one quarter for small placements with VINT_VRAM_PACK=1) in three pools of the layer's, by what they may hold
//! (`d3d12ma/shim.cpp` has why the pools are the layer's and their heaps of
//! one size), and a piece taken back when the host destroys the texture
//! placed in it (the piece is the texture's private data).
//!
//! Whether a heap may be made for a texture is the budget's word
//! (`crate::cardmem::may_grow`): while the card's use with one more heap is
//! at or under the target, it may; from there a texture takes free space of
//! the heaps there are, which `crate::mips` holds free by dropping kept
//! textures. A texture that finds no room there has a heap made all the
//! same, counted: it is one the title shows. A texture larger than a heap
//! has a heap of its own, counted.
//!
//! The heaps that hold targets have a target's residency tier, critical
//! (`crate::residency`; the system's default for a heap of targets is in
//! the same bucket, so this states it rather than raises it); the others
//! keep the default with the streamed textures in them, for the system to
//! evict first (#9).
//!
//! A texture that takes 128 KiB or less at the default 64 KiB is placed
//! on 4 KiB instead where the host allows it and it then takes less
//! (`d3d12ma/shim.cpp` `on_4k`): the title streams tens of thousands of
//! textures smaller than 64 KiB, and at the default each takes that. They
//! have heaps of their own, so that their coming and going leaves the
//! larger textures' heaps whole spaces.
//! Counted with the budget's line (`crate::cardmem`).
//!
//! The layer lets a texture go only once the submissions that name
//! it have finished, so a piece is not taken again while the card may use
//! it. A piece holds what the texture before it held: the levels a
//! placement shows are uploaded before they are read
//! (`crate::texevents`).

use std::ffi::c_void;
use std::sync::OnceLock;

use windows::Win32::Graphics::Direct3D12::{
    D3D12_RESOURCE_DESC, D3D12_RESOURCE_STATES, ID3D12Resource,
};
use windows::Win32::Graphics::Dxgi::{
    CreateDXGIFactory2, DXGI_CREATE_FACTORY_FLAGS, IDXGIAdapter, IDXGIFactory4,
};
use windows::core::{HRESULT, Interface};

unsafe extern "C" {
    fn vint_d3d12ma_create(
        device: *mut c_void,
        adapter: *mut c_void,
        block: u64,
        target_priority: i32,
        pack: i32,
        heaps: *mut *mut c_void,
    ) -> HRESULT;
    fn vint_d3d12ma_texture(
        heaps: *mut c_void,
        device: *mut c_void,
        desc: *const D3D12_RESOURCE_DESC,
        state: i32,
        grow: i32,
        texture: *mut *mut c_void,
        bytes: *mut u64,
        how: *mut u32,
        saved: *mut u64,
        heap_id: *mut usize,
    ) -> HRESULT;
    fn vint_d3d12ma_bytes(heaps: *mut c_void, all: *mut u64, taken: *mut u64);
    fn vint_d3d12ma_blocks(heaps: *mut c_void, count: *mut u64, bytes: *mut u64);
}

/// The maximum size of a heap of the pools': textures of up to this are cut from
/// such heaps (the allocator's own default size for its heaps).
pub(crate) const BLOCK: u64 = 64 << 20;

pub(crate) fn packing() -> bool {
    static PACK: OnceLock<bool> = OnceLock::new();
    *PACK.get_or_init(|| !std::env::var_os("VINT_VRAM_PACK").is_some_and(|v| v == "0"))
}

// Count all Hosted owners, including non-mip textures. Outstanding lists can
// hold COM references longer. This is a selection hint, never a release fence.
static LIVE: std::sync::Mutex<std::collections::BTreeMap<usize, usize>> =
    std::sync::Mutex::new(std::collections::BTreeMap::new());

pub(crate) struct Placement(usize);

impl Placement {
    pub(crate) fn new(heap: usize) -> Self {
        if heap != 0 {
            *LIVE.lock().unwrap().entry(heap).or_default() += 1;
        }
        Self(heap)
    }

    pub(crate) fn id(&self) -> Option<usize> {
        (self.0 != 0).then_some(self.0)
    }
}

impl Drop for Placement {
    fn drop(&mut self) {
        if self.0 != 0 {
            let mut live = LIVE.lock().unwrap();
            let n = live.get_mut(&self.0).unwrap();
            *n -= 1;
            if *n == 0 {
                live.remove(&self.0);
            }
        }
    }
}

/// Prefer the least costly whole group of cold textures. Never hold LIVE
/// during retirement. Partial groups (including a truncated scan) lose.
pub(crate) fn cold_heap(
    cold: &std::collections::BTreeMap<usize, (usize, u64, u64)>,
) -> Option<usize> {
    let live = LIVE.lock().unwrap();
    cold.iter()
        .filter(|(id, (count, bytes, _))| {
            *count <= 64 && *bytes <= 8 << 20 && live.get(id) == Some(count)
        })
        .min_by_key(|(_, (_, bytes, newest))| (*bytes, *newest))
        .map(|(&id, _)| id)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    #[ignore = "requires a D3D12 adapter supporting small texture alignment"]
    fn small_heap_residency_on_device() {
        use windows::Win32::Graphics::{
            Direct3D::D3D_FEATURE_LEVEL_12_0,
            Direct3D12::*,
            Dxgi::Common::{DXGI_FORMAT_R8G8B8A8_UNORM, DXGI_SAMPLE_DESC},
        };
        let mut device: Option<ID3D12Device> = None;
        // SAFETY: the device, adapter and out parameters live throughout.
        unsafe { D3D12CreateDevice(None, D3D_FEATURE_LEVEL_12_0, &mut device) }.unwrap();
        let device = device.unwrap();
        let adapter: IDXGIAdapter = unsafe {
            CreateDXGIFactory2::<IDXGIFactory4>(DXGI_CREATE_FACTORY_FLAGS(0))
                .unwrap()
                .EnumAdapterByLuid(device.GetAdapterLuid())
                .unwrap()
        };
        let desc = D3D12_RESOURCE_DESC {
            Dimension: D3D12_RESOURCE_DIMENSION_TEXTURE2D,
            Width: 128,
            Height: 64,
            DepthOrArraySize: 1,
            MipLevels: 1,
            Format: DXGI_FORMAT_R8G8B8A8_UNORM,
            SampleDesc: DXGI_SAMPLE_DESC {
                Count: 1,
                Quality: 0,
            },
            ..Default::default()
        };
        for pack in [false, true] {
            let mut heaps = std::ptr::null_mut();
            // SAFETY: same process-lifetime allocator and piece ownership as production.
            unsafe {
                vint_d3d12ma_create(
                    device.as_raw(),
                    adapter.as_raw(),
                    BLOCK,
                    0,
                    pack.into(),
                    &mut heaps,
                )
                .ok()
                .unwrap();
            }
            let stats = || {
                let (mut all, mut taken) = (0, 0);
                // SAFETY: initialized allocator and writable outputs.
                unsafe { vint_d3d12ma_bytes(heaps, &mut all, &mut taken) };
                (all, taken)
            };
            let mut textures = Vec::new();
            for _ in 0..1100 {
                let mut raw = std::ptr::null_mut();
                let (mut size, mut how, mut saved, mut heap) = (0, 0, 0, 0);
                // SAFETY: valid inputs and outputs. Exercise the required-growth retry.
                let texture = unsafe {
                    vint_d3d12ma_texture(
                        heaps,
                        device.as_raw(),
                        &desc,
                        D3D12_RESOURCE_STATE_COPY_DEST.0,
                        0,
                        &mut raw,
                        &mut size,
                        &mut how,
                        &mut saved,
                        &mut heap,
                    )
                    .ok()
                    .unwrap();
                    ID3D12Resource::from_raw(raw)
                };
                assert_eq!(how & 4, 4);
                assert_eq!(heap != 0, pack);
                let placed = unsafe { texture.GetDesc() };
                assert_eq!(
                    (placed.Width, placed.Height, placed.Format, placed.MipLevels),
                    (desc.Width, desc.Height, desc.Format, desc.MipLevels)
                );
                textures.push((texture, Placement::new(heap)));
            }
            let mut cold = std::collections::BTreeMap::new();
            if let Some(id) = textures[0].1.id() {
                cold.insert(id, (1, 32768, 1));
                assert_eq!(cold_heap(&cold), None);
            }
            let full = stats();
            textures.truncate(1);
            if pack {
                assert_eq!(cold_heap(&cold), textures[0].1.id());
            }
            let tail = stats();
            // A pending GPU reference can outlive the cache owner. Retiring
            // that owner must not allow its placement to be reused early.
            let held = textures[0].0.clone();
            drop(textures);
            assert_eq!(cold_heap(&cold), None);
            assert_eq!(stats(), tail);
            drop(held);
            let empty = stats();
            eprintln!("pack={pack} full={full:?} tail={tail:?} empty={empty:?}");
            assert_eq!(empty.1, 0);
            assert_eq!(tail.1 * 1100, full.1);
            assert!(tail.1 > 0);
            if pack {
                assert!(tail.0 <= BLOCK / 2);
                assert!(empty.0 <= BLOCK / 4);
            } else {
                assert_eq!(tail.0, BLOCK);
            }
        }
    }

    #[test]
    fn cold_heap_requires_every_owner_and_bounds_the_cost() {
        let a = Placement::new(11);
        let extra = Placement::new(11);
        let b = Placement::new(12);
        let mut cold = std::collections::BTreeMap::from([(11, (1, 1024, 1)), (12, (1, 2048, 2))]);
        assert_eq!(Placement::new(0).id(), None);
        assert_eq!(cold_heap(&cold), Some(12));
        cold.insert(11, (2, 1024, 1));
        assert_eq!(cold_heap(&cold), Some(11));
        cold.insert(11, (1, 1024, 1));
        drop(extra);
        assert_eq!(cold_heap(&cold), Some(11));
        cold.insert(11, (1, 2048, 3));
        assert_eq!(cold_heap(&cold), Some(12));
        drop(b);
        cold.insert(11, (1, (8 << 20) + 1, 3));
        assert_eq!(cold_heap(&cold), None);
        drop(a);
        let owners: Vec<_> = (0..65).map(|_| Placement::new(11)).collect();
        cold.insert(11, (owners.len(), 4096, 4));
        assert_eq!(cold_heap(&cold), None);
    }
}

/// The allocator and its pools (the shim's `Heaps`), kept for the run.
struct Allocator(*mut c_void);
// SAFETY: D3D12 Memory Allocator's allocator is made for use from any
// thread (its own locks).
unsafe impl Send for Allocator {}
// SAFETY: as above.
unsafe impl Sync for Allocator {}

static ALLOCATOR: OnceLock<Option<Allocator>> = OnceLock::new();

fn allocator(host: &crate::host::Host) -> Option<&'static Allocator> {
    ALLOCATOR
        .get_or_init(|| {
            // SAFETY: plain queries and object creation; the allocator
            // holds the device and the adapter it is given.
            let made = unsafe {
                (|| -> windows::core::Result<Allocator> {
                    let adapter: IDXGIAdapter = CreateDXGIFactory2::<IDXGIFactory4>(DXGI_CREATE_FACTORY_FLAGS(0))?
                        .EnumAdapterByLuid(host.device.GetAdapterLuid())?;
                    let mut allocator = std::ptr::null_mut();
                    let target_priority = crate::residency::raw_for_heaps(crate::residency::Priority::Critical);
                    vint_d3d12ma_create(host.device.as_raw(), adapter.as_raw(), BLOCK, target_priority, packing().into(), &mut allocator)
                        .ok()?;
                    Ok(Allocator(allocator))
                })()
            };
            match made {
                Ok(allocator) => {
                    tracing::info!(
                        "placed textures: host textures cut from D3D12 Memory Allocator's heaps of up to {} MB in the \
                         layer's pools, a heap made while the card's budget allows",
                        BLOCK >> 20
                    );
                    Some(allocator)
                }
                Err(e) => {
                    tracing::error!(error = %e, "placed textures: no allocator for their host textures: none is made");
                    None
                }
            }
        })
        .as_ref()
}

/// A host texture of `desc` (the host's layout) in `state`, placed in a
/// piece of a heap of the allocator's (module comment: whether one may be
/// made for it). `None`, said once, if the allocator or the host refuses
/// it.
#[track_caller]
pub(crate) fn texture(
    host: &crate::host::Host,
    desc: *const D3D12_RESOURCE_DESC,
    state: D3D12_RESOURCE_STATES,
    heap_id: &mut usize,
) -> Option<ID3D12Resource> {
    let allocator = allocator(host)?;
    let mut texture = std::ptr::null_mut();
    let (mut bytes, mut how, mut saved) = (0u64, 0u32, 0u64);
    let grow = crate::cardmem::may_grow(BLOCK);
    // SAFETY: the allocator and the device are live; `desc` is a whole
    // description the caller holds; the out pointers are ours.
    let made = unsafe {
        vint_d3d12ma_texture(
            allocator.0,
            host.device.as_raw(),
            desc,
            state.0,
            grow.into(),
            &mut texture,
            &mut bytes,
            &mut how,
            &mut saved,
            heap_id,
        )
    };
    if made.is_err() || texture.is_null() {
        static SAID: std::sync::Once = std::sync::Once::new();
        SAID.call_once(|| {
            tracing::error!(
                error = %windows::core::Error::from(made),
                bytes,
                "placed textures: a host texture could not be placed in a heap: none is made (said once)"
            );
        });
        return None;
    }
    match how & 3 {
        1 => crate::cardmem::add(crate::cardmem::PAST_TARGET, 1),
        2 => crate::cardmem::add(crate::cardmem::OWN_HEAP, 1),
        _ => {}
    }
    crate::cardmem::add(crate::cardmem::PLACED, 1);
    if how & 4 != 0 {
        crate::cardmem::add(crate::cardmem::PLACED_SMALL, 1);
        crate::cardmem::add(crate::cardmem::PLACED_SMALL_SAVED, saved);
    }
    crate::made::at("texture placed in a heap", bytes);
    // SAFETY: a reference the call gave us.
    Some(unsafe { ID3D12Resource::from_raw(texture) })
}

/// The bytes of the heaps on the card and, of them, those in pieces taken
/// (the allocator's own counts); `None` before the first texture. A piece
/// given back is free space of its heap, for the next texture: the heap
/// itself goes back to the system only when it is empty, so letting
/// textures go lowers the second figure and, as a rule, not the card's
/// memory in use.
pub(crate) fn bytes() -> Option<[u64; 2]> {
    let allocator = ALLOCATOR.get()?.as_ref()?;
    let (mut heaps, mut taken) = (0u64, 0u64);
    // SAFETY: the allocator is live for the run; the out pointers are ours.
    unsafe { vint_d3d12ma_bytes(allocator.0, &mut heaps, &mut taken) };
    Some([heaps, taken])
}

/// The pools' heaps, their count and bytes, and the bytes of all the
/// allocator's heaps (the rest are heaps of one texture); `None` before
/// the first texture. A pass over the heaps: for a line, not a frame.
pub(crate) fn blocks() -> Option<[u64; 3]> {
    let allocator = ALLOCATOR.get()?.as_ref()?;
    let (mut count, mut pooled, mut all, mut taken) = (0u64, 0u64, 0u64, 0u64);
    // SAFETY: the allocator is live for the run; the out pointers are ours.
    unsafe {
        vint_d3d12ma_blocks(allocator.0, &mut count, &mut pooled);
        vint_d3d12ma_bytes(allocator.0, &mut all, &mut taken);
    }
    Some([count, pooled, all])
}
