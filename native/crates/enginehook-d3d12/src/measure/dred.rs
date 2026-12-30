//! Device Removed Extended Data (DRED), measuring and diagnostics builds.
//!
//! [`enable`] runs before the device exists and turns on the auto
//! breadcrumbs (diagnostics builds only: they cost per command) and the
//! page-fault report (bookkeeping per created and destroyed object). After the device is removed,
//! [`report`] reads what the driver recorded: for every command list that did
//! not finish, the operations around the last one that completed, and for a
//! page fault the faulting address with the allocations near it. The report
//! is appended to the `STRICT STOP` lines (see `device::stop_detail`), once.

use std::fmt::Write;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Mutex;

use windows::Win32::Graphics::Direct3D12::{
    D3D12GetDebugInterface, ID3D12Device, ID3D12DeviceRemovedExtendedData, ID3D12DeviceRemovedExtendedData2,
    ID3D12DeviceRemovedExtendedDataSettings, D3D12_AUTO_BREADCRUMB_NODE, D3D12_AUTO_BREADCRUMB_OP,
    D3D12_DRED_ALLOCATION_NODE, D3D12_DRED_ALLOCATION_NODE1, D3D12_DRED_ENABLEMENT_FORCED_ON,
    D3D12_DRED_PAGE_FAULT_OUTPUT2,
};
use windows::core::Interface;

/// Nodes (and allocations per list) one report carries.
const NODES_MOST: usize = 8;
/// Operations shown before and after the last completed one.
const BEFORE: usize = 3;
const AFTER: usize = 5;

struct Published(ID3D12Device);
// SAFETY: the device is a free-threaded D3D12 interface, used under the mutex.
unsafe impl Send for Published {}

static DEVICE: Mutex<Option<Published>> = Mutex::new(None);
static PRINTED: AtomicBool = AtomicBool::new(false);

/// Turns DRED on, forced, before the device is created. A failed query is a
/// stop at the caller, never a silent run without it.
pub(crate) fn enable() -> windows::core::Result<()> {
    let mut settings: Option<ID3D12DeviceRemovedExtendedDataSettings> = None;
    unsafe { D3D12GetDebugInterface(&mut settings) }?;
    let settings = settings.ok_or_else(|| windows::core::Error::from(windows::Win32::Foundation::E_POINTER))?;
    unsafe {
        if cfg!(feature = "diagnostics") {
            settings.SetAutoBreadcrumbsEnablement(D3D12_DRED_ENABLEMENT_FORCED_ON);
        }
        settings.SetPageFaultEnablement(D3D12_DRED_ENABLEMENT_FORCED_ON);
    }
    Ok(())
}

/// What runs the moment the device is removed (the app's stack dump).
static ON_REMOVED: std::sync::OnceLock<fn()> = std::sync::OnceLock::new();

/// Names what runs the moment the device is removed: every thread's stack,
/// taken while the thread that removed it may still be inside the driver.
pub fn on_removed(hook: fn()) {
    let _ = ON_REMOVED.set(hook);
}

/// Keeps the device for the stop report and, in a diagnostics build, watches for its removal: a
/// removed device signals every fence to `u64::MAX`, so a fence event at that
/// value wakes a watcher at the removal itself, not at the next call that
/// happens to see it.
pub(crate) fn publish(device: &ID3D12Device) {
    *DEVICE.lock().unwrap_or_else(std::sync::PoisonError::into_inner) = Some(Published(device.clone()));
    let state = fault_state(device);
    tracing::info!(armed = state == ON_ALIVE, state = format_args!("{state:#x}"), "GPU page-fault report");
    if !cfg!(feature = "diagnostics") {
        return;
    }
    use windows::Win32::Graphics::Direct3D12::{ID3D12Fence, D3D12_FENCE_FLAG_NONE};
    use windows::Win32::System::Threading::{CreateEventW, WaitForSingleObject, INFINITE};
    let Ok(fence) = (unsafe { device.CreateFence::<ID3D12Fence>(0, D3D12_FENCE_FLAG_NONE) }) else { return };
    let Ok(event) = (unsafe { CreateEventW(None, false, false, None) }) else { return };
    if unsafe { fence.SetEventOnCompletion(u64::MAX, event) }.is_err() {
        return;
    }
    struct Watch(#[allow(dead_code)] ID3D12Fence, windows::Win32::Foundation::HANDLE);
    // SAFETY: a free-threaded fence and an event handle owned by the watcher.
    unsafe impl Send for Watch {}
    let watch = Watch(fence, event);
    let _ = std::thread::Builder::new().name("dred-removal-watch".into()).spawn(move || {
        let watch = watch;
        // SAFETY: the event lives for the process; the fence keeps the device.
        unsafe { WaitForSingleObject(watch.1, INFINITE) };
        let at = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |d| d.as_micros());
        tracing::error!(unix_us = at as u64, "device removed now (removal watcher): every thread's stack follows");
        eprintln!("EngineHook: device removed now (unix_us={at}); stacks follow");
        if let Some(hook) = ON_REMOVED.get() {
            hook();
        }
    });
}

/// The report for the published device, the first time a removed device asks
/// for it; empty afterwards and when the device is not removed.
pub(crate) fn report_once() -> String {
    let guard = DEVICE.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
    let Some(Published(device)) = guard.as_ref() else {
        return String::new();
    };
    if unsafe { device.GetDeviceRemovedReason() }.is_ok() || PRINTED.swap(true, Ordering::AcqRel) {
        return String::new();
    }
    report(device)
}

/// Free address space per 4 GiB band of the first 64 GiB, and the largest
/// free region of each: a driver that needs low addresses fails without a
/// fault when the loader's layout took them.
fn address_space(out: &mut String) {
    use windows::Win32::System::Memory::{VirtualQuery, MEMORY_BASIC_INFORMATION, MEM_FREE};
    const BAND: usize = 1 << 32;
    let mut at = 0x1_0000usize;
    let mut bands = [(0usize, 0usize); 16];
    while at < 16 * BAND {
        let mut info = MEMORY_BASIC_INFORMATION::default();
        // SAFETY: a query of this process's address space into a local.
        let got = unsafe { VirtualQuery(Some(at as *const _), &mut info, size_of::<MEMORY_BASIC_INFORMATION>()) };
        if got == 0 || info.RegionSize == 0 {
            break;
        }
        if info.State == MEM_FREE {
            let band = &mut bands[at / BAND];
            band.0 += info.RegionSize;
            band.1 = band.1.max(info.RegionSize);
        }
        at = info.BaseAddress as usize + info.RegionSize;
    }
    for (i, (free, largest)) in bands.iter().enumerate() {
        let _ = writeln!(out, "dred address-space band={i}x4GiB free_mib={} largest_mib={}", free >> 20, largest >> 20);
    }
}

/// What DRED recorded for `device`, one line per item.
pub fn report(device: &ID3D12Device) -> String {
    let mut out = String::new();
    address_space(&mut out);
    let Ok(data) = device.cast::<ID3D12DeviceRemovedExtendedData>() else {
        return "dred unavailable: no ID3D12DeviceRemovedExtendedData\n".into();
    };
    if cfg!(feature = "diagnostics") {
        match unsafe { data.GetAutoBreadcrumbsOutput() } {
            Ok(output) => breadcrumbs(&mut out, output.pHeadAutoBreadcrumbNode),
            Err(e) => {
                let _ = writeln!(out, "dred breadcrumbs unavailable hr={:#010x}", e.code().0);
            }
        }
    }
    match page_fault_of(device) {
        Ok(Some(fault)) => {
            let _ = writeln!(
                out,
                "dred page-fault va={:#x} flags={:#x} allocations existing={} freed={} (DRED's own list: D3D12 objects whose VA range holds the fault)",
                fault.va,
                fault.flags,
                fault.existing.len(),
                fault.freed.len()
            );
            for (kind, nodes) in [("existing", &fault.existing), ("freed", &fault.freed)] {
                for n in nodes.iter() {
                    let _ = writeln!(
                        out,
                        "dred allocation {kind} type={} object={:#x} name={}",
                        allocation_type(n.kind),
                        n.object,
                        n.name
                    );
                }
            }
            cpu_view(&mut out, fault.va);
        }
        Ok(None) => {
            let _ = writeln!(out, "dred page-fault none recorded");
        }
        Err(e) => {
            let _ = writeln!(out, "dred page-fault unavailable hr={:#010x}", e.code().0);
        }
    }
    crate::measure::mesh_groups::report(&mut out);
    out
}

/// One DRED allocation node: its type, the object pointer (0 when the
/// runtime gave none; the book's lookup names a booked object by it) and
/// its debug name.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Allocation {
    pub kind: i32,
    pub object: u64,
    pub name: String,
}

/// What DRED recorded for a page fault.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct PageFault {
    pub va: u64,
    pub flags: i32,
    pub existing: Vec<Allocation>,
    pub freed: Vec<Allocation>,
}

/// The page fault of `device`: DRED 1.2 output (allocation nodes with
/// their object) when the runtime has it, else the 1.1 output (names
/// only). `None` when no fault was recorded (VA 0 and no nodes).
fn page_fault_of(device: &ID3D12Device) -> windows::core::Result<Option<PageFault>> {
    let fault = if let Ok(data) = device.cast::<ID3D12DeviceRemovedExtendedData2>() {
        let mut out = D3D12_DRED_PAGE_FAULT_OUTPUT2::default();
        // SAFETY: a live device interface writing one local output.
        unsafe { data.GetPageFaultAllocationOutput2(&mut out) }?;
        PageFault {
            va: out.PageFaultVA,
            flags: out.PageFaultFlags.0,
            existing: nodes1(out.pHeadExistingAllocationNode),
            freed: nodes1(out.pHeadRecentFreedAllocationNode),
        }
    } else {
        let data = device.cast::<ID3D12DeviceRemovedExtendedData>()?;
        // SAFETY: a live device interface; the output is read once.
        let out = unsafe { data.GetPageFaultAllocationOutput() }?;
        PageFault {
            va: out.PageFaultVA,
            flags: 0,
            existing: nodes(out.pHeadExistingAllocationNode),
            freed: nodes(out.pHeadRecentFreedAllocationNode),
        }
    };
    let none = fault.va == 0 && fault.existing.is_empty() && fault.freed.is_empty();
    Ok((!none).then_some(fault))
}

fn nodes1(head: *const D3D12_DRED_ALLOCATION_NODE1) -> Vec<Allocation> {
    let (mut node, mut all) = (head, Vec::new());
    // SAFETY: the runtime's list, valid while the device lives.
    while let Some(n) = unsafe { node.as_ref() } {
        if all.len() == NODES_MOST {
            break;
        }
        let object = n.pObject.as_ref().map_or(0, |o| o.as_raw() as u64);
        all.push(Allocation { kind: n.AllocationType.0, object, name: wide(n.ObjectNameW.0) });
        node = n.pNext;
    }
    all
}

fn nodes(head: *const D3D12_DRED_ALLOCATION_NODE) -> Vec<Allocation> {
    let (mut node, mut all) = (head, Vec::new());
    // SAFETY: the runtime's list, valid while the device lives.
    while let Some(n) = unsafe { node.as_ref() } {
        if all.len() == NODES_MOST {
            break;
        }
        all.push(Allocation { kind: n.AllocationType.0, object: 0, name: wide(n.ObjectNameW.0) });
        node = n.pNext;
    }
    all
}

/// `D3D12_DRED_ALLOCATION_TYPE` by name (the ones a fault can name).
pub fn allocation_type(kind: i32) -> String {
    let name = match kind {
        19 => "command-queue",
        20 => "command-allocator",
        21 => "pipeline-state",
        22 => "command-list",
        23 => "fence",
        24 => "descriptor-heap",
        25 => "heap",
        27 => "query-heap",
        28 => "command-signature",
        29 => "pipeline-library",
        34 => "resource",
        35 => "pass",
        42 => "state-object",
        43 => "metacommand",
        _ => return format!("type{kind}"),
    };
    name.into()
}

/// The fault VA read as an address of this process. GPU and CPU address
/// spaces are separate, so a committed hit is evidence, not proof, that a
/// CPU pointer reached the GPU; it names the CPU allocation (base, type) to
/// compare with the heaps the boot log lists.
fn cpu_view(out: &mut String, va: u64) {
    use windows::Win32::System::Memory::{VirtualQuery, MEMORY_BASIC_INFORMATION};
    let mut info = MEMORY_BASIC_INFORMATION::default();
    // SAFETY: a query of this process's address space into a local.
    let got = unsafe { VirtualQuery(Some(va as usize as *const _), &mut info, size_of::<MEMORY_BASIC_INFORMATION>()) };
    if got == 0 {
        let _ = writeln!(out, "dred page-fault cpu-view va={va:#x}: outside this process's address space");
        return;
    }
    let _ = writeln!(out, "dred page-fault cpu-view {}", cpu_region(va, &region_of(&info)));
}

/// The fields of one `VirtualQuery` answer a report prints.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Region {
    pub state: u32,
    pub kind: u32,
    pub protect: u32,
    pub base: u64,
    pub size: u64,
    pub allocation_base: u64,
}

fn region_of(info: &windows::Win32::System::Memory::MEMORY_BASIC_INFORMATION) -> Region {
    Region {
        state: info.State.0,
        kind: info.Type.0,
        protect: info.Protect.0,
        base: info.BaseAddress as u64,
        size: info.RegionSize as u64,
        allocation_base: info.AllocationBase as u64,
    }
}

/// One line for `va` in `region`. Device-free and pure.
pub fn cpu_region(va: u64, region: &Region) -> String {
    let state = match region.state {
        0x1000 => "commit",
        0x2000 => "reserve",
        0x10000 => "free",
        _ => "?",
    };
    let kind = match region.kind {
        0x20000 => "private",
        0x40000 => "mapped",
        0x1000000 => "image",
        0 => "-",
        _ => "?",
    };
    if region.state == 0x10000 {
        return format!("va={va:#x}: free in this process (no CPU allocation holds it)");
    }
    format!(
        "va={va:#x}: {state} {kind} protect={:#x} allocation_base={:#x} (+{:#x}) region={:#x}+{:#x}",
        region.protect,
        region.allocation_base,
        va.wrapping_sub(region.allocation_base),
        region.base,
        region.size
    )
}

fn breadcrumbs(out: &mut String, head: *const D3D12_AUTO_BREADCRUMB_NODE) {
    let (mut node, mut shown, mut total) = (head, 0usize, 0usize);
    // SAFETY: the nodes are the runtime's list, valid while the device lives.
    while let Some(n) = unsafe { node.as_ref() } {
        node = n.pNext;
        total += 1;
        let last = if n.pLastBreadcrumbValue.is_null() { 0 } else { unsafe { *n.pLastBreadcrumbValue } };
        if last >= n.BreadcrumbCount || shown == NODES_MOST {
            continue;
        }
        shown += 1;
        let _ = write!(
            out,
            "dred breadcrumb list={} queue={} completed={last}/{} ops=",
            wide(n.pCommandListDebugNameW.0),
            wide(n.pCommandQueueDebugNameW.0),
            n.BreadcrumbCount
        );
        if !n.pCommandHistory.is_null() {
            let from = (last as usize).saturating_sub(BEFORE);
            let to = (last as usize + AFTER).min(n.BreadcrumbCount as usize);
            for i in from..to {
                let op = unsafe { *n.pCommandHistory.add(i) };
                let mark = if i == last as usize { ">" } else { "" };
                let _ = write!(out, "{mark}{i}:{} ", op_name(op));
            }
        }
        out.push('\n');
    }
    let _ = writeln!(out, "dred breadcrumb nodes={total} incomplete_shown={shown}");
}

/// A NUL-terminated UTF-16 debug name, or `-` when the object has none.
fn wide(p: *const u16) -> String {
    if p.is_null() {
        return "-".into();
    }
    let mut len = 0;
    while len < 256 && unsafe { *p.add(len) } != 0 {
        len += 1;
    }
    String::from_utf16_lossy(unsafe { std::slice::from_raw_parts(p, len) })
}

fn op_name(op: D3D12_AUTO_BREADCRUMB_OP) -> String {
    let name = match op.0 {
        0 => "SetMarker",
        1 => "BeginEvent",
        2 => "EndEvent",
        3 => "DrawInstanced",
        4 => "DrawIndexedInstanced",
        5 => "ExecuteIndirect",
        6 => "Dispatch",
        7 => "CopyBufferRegion",
        8 => "CopyTextureRegion",
        9 => "CopyResource",
        10 => "CopyTiles",
        11 => "ResolveSubresource",
        12 => "ClearRenderTargetView",
        13 => "ClearUnorderedAccessView",
        14 => "ClearDepthStencilView",
        15 => "ResourceBarrier",
        16 => "ExecuteBundle",
        17 => "Present",
        18 => "ResolveQueryData",
        19 => "BeginSubmission",
        20 => "EndSubmission",
        25 => "ResolveSubresourceRegion",
        26 => "WriteBufferImmediate",
        31 => "BuildRaytracingAccelerationStructure",
        32 => "EmitRaytracingAccelerationStructurePostbuildInfo",
        33 => "CopyRaytracingAccelerationStructure",
        34 => "DispatchRays",
        39 => "SetPipelineState1",
        42 => "DispatchMesh",
        45 => "Barrier",
        46 => "BeginCommandList",
        _ => return format!("op{}", op.0),
    };
    name.into()
}

/// The page fault DRED recorded for the removed device, `None` when there
/// is none (no device published, no fault): the stop's book lookup names
/// the resource its VA and its allocation objects belong to, live or freed.
pub fn page_fault() -> Option<PageFault> {
    let guard = DEVICE.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
    let Published(device) = guard.as_ref()?;
    page_fault_of(device).ok().flatten()
}

/// What the page-fault query answers on a live device with the report on...
const ON_ALIVE: u32 = 0x887A_0022;
/// ...and with it off.
#[cfg(test)]
const OFF: u32 = 0x887A_0004;

fn fault_state(device: &ID3D12Device) -> u32 {
    let Ok(data) = device.cast::<ID3D12DeviceRemovedExtendedData>() else { return 0 };
    // SAFETY: a live device interface; reads only.
    unsafe { data.GetPageFaultAllocationOutput() }.map_or_else(|e| e.code().0 as u32, |_| 0)
}

/// Logs the page fault at the first sight of a removal: a title thread may
/// end the process before the stop block, which names the owner, is written.
#[cold]
pub(crate) fn log_fault(at: &'static str) {
    match page_fault() {
        Some(fault) => tracing::error!(
            at,
            va = format_args!("{:#x}", fault.va),
            live = %named(&fault.existing),
            freed = %named(&fault.freed),
            view_heap = %crate::descriptor::identity::get().map_or_else(|| "none".into(), |h| near_heap(fault.va, h.gpu_start())),
            "GPU page fault: the GPU used an address no live memory backs"
        ),
        None => tracing::error!(at, "GPU page fault: none recorded"),
    }
}

/// Where a fault lies against the view heap at `start`. The host's shaders
/// add a descriptor's offset in 32 bits to the heap's low half and take the
/// high half from their own code address, so a bad index faults inside the
/// heap's own 4 GiB; a fault in another one is not a bad index.
fn near_heap(va: u64, start: u64) -> String {
    let same = va >> 32 == start >> 32;
    let slot = (va as u32).wrapping_sub(start as u32) / 32;
    if same { format!("start={start:#x} same-4GiB slot-of-page={slot}") } else { format!("start={start:#x} other-4GiB") }
}

fn named(nodes: &[Allocation]) -> String {
    let one = |n: &Allocation| format!("{} {:#x} {}", allocation_type(n.kind), n.object, n.name);
    nodes.iter().map(one).collect::<Vec<_>>().join(", ")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_fault_is_placed_against_the_view_heap() {
        assert_eq!(near_heap(0x22_5df4_3000, 0x22_5df4_2000), "start=0x225df42000 same-4GiB slot-of-page=128");
        assert_eq!(near_heap(0x22_0000_1000, 0x22_ffff_f000), "start=0x22fffff000 same-4GiB slot-of-page=256");
        assert_eq!(near_heap(0x22_5df4_3000, 0x2_5df4_2000), "start=0x25df42000 other-4GiB");
    }

    /// What the armed page-fault report costs the creates and releases of the
    /// runtime, on the software device. The runtime takes the setting with
    /// its first device, so each side is a test of its own process.
    #[test]
    #[ignore = "arms DRED for the process and prints timings: run alone (WARP)"]
    fn bench_creates_with_the_page_fault_report() {
        enable().unwrap();
        bench_creates(ON_ALIVE);
    }

    #[test]
    #[ignore = "prints timings: run alone (WARP)"]
    fn bench_creates_without_the_page_fault_report() {
        bench_creates(OFF);
    }

    fn bench_creates(expected: u32) {
        use windows::Win32::Graphics::Direct3D12::*;
        use windows::Win32::Graphics::Dxgi::Common::DXGI_SAMPLE_DESC;
        const BUFFERS: u64 = 1000;
        // The global create, like the product's: a device factory has
        // settings of its own.
        let device = enginehook_contract::test_card::warp().device();
        let desc = D3D12_HEAP_DESC {
            SizeInBytes: BUFFERS << 16,
            Properties: D3D12_HEAP_PROPERTIES { Type: D3D12_HEAP_TYPE_DEFAULT, ..Default::default() },
            Flags: D3D12_HEAP_FLAG_ALLOW_ONLY_BUFFERS,
            ..Default::default()
        };
        let mut heap: Option<ID3D12Heap> = None;
        // SAFETY: plain creation arguments that outlive the call.
        unsafe { device.CreateHeap(&desc, &mut heap) }.unwrap();
        let heap = heap.unwrap();
        let desc = D3D12_RESOURCE_DESC {
            Dimension: D3D12_RESOURCE_DIMENSION_BUFFER,
            Width: 1 << 16,
            Height: 1,
            DepthOrArraySize: 1,
            MipLevels: 1,
            SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
            Layout: D3D12_TEXTURE_LAYOUT_ROW_MAJOR,
            ..Default::default()
        };
        let mut best = f64::MAX;
        for _ in 0..20 {
            let start = std::time::Instant::now();
            let made: Vec<Option<ID3D12Resource>> = (0..BUFFERS)
                .map(|i| {
                    let mut out = None;
                    // SAFETY: as above; the range lies inside the heap.
                    unsafe { device.CreatePlacedResource(&heap, i << 16, &desc, D3D12_RESOURCE_STATE_COMMON, None, &mut out) }.unwrap();
                    out
                })
                .collect();
            drop(made);
            best = best.min(start.elapsed().as_secs_f64() * 1e6 / BUFFERS as f64);
        }
        println!("placed buffer create + release: {best:.2} us");
        assert_eq!(fault_state(&device), expected);
    }

    #[test]
    fn a_committed_region_names_its_allocation_and_offset() {
        let region = Region {
            state: 0x1000,
            kind: 0x20000,
            protect: 0x4,
            base: 0x25c_9010_0000,
            size: 0x20_0000,
            allocation_base: 0x25c_9000_0000,
        };
        assert_eq!(
            cpu_region(0x25c_9017_d000, &region),
            "va=0x25c9017d000: commit private protect=0x4 allocation_base=0x25c90000000 (+0x17d000) region=0x25c90100000+0x200000"
        );
    }

    #[test]
    fn a_free_region_says_no_cpu_allocation_holds_it() {
        let region = Region { state: 0x10000, kind: 0, protect: 1, base: 0x1000, size: 0x1000, allocation_base: 0 };
        assert_eq!(cpu_region(0x1800, &region), "va=0x1800: free in this process (no CPU allocation holds it)");
    }

    #[test]
    fn allocation_types_are_named() {
        assert_eq!(allocation_type(34), "resource");
        assert_eq!(allocation_type(25), "heap");
        assert_eq!(allocation_type(99), "type99");
    }
}
