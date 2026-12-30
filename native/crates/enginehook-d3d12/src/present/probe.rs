//! Diagnostics-only content probe (feature `diagnostics`): on a few chosen
//! presents it copies the presented planes and the composed back buffer into
//! readback buffers once, waits that present's own fence, and logs the
//! per-channel min/max/mean; during the frame before each chosen present it
//! logs every render-target set and clear with the resource the view names.
//! It answers "is anything drawn" without a capture tool. Product builds do
//! not compile it.

use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Mutex, OnceLock, PoisonError};

use windows::Win32::Graphics::Direct3D12::{
    ID3D12Device, ID3D12GraphicsCommandList, ID3D12Resource, D3D12_CPU_DESCRIPTOR_HANDLE,
    D3D12_HEAP_FLAG_NONE, D3D12_HEAP_PROPERTIES, D3D12_HEAP_TYPE_READBACK,
    D3D12_PLACED_SUBRESOURCE_FOOTPRINT, D3D12_RESOURCE_DESC, D3D12_RESOURCE_DIMENSION_BUFFER,
    D3D12_RESOURCE_STATE_COPY_DEST, D3D12_TEXTURE_COPY_LOCATION, D3D12_TEXTURE_COPY_LOCATION_0,
    D3D12_TEXTURE_COPY_TYPE_PLACED_FOOTPRINT, D3D12_TEXTURE_COPY_TYPE_SUBRESOURCE_INDEX,
    D3D12_TEXTURE_LAYOUT_ROW_MAJOR,
};
use windows::Win32::Graphics::Dxgi::Common::DXGI_SAMPLE_DESC;
use windows::core::Interface;

/// The presents whose frame is probed (early: the runs are capped at 20 s).
const FRAMES: [u64; 3] = [150, 300, 450];

static PRESENTS: AtomicU64 = AtomicU64::new(0);
static ARMED: AtomicBool = AtomicBool::new(false);

/// Native RTV handle -> (resource pointer, width, height, format).
fn owners() -> &'static Mutex<HashMap<usize, (usize, u64, u32, i32)>> {
    static OWNERS: OnceLock<Mutex<HashMap<usize, (usize, u64, u32, i32)>>> = OnceLock::new();
    OWNERS.get_or_init(|| Mutex::new(HashMap::new()))
}

/// One copy recorded on a title list and the submission that carries it.
struct Pass<T> {
    /// The console list and its recording generation.
    list: (usize, u64),
    /// The direct queue's value the list was submitted at (0: not yet).
    value: u64,
    /// The probed frame the copy belongs to.
    frame: u64,
    copy: T,
}

/// Copies recorded on the title's lists during an armed frame. The title
/// records ahead of the present, so a list that holds one may be submitted
/// after the probed present: each copy keeps its readback buffer until its own
/// list's submission completed ([`take_done`]). Freeing them at the present's
/// fence let the GPU copy into released memory (a page fault on `diagnostics`
/// builds, seen on NVIDIA).
fn pending() -> &'static Mutex<Vec<Pass<Item>>> {
    static PENDING: OnceLock<Mutex<Vec<Pass<Item>>>> = OnceLock::new();
    PENDING.get_or_init(|| Mutex::new(Vec::new()))
}

/// Names the submission of every copy `list` carries in this recording.
fn stamp<T>(passes: &mut [Pass<T>], list: (usize, u64), value: u64) {
    for pass in passes.iter_mut().filter(|p| p.list == list && p.value == 0) {
        pass.value = value;
    }
}

/// Takes the copies whose submission the queue completed (`completed`: its
/// fence value); the others keep their buffers.
fn take_done<T>(passes: &mut Vec<Pass<T>>, completed: u64) -> Vec<Pass<T>> {
    let (done, kept) = std::mem::take(passes).into_iter().partition(|p| p.value != 0 && p.value <= completed);
    *passes = kept;
    done
}

/// Console list `list` (recording `generation`) was submitted at `value` on
/// the queue of clock index `clock` (0: the direct queue, the only one whose
/// lists are probed).
pub fn submitted(list: usize, generation: u64, clock: usize, value: u64) {
    if clock == 0 {
        stamp(&mut pending().lock().unwrap_or_else(PoisonError::into_inner), (list, generation), value);
    }
}

/// Host PSO -> its stage ids; stage id -> bytes (diagnostics memory only).
fn pipelines() -> &'static Mutex<(HashMap<usize, String>, HashMap<u64, Vec<u8>>)> {
    static PIPES: OnceLock<Mutex<(HashMap<usize, String>, HashMap<u64, Vec<u8>>)>> = OnceLock::new();
    PIPES.get_or_init(|| Mutex::new((HashMap::new(), HashMap::new())))
}

/// Pipelines named at most (diagnostics memory bound).
const PIPELINE_NAMES: usize = 65_536;
/// Distinct stage programs whose bytes are kept at most.
const STAGE_COPIES: usize = 4_096;

/// Records a created graphics PSO's stages (every create, up to the bounds:
/// past them a pipeline is unnamed and a stage's bytes are not kept).
pub fn note_pipeline(host: usize, stages: &[(String, &[u8])]) {
    let mut guard = pipelines().lock().unwrap_or_else(PoisonError::into_inner);
    let mut ids = String::new();
    for (stage, bytes) in stages {
        let id = bytes.iter().fold(0xcbf2_9ce4_8422_2325u64, |h, b| (h ^ u64::from(*b)).wrapping_mul(0x0100_0000_01b3));
        ids.push_str(&format!("{stage}:{id:016x} "));
        if guard.1.len() < STAGE_COPIES {
            guard.1.entry(id).or_insert_with(|| bytes.to_vec());
        }
    }
    if guard.0.len() < PIPELINE_NAMES || guard.0.contains_key(&host) {
        guard.0.insert(host, ids);
    }
}

/// Logs a pipeline bind during an armed frame and writes its stages to
/// `probe-stages/<id>.bin` in the logs folder.
pub fn log_pipeline(host: usize) {
    if !ARMED.load(Ordering::Relaxed) {
        return;
    }
    let guard = pipelines().lock().unwrap_or_else(PoisonError::into_inner);
    let ids = guard.0.get(&host).cloned().unwrap_or_else(|| format!("unknown-pso:{host:#x}"));
    let dir = enginehook_host::data_folder::dump_dir(enginehook_host::layout::PROBE_STAGES);
    for word in ids.split_whitespace() {
        if let Some(Ok(id)) = word.rsplit(':').next().map(|h| u64::from_str_radix(h, 16)) {
            if let (Some(dir), Some(bytes)) = (&dir, guard.1.get(&id)) {
                let _ = std::fs::write(dir.join(format!("{id:016x}.bin")), bytes);
            }
        }
    }
    tracing::warn!(frame = PRESENTS.load(Ordering::Relaxed) + 1, pipeline = ids, "probe: pipeline");
}

/// Whether the current frame is armed.
pub fn armed() -> bool {
    ARMED.load(Ordering::Relaxed)
}

/// Records, on a title list during an armed frame, the copy of `source`
/// (already in a copy-source layout); `key` is the console list and its
/// recording generation, as [`submitted`] names them.
pub fn record_pass(key: (usize, u64), list: &ID3D12GraphicsCommandList, source: &ID3D12Resource) {
    if let Some(copy) = copy_item("pass", list, source) {
        let frame = PRESENTS.load(Ordering::Relaxed) + 1;
        pending().lock().unwrap_or_else(PoisonError::into_inner).push(Pass { list: key, value: 0, frame, copy });
    }
}

/// `D3D12_BARRIER_SYNC_SPLIT`: a barrier whose `SyncAfter` holds it begins a
/// split transition; the layout is undefined until its end barrier.
const SYNC_SPLIT: u32 = 0x8000_0000;
/// `D3D12_BARRIER_ACCESS_NO_ACCESS`.
const ACCESS_NO_ACCESS: u32 = 0x8000_0000;
/// `D3D12_BARRIER_LAYOUT_UNDEFINED`.
const LAYOUT_UNDEFINED: u32 = u32::MAX;

/// The probe barriers for one title `Barrier` call, from its texture barriers
/// in host form and in record order: for every resource that some barrier
/// moves out of `RENDER_TARGET`, the pair (into `COPY_SOURCE`, back) built
/// from the **last** barrier of the call that names it. The title batches
/// barriers (up to 0x400 records), so one call can move a target
/// `RENDER_TARGET -> SHADER_RESOURCE` and back again; the layout after the
/// call is the last barrier's, never the first's (the debug-layer error 1334
/// "layout SHADER_RESOURCE does not match RENDER_TARGET" came from taking the
/// first one). A resource whose last barrier begins a split, leaves no access
/// or an undefined layout, or does not cover subresource 0 (the one copied) is
/// not probed. The pair names only that barrier's subresources.
pub fn pass_barriers(barriers: &[crate::console::list::ConsoleTexture]) -> Vec<[crate::console::list::ConsoleTexture; 2]> {
    use windows::Win32::Graphics::Direct3D12::{
        D3D12_BARRIER_ACCESS_COPY_SOURCE, D3D12_BARRIER_LAYOUT_COPY_SOURCE, D3D12_BARRIER_LAYOUT_RENDER_TARGET,
        D3D12_BARRIER_SYNC_COPY,
    };
    let rt = D3D12_BARRIER_LAYOUT_RENDER_TARGET.0 as u32;
    let mut out = Vec::new();
    for (at, first) in barriers.iter().enumerate() {
        if first.resource.is_null() || first.layout[0] != rt {
            continue;
        }
        // One pair per resource: only at its first leaving barrier.
        if barriers[..at].iter().any(|b| b.resource == first.resource && b.layout[0] == rt) {
            continue;
        }
        let Some(last) = barriers.iter().rev().find(|b| b.resource == first.resource) else {
            continue;
        };
        // Range: `IndexOrFirstMipLevel` all (`0xFFFFFFFF`); subresource index 0
        // (`NumMipLevels` 0); or mip 0, array 0, plane 0.
        let r = last.range;
        let covers_zero = r[0] == u32::MAX || (r[0] == 0 && (r[1] == 0 || (r[2] == 0 && r[4] == 0)));
        if last.sync[1] & SYNC_SPLIT != 0
            || last.access[1] & ACCESS_NO_ACCESS != 0
            || last.layout[1] == LAYOUT_UNDEFINED
            || !covers_zero
        {
            continue;
        }
        let copy = (D3D12_BARRIER_SYNC_COPY.0 as u32, D3D12_BARRIER_ACCESS_COPY_SOURCE.0 as u32, D3D12_BARRIER_LAYOUT_COPY_SOURCE.0 as u32);
        let to_copy = crate::console::list::ConsoleTexture {
            sync: [last.sync[1], copy.0],
            access: [last.access[1], copy.1],
            layout: [last.layout[1], copy.2],
            flags: 0,
            ..*last
        };
        let back = crate::console::list::ConsoleTexture {
            sync: [copy.0, last.sync[1]],
            access: [copy.1, last.access[1]],
            layout: [copy.2, last.layout[1]],
            ..to_copy
        };
        out.push([to_copy, back]);
    }
    out
}

/// Counts one present; answers its number when it is a probed one. The
/// list logging is armed for the frame recorded before a probed present.
pub fn tick() -> Option<u64> {
    let n = PRESENTS.fetch_add(1, Ordering::Relaxed) + 1;
    ARMED.store(FRAMES.contains(&(n + 1)), Ordering::Relaxed);
    FRAMES.contains(&n).then_some(n)
}

/// Records which resource a native RTV names (every `CreateRenderTargetView`).
pub fn note_rtv(native: usize, resource: Option<&ID3D12Resource>) {
    let entry = match resource {
        // SAFETY: a live resource.
        Some(r) => {
            let d = unsafe { r.GetDesc() };
            (r.as_raw() as usize, d.Width, d.Height, d.Format.0)
        }
        None => (0, 0, 0, 0),
    };
    owners().lock().unwrap_or_else(PoisonError::into_inner).insert(native, entry);
}

fn owner(native: usize) -> String {
    match owners().lock().unwrap_or_else(PoisonError::into_inner).get(&native) {
        Some((r, w, h, f)) => format!("{r:#x}:{w}x{h}:fmt{f}"),
        None => format!("unknown-rtv:{native:#x}"),
    }
}

/// Logs one render-target set during an armed frame.
pub fn log_targets(colors: &[D3D12_CPU_DESCRIPTOR_HANDLE], depth: bool) {
    if !ARMED.load(Ordering::Relaxed) {
        return;
    }
    let names: Vec<String> = colors.iter().map(|h| owner(h.ptr)).collect();
    tracing::warn!(frame = PRESENTS.load(Ordering::Relaxed) + 1, ?names, depth, "probe: render targets");
}

/// Logs one render-target clear during an armed frame.
pub fn log_clear(native: D3D12_CPU_DESCRIPTOR_HANDLE, color: &[f32; 4]) {
    if !ARMED.load(Ordering::Relaxed) {
        return;
    }
    tracing::warn!(frame = PRESENTS.load(Ordering::Relaxed) + 1, target = owner(native.ptr), ?color, "probe: clear");
}

/// The 128 bit colour formats (`R32G32B32A32` typeless, float, uint, sint):
/// measured on an AMD card, it has no fast clear for them.
fn wide(format: i32) -> bool {
    (1..=4).contains(&format)
}

/// Logs, once for each title call path, who clears a 128 bit colour target:
/// the title's frames above the clear (image RVAs, innermost first) and the
/// title's draw list. It names the engine function that decides the clear,
/// which static reading did not pin.
pub fn log_wide_clear(native: D3D12_CPU_DESCRIPTOR_HANDLE) {
    static SEEN: Mutex<Vec<usize>> = Mutex::new(Vec::new());
    let known = owners().lock().unwrap_or_else(PoisonError::into_inner).get(&native.ptr).copied();
    let Some((_, width, height, format)) = known else { return };
    if !wide(format) {
        return;
    }
    let title: Vec<usize> =
        enginehook_seam::stack::capture(1).into_iter().filter_map(|pc| enginehook_seam::stack::title_rva(pc).map(|(rva, _)| rva)).take(10).collect();
    // The path, not the innermost frame: the clear goes through the title's shared helpers.
    let key = title.iter().take(6).fold(0usize, |k, rva| k.rotate_left(7) ^ rva);
    {
        let mut seen = SEEN.lock().unwrap_or_else(PoisonError::into_inner);
        if seen.contains(&key) || seen.len() >= 64 {
            return;
        }
        seen.push(key);
    }
    let callers: Vec<String> = title.iter().map(|rva| format!("{rva:#x}")).collect();
    tracing::warn!(
        frame = PRESENTS.load(Ordering::Relaxed) + 1, width, height, format, draw_list = crate::measure::gpu_events::draw_list(), ?callers,
        "probe: a 128 bit target is cleared"
    );
}

/// Logs one draw during an armed frame.
pub fn log_draw(vertices: u32, instances: u32) {
    if !ARMED.load(Ordering::Relaxed) {
        return;
    }
    tracing::warn!(frame = PRESENTS.load(Ordering::Relaxed) + 1, vertices, instances, "probe: draw");
}

/// One recorded copy: name, source, readback buffer, footprint, format, row bytes.
type Item = (&'static str, usize, ID3D12Resource, D3D12_PLACED_SUBRESOURCE_FOOTPRINT, i32, u64);

/// The copies of one probed present.
pub struct Capture {
    frame: u64,
    items: Vec<Item>,
}

/// Records the copy of every named texture into its own readback buffer on
/// `list` (sources in `COMMON`/`PRESENT`: implicit promotion to copy source).
pub fn record(frame: u64, list: &ID3D12GraphicsCommandList, sources: &[(&'static str, &ID3D12Resource)]) -> Capture {
    let items = sources.iter().filter_map(|&(name, source)| copy_item(name, list, source)).collect();
    Capture { frame, items }
}

fn copy_item(name: &'static str, list: &ID3D12GraphicsCommandList, source: &ID3D12Resource) -> Option<Item> {
    // SAFETY: a live resource.
    let desc = unsafe { source.GetDesc() };
    let mut device: Option<ID3D12Device> = None;
    // SAFETY: a live device child.
    unsafe { source.GetDevice(&mut device) }.ok()?;
    let device = device?;
    let mut footprint = D3D12_PLACED_SUBRESOURCE_FOOTPRINT::default();
    let mut total = 0u64;
    let mut row = 0u64;
    // SAFETY: a complete description and out pointers for one subresource.
    unsafe { device.GetCopyableFootprints(&desc, 0, 1, 0, Some(&mut footprint), None, Some(&mut row), Some(&mut total)) };
    let heap = D3D12_HEAP_PROPERTIES { Type: D3D12_HEAP_TYPE_READBACK, ..Default::default() };
    let buffer = D3D12_RESOURCE_DESC {
        Dimension: D3D12_RESOURCE_DIMENSION_BUFFER,
        Width: total,
        Height: 1,
        DepthOrArraySize: 1,
        MipLevels: 1,
        SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
        Layout: D3D12_TEXTURE_LAYOUT_ROW_MAJOR,
        ..Default::default()
    };
    let mut readback: Option<ID3D12Resource> = None;
    // SAFETY: complete descriptions; the out slot is owned here.
    let made = unsafe {
        device.CreateCommittedResource(&heap, D3D12_HEAP_FLAG_NONE, &buffer, D3D12_RESOURCE_STATE_COPY_DEST, None, &mut readback)
    };
    let (Ok(()), Some(readback)) = (made, readback) else {
        tracing::warn!(name, "probe: readback buffer refused");
        return None;
    };
    // Named for the address report until `stats` read it.
    #[cfg(feature = "diagnostics")]
    crate::measure::va_check::name_created(&readback, "present-probe-readback");
    let dst = D3D12_TEXTURE_COPY_LOCATION {
        pResource: std::mem::ManuallyDrop::new(Some(readback.clone())),
        Type: D3D12_TEXTURE_COPY_TYPE_PLACED_FOOTPRINT,
        Anonymous: D3D12_TEXTURE_COPY_LOCATION_0 { PlacedFootprint: footprint },
    };
    let src = D3D12_TEXTURE_COPY_LOCATION {
        pResource: std::mem::ManuallyDrop::new(Some(source.clone())),
        Type: D3D12_TEXTURE_COPY_TYPE_SUBRESOURCE_INDEX,
        Anonymous: D3D12_TEXTURE_COPY_LOCATION_0 { SubresourceIndex: 0 },
    };
    // SAFETY: a recording list and two live locations.
    unsafe { list.CopyTextureRegion(&dst, 0, 0, 0, &src, None) };
    // The two location references are released here: a recorded list holds
    // no reference (the caller keeps `source` alive until the list ran, the
    // capture keeps the readback). A leaked one on a back buffer made every
    // later `ResizeBuffers` answer `DXGI_ERROR_INVALID_CALL`.
    drop(std::mem::ManuallyDrop::into_inner(dst.pResource));
    drop(std::mem::ManuallyDrop::into_inner(src.pResource));
    Some((name, source.as_raw() as usize, readback, footprint, desc.Format.0, row))
}

/// After the present's fence: maps the present's own buffers and logs their
/// statistics.
pub fn finish(capture: Capture) {
    for item in capture.items {
        stats(capture.frame, item);
    }
}

/// Every present: maps and logs the pass copies whose list completed
/// (`completed`: the direct queue's fence value).
pub fn finish_passes(completed: u64) {
    let done = take_done(&mut pending().lock().unwrap_or_else(PoisonError::into_inner), completed);
    for pass in done {
        stats(pass.frame, pass.copy);
    }
}

fn half(bits: u16) -> f32 {
    let sign = if bits >> 15 != 0 { -1.0 } else { 1.0 };
    let exp = i32::from((bits >> 10) & 0x1f);
    let man = f32::from(bits & 0x3ff);
    match exp {
        0 => sign * man * 2f32.powi(-24),
        31 => if man == 0.0 { sign * f32::INFINITY } else { f32::NAN },
        _ => sign * (1.0 + man / 1024.0) * 2f32.powi(exp - 15),
    }
}

fn stats(frame: u64, (name, source, buffer, fp, format, row): Item) {
    #[cfg(feature = "diagnostics")]
    crate::measure::va_check::name_destroyed(&buffer);
    let mut data = std::ptr::null_mut();
    // SAFETY: a readback buffer whose copy completed.
    if unsafe { buffer.Map(0, None, Some(&mut data)) }.is_err() || data.is_null() {
        return;
    }
    let (w, h, pitch) = (fp.Footprint.Width as usize, fp.Footprint.Height as usize, fp.Footprint.RowPitch as usize);
    let bpp = (row as usize / w.max(1)).max(1);
    let mut min = [f32::MAX; 4];
    let mut max = [f32::MIN; 4];
    let mut sum = [0f64; 4];
    let (mut lit, mut nan, mut nonzero_bytes) = (0u64, 0u64, 0u64);
    for y in 0..h {
        // SAFETY: the footprint's rows lie inside the mapped buffer.
        let line = unsafe { std::slice::from_raw_parts(data.cast::<u8>().add(y * pitch), row as usize) };
        nonzero_bytes += line.iter().filter(|b| **b != 0).count() as u64;
        if bpp != 4 && bpp != 8 {
            continue;
        }
        for px in line.chunks_exact(bpp) {
            let v: [f32; 4] = if bpp == 4 {
                [0, 1, 2, 3].map(|c| f32::from(px[c]))
            } else {
                [0, 1, 2, 3].map(|c| half(u16::from_le_bytes([px[2 * c], px[2 * c + 1]])))
            };
            if v.iter().any(|x| x.is_nan()) {
                nan += 1;
                continue;
            }
            if v[0] != 0.0 || v[1] != 0.0 || v[2] != 0.0 {
                lit += 1;
            }
            for c in 0..4 {
                min[c] = min[c].min(v[c]);
                max[c] = max[c].max(v[c]);
                sum[c] += f64::from(v[c]);
            }
        }
    }
    let n = (w * h).max(1) as f64;
    let mean = sum.map(|s| (s / n) as f32);
    // SAFETY: mapped above.
    unsafe { buffer.Unmap(0, None) };
    tracing::warn!(frame, name, source = format_args!("{source:#x}"), w, h, format, bpp,
        ?min, ?max, ?mean, lit_pixels = lit, nan_pixels = nan, nonzero_bytes,
        "probe: content (4-byte texels as bytes, 8-byte as half floats)");
}


#[cfg(test)]
mod tests {
    use super::*;
    use crate::console::list::ConsoleTexture;
    use windows::Win32::Graphics::Direct3D12::{
        D3D12_BARRIER_ACCESS_RENDER_TARGET, D3D12_BARRIER_ACCESS_SHADER_RESOURCE, D3D12_BARRIER_LAYOUT_COPY_SOURCE,
        D3D12_BARRIER_LAYOUT_RENDER_TARGET, D3D12_BARRIER_LAYOUT_SHADER_RESOURCE, D3D12_BARRIER_SYNC_PIXEL_SHADING,
        D3D12_BARRIER_SYNC_RENDER_TARGET,
    };

    const RT: u32 = D3D12_BARRIER_LAYOUT_RENDER_TARGET.0 as u32;
    const SR: u32 = D3D12_BARRIER_LAYOUT_SHADER_RESOURCE.0 as u32;
    const CS: u32 = D3D12_BARRIER_LAYOUT_COPY_SOURCE.0 as u32;

    fn barrier(resource: usize, before: u32, after: u32) -> ConsoleTexture {
        let side = |l: u32| {
            if l == RT {
                (D3D12_BARRIER_SYNC_RENDER_TARGET.0 as u32, D3D12_BARRIER_ACCESS_RENDER_TARGET.0 as u32)
            } else {
                (D3D12_BARRIER_SYNC_PIXEL_SHADING.0 as u32, D3D12_BARRIER_ACCESS_SHADER_RESOURCE.0 as u32)
            }
        };
        let (b, a) = (side(before), side(after));
        ConsoleTexture {
            sync: [b.0, a.0],
            access: [b.1, a.1],
            layout: [before, after],
            resource: resource as *mut std::ffi::c_void,
            range: [u32::MAX, 0, 0, 0, 0, 0],
            flags: 0,
        }
    }

    #[test]
    fn a_pass_copy_is_kept_until_its_own_list_completed() {
        let pass = |list, copy| Pass { list, value: 0, frame: 150, copy };
        let mut passes = vec![pass((1, 7), 'a'), pass((2, 3), 'b'), pass((1, 8), 'c')];
        // The present's fence passed, but no list of theirs was submitted.
        assert!(take_done(&mut passes, 100).is_empty());
        stamp(&mut passes, (1, 7), 90);
        stamp(&mut passes, (2, 3), 101);
        let done = take_done(&mut passes, 100);
        assert_eq!(done.iter().map(|p| p.copy).collect::<String>(), "a");
        // Submitted after the present, and the same list's next recording.
        assert_eq!(passes.iter().map(|p| p.copy).collect::<String>(), "bc");
        assert_eq!(take_done(&mut passes, 101).len(), 1);
        // A later submission never renames a stamped one.
        stamp(&mut passes, (1, 8), 120);
        stamp(&mut passes, (1, 8), 130);
        assert_eq!(passes[0].value, 120);
    }

    #[test]
    fn a_target_left_for_reading_is_copied_from_its_new_layout_and_restored() {
        let pairs = pass_barriers(&[barrier(0x10, RT, SR)]);
        assert_eq!(pairs.len(), 1);
        assert_eq!(pairs[0][0].layout, [SR, CS]);
        assert_eq!(pairs[0][1].layout, [CS, SR]);
        assert_eq!(pairs[0][1].sync[1], pairs[0][0].sync[0]);
        assert_eq!(pairs[0][1].access[1], pairs[0][0].access[0]);
    }

    #[test]
    fn a_target_moved_out_and_back_in_one_call_is_copied_from_render_target() {
        // The batched call of the 1334 run: RT -> SR, then SR -> RT on the
        // same target. After the call it is RT; the probe must name RT.
        let pairs = pass_barriers(&[barrier(0x10, RT, SR), barrier(0x20, SR, RT), barrier(0x10, SR, RT)]);
        assert_eq!(pairs.len(), 1);
        assert_eq!(pairs[0][0].resource as usize, 0x10);
        assert_eq!(pairs[0][0].layout, [RT, CS]);
        assert_eq!(pairs[0][1].layout, [CS, RT]);
        // The barrier sequence the list sees chains layout for layout.
        let seq = [RT, SR, SR, RT, RT, CS, CS, RT];
        assert!(seq.chunks(2).collect::<Vec<_>>().windows(2).all(|w| w[0][1] == w[1][0]));
    }

    #[test]
    fn one_pair_per_target_and_none_for_split_or_partial_ends() {
        let pairs = pass_barriers(&[barrier(0x10, RT, SR), barrier(0x10, SR, RT), barrier(0x10, RT, SR)]);
        assert_eq!(pairs.len(), 1);
        assert_eq!(pairs[0][0].layout, [SR, CS]);
        let mut split = barrier(0x30, RT, SR);
        split.sync[1] = SYNC_SPLIT;
        let mut partial = barrier(0x40, RT, SR);
        partial.range = [1, 1, 0, 1, 0, 1];
        let mut gone = barrier(0x50, RT, LAYOUT_UNDEFINED);
        gone.access[1] = ACCESS_NO_ACCESS;
        assert!(pass_barriers(&[split, partial, gone]).is_empty());
        assert!(pass_barriers(&[barrier(0x60, SR, RT)]).is_empty());
    }
}
