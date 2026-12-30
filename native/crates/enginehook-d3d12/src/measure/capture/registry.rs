//! What this module knows of the host objects a program can read through:
//! every resource with the heap range and layout it was made with, every
//! descriptor written into a heap, and the layout of every texture
//! subresource as the submitted lists leave it.
//!
//! Each fact is noted beside the one call that makes it; nothing is asked
//! back from the driver. A descriptor copied from a slot nobody noted is
//! itself unknown, and reading through it refuses the capture.

use std::collections::{BTreeMap, HashMap};
use std::ffi::c_void;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{LazyLock, Mutex, MutexGuard, OnceLock};

use windows::Win32::Graphics::Direct3D::ID3DDestructionNotifier;
use windows::Win32::Graphics::Direct3D12::{
    D3D12_BARRIER_LAYOUT, D3D12_BARRIER_LAYOUT_UNDEFINED, D3D12_BARRIER_SUBRESOURCE_RANGE, D3D12_CONSTANT_BUFFER_VIEW_DESC,
    D3D12_DEPTH_STENCIL_VIEW_DESC, D3D12_CPU_DESCRIPTOR_HANDLE, D3D12_DESCRIPTOR_HEAP_TYPE, D3D12_DESCRIPTOR_HEAP_TYPE_CBV_SRV_UAV, D3D12_FEATURE_DATA_FORMAT_INFO, D3D12_FEATURE_FORMAT_INFO, D3D12_HEAP_FLAGS,
    D3D12_HEAP_PROPERTIES, D3D12_RENDER_TARGET_VIEW_DESC, D3D12_RESOURCE_DESC, D3D12_RESOURCE_DIMENSION_BUFFER,
    D3D12_RESOURCE_DIMENSION_TEXTURE3D, D3D12_SAMPLER_DESC, D3D12_SHADER_RESOURCE_VIEW_DESC, D3D12_TEXTURE_BARRIER,
    D3D12_UNORDERED_ACCESS_VIEW_DESC, ID3D12Device, ID3D12Heap, ID3D12Resource,
};
use windows::core::{IUnknown, Interface};

/// The largest raw description of a view or a sampler, in bytes.
pub const DESC_BYTES: usize = 64;

/// What kind of descriptor a slot holds.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u32)]
pub enum Kind {
    Srv = 0,
    Uav = 1,
    Cbv = 2,
    Sampler = 3,
    Rtv = 4,
    Dsv = 5,
}

impl Kind {
    pub fn of(value: u32) -> Option<Self> {
        [Self::Srv, Self::Uav, Self::Cbv, Self::Sampler, Self::Rtv, Self::Dsv].into_iter().find(|k| *k as u32 == value)
    }
}

/// One noted descriptor: the native description byte for byte.
#[derive(Clone, Copy, Debug)]
pub struct Descriptor {
    pub kind: Kind,
    /// The resource's pointer, 0 for a null view (or a CBV or sampler).
    pub resource: usize,
    /// That resource's [`Resource::generation`].
    pub generation: u64,
    pub desc: [u8; DESC_BYTES],
}

/// A raw D3D12 description as bytes. The structures are plain data the
/// product filled; padding is copied as it stands.
pub fn raw<T: Copy>(desc: &T) -> [u8; DESC_BYTES] {
    const { assert!(size_of::<T>() <= DESC_BYTES) };
    let mut out = [0u8; DESC_BYTES];
    // SAFETY: `T` is plain data no longer than the array.
    unsafe { std::ptr::copy_nonoverlapping(std::ptr::from_ref(desc).cast::<u8>(), out.as_mut_ptr(), size_of::<T>()) };
    out
}

/// The description [`raw`] was made from.
///
/// # Safety
/// `bytes` came from `raw` of the same `T`.
pub unsafe fn unraw<T: Copy>(bytes: &[u8; DESC_BYTES]) -> T {
    const { assert!(size_of::<T>() <= DESC_BYTES) };
    // SAFETY: by this function's contract.
    unsafe { bytes.as_ptr().cast::<T>().read_unaligned() }
}

/// One live host resource.
#[derive(Clone)]
pub struct Resource {
    pub generation: u64,
    pub object: usize,
    /// The heap it lies in (its own pointer for a committed one) and where.
    pub heap: usize,
    pub heap_offset: u64,
    pub props: D3D12_HEAP_PROPERTIES,
    pub desc: D3D12_RESOURCE_DESC,
    pub layout: D3D12_BARRIER_LAYOUT,
    pub cast: i32,
    pub va: u64,
    pub planes: u32,
}

impl Resource {
    pub fn is_buffer(&self) -> bool {
        self.desc.Dimension == D3D12_RESOURCE_DIMENSION_BUFFER
    }

    /// Array slices as subresources count them (a 3D texture has one).
    pub fn slices(&self) -> u32 {
        if self.desc.Dimension == D3D12_RESOURCE_DIMENSION_TEXTURE3D { 1 } else { u32::from(self.desc.DepthOrArraySize) }
    }

    pub fn subresources(&self) -> u32 {
        u32::from(self.desc.MipLevels) * self.slices() * self.planes
    }

    /// The live object, one reference taken.
    pub fn object(&self) -> Option<ID3D12Resource> {
        let raw = self.object as *mut c_void;
        // SAFETY: the registry drops an entry when its object is destroyed,
        // and the caller holds a list or descriptor the title keeps it alive for.
        unsafe { ID3D12Resource::from_raw_borrowed(&raw) }.cloned()
    }
}

#[derive(Default)]
struct Resources {
    live: HashMap<usize, Resource>,
    /// Buffers by GPU address (several may share a range).
    by_va: BTreeMap<(u64, usize), u64>,
}

static RESOURCES: LazyLock<Mutex<Resources>> = LazyLock::new(Mutex::default);
static GENERATION: AtomicU64 = AtomicU64::new(1);

const SHARDS: usize = 64;
static DESCRIPTORS: LazyLock<Vec<Mutex<HashMap<usize, Descriptor>>>> = LazyLock::new(|| (0..SHARDS).map(|_| Mutex::default()).collect());
static INCREMENTS: OnceLock<[usize; 4]> = OnceLock::new();

type Logged = (usize, D3D12_BARRIER_SUBRESOURCE_RANGE, D3D12_BARRIER_LAYOUT);
/// The texture layout changes each open or closed list records, by list.
static LOGS: LazyLock<Mutex<HashMap<usize, Vec<Logged>>>> = LazyLock::new(Mutex::default);
/// The layouts of the textures a submitted list ever moved.
static LAYOUTS: LazyLock<Mutex<HashMap<usize, (u64, Vec<D3D12_BARRIER_LAYOUT>)>>> = LazyLock::new(Mutex::default);

pub(super) fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(std::sync::PoisonError::into_inner)
}

fn shard(at: usize) -> &'static Mutex<HashMap<usize, Descriptor>> {
    &DESCRIPTORS[(at / 32) % SHARDS]
}

/// The one address of a COM object, whichever interface names it.
pub fn identity<T: Interface>(object: &T) -> usize {
    object.cast::<IUnknown>().map_or(object.as_raw() as usize, |unknown| unknown.as_raw() as usize)
}

unsafe extern "system" fn destroyed(object: *mut c_void) {
    let object = object as usize;
    let mut resources = lock(&RESOURCES);
    if let Some(dead) = resources.live.remove(&object) {
        resources.by_va.remove(&(dead.va, object));
    }
}

/// A resource just made, in `heap` at an offset (`None`: committed), created
/// in `layout` (`UNDEFINED` for a buffer), with its castable format.
pub fn note_resource(resource: &ID3D12Resource, heap: Option<(&ID3D12Heap, u64)>, layout: D3D12_BARRIER_LAYOUT, cast: i32) {
    let object = resource.as_raw() as usize;
    // SAFETY: a live resource.
    let desc = unsafe { resource.GetDesc() };
    let props = match heap {
        // The heap answers for what lies in it: a reserved resource (the
        // descriptor arena) has no heap properties of its own.
        // SAFETY: a live heap.
        Some((heap, _)) => unsafe { heap.GetDesc() }.Properties,
        None => {
            let (mut props, mut flags) = (D3D12_HEAP_PROPERTIES::default(), D3D12_HEAP_FLAGS::default());
            // SAFETY: a live resource and local out slots.
            if let Err(error) = unsafe { resource.GetHeapProperties(Some(&mut props), Some(&mut flags)) } {
                tracing::error!(target: "enginehook::capture", %error, width = desc.Width, "[capture] resource not noted: no heap properties");
                return;
            }
            props
        }
    };
    let buffer = desc.Dimension == D3D12_RESOURCE_DIMENSION_BUFFER;
    // SAFETY: a live buffer.
    let va = if buffer { unsafe { resource.GetGPUVirtualAddress() } } else { 0 };
    let planes = if buffer { 1 } else { planes_of(resource, &desc) };
    let entry = Resource {
        generation: GENERATION.fetch_add(1, Ordering::Relaxed),
        object,
        heap: heap.map_or(object, |(heap, _)| identity(heap)),
        heap_offset: heap.map_or(0, |(_, offset)| offset),
        props,
        desc,
        layout,
        cast,
        va,
        planes,
    };
    {
        let mut resources = lock(&RESOURCES);
        if buffer {
            resources.by_va.insert((va, object), desc.Width);
        }
        resources.live.insert(object, entry);
    }
    // The entry leaves with its object, on every release path at once.
    if let Ok(notifier) = resource.cast::<ID3DDestructionNotifier>() {
        // SAFETY: the callback only uses the value as a key.
        let _ = unsafe { notifier.RegisterDestructionCallback(Some(destroyed), object as *const c_void) };
    }
}

fn planes_of(resource: &ID3D12Resource, desc: &D3D12_RESOURCE_DESC) -> u32 {
    let mut device: Option<ID3D12Device> = None;
    // SAFETY: a live resource answers its device.
    let _ = unsafe { resource.GetDevice(&mut device) };
    let mut info = D3D12_FEATURE_DATA_FORMAT_INFO { Format: desc.Format, PlaneCount: 0 };
    if let Some(device) = device {
        // SAFETY: the feature's own structure and size.
        let _ = unsafe { device.CheckFeatureSupport(D3D12_FEATURE_FORMAT_INFO, std::ptr::from_mut(&mut info).cast(), size_of_val(&info) as u32) };
    }
    u32::from(info.PlaneCount.max(1))
}

/// The live resource at `object`, when it is still generation `generation`.
pub fn resource(object: usize, generation: u64) -> Option<Resource> {
    lock(&RESOURCES).live.get(&object).filter(|r| r.generation == generation).cloned()
}

/// Why the resource of `d` is not the live one: what the registry knows of
/// its address now. A view of memory the title still owns can outlive the
/// resource it was made on; a view written before its resource was noted is
/// this module's own gap. The two must not be read as one.
pub fn gone(d: &Descriptor) -> &'static str {
    match (d.generation, lock(&RESOURCES).live.get(&d.resource)) {
        (0, None) => "the view's resource was never noted, and nothing is noted at its address now",
        (0, Some(_)) => "the view was written before its resource was noted, and the resource is live",
        (_, None) => "the view's resource was noted and has been destroyed since",
        (_, Some(_)) => "the view's resource was destroyed, and a later one has its address",
    }
}

/// The live resource at `object`.
pub fn resource_now(object: usize) -> Option<Resource> {
    lock(&RESOURCES).live.get(&object).cloned()
}

/// The buffer that holds GPU address `va`, and the offset in it: the one
/// that reaches furthest, when buffers share the range.
pub fn buffer_at(va: u64) -> Option<(Resource, u64)> {
    let resources = lock(&RESOURCES);
    // A shared range starts at most a few buffers back.
    let (key, _) = resources
        .by_va
        .range(..=(va, usize::MAX))
        .rev()
        .take(256)
        .filter(|((start, _), size)| va - start < **size)
        .max_by_key(|((start, _), size)| start + **size)?;
    let found = resources.live.get(&key.1)?.clone();
    let offset = va - found.va;
    Some((found, offset))
}

fn note(at: usize, kind: Kind, object: usize, desc: [u8; DESC_BYTES]) {
    let generation = if object == 0 { 0 } else { resource_now(object).map_or(0, |r| r.generation) };
    lock(shard(at)).insert(at, Descriptor { kind, resource: object, generation, desc });
}

fn object(resource: Option<&ID3D12Resource>) -> usize {
    resource.map_or(0, |r| r.as_raw() as usize)
}

/// A shader resource view just written at native CPU handle `at`.
pub fn note_srv(at: usize, resource: Option<&ID3D12Resource>, desc: &D3D12_SHADER_RESOURCE_VIEW_DESC) {
    note(at, Kind::Srv, object(resource), raw(desc));
}

/// An unordered access view just written at `at`.
pub fn note_uav(at: usize, resource: Option<&ID3D12Resource>, desc: &D3D12_UNORDERED_ACCESS_VIEW_DESC) {
    note(at, Kind::Uav, object(resource), raw(desc));
}

/// A constant buffer view just written at `at` (`None`: the null view).
pub fn note_cbv(at: usize, desc: Option<&D3D12_CONSTANT_BUFFER_VIEW_DESC>) {
    note(at, Kind::Cbv, 0, raw(&desc.copied().unwrap_or_default()));
}

/// A sampler just written at `at`.
pub fn note_sampler(at: usize, desc: &D3D12_SAMPLER_DESC) {
    note(at, Kind::Sampler, 0, raw(desc));
}

/// A render target view just written at `at`.
pub fn note_rtv(at: usize, resource: Option<&ID3D12Resource>, desc: &D3D12_RENDER_TARGET_VIEW_DESC) {
    note(at, Kind::Rtv, object(resource), raw(desc));
}

/// A depth view just written at `at`.
pub fn note_dsv(at: usize, resource: Option<&ID3D12Resource>, desc: &D3D12_DEPTH_STENCIL_VIEW_DESC) {
    note(at, Kind::Dsv, object(resource), raw(desc));
}

/// The descriptor size of heaps of `kind` on `device`.
pub fn increment(device: &ID3D12Device, kind: D3D12_DESCRIPTOR_HEAP_TYPE) -> usize {
    let all = INCREMENTS.get_or_init(|| {
        // SAFETY: a plain device query per heap type.
        std::array::from_fn(|k| unsafe { device.GetDescriptorHandleIncrementSize(D3D12_DESCRIPTOR_HEAP_TYPE(k as i32)) } as usize)
    });
    usize::try_from(kind.0).ok().and_then(|k| all.get(k)).copied().unwrap_or(0)
}

/// `count` descriptors just copied from `src` to `dst` (native handles). A
/// source nobody noted leaves its destination unknown.
pub fn note_copy(device: &ID3D12Device, count: u32, dst: usize, src: usize, kind: D3D12_DESCRIPTOR_HEAP_TYPE) {
    let step = increment(device, kind);
    for index in 0..count as usize {
        let (to, from) = (dst + index * step, src + index * step);
        let found = lock(shard(from)).get(&from).copied();
        match found {
            Some(descriptor) => lock(shard(to)).insert(to, descriptor),
            None => lock(shard(to)).remove(&to),
        };
    }
}

/// One `CopyDescriptors`: runs of destinations, one source per descriptor.
pub fn note_copy_runs(device: &ID3D12Device, to: &[D3D12_CPU_DESCRIPTOR_HANDLE], sizes: &[u32], from: &[D3D12_CPU_DESCRIPTOR_HANDLE]) {
    let step = increment(device, D3D12_DESCRIPTOR_HEAP_TYPE_CBV_SRV_UAV);
    let slots = to.iter().zip(sizes).flat_map(|(start, count)| (0..*count as usize).map(move |index| start.ptr + index * step));
    for (to, from) in slots.zip(from) {
        note_copy(device, 1, to, from.ptr, D3D12_DESCRIPTOR_HEAP_TYPE_CBV_SRV_UAV);
    }
}

/// The descriptor at native CPU handle `at`.
pub fn descriptor(at: usize) -> Option<Descriptor> {
    lock(shard(at)).get(&at).copied()
}

/// Texture barriers `list` just recorded.
pub fn note_barriers<T: Interface>(list: &T, barriers: &[D3D12_TEXTURE_BARRIER]) {
    let moved = barriers.iter().filter(|b| b.LayoutBefore != b.LayoutAfter);
    let mut logged: Vec<Logged> = Vec::new();
    for b in moved {
        // SAFETY: a barrier borrows its resource pointer; only its value is read.
        let object = unsafe { *std::ptr::from_ref(&b.pResource).cast::<usize>() };
        logged.push((object, b.Subresources, b.LayoutAfter));
    }
    if !logged.is_empty() {
        lock(&LOGS).entry(identity(list)).or_default().append(&mut logged);
    }
}

/// `list` starts a new recording.
pub fn forget_list(list: usize) {
    lock(&LOGS).remove(&list);
}

fn each_subresource(r: &Resource, range: &D3D12_BARRIER_SUBRESOURCE_RANGE, mut visit: impl FnMut(usize)) {
    let mips = u32::from(r.desc.MipLevels);
    if range.NumMipLevels == 0 {
        if range.IndexOrFirstMipLevel == u32::MAX {
            (0..r.subresources()).for_each(|s| visit(s as usize));
        } else {
            visit(range.IndexOrFirstMipLevel as usize);
        }
        return;
    }
    let end = |first: u32, count: u32, total: u32| first.saturating_add(count).min(total);
    for plane in range.FirstPlane..end(range.FirstPlane, range.NumPlanes, r.planes) {
        for slice in range.FirstArraySlice..end(range.FirstArraySlice, range.NumArraySlices, r.slices()) {
            for mip in range.IndexOrFirstMipLevel..end(range.IndexOrFirstMipLevel, range.NumMipLevels, mips) {
                visit((mip + slice * mips + plane * mips * r.slices()) as usize);
            }
        }
    }
}

/// Whether `list` recorded a texture layout change.
pub fn moved(list: usize) -> bool {
    lock(&LOGS).contains_key(&list)
}

/// `list` is submitted: its layout changes become the textures' layouts.
pub fn submitted(list: usize) {
    let Some(log) = lock(&LOGS).get(&list).cloned() else { return };
    let mut layouts = lock(&LAYOUTS);
    for (object, range, after) in log {
        let Some(r) = resource_now(object) else { continue };
        let entry = layouts.entry(object).or_insert_with(|| (r.generation, Vec::new()));
        if entry.0 != r.generation || entry.1.is_empty() {
            *entry = (r.generation, vec![r.layout; r.subresources() as usize]);
        }
        each_subresource(&r, &range, |s| {
            if let Some(slot) = entry.1.get_mut(s) {
                *slot = after;
            }
        });
    }
}

/// The layout subresource `index` of `r` is in after everything submitted.
pub fn layout(r: &Resource, index: u32) -> Option<D3D12_BARRIER_LAYOUT> {
    let layouts = lock(&LAYOUTS);
    let at = match layouts.get(&r.object) {
        Some((generation, all)) if *generation == r.generation => *all.get(index as usize)?,
        _ => r.layout,
    };
    (at != D3D12_BARRIER_LAYOUT_UNDEFINED).then_some(at)
}
