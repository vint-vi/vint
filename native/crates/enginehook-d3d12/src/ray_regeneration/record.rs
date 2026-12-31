// VINT, 2026-12-31. Adapted from the VINT renderer for EngineHook.
use super::retirement::{self, Published};
use super::views::{Input, Tables};
use super::*;
use crate::pipeline::{ShaderBytecode, ShaderStage};
use std::collections::HashMap;
use std::sync::LazyLock;

#[derive(Clone, Copy, Debug, PartialEq)]
enum Role {
    Producer(Surface, Trace),
    Lighting(Surface),
}

fn stage_role(stage: ShaderStage, key: &str) -> Option<Role> {
    match stage {
        ShaderStage::Compute => Trace::from_key(key)
            .map(|pass| Role::Producer(Surface::Opaque, pass))
            .or_else(|| {
                Surface::from_resolve(key).map(|channel| Role::Producer(channel, Trace::Spatial))
            }),
        ShaderStage::Pixel => Surface::from_pixel(key).map(Role::Lighting),
        ShaderStage::Vertex
            if matches!(
                key,
                "25ebc92075b62822" | "1d7b30217b395cd8" | "72c739b61097456d"
            ) =>
        {
            Some(Role::Lighting(Surface::Opaque))
        }
        _ => None,
    }
}

// Hold only recognized PSOs so no reused pointer can inherit a title role.
type Pipelines = HashMap<usize, (ID3D12PipelineState, Role)>;
static PIPELINES: LazyLock<std::sync::RwLock<Pipelines>> = LazyLock::new(Default::default);

pub(crate) fn pipeline(pipeline: &ID3D12PipelineState, stages: &[ShaderBytecode<'_>]) {
    if !enabled() {
        return;
    }
    let mut selected = None;
    for shader in stages.iter().filter(|s| s.needs_translation()) {
        let hash = blake3::hash(shader.bytes).to_hex();
        if let Some(role) = stage_role(shader.stage, &hash[..16]) {
            selected = Some(role);
            if shader.stage != ShaderStage::Vertex {
                break;
            }
        }
    }
    if let Some(role) = selected {
        if let Role::Producer(channel, Trace::Spatial) = role {
            ACTIVITY[channel.index()].mark(REGISTERED);
        }
        PIPELINES
            .write()
            .unwrap_or_else(|e| e.into_inner())
            .insert(pipeline.as_raw() as usize, (pipeline.clone(), role));
    }
}

fn role(pso: usize) -> Option<Role> {
    PIPELINES
        .read()
        .unwrap_or_else(|e| e.into_inner())
        .get(&pso)
        .map(|p| p.1)
}

pub(crate) fn lighting(pso: usize) -> Option<Surface> {
    let Role::Lighting(channel) = role(pso)? else {
        return None;
    };
    channel.active().then_some(channel)
}

struct List<'a> {
    id: Recording,
    native: &'a ID3D12GraphicsCommandList,
    barriers: &'a ID3D12GraphicsCommandList7,
    device: &'a ID3D12Device,
    reset: bool,
}

fn fail(channel: Surface, why: &str) {
    use std::sync::atomic::AtomicU64;
    static N: [AtomicU64; 3] = [const { AtomicU64::new(0) }; 3];
    let n = N[channel.index()].fetch_add(1, Ordering::Relaxed);
    if n < 5 || n.is_multiple_of(600) {
        tracing::warn!(?channel, why, "Ray Regeneration kept title lighting");
    }
}

struct Open {
    list: Recording,
    frame: u64,
    meta: usize,
    expected: Option<usize>,
    constants: [u32; 36],
    bindings: Arc<gpu::Bindings>,
}

// Keep a small pool per surface on the process's single host device.
// The cap limits idle allocations, never the number of lists in flight.
const CACHED_BINDINGS: usize = 8;

pub(crate) fn acquire_bindings<T, E>(
    pool: &mut Vec<Arc<T>>,
    create: impl FnOnce() -> Result<T, E>,
) -> Result<Arc<T>, E> {
    // Both the open pass and the recorded list hold a reference. The list
    // releases its copy only after retirement. Never rewrite a live heap.
    for entry in pool.iter_mut() {
        if Arc::get_mut(entry).is_some() {
            return Ok(Arc::clone(entry));
        }
    }
    let bindings = Arc::new(create()?);
    if pool.len() < CACHED_BINDINGS {
        pool.push(Arc::clone(&bindings));
    }
    Ok(bindings)
}

#[derive(Default)]
struct State {
    bindings: Vec<Arc<gpu::Bindings>>,
    work: Option<Arc<Work>>,
    last: Option<(u64, Camera)>,
    open: Option<Open>,
    unavailable: bool,
    history_frames: u8,
}

static STATE: [OnceLock<Mutex<State>>; 3] = [const { OnceLock::new() }; 3];

impl State {
    fn start(&mut self, list: &List, channel: Surface, t: Tables, frame: u64) -> bool {
        if self.unavailable || self.last.is_some_and(|(at, _)| at >= frame) {
            return false;
        }
        let (src, packet, target, moving) = if channel == Surface::Opaque {
            let Some(src) = t.inputs() else {
                fail(channel, "unrecognised input footprint");
                return false;
            };
            let Some(camera) = t.camera(src[4].extent, 11) else {
                fail(channel, "unrecognised camera");
                return false;
            };
            (Vec::from(src), camera, None, false)
        } else {
            let Some((src, out, camera, moving)) = t.late(channel) else {
                fail(channel, "unrecognised reflection resolve");
                return false;
            };
            (src, camera, Some(out), moving)
        };
        // An auxiliary view must never close the main pass, nor reserve
        // this channel before the camera and all guides have been checked.
        if !retirement::available(channel, list.id) {
            return false;
        }
        if self.open.take().is_some() {
            self.last = None;
        }
        let full = src[0].extent.map(|v| 2 * v);
        if self.work.as_ref().is_none_or(|w| w.full != full) {
            match Work::new(list.device, full, channel) {
                Ok(w) => {
                    // Cached private views belong to exactly one set of images.
                    // In-flight lists keep the old heaps and images alive together.
                    self.bindings.clear();
                    self.work = Some(Arc::new(w));
                    self.last = None;
                }
                Err(s) => {
                    self.unavailable = true;
                    fail(channel, &s);
                    return false;
                }
            }
        }
        let work = self.work.as_ref().unwrap();
        let reset = list.reset || !packet.continuous(frame, self.last);
        let old = if reset { packet } else { self.last.unwrap().1 };
        let Ok(bindings) = acquire_bindings(&mut self.bindings, || {
            gpu::Bindings::new(list.device, &work.images)
        }) else {
            fail(channel, "adapter heap");
            return false;
        };
        let meta = src[2].id;
        let (frames, blend) = history_blend(self.history_frames, reset);
        let mut constants = packet.constants(&old, full);
        constants[22] = blend.to_bits();
        constants[23] = match channel {
            Surface::Opaque => 0,
            Surface::Water => 0,
            Surface::Glass => moving.into(),
        };
        let source = src.iter().map(|s| &s.texture).collect::<Vec<_>>();
        bindings.prepare(
            list.native,
            &work.kernels,
            &work.images,
            &constants,
            &source,
        );
        retirement::hold(list.id, (work.clone(), bindings.clone(), src));
        let rc = work.denoise(list.native, frame, &packet, &old, reset);
        if rc == ffx::OK {
            ACTIVITY[channel.index()].mark(RECORDED);
            let open = Open {
                list: list.id,
                frame,
                meta,
                expected: None,
                constants,
                bindings,
            };
            self.last = Some((frame, packet));
            self.history_frames = frames;
            if reset || frame.is_multiple_of(120) {
                tracing::info!(
                    ?channel,
                    frame,
                    reset,
                    ?full,
                    beer_raw = channel.raw(),
                    beer_detail = beer_detail(),
                    beer_full = channel.full_rate(),
                    beer_rough = channel.raw() && rough_enabled(),
                    object_motion = channel == Surface::Opaque || moving,
                    "Ray Regeneration recorded indirect specular"
                );
            }
            // Water and glass write the consumer texture in the same
            // temporal pass. Opaque needs the later history update.
            if let Some(output) = target {
                Self::publish(work, list, open, output);
            } else {
                self.open = Some(open);
            }
        } else {
            self.last = None;
            self.unavailable = true;
            fail(channel, &format!("dispatch returned {rc:#x}"));
        }
        true
    }

    fn finish(&mut self, list: &List, t: Tables, frame: u64, pass: Trace) -> bool {
        let Some(open) = &mut self.open else {
            return false;
        };
        if open.frame != frame || list.id != open.list {
            return false;
        }
        if pass == Trace::Temporal {
            let metadata = t.image(1, 6, false, DXGI_FORMAT_R32_UINT);
            if metadata.is_some_and(|input| input.id == open.meta) {
                open.expected = t.image(1, 16, true, DXGI_FORMAT_R32_UINT).map(|i| i.id);
            }
            return false;
        }
        let open = self.open.take().unwrap();
        let Some(output) = t.image(1, 5, true, DXGI_FORMAT_R32_UINT) else {
            self.last = None;
            fail(Surface::Opaque, "history view");
            return false;
        };
        let work = self.work.as_ref().unwrap();
        if open.expected != Some(output.id) || output.extent != work.full {
            self.last = None;
            fail(Surface::Opaque, "unrelated history or view");
            return false;
        }
        Self::publish(work, list, open, output);
        true
    }

    fn publish(work: &Arc<Work>, list: &List, open: Open, output: Input) {
        let frame = open.frame;
        let channel = work.channel;
        // Only read the native result. Restore the original UAV layout before
        // the title's following barriers and keep every history surface intact.
        use crate::texture::layout;
        let barrier = |before, after| {
            layout::barrier(
                &output.texture,
                before,
                after,
                layout::ALL,
                D3D12_TEXTURE_BARRIER_FLAG_NONE,
            )
        };
        let write = D3D12_BARRIER_LAYOUT_UNORDERED_ACCESS;
        let read = D3D12_BARRIER_LAYOUT_SHADER_RESOURCE;
        layout::record(list.barriers, &[barrier(write, read)]);
        open.bindings.resolve(
            list.native,
            &work.kernels,
            &work.images,
            &open.constants,
            &output.texture,
        );
        layout::record(list.barriers, &[barrier(read, write)]);
        retirement::publish(
            list.id,
            Published {
                frame,
                source: output.id,
                channel,
                work: work.clone(),
            },
        );
        retirement::hold(list.id, output.texture);
    }
}

pub(crate) fn after(
    id: Recording,
    native: &ID3D12GraphicsCommandList,
    barriers: &ID3D12GraphicsCommandList7,
    pipeline: usize,
    base: [u32; 2],
) -> bool {
    let Some(Role::Producer(channel, pass)) = role(pipeline) else {
        return false;
    };
    if !channel.active() {
        return false;
    }
    super::views::arm();
    let heap = crate::descriptor::identity::get().filter(|h| h.private_slots() != 0);
    if pass == Trace::Spatial {
        let stage = if heap.is_some() {
            PRODUCER
        } else {
            HEAP_MISSING
        };
        ACTIVITY[channel.index()].mark(stage);
    }
    let Some(heap) = heap else {
        return false;
    };
    let info = *FRAME.lock().unwrap_or_else(|e| e.into_inner());
    if info.sizes == [0; 4] {
        return false;
    }
    let list = List {
        id,
        native,
        barriers,
        device: heap.device(),
        reset: info.reset,
    };
    let tables = Tables {
        base,
        sizes: info.sizes,
    };
    let mut state = STATE[channel.index()]
        .get_or_init(Default::default)
        .lock()
        .unwrap_or_else(|e| e.into_inner());
    if pass == Trace::Spatial {
        state.start(&list, channel, tables, info.id)
    } else {
        state.finish(&list, tables, info.id, pass)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pass_identity_needs_the_correct_stage_and_reviewed_hash() {
        assert_eq!(
            stage_role(ShaderStage::Compute, "ff6fdf23ce0b9048"),
            Some(Role::Producer(Surface::Opaque, Trace::Spatial))
        );
        assert_eq!(stage_role(ShaderStage::Pixel, "ff6fdf23ce0b9048"), None);
        assert_eq!(
            stage_role(ShaderStage::Pixel, "5630e9f88a7bf24d"),
            Some(Role::Lighting(Surface::Glass))
        );
        assert_eq!(
            stage_role(ShaderStage::Vertex, "25ebc92075b62822"),
            Some(Role::Lighting(Surface::Opaque))
        );
        assert_eq!(stage_role(ShaderStage::Compute, "ffffffffffffffff"), None);
    }
}
