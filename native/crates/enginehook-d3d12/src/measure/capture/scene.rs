//! A capture made real again on a device: its buffers and textures in heaps
//! of the same kind, its descriptors in the same slots, its root arguments
//! and its call. Shared by every variant of a replay.

use windows::Win32::Foundation::RECT;
use windows::Win32::Graphics::Direct3D12::*;
use windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT;

use super::bound::{self, RootSet, State};
use super::copies::{Copies, Print, full_barrier, move_layouts, staged, subresource};
use super::file::{Arg, Call, Capture, Target, View, indirect_words};
use super::registry::{Kind, unraw};
use super::run::{buffer, upload};

/// The device refused an object of the capture.
pub const OBJECT: &str = "replay-object-refused";
/// A capture that names something it does not hold.
pub const INCONSISTENT: &str = "replay-capture-inconsistent";
/// The call starts more work than one submission may.
pub const UNBOUNDED: &str = "replay-call-too-large";
/// The capture was taken on a queue kind this cannot make.
pub const QUEUE: &str = "replay-queue-kind";

/// Thread groups, or vertices, one call may start.
const MAX_GROUPS: u64 = 1 << 24;
const MAX_VERTICES: u64 = 1 << 28;

fn made<T>(what: &str, result: windows::core::Result<T>) -> Result<T, String> {
    result.map_err(|e| format!("{OBJECT}: {what}: {e}"))
}

/// Refuses a call whose size alone could hold the card.
pub fn bounded(call: &Call) -> Result<(), String> {
    // The title's own calls go past the 65,535 groups an axis D3D12 names,
    // so only the whole count binds.
    let groups = |n: &[u32]| n.iter().fold(1u64, |all, v| all.saturating_mul(u64::from(*v)));
    let vertices = |n: &[u32]| u64::from(n[0]) * u64::from(n[1]);
    let (size, most) = match call {
        Call::Dispatch(n) | Call::DispatchMesh(n) => (groups(n), MAX_GROUPS),
        Call::Draw(n) => (vertices(n), MAX_VERTICES),
        Call::DrawIndexed(n) => (vertices(n), MAX_VERTICES),
        Call::Indirect { work, stride, count, records } => {
            use super::file::Work;
            let read: Vec<_> = indirect_words(records, *work, *stride).take(*count as usize).collect();
            if read.len() != *count as usize {
                return Err(format!("{INCONSISTENT}: indirect records"));
            }
            let draws = matches!(work, Work::Draw | Work::DrawIndexed);
            let sizes = read.iter().map(|r| if draws { vertices(r) } else { groups(r) });
            (sizes.fold(0u64, u64::saturating_add), if draws { MAX_VERTICES } else { MAX_GROUPS })
        }
    };
    if size > most { Err(format!("{UNBOUNDED}: {size}")) } else { Ok(()) }
}

struct Texture {
    object: ID3D12Resource,
    layouts: Vec<D3D12_BARRIER_LAYOUT>,
}

/// The parts written memory is put back from.
struct Back {
    source: ID3D12Resource,
    buffers: Vec<(u64, usize, u64, u64)>,
    textures: Vec<(u64, usize, u32, Print)>,
}

/// Everything of a capture but its programs.
pub struct Scene {
    pub device: ID3D12Device,
    pub state: State,
    pub raster: bool,
    call: Call,
    indirect: Option<(ID3D12CommandSignature, ID3D12Resource)>,
    buffers: Vec<ID3D12Resource>,
    textures: Vec<Texture>,
    back: Back,
    /// What the call may write: buffer ranges, then subresources.
    written: (Vec<(usize, u64, u64)>, Vec<(usize, u32)>),
    views: ID3D12DescriptorHeap,
    samplers: ID3D12DescriptorHeap,
    _targets: [Option<ID3D12DescriptorHeap>; 2],
}

/// The uploads a fresh scene still needs on the card.
pub struct Fill {
    steps: Vec<(ID3D12Resource, usize, bool)>,
    textures: Vec<(ID3D12Resource, usize, u32, Print)>,
    back: ID3D12Resource,
}

fn heap(device: &ID3D12Device, kind: D3D12_DESCRIPTOR_HEAP_TYPE, count: u32, visible: bool) -> Result<ID3D12DescriptorHeap, String> {
    let desc = D3D12_DESCRIPTOR_HEAP_DESC {
        Type: kind,
        NumDescriptors: count.max(1),
        Flags: if visible { D3D12_DESCRIPTOR_HEAP_FLAG_SHADER_VISIBLE } else { D3D12_DESCRIPTOR_HEAP_FLAG_NONE },
        NodeMask: 0,
    };
    // SAFETY: a live device and a complete description.
    made("descriptor heap", unsafe { device.CreateDescriptorHeap(&desc) })
}

fn slot(device: &ID3D12Device, heap: &ID3D12DescriptorHeap, kind: D3D12_DESCRIPTOR_HEAP_TYPE, index: u32) -> D3D12_CPU_DESCRIPTOR_HANDLE {
    // SAFETY: plain queries on live objects.
    unsafe {
        D3D12_CPU_DESCRIPTOR_HANDLE {
            ptr: heap.GetCPUDescriptorHandleForHeapStart().ptr + index as usize * device.GetDescriptorHandleIncrementSize(kind) as usize,
        }
    }
}

/// Whether the CPU writes memory of these heap properties.
fn mapped(p: &D3D12_HEAP_PROPERTIES) -> bool {
    p.Type == D3D12_HEAP_TYPE_UPLOAD
        || p.Type == D3D12_HEAP_TYPE_GPU_UPLOAD
        || (p.Type == D3D12_HEAP_TYPE_CUSTOM && [D3D12_CPU_PAGE_PROPERTY_WRITE_COMBINE, D3D12_CPU_PAGE_PROPERTY_WRITE_BACK].contains(&p.CPUPageProperty))
}

fn write(resource: &ID3D12Resource, at: u64, bytes: &[u8]) -> Result<(), String> {
    let mut to = std::ptr::null_mut();
    // SAFETY: a mappable buffer that holds `at + bytes`.
    unsafe {
        made("map", resource.Map(0, Some(&D3D12_RANGE { Begin: 0, End: 0 }), Some(&mut to)))?;
        std::ptr::copy_nonoverlapping(bytes.as_ptr(), to.cast::<u8>().add(at as usize), bytes.len());
        resource.Unmap(0, None);
    }
    Ok(())
}

impl Scene {
    /// Makes the capture's objects. `samplers`: slots the capture may lack
    /// (a new translation's own literals).
    pub fn new(device: &ID3D12Device, c: &Capture, samplers: &[(u32, D3D12_SAMPLER_DESC)]) -> Result<(Self, Fill), String> {
        bounded(&c.call)?;
        let mut fill = Vec::new();
        let mut buffers = Vec::new();
        for (index, b) in c.buffers.iter().enumerate() {
            let props = D3D12_HEAP_PROPERTIES {
                Type: D3D12_HEAP_TYPE(b.heap[0]),
                CPUPageProperty: D3D12_CPU_PAGE_PROPERTY(b.heap[1]),
                MemoryPoolPreference: D3D12_MEMORY_POOL(b.heap[2]),
                ..Default::default()
            };
            let flags = if b.uav { D3D12_RESOURCE_FLAG_ALLOW_UNORDERED_ACCESS } else { D3D12_RESOURCE_FLAG_NONE };
            // Whole constant blocks, as a constant view reads them.
            let desc = crate::resource::buffer::buffer_desc((b.before.len() as u64).max(1).next_multiple_of(256), flags);
            let state = if props.Type == D3D12_HEAP_TYPE_UPLOAD { D3D12_RESOURCE_STATE_GENERIC_READ } else { D3D12_RESOURCE_STATE_COMMON };
            let mut out: Option<ID3D12Resource> = None;
            // SAFETY: a live device, complete descriptions, a local out slot.
            made(&format!("buffer {index} heap {:?}", b.heap), unsafe {
                device.CreateCommittedResource(&props, D3D12_HEAP_FLAG_CREATE_NOT_ZEROED, &desc, state, None, &mut out)
            })?;
            let object = out.ok_or(OBJECT)?;
            if mapped(&props) {
                write(&object, 0, &b.before)?;
            } else if !b.before.is_empty() {
                fill.push((upload(device, &b.before)?, index, true));
            }
            buffers.push(object);
        }
        let mut textures = Vec::new();
        let mut texture_fill = Vec::new();
        for (index, t) in c.textures.iter().enumerate() {
            let object = texture(device, t).map_err(|e| format!("{e} (texture {index})"))?;
            // SAFETY: the capture stored this very type.
            let desc: D3D12_RESOURCE_DESC = unsafe { unraw(&t.desc) };
            for (sub, packed) in &t.before {
                let print = Print::of(device, &desc, *sub);
                if print.packed() != packed.len() {
                    return Err(format!("{INCONSISTENT}: texture {index} subresource {sub}"));
                }
                let mut rows = vec![0; print.bytes as usize];
                print.unpack(packed, &mut rows);
                texture_fill.push((upload(device, &rows)?, index, *sub, print));
            }
            textures.push(Texture { object, layouts: t.layouts.iter().map(|l| D3D12_BARRIER_LAYOUT(*l)).collect() });
        }
        let (back, pristine) = back(device, c)?;
        let views = views(device, c, &buffers, &textures)?;
        let sampler_heap = sampler_heap(device, c, samplers)?;
        let (state, targets) = state(device, c, &buffers, &textures, &views)?;
        let indirect = match &c.call {
            Call::Indirect { work, stride, records, .. } => Some((signature(device, *work as i32, *stride)?, {
                let held = buffer(device, D3D12_HEAP_TYPE_DEFAULT, (records.len() as u64).max(256), D3D12_RESOURCE_FLAG_NONE)?;
                fill.push((upload(device, records)?, usize::MAX, true));
                held
            })),
            _ => None,
        };
        let scene = Self {
            device: device.clone(),
            raster: c.raster.is_some(),
            call: c.call.clone(),
            written: (
                c.buffers.iter().enumerate().flat_map(|(i, b)| b.after.iter().map(move |(at, d)| (i, *at, d.len() as u64))).collect(),
                c.textures.iter().enumerate().flat_map(|(i, t)| t.after.iter().map(move |(sub, _)| (i, *sub))).collect(),
            ),
            state,
            indirect,
            buffers,
            textures,
            back,
            views,
            samplers: sampler_heap,
            _targets: targets,
        };
        Ok((scene, Fill { steps: fill, textures: texture_fill, back: pristine }))
    }

    /// Records the first contents. `fill` lives until the list has run.
    pub fn fill(&self, list: &ID3D12GraphicsCommandList7, fill: &Fill) {
        // SAFETY: an open list; every source is at least as long as what is
        // read and every target holds it (made from the same capture).
        unsafe {
            for (from, index, _) in &fill.steps {
                let to = self.buffers.get(*index).or(self.indirect.as_ref().map(|i| &i.1));
                if let Some(to) = to {
                    list.CopyBufferRegion(to, 0, from, 0, from.GetDesc().Width.min(to.GetDesc().Width));
                }
            }
            list.CopyBufferRegion(&self.back.source, 0, &fill.back, 0, self.back.source.GetDesc().Width);
            let into: Vec<_> =
                fill.textures.iter().map(|(_, t, sub, _)| (&self.textures[*t].object, *sub, D3D12_BARRIER_LAYOUT_COMMON, D3D12_BARRIER_LAYOUT_COPY_DEST)).collect();
            move_layouts(list, &into);
            for (from, t, sub, print) in &fill.textures {
                list.CopyTextureRegion(&subresource(&self.textures[*t].object, *sub), 0, 0, 0, &staged(from, print, 0), None);
            }
        }
        let out: Vec<_> = fill
            .textures
            .iter()
            .map(|(_, t, sub, _)| (&self.textures[*t].object, *sub, D3D12_BARRIER_LAYOUT_COPY_DEST, self.textures[*t].layouts[*sub as usize]))
            .collect();
        move_layouts(list, &out);
        full_barrier(list);
    }

    /// Binds the heaps every variant shares.
    pub fn heaps(&self, list: &ID3D12GraphicsCommandList7) {
        // SAFETY: an open list and two live shader-visible heaps.
        unsafe { list.SetDescriptorHeaps(&[Some(self.views.clone()), Some(self.samplers.clone())]) };
    }

    /// Puts all written memory back to what it held before the call.
    pub fn restore(&self, list: &ID3D12GraphicsCommandList7) {
        full_barrier(list);
        // SAFETY: an open list; ranges planned over these very objects.
        unsafe {
            for (at, index, offset, bytes) in &self.back.buffers {
                list.CopyBufferRegion(&self.buffers[*index], *offset, &self.back.source, *at, *bytes);
            }
            let layout = |t: usize, sub: u32| self.textures[t].layouts[sub as usize];
            let textures = &self.back.textures;
            let into: Vec<_> = textures.iter().map(|(_, t, s, _)| (&self.textures[*t].object, *s, layout(*t, *s), D3D12_BARRIER_LAYOUT_COPY_DEST)).collect();
            move_layouts(list, &into);
            for (at, t, sub, print) in textures {
                list.CopyTextureRegion(&subresource(&self.textures[*t].object, *sub), 0, 0, 0, &staged(&self.back.source, print, *at), None);
            }
            let out: Vec<_> = textures.iter().map(|(_, t, s, _)| (&self.textures[*t].object, *s, D3D12_BARRIER_LAYOUT_COPY_DEST, layout(*t, *s))).collect();
            move_layouts(list, &out);
        }
        full_barrier(list);
    }

    /// The call itself; the state is bound.
    pub fn issue(&self, list: &ID3D12GraphicsCommandList7) {
        // SAFETY: an open list with the call's whole state; sizes checked by
        // [`bounded`].
        unsafe {
            match &self.call {
                Call::Dispatch([x, y, z]) => list.Dispatch(*x, *y, *z),
                Call::DispatchMesh([x, y, z]) => list.DispatchMesh(*x, *y, *z),
                Call::Draw([a, b, c, d]) => list.DrawInstanced(*a, *b, *c, *d),
                Call::DrawIndexed([a, b, c, d, e]) => list.DrawIndexedInstanced(*a, *b, *c, *d as i32, *e),
                Call::Indirect { count, .. } => {
                    if let Some((signature, records)) = &self.indirect {
                        list.ExecuteIndirect(signature, *count, records, 0, None::<&ID3D12Resource>, 0);
                    }
                }
            }
        }
    }

    /// Plans the copies of everything written, in the order of [`expected`].
    pub fn results(&self) -> Copies {
        let mut copies = Copies::default();
        for (index, at, bytes) in &self.written.0 {
            copies.buffer(&self.buffers[*index], *at, *bytes);
        }
        for (index, sub) in &self.written.1 {
            let t = &self.textures[*index];
            // SAFETY: a live resource.
            let print = Print::of(&self.device, &unsafe { t.object.GetDesc() }, *sub);
            copies.texture(&t.object, *sub, t.layouts[*sub as usize], print);
        }
        copies
    }
}

/// The reference bytes with their names, in the order of [`Scene::results`].
pub fn expected(c: &Capture) -> Vec<(String, &[u8])> {
    let buffers = c.buffers.iter().enumerate().flat_map(|(i, b)| b.after.iter().map(move |(at, d)| (format!("buffer {i} from {at:#x}"), d.as_slice())));
    let textures = c.textures.iter().enumerate().flat_map(|(i, t)| t.after.iter().map(move |(sub, d)| (format!("texture {i} subresource {sub}"), d.as_slice())));
    buffers.chain(textures).collect()
}

/// The bytes written memory held before the call, laid out for the copies
/// that put them back, and the upload that carries them.
fn back(device: &ID3D12Device, c: &Capture) -> Result<(Back, ID3D12Resource), String> {
    let mut bytes: Vec<u8> = Vec::new();
    let (mut buffers, mut textures) = (Vec::new(), Vec::new());
    for (index, b) in c.buffers.iter().enumerate() {
        for (at, after) in &b.after {
            let held = b.before.get(*at as usize..*at as usize + after.len()).ok_or_else(|| format!("{INCONSISTENT}: buffer {index}"))?;
            buffers.push((bytes.len() as u64, index, *at, held.len() as u64));
            bytes.extend_from_slice(held);
            bytes.resize(bytes.len().next_multiple_of(512), 0);
        }
    }
    for (index, t) in c.textures.iter().enumerate() {
        // SAFETY: the capture stored this very type.
        let desc: D3D12_RESOURCE_DESC = unsafe { unraw(&t.desc) };
        for (sub, _) in &t.after {
            let packed = t.before.iter().find(|(s, _)| s == sub).map(|(_, d)| d).ok_or_else(|| format!("{INCONSISTENT}: texture {index}"))?;
            let print = Print::of(device, &desc, *sub);
            if print.packed() != packed.len() {
                return Err(format!("{INCONSISTENT}: texture {index} subresource {sub}"));
            }
            let at = bytes.len();
            bytes.resize((at + print.bytes as usize).next_multiple_of(512), 0);
            print.unpack(packed, &mut bytes[at..]);
            textures.push((at as u64, index, *sub, print));
        }
    }
    bytes.resize(bytes.len().max(512), 0);
    let source = buffer(device, D3D12_HEAP_TYPE_DEFAULT, bytes.len() as u64, D3D12_RESOURCE_FLAG_NONE)?;
    Ok((Back { source, buffers, textures }, upload(device, &bytes)?))
}

fn texture(device: &ID3D12Device, t: &super::file::Texture) -> Result<ID3D12Resource, String> {
    use windows::core::Interface;
    // SAFETY: the capture stored this very type.
    let d: D3D12_RESOURCE_DESC = unsafe { unraw(&t.desc) };
    let desc = D3D12_RESOURCE_DESC1 {
        Dimension: d.Dimension,
        // The placement is ours; the driver's choice of it does not change
        // the layout of the texels.
        Alignment: 0,
        Width: d.Width,
        Height: d.Height,
        DepthOrArraySize: d.DepthOrArraySize,
        MipLevels: d.MipLevels,
        Format: d.Format,
        SampleDesc: d.SampleDesc,
        Layout: d.Layout,
        Flags: d.Flags,
        ..Default::default()
    };
    let props = D3D12_HEAP_PROPERTIES { Type: D3D12_HEAP_TYPE_DEFAULT, ..Default::default() };
    let cast = [DXGI_FORMAT(t.cast)];
    let casts = (t.cast != 0).then_some(&cast[..]);
    let device: ID3D12Device10 = made("device", device.cast())?;
    let mut out: Option<ID3D12Resource> = None;
    // SAFETY: a live device, complete descriptions, a local out slot.
    made("texture", unsafe {
        device.CreateCommittedResource3(&props, D3D12_HEAP_FLAG_NONE, &desc, D3D12_BARRIER_LAYOUT_COMMON, None, None, casts, &mut out)
    })?;
    out.ok_or_else(|| OBJECT.to_owned())
}

fn view(device: &ID3D12Device, v: &View, at: D3D12_CPU_DESCRIPTOR_HANDLE, buffers: &[ID3D12Resource], textures: &[Texture]) -> Result<(), String> {
    let missing = || format!("{INCONSISTENT}: view slot {}", v.slot);
    let (target, is_buffer) = match v.target {
        Target::Null => (None, false),
        Target::Buffer(i) => (Some(buffers.get(i as usize).ok_or_else(missing)?), true),
        Target::Texture(i) => (Some(&textures.get(i as usize).ok_or_else(missing)?.object), false),
    };
    // SAFETY: the kind names the type the bytes were stored from; the handle
    // is a slot of a live heap of that kind.
    unsafe {
        match Kind::of(v.kind).ok_or_else(missing)? {
            Kind::Srv => {
                let d: D3D12_SHADER_RESOURCE_VIEW_DESC = unraw(&v.desc);
                device.CreateShaderResourceView(target, Some(&d), at);
            }
            Kind::Uav => {
                let d: D3D12_UNORDERED_ACCESS_VIEW_DESC = unraw(&v.desc);
                device.CreateUnorderedAccessView(target, None::<&ID3D12Resource>, Some(&d), at);
            }
            Kind::Cbv => {
                let mut d: D3D12_CONSTANT_BUFFER_VIEW_DESC = unraw(&v.desc);
                if let Some(target) = target.filter(|_| is_buffer) {
                    if d.BufferLocation + u64::from(d.SizeInBytes) > target.GetDesc().Width {
                        return Err(missing());
                    }
                    d.BufferLocation += target.GetGPUVirtualAddress();
                } else {
                    d = D3D12_CONSTANT_BUFFER_VIEW_DESC::default();
                }
                device.CreateConstantBufferView(Some(&d), at);
            }
            Kind::Rtv => {
                let d: D3D12_RENDER_TARGET_VIEW_DESC = unraw(&v.desc);
                device.CreateRenderTargetView(target, Some(&d), at);
            }
            Kind::Dsv => {
                let d: D3D12_DEPTH_STENCIL_VIEW_DESC = unraw(&v.desc);
                device.CreateDepthStencilView(target, Some(&d), at);
            }
            Kind::Sampler => return Err(missing()),
        }
    }
    Ok(())
}

/// The view heap: each captured slot where it was, null views everywhere else.
fn views(device: &ID3D12Device, c: &Capture, buffers: &[ID3D12Resource], textures: &[Texture]) -> Result<ID3D12DescriptorHeap, String> {
    const KIND: D3D12_DESCRIPTOR_HEAP_TYPE = D3D12_DESCRIPTOR_HEAP_TYPE_CBV_SRV_UAV;
    let heap = heap(device, KIND, c.view_slots, true)?;
    let null = D3D12_SHADER_RESOURCE_VIEW_DESC {
        Format: windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT_R32_UINT,
        ViewDimension: D3D12_SRV_DIMENSION_BUFFER,
        Shader4ComponentMapping: D3D12_DEFAULT_SHADER_4_COMPONENT_MAPPING,
        Anonymous: D3D12_SHADER_RESOURCE_VIEW_DESC_0 { Buffer: D3D12_BUFFER_SRV { NumElements: 1, ..Default::default() } },
    };
    let start = slot(device, &heap, KIND, 0).ptr;
    let step = slot(device, &heap, KIND, 1).ptr - start;
    for index in 0..c.view_slots as usize {
        // SAFETY: a live device; the handle lies in the heap just made.
        unsafe { device.CreateShaderResourceView(None::<&ID3D12Resource>, Some(&null), D3D12_CPU_DESCRIPTOR_HANDLE { ptr: start + index * step }) };
    }
    for v in &c.views {
        if v.slot >= c.view_slots {
            return Err(format!("{INCONSISTENT}: view slot {}", v.slot));
        }
        view(device, v, slot(device, &heap, KIND, v.slot), buffers, textures)?;
    }
    Ok(heap)
}

fn sampler_heap(device: &ID3D12Device, c: &Capture, more: &[(u32, D3D12_SAMPLER_DESC)]) -> Result<ID3D12DescriptorHeap, String> {
    const KIND: D3D12_DESCRIPTOR_HEAP_TYPE = D3D12_DESCRIPTOR_HEAP_TYPE_SAMPLER;
    let heap = heap(device, KIND, c.sampler_slots, true)?;
    let plain = D3D12_SAMPLER_DESC {
        AddressU: D3D12_TEXTURE_ADDRESS_MODE_CLAMP,
        AddressV: D3D12_TEXTURE_ADDRESS_MODE_CLAMP,
        AddressW: D3D12_TEXTURE_ADDRESS_MODE_CLAMP,
        ..Default::default()
    };
    // SAFETY: the capture stored this very type.
    let captured = c.samplers.iter().map(|(at, desc)| (*at, unsafe { unraw::<D3D12_SAMPLER_DESC>(desc) }));
    let all = (0..c.sampler_slots).map(|at| (at, plain)).chain(more.iter().copied()).chain(captured);
    for (at, desc) in all {
        if at >= c.sampler_slots {
            return Err(format!("{INCONSISTENT}: sampler slot {at}"));
        }
        // SAFETY: a live device; the handle lies in the heap just made.
        unsafe { device.CreateSampler(&desc, slot(device, &heap, KIND, at)) };
    }
    Ok(heap)
}

fn signature(device: &ID3D12Device, kind: i32, stride: u32) -> Result<ID3D12CommandSignature, String> {
    let argument = D3D12_INDIRECT_ARGUMENT_DESC { Type: D3D12_INDIRECT_ARGUMENT_TYPE(kind), ..Default::default() };
    let desc = D3D12_COMMAND_SIGNATURE_DESC { ByteStride: stride, NumArgumentDescs: 1, pArgumentDescs: &argument, NodeMask: 0 };
    let mut out: Option<ID3D12CommandSignature> = None;
    // SAFETY: a live device, a complete description, a local out slot.
    made("command signature", unsafe { device.CreateCommandSignature(&desc, None, &mut out) })?;
    out.ok_or_else(|| OBJECT.to_owned())
}

type Bound = (State, [Option<ID3D12DescriptorHeap>; 2]);

fn state(device: &ID3D12Device, c: &Capture, buffers: &[ID3D12Resource], textures: &[Texture], views: &ID3D12DescriptorHeap) -> Result<Bound, String> {
    // SAFETY (all address queries): live buffers and heaps.
    let va = |index: u32, offset: u64| {
        let held = buffers.get(index as usize).ok_or(INCONSISTENT)?;
        unsafe { if offset > held.GetDesc().Width { Err(INCONSISTENT.to_owned()) } else { Ok(held.GetGPUVirtualAddress() + offset) } }
    };
    let (start, step) =
        unsafe { (views.GetGPUDescriptorHandleForHeapStart().ptr, device.GetDescriptorHandleIncrementSize(D3D12_DESCRIPTOR_HEAP_TYPE_CBV_SRV_UAV)) };
    let root = c
        .args
        .iter()
        .map(|arg| {
            Ok(match arg {
                Arg::Constants { param, offset, words } => RootSet::Constants { param: *param, offset: *offset, words: words.clone() },
                Arg::View { param, class, buffer, offset } => RootSet::View { param: *param, uav: *class == 1, va: va(*buffer, *offset)? },
                Arg::Table { param, slot } => RootSet::Table { param: *param, handle: start + u64::from(*slot) * u64::from(step) },
            })
        })
        .collect::<Result<Vec<_>, String>>()?;
    let Some(r) = &c.raster else { return Ok((State { pipeline: 0, root, raster: None }, [None, None])) };
    let (rtv, dsv) = (D3D12_DESCRIPTOR_HEAP_TYPE_RTV, D3D12_DESCRIPTOR_HEAP_TYPE_DSV);
    let (color_heap, depth_heap) = (heap(device, rtv, r.colors.len() as u32, false)?, heap(device, dsv, 1, false)?);
    let mut colors = Vec::new();
    for (index, v) in r.colors.iter().enumerate() {
        let at = slot(device, &color_heap, rtv, index as u32);
        view(device, v, at, buffers, textures)?;
        colors.push(at.ptr);
    }
    let depth = match &r.depth {
        Some(v) => {
            let at = slot(device, &depth_heap, dsv, 0);
            view(device, v, at, buffers, textures)?;
            Some(at.ptr)
        }
        None => None,
    };
    let index = match r.index {
        Some((buffer, offset, bytes, format)) => Some(D3D12_INDEX_BUFFER_VIEW { BufferLocation: va(buffer, offset)?, SizeInBytes: bytes, Format: DXGI_FORMAT(format) }),
        None => None,
    };
    let vertex = r
        .vertex
        .iter()
        .map(|(slot, buffer, offset, bytes, stride)| {
            Ok((*slot, D3D12_VERTEX_BUFFER_VIEW { BufferLocation: va(*buffer, *offset)?, SizeInBytes: *bytes, StrideInBytes: *stride }))
        })
        .collect::<Result<Vec<_>, String>>()?;
    let raster = bound::Raster {
        topology: r.topology,
        viewports: r
            .viewports
            .iter()
            .map(|v| D3D12_VIEWPORT { TopLeftX: v[0], TopLeftY: v[1], Width: v[2], Height: v[3], MinDepth: v[4], MaxDepth: v[5] })
            .collect(),
        scissors: r.scissors.iter().map(|s| RECT { left: s[0], top: s[1], right: s[2], bottom: s[3] }).collect(),
        blend: r.blend_factor,
        stencil: r.stencil,
        depth_bounds: r.bounds.map(|b| (b[0], b[1])),
        colors,
        single: false,
        depth,
        index,
        vertex,
    };
    Ok((State { pipeline: 0, root, raster: Some(raster) }, [Some(color_heap), Some(depth_heap)]))
}
