// VINT, 2026-12-31. Adapted from the VINT renderer for EngineHook.
//! Remember only the native views that the reviewed reflection passes use.
//! Descriptor metadata does not retain title resources or heap allocations.
use super::*;
use crate::descriptor::{arena, identity};
use std::collections::HashMap;
use std::sync::LazyLock;
use windows::Win32::Graphics::Direct3D::ID3DDestructionNotifier;
use windows::Win32::System::Diagnostics::Debug::ReadProcessMemory;
use windows::Win32::System::Threading::GetCurrentProcess;

#[derive(Clone, Copy)]
enum View {
    Texture {
        object: usize,
        serial: u64,
        write: bool,
        format: DXGI_FORMAT,
    },
    Constants(u64),
}

#[derive(Default)]
struct Registry {
    views: HashMap<usize, View>,
    serial: u64,
    live: HashMap<usize, u64>,
    // A shared fill, unlike a per-draw fill, has an exact CPU mirror.
    shared: HashMap<u32, Vec<u32>>,
    previous: HashMap<u32, Vec<u32>>,
}

static REGISTRY: LazyLock<Mutex<Registry>> = LazyLock::new(Mutex::default);

/// Whether table fills are followed. Every recording thread fills tables, tens
/// of thousands a frame, so following them all behind one lock serializes the
/// frame's recording. Nothing reads a table until a reviewed reflection pass is
/// dispatched directly, so none is followed before the first.
static ARMED: AtomicBool = AtomicBool::new(false);

fn registry() -> std::sync::MutexGuard<'static, Registry> {
    REGISTRY.lock().unwrap_or_else(|e| e.into_inner())
}

unsafe extern "system" fn destroyed(key: *mut c_void) {
    registry().live.remove(&(key as usize));
}

impl Registry {
    fn texture(
        &mut self,
        resource: &ID3D12Resource,
        write: bool,
        format: DXGI_FORMAT,
    ) -> Option<View> {
        let object = resource.as_raw() as usize;
        let serial = match self.live.get(&object) {
            Some(&id) => id,
            None => {
                let notifier = resource.cast::<ID3DDestructionNotifier>().ok()?;
                // SAFETY: the process-lifetime callback only uses the raw value as a map key.
                unsafe {
                    notifier.RegisterDestructionCallback(Some(destroyed), object as *const c_void)
                }
                .ok()?;
                self.serial = self.serial.checked_add(1)?;
                self.live.insert(object, self.serial);
                self.serial
            }
        };
        Some(View::Texture {
            object,
            serial,
            write,
            format,
        })
    }

    fn write(&mut self, dst: usize, view: Option<View>) {
        if let Some(v) = view {
            self.views.insert(dst, v);
        } else {
            self.views.remove(&dst);
        }
    }

    fn propagate(&mut self, dst: usize, src: usize) {
        self.write(dst, self.views.get(&src).copied());
    }

    /// Fills that went by unfollowed left whatever these slots named before.
    /// That texture can still be alive, so its serial alone would vouch for it.
    /// Forget the slots: each is known again from its next fill or copy.
    fn forget(&mut self, heaps: &[std::ops::Range<usize>]) {
        self.views
            .retain(|at, _| !heaps.iter().any(|heap| heap.contains(at)));
        self.shared.clear();
    }

    fn object(&self, address: usize, writes: bool, expected: DXGI_FORMAT) -> Option<usize> {
        let View::Texture {
            object,
            serial,
            write,
            format,
        } = *self.views.get(&address)?
        else {
            return None;
        };
        (write == writes && expected == format && self.live.get(&object) == Some(&serial))
            .then_some(object)
    }
}

fn texture(dst: usize, resource: Option<&ID3D12Resource>, write: bool, format: DXGI_FORMAT) {
    let mut registry = registry();
    let view = resource
        .filter(|_| {
            matches!(
                format,
                DXGI_FORMAT_R11G11B10_FLOAT
                    | DXGI_FORMAT_R16G16_FLOAT
                    | DXGI_FORMAT_R32_UINT
                    | DXGI_FORMAT_R32_FLOAT
                    | DXGI_FORMAT_B8G8R8A8_UNORM
                    | DXGI_FORMAT_R8G8B8A8_UNORM
                    | DXGI_FORMAT_R32G32_UINT
                    | DXGI_FORMAT_R32_FLOAT_X8X24_TYPELESS
                    | DXGI_FORMAT_R9G9B9E5_SHAREDEXP
            )
        })
        .and_then(|r| registry.texture(r, write, format));
    registry.write(dst, view);
}

pub(crate) fn srv(
    dst: usize,
    resource: Option<&ID3D12Resource>,
    desc: &D3D12_SHADER_RESOURCE_VIEW_DESC,
) {
    if !enabled() {
        return;
    }
    let view = resource.filter(|_| desc.ViewDimension == D3D12_SRV_DIMENSION_TEXTURE2D
        && desc.Shader4ComponentMapping == D3D12_DEFAULT_SHADER_4_COMPONENT_MAPPING
        // SAFETY: checked the active union member.
        && unsafe { desc.Anonymous.Texture2D.MostDetailedMip == 0 && desc.Anonymous.Texture2D.PlaneSlice == 0 });
    texture(dst, view, false, desc.Format);
}

pub(crate) fn uav(
    dst: usize,
    resource: Option<&ID3D12Resource>,
    desc: &D3D12_UNORDERED_ACCESS_VIEW_DESC,
) {
    if !enabled() {
        return;
    }
    let view = resource.filter(|_| desc.ViewDimension == D3D12_UAV_DIMENSION_TEXTURE2D
        // SAFETY: checked the active union member.
        && unsafe { desc.Anonymous.Texture2D.MipSlice == 0 && desc.Anonymous.Texture2D.PlaneSlice == 0 });
    texture(dst, view, true, desc.Format);
}

pub(crate) fn cbv(dst: usize, desc: &D3D12_CONSTANT_BUFFER_VIEW_DESC) {
    if enabled() {
        registry().write(
            dst,
            (desc.SizeInBytes == 512 && arena::contains(desc.BufferLocation, 512))
                .then_some(View::Constants(desc.BufferLocation)),
        );
    }
}

pub(crate) fn copy(dst: usize, src: usize, count: u32) {
    if !enabled() {
        return;
    }
    let mut reg = registry();
    for i in 0..count as usize {
        reg.propagate(dst + 32 * i, src + 32 * i);
    }
}

/// Follow table fills from here on. The pass that calls this first is still
/// refused, since its own tables were filled unfollowed.
pub(super) fn arm() {
    if ARMED.load(Ordering::Acquire) {
        return;
    }
    let Some(heap) = identity::get() else { return };
    let bytes = heap.plan().slots() as usize * 32;
    let heaps = [heap.visible_cpu(0).ptr, heap.staging_cpu(0).ptr].map(|at| at..at + bytes);
    let mut reg = registry();
    // Under the lock, so a second caller cannot forget fills already followed.
    if !ARMED.load(Ordering::Relaxed) {
        reg.forget(&heaps);
        ARMED.store(true, Ordering::Release);
        tracing::info!("Ray Regeneration: reflection pass seen, following descriptor tables");
    }
}

pub(crate) fn filled(
    table: u32,
    words: &[(u32, u32)],
    sources: &[D3D12_CPU_DESCRIPTOR_HANDLE],
    shared: bool,
) {
    if !ARMED.load(Ordering::Acquire) {
        return;
    }
    let Some(heap) = identity::get() else { return };
    let mut reg = registry();
    if shared {
        let slots = reg.shared.entry(table).or_default();
        slots.clear();
        slots.extend(words.iter().map(|&(i, _)| i));
        slots.sort_unstable();
        slots.dedup();
    } else {
        reg.shared.remove(&table);
    }
    for (&(i, _), src) in words.iter().zip(sources) {
        if shared {
            reg.propagate(heap.staging_cpu(i).ptr, src.ptr);
        }
        reg.propagate(heap.visible_cpu(i).ptr, src.ptr);
    }
}

pub(super) struct Input {
    pub id: usize,
    pub texture: ID3D12Resource,
    pub extent: [u32; 2],
}

#[derive(Clone, Copy)]
pub(super) struct Tables {
    pub base: [u32; 2],
    pub sizes: [u32; 4],
}

impl Tables {
    fn at(self, table: usize, entry: u64) -> Option<usize> {
        let heap = identity::get()?;
        let base = self.base[table];
        let index = (base / 32).checked_add(entry.try_into().ok()?)?;
        (base % 32 == 0 && heap.plan().fits(index, 1)).then(|| heap.visible_cpu(index).ptr)
    }

    pub(super) fn camera(self, full: [u32; 2], entry: u64) -> Option<Camera> {
        let View::Constants(at) = *registry().views.get(&self.at(1, entry)?)? else {
            return None;
        };
        let plan = arena::plan()?;
        let offset = at.checked_sub(arena::gpu_va()?)?;
        // The optional video tail is write-combined and never CPU-read.
        if offset.checked_add(480)? > plan.native_bytes {
            return None;
        }
        let cpu = plan.cpu_of(offset);
        if arena::gpu_address(cpu, 480) != Some(at) {
            return None;
        }
        let mut data = [0f32; 120];
        let mut read = 0;
        // SAFETY: only a bounded packet in this process's registered arena.
        // Decline an inaccessible or partially committed packet.
        unsafe {
            ReadProcessMemory(
                GetCurrentProcess(),
                cpu as *const c_void,
                data.as_mut_ptr().cast(),
                480,
                Some(&mut read),
            )
        }
        .ok()?;
        if read != 480 {
            return None;
        }
        Camera::decode(&data, full)
    }

    pub fn image(
        self,
        table: usize,
        entry: u64,
        write: bool,
        format: DXGI_FORMAT,
    ) -> Option<Input> {
        let id = registry().object(self.at(table, entry)?, write, format)?;
        let raw = id as *mut c_void;
        // SAFETY: these are bound textures of the dispatch just recorded.
        // The title owns them to queue retirement. Only borrow after the
        // descriptor and the resource generation have both been checked.
        let texture = unsafe { ID3D12Resource::from_raw_borrowed(&raw) }?.clone();
        // SAFETY: the live texture above.
        let d = unsafe { texture.GetDesc() };
        let depth = matches!(
            (format, d.Format),
            (DXGI_FORMAT_R32_FLOAT, DXGI_FORMAT_R32_TYPELESS)
                | (
                    DXGI_FORMAT_R32_FLOAT_X8X24_TYPELESS,
                    DXGI_FORMAT_R32G8X24_TYPELESS
                )
        );
        // An output must really be a UAV, and never one of the special
        // CPU-written title textures whose resting layout stays COMMON.
        if write
            && (!d.Flags.contains(D3D12_RESOURCE_FLAG_ALLOW_UNORDERED_ACCESS)
                || crate::texture::common_rest::of(raw).is_some())
        {
            return None;
        }
        if (!depth && d.Format != format)
            || d.MipLevels != 1
            || d.DepthOrArraySize != 1
            || d.SampleDesc.Count != 1
            || d.Dimension != D3D12_RESOURCE_DIMENSION_TEXTURE2D
            || d.Flags.contains(D3D12_RESOURCE_FLAG_DENY_SHADER_RESOURCE)
        {
            return None;
        }
        Some(Input {
            id,
            texture,
            extent: [d.Width.try_into().ok()?, d.Height],
        })
    }
    pub fn inputs(self) -> Option<[Input; 8]> {
        let s = [
            self.image(1, 8, false, DXGI_FORMAT_R11G11B10_FLOAT)?,
            self.image(1, 2, false, DXGI_FORMAT_R16G16_FLOAT)?,
            self.image(1, 4, false, DXGI_FORMAT_R32_UINT)?,
            self.image(1, 7, false, DXGI_FORMAT_R32_FLOAT)?,
            self.image(0, 66, false, DXGI_FORMAT_R16G16_FLOAT)?,
            self.image(1, 6, false, DXGI_FORMAT_B8G8R8A8_UNORM)?,
            self.image(0, 83, false, DXGI_FORMAT_R8G8B8A8_UNORM)?,
            self.image(0, 101, false, DXGI_FORMAT_R32_FLOAT)?,
        ];
        if !compatible(s[0].extent, s[4].extent, self.sizes)
            || s[..4].iter().any(|x| x.extent != s[0].extent)
            || s[4..].iter().any(|x| x.extent != s[4].extent)
        {
            return None;
        }
        Some(s)
    }

    // The late passes consume both the unfiltered radiance and the ray
    // metadata. The two paths have distinct geometry and no dependency on
    // the opaque G-buffer behind the reflective surface. The last value tells
    // whether glass has the velocity and depth its title resolve reads.
    pub fn late(&self, channel: Surface) -> Option<(Vec<Input>, Input, Camera, bool)> {
        let (colour, target, packet) = match channel {
            Surface::Water => (13, 16, 19),
            Surface::Glass => (14, 17, 20),
            Surface::Opaque => return None,
        };
        let out = self.image(1, target, true, DXGI_FORMAT_R32_UINT)?;
        let full = out.extent;
        let mut inputs = vec![
            self.image(1, colour, false, DXGI_FORMAT_R11G11B10_FLOAT)?,
            self.image(1, 2, false, DXGI_FORMAT_R16G16_FLOAT)?,
            self.image(1, 6, false, DXGI_FORMAT_R32_UINT)?,
        ];
        if channel == Surface::Water {
            inputs.push(self.image(1, 4, false, DXGI_FORMAT_R32_FLOAT)?);
            inputs.push(self.image(1, 12, false, DXGI_FORMAT_R8G8B8A8_UNORM)?);
        } else {
            inputs.push(self.image(0, 117, false, DXGI_FORMAT_R32G32_UINT)?);
        }
        if !compatible(inputs[0].extent, full, self.sizes)
            || inputs[1..3].iter().any(|v| v.extent != inputs[0].extent)
            || inputs[3..].iter().any(|v| v.extent != full)
        {
            return None;
        }
        let mut moving = false;
        if channel == Surface::Glass {
            // This depth shares its texture with stencil, unlike water's.
            let behind = [
                (66, DXGI_FORMAT_R16G16_FLOAT),
                (94, DXGI_FORMAT_R32_FLOAT_X8X24_TYPELESS),
            ]
            .map(|(entry, format)| self.image(0, entry, false, format));
            moving = behind
                .iter()
                .all(|v| v.as_ref().is_some_and(|v| v.extent == full));
            for found in behind {
                // Keep every declared slot valid. The shader reads neither
                // substitute, as the flag keeps it to camera motion.
                let input = found.filter(|_| moving).unwrap_or_else(|| Input {
                    id: inputs[0].id,
                    texture: inputs[0].texture.clone(),
                    extent: inputs[0].extent,
                });
                inputs.push(input);
            }
        }
        Some((inputs, out, self.camera(full, packet)?, moving))
    }
}

// Capture only complete shared tables with an exact CPU mirror. A per-draw
// fill has no staging copy, and is never a legal CopyDescriptors source.
pub(super) fn snapshot(base: u32, target: u32, channel: Surface) -> Option<usize> {
    let heap = identity::get()?;
    let table = base / 32;
    let entry = table.checked_add(channel.entry() as u32)?;
    if base % 32 != 0 || !heap.plan().fits(entry, 1) {
        return None;
    }
    // Take all the writer stripes in their normal order, before the metadata.
    let _writers = crate::descriptor::write::batch_locks(
        (0..super::retirement::WIDTH).map(|i| heap.engine_cpu_start() + i as usize * 32),
    );
    let mut reg = registry();
    let slots = reg.shared.get(&table)?;
    if !slots.contains(&entry)
        || slots
            .iter()
            .any(|&i| i.wrapping_sub(table) >= super::retirement::WIDTH)
    {
        return None;
    }
    let id = reg.object(
        heap.visible_cpu(entry).ptr,
        false,
        DXGI_FORMAT_R9G9B9E5_SHAREDEXP,
    )?;
    if reg.object(
        heap.staging_cpu(entry).ptr,
        false,
        DXGI_FORMAT_R9G9B9E5_SHAREDEXP,
    ) != Some(id)
    {
        return None;
    }
    // A recycled table must never leave a stale SRV (or a stale address
    // word) in a hole that was filled by a different shader's layout.
    if let Some(old) = reg.previous.get(&target) {
        for &offset in old {
            if slots.binary_search(&(table + offset)).is_err() {
                let private = target + offset;
                identity::write_null_view(heap.device(), heap.visible_cpu(private).ptr);
                heap.visible_words().set(private, 0);
                heap.visible_words().set_address(private, 0);
            }
        }
    }
    let offsets: Vec<_> = slots.iter().map(|i| i - table).collect();
    let mut src = Vec::with_capacity(slots.len());
    let mut dst = Vec::with_capacity(slots.len());
    let words = heap.staging_words();
    for &i in slots {
        let private = target + (i - table);
        let word = words.get(i);
        heap.visible_words().set(private, word);
        if word == crate::descriptor::view_word::VIEW_RTAS {
            heap.visible_words().set_address(private, words.address(i));
        }
        src.push(heap.staging_cpu(i));
        dst.push(heap.visible_cpu(private));
    }
    // SAFETY: each live CPU-only source and private destination was verified
    // above. Its retirement ticket excludes other writers and GPU readers.
    unsafe {
        heap.device().CopyDescriptors(
            dst.len() as u32,
            dst.as_ptr(),
            None,
            src.len() as u32,
            src.as_ptr(),
            None,
            D3D12_DESCRIPTOR_HEAP_TYPE_CBV_SRV_UAV,
        );
    }
    reg.previous.insert(target, offsets);
    Some(id)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_reused_resource_or_replaced_view_cannot_be_a_guide() {
        let mut reg = Registry::default();
        let format = DXGI_FORMAT_R32_UINT;
        reg.live.insert(33, 1);
        reg.write(
            32,
            Some(View::Texture {
                object: 33,
                serial: 1,
                write: true,
                format,
            }),
        );
        reg.propagate(96, 32);
        assert_eq!(reg.object(96, true, format), Some(33));
        assert_eq!(reg.object(96, false, format), None);
        reg.live.insert(33, 2);
        assert_eq!(reg.object(96, true, format), None);
        reg.propagate(96, 64);
        assert!(!reg.views.contains_key(&96));
    }

    #[test]
    fn arming_forgets_the_heap_slots_but_not_the_views_they_were_copied_from() {
        let format = DXGI_FORMAT_R32_UINT;
        let view = |object| {
            Some(View::Texture {
                object,
                serial: 1,
                write: false,
                format,
            })
        };
        let (visible, staging, source) = (0x1000..0x2000, 0x3000..0x4000, 0x9000);
        let mut reg = Registry::default();
        reg.live.insert(7, 1);
        reg.live.insert(8, 1);
        // The slots still name texture 7, alive, after a fill that went by.
        for slot in [0x1000, 0x1fe0, 0x3000, 0x3fe0] {
            reg.write(slot, view(7));
        }
        reg.write(source, view(8));
        reg.shared.insert(0, vec![0, 1]);
        reg.forget(&[visible, staging]);
        for slot in [0x1000, 0x1fe0, 0x3000, 0x3fe0] {
            assert_eq!(reg.object(slot, false, format), None);
        }
        assert!(reg.shared.is_empty());
        // Views made before arming still reach the slots of later fills.
        reg.propagate(0x1000, source);
        assert_eq!(reg.object(0x1000, false, format), Some(8));
    }
}
