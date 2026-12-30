//! Warm-cache PSO create cost on this machine's driver: the numbers behind
//! the hybrid PSO policy.
//!
//! Ignored: it needs a GPU and the product caches a run wrote under
//! `enginehook/` in the configured cache folder: the
//! pre-create list (`pso-list/precreate.list`) and the stage store
//! (`p2/`). Both are copied once into `<repo>/target/pso-bench/cache` and only
//! the copy is opened, so the bench never clears, rewrites or adds to the product
//! caches, and never touches the driver's own cache folder.
//!
//! A deterministic sample of real title pipelines (evenly spaced over the
//! list per kind: graphics including depth-bounds streams, mesh streams,
//! compute) is rebuilt exactly as the pre-create walk rebuilds it
//! ([`super::super::prepare::precreate::graphics_desc`], [`super::super::make::mesh_stream::stream`],
//! [`super::super::prepare::precreate::compute_desc`]). Two tests, each its own process (run
//! them one at a time, `--test-threads=1`, warm first):
//!
//! 1. `pso_bench_1_warm`: creates every sampled pipeline once on
//!    4 worker threads (fills the driver's disk cache for this test
//!    executable's path), stores each in a fresh `ID3D12PipelineLibrary`,
//!    writes the serialized library to `target/pso-bench/bench.psolib`, and
//!    releases everything. Its times are first creates in this executable
//!    (cold unless an earlier warm run filled the cache).
//! 2. `pso_bench_2_measure`: a new process, so nothing is in the driver's
//!    in-process memory. Per kind, half the sample is created directly and
//!    half loaded from the library blob (the product's warm-boot path), all
//!    single-threaded and timed one call at a time; private bytes are read
//!    before and while held (RAM per live PSO), each release is timed and
//!    the private bytes after it read. Then the same process re-creates all
//!    of them (in-process warm), loads all from the library, and finally
//!    creates all again on 4 worker threads (async-worker
//!    throughput). Per-call times go to `target/pso-bench/measure.tsv`.
//!
//! Sample sizes (constants at the call site): graphics 2400, mesh 800,
//! compute 300. These are bench parameters, not product
//! switches.

use std::collections::HashMap;
use std::ffi::CString;
use std::fmt::Write as _;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant};

use windows::Win32::Graphics::Direct3D12::{
    ID3D12Device, ID3D12Device1, ID3D12Device2, ID3D12PipelineLibrary1, ID3D12PipelineState,
    D3D12_PIPELINE_STATE_STREAM_DESC,
};
use windows::Win32::Graphics::Dxgi::{
    DXGI_MEMORY_SEGMENT_GROUP, DXGI_MEMORY_SEGMENT_GROUP_LOCAL, DXGI_MEMORY_SEGMENT_GROUP_NON_LOCAL,
    DXGI_QUERY_VIDEO_MEMORY_INFO, IDXGIAdapter3,
};
use windows::Win32::System::ProcessStatus::{GetProcessMemoryInfo, PROCESS_MEMORY_COUNTERS, PROCESS_MEMORY_COUNTERS_EX};
use windows::Win32::System::Threading::GetCurrentProcess;
use windows::core::{Interface, PCWSTR};

use super::super::prepare::precreate::list::{self, Compute, Graphics, Mesh, Record};
use super::super::prepare::precreate::{self as pre, StageKey};
use super::super::{
    RootSignature, RootSignaturePlan, ShaderStage, make::{bounds, mesh_stream, rect},
    stage::{replace, stage_store, stages},
};
use super::super::stage::stage_store::StageStore;

// ---- setup ----------------------------------------------------------------

fn bench_dir() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../target/pso-bench")
}

fn product_cache() -> PathBuf {
    enginehook_host::Config::load().expect("the configuration that names the cache").cache_dir.join("enginehook")
}

/// Bench parameter: edit the constant at the call site to change it.
fn env_usize(_name: &str, default: usize) -> usize {
    default
}

fn copy_dir(from: &Path, to: &Path) {
    std::fs::create_dir_all(to).unwrap_or_else(|e| panic!("{}: {e}", to.display()));
    for entry in std::fs::read_dir(from).unwrap_or_else(|e| panic!("{}: {e}", from.display())) {
        let entry = entry.expect("dir entry");
        let path = entry.path();
        let target = to.join(entry.file_name());
        if entry.file_type().expect("file type").is_dir() {
            copy_dir(&path, &target);
        } else {
            std::fs::copy(&path, &target).unwrap_or_else(|e| panic!("{}: {e}", path.display()));
        }
    }
}

/// Copies the list and the stage store out of the product cache (replacing
/// an earlier copy). Read only on the product side.
fn copy_caches() {
    let from = product_cache();
    let to = bench_dir().join("cache");
    if to.exists() {
        std::fs::remove_dir_all(&to).expect("old bench copy");
    }
    let begun = Instant::now();
    copy_dir(&stage_store::folder(&from), &stage_store::folder(&to));
    std::fs::create_dir_all(to.join("pso-list")).expect("pso-list copy dir");
    std::fs::copy(from.join("pso-list").join(list::FILE), to.join("pso-list").join(list::FILE)).expect("precreate.list");
    println!("copied stage store and list from {} in {:.1} s", from.display(), begun.elapsed().as_secs_f64());
}

/// The biggest set of the copied store: the one a whole precompile filled.
fn open_stage_copy() -> StageStore {
    let root = bench_dir().join("cache");
    let sets = enginehook_cache::sets::list(&stage_store::folder(&root)).expect("the copied sets");
    let (set, _) = sets.into_iter().max_by_key(|(_, bytes)| *bytes).expect("a set of translated shaders");
    StageStore::open(&root, set).expect("open copied stage store")
}

fn read_list() -> Vec<Record> {
    let path = bench_dir().join("cache/pso-list").join(list::FILE);
    let bytes = std::fs::read(&path).unwrap_or_else(|e| panic!("{}: {e}", path.display()));
    list::parse(&bytes, pre::LIST_IDENTITY).records
}

struct Dev {
    device: ID3D12Device,
    device1: ID3D12Device1,
    device2: ID3D12Device2,
    /// The device's adapter, for its video memory budget readings.
    adapter: IDXGIAdapter3,
}

fn device() -> Dev {
    let device = enginehook_contract::test_card::card().device();
    let adapter = super::super::prepare::disk::AdapterId::of(&device).expect("adapter");
    // A plain device (not made through AGS): no driver-extension intrinsics.
    super::super::set_host_device(adapter.vendor, false, 0, false, false);
    // SAFETY: live device; owned locals.
    let (name, adapter3) = unsafe {
        let a = enginehook_contract::test_card::card().adapter();
        let d = a.GetDesc1().expect("desc");
        (String::from_utf16_lossy(&d.Description).trim_end_matches('\0').to_owned(), a.cast::<IDXGIAdapter3>().expect("Adapter3"))
    };
    println!("adapter: {name} (vendor {:04x}, driver {:#x})", adapter.vendor, adapter.driver);
    Dev { device1: device.cast().expect("Device1"), device2: device.cast().expect("Device2"), device, adapter: adapter3 }
}

// ---- sample ---------------------------------------------------------------

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
enum Kind {
    Graphics,
    Mesh,
    Compute,
}

const KINDS: [Kind; 3] = [Kind::Graphics, Kind::Mesh, Kind::Compute];

impl Kind {
    fn label(self) -> &'static str {
        match self {
            Kind::Graphics => "graphics",
            Kind::Mesh => "mesh",
            Kind::Compute => "compute",
        }
    }
}

enum Shape<'a> {
    Graphics { g: &'a Graphics, vs: Option<Arc<[u8]>>, ps: Option<Arc<[u8]>>, gs: Option<Arc<[u8]>>, rect: Option<Vec<u8>>, names: Vec<CString> },
    Mesh { m: &'a Mesh, ms: Arc<[u8]>, ps: Option<Arc<[u8]>> },
    Compute { c: &'a Compute, cs: Arc<[u8]> },
}

struct Entry<'a> {
    kind: Kind,
    root: &'a RootSignature,
    shape: Shape<'a>,
    /// Library name: `psobench-<list index>`, NUL-terminated UTF-16.
    name: Vec<u16>,
}

/// The stored stage under `key` as the create would use it (a listed native
/// replacement in place of the translation), if it is the stage `want`.
fn stage(shaders: &StageStore, key: &StageKey, want: ShaderStage) -> Option<Arc<[u8]>> {
    let stage = replace::resolve(key, stages::stored_stage(Some(shaders), key)?).ok()?;
    (stage.stage == want && !stage.dxil.is_empty()).then_some(stage.dxil)
}

fn opt_stage(shaders: &StageStore, key: &Option<StageKey>, want: ShaderStage) -> Option<Option<Arc<[u8]>>> {
    match key {
        Some(key) => stage(shaders, key, want).map(Some),
        None => Some(None),
    }
}

/// Evenly spaced picks of `want` out of `n`.
fn spaced(n: usize, want: usize) -> Vec<usize> {
    if want >= n {
        return (0..n).collect();
    }
    (0..want).map(|i| i * n / want).collect()
}

/// The sample: every stage loaded and decoded before any timing.
fn sample<'a>(records: &'a [Record], roots: &'a HashMap<u128, RootSignature>, shaders: &StageStore) -> Vec<Entry<'a>> {
    let mut by_kind: HashMap<Kind, Vec<usize>> = HashMap::new();
    for (i, r) in records.iter().enumerate() {
        let kind = match r {
            Record::Graphics(_) => Kind::Graphics,
            Record::Mesh(_) => Kind::Mesh,
            Record::Compute(_) => Kind::Compute,
            Record::Root(_) => continue,
        };
        by_kind.entry(kind).or_default().push(i);
    }
    let wants = [
        (Kind::Graphics, env_usize("PSOBENCH_GRAPHICS", 2400)),
        (Kind::Mesh, env_usize("PSOBENCH_MESH", 800)),
        (Kind::Compute, env_usize("PSOBENCH_COMPUTE", 300)),
    ];
    let mut out = Vec::new();
    for (kind, want) in wants {
        let all = by_kind.get(&kind).map_or(&[][..], Vec::as_slice);
        let (mut taken, mut dropped) = (0, 0);
        for pick in spaced(all.len(), want) {
            let index = all[pick];
            match entry(&records[index], index, roots, shaders) {
                Some(e) => {
                    out.push(e);
                    taken += 1;
                }
                None => dropped += 1,
            }
        }
        println!("sample {}: {taken} of {} listed ({dropped} without stage/root)", kind.label(), all.len());
    }
    out
}

fn entry<'a>(record: &'a Record, index: usize, roots: &'a HashMap<u128, RootSignature>, shaders: &StageStore) -> Option<Entry<'a>> {
    let name: Vec<u16> = format!("psobench-{index}\0").encode_utf16().collect();
    match record {
        Record::Graphics(g) => {
            let root = roots.get(&g.root)?;
            let vs = opt_stage(shaders, &g.vs, ShaderStage::Vertex)?;
            let ps = opt_stage(shaders, &g.ps, ShaderStage::Pixel)?;
            let gs = opt_stage(shaders, &g.gs, ShaderStage::Geometry)?;
            let rect = if g.rect_list { Some(rect::geometry_stage(vs.as_deref()?, ps.as_deref()).ok()?) } else { None };
            let names = pre::semantic_names(&g.input_layout)?;
            Some(Entry { kind: Kind::Graphics, root, shape: Shape::Graphics { g, vs, ps, gs, rect, names }, name })
        }
        Record::Mesh(m) => {
            let root = roots.get(&m.root)?;
            let ms = stage(shaders, &m.ms, ShaderStage::Mesh)?;
            let ps = opt_stage(shaders, &m.ps, ShaderStage::Pixel)?;
            Some(Entry { kind: Kind::Mesh, root, shape: Shape::Mesh { m, ms, ps }, name })
        }
        Record::Compute(c) => {
            let root = roots.get(&c.root)?;
            let cs = stage(shaders, &c.cs, ShaderStage::Compute)?;
            Some(Entry { kind: Kind::Compute, root, shape: Shape::Compute { c, cs }, name })
        }
        Record::Root(_) => None,
    }
}

fn roots_of(device: &ID3D12Device, records: &[Record]) -> HashMap<u128, RootSignature> {
    records
        .iter()
        .filter_map(|r| match r {
            Record::Root(root) => RootSignature::create(device, &RootSignaturePlan { blob: &root.blob, console_pointer: None, node_mask: root.node_mask })
                .ok()
                .map(|made| (root.key, made)),
            _ => None,
        })
        .collect()
}

// ---- one create -----------------------------------------------------------

/// The library the bench loads from; the runtime's library is thread-safe
/// for loads and stores of distinct names.
struct Lib(ID3D12PipelineLibrary1);
// SAFETY: ID3D12PipelineLibrary is free-threaded (D3D12 documents concurrent
// use; only concurrent loads of one name need the caller's order, and every
// bench thread uses distinct names).
unsafe impl Sync for Lib {}
// SAFETY: as above.
unsafe impl Send for Lib {}

type Made = windows::core::Result<ID3D12PipelineState>;

impl Entry<'_> {
    /// Creates (`lib` none) or loads from `lib` this pipeline; the time of
    /// the driver call alone (the description is rebuilt before the clock).
    fn make(&self, dev: &Dev, lib: Option<&Lib>) -> (Made, Duration) {
        let name = PCWSTR(self.name.as_ptr());
        match &self.shape {
            Shape::Graphics { g, vs, ps, gs, rect, names } => {
                let elements = pre::input_elements(&g.input_layout, names);
                let gs = rect.as_deref().or(gs.as_deref());
                let desc = pre::graphics_desc(self.root, [vs.as_deref(), ps.as_deref(), gs], &elements, g);
                if g.bounds {
                    let mut s = bounds::stream(&desc);
                    let sd = D3D12_PIPELINE_STATE_STREAM_DESC {
                        SizeInBytes: bounds::STREAM_BYTES,
                        pPipelineStateSubobjectStream: std::ptr::from_mut(&mut s).cast(),
                    };
                    return stream(dev, lib, name, &sd);
                }
                let begun = Instant::now();
                // SAFETY: the description and everything it points at outlive the call.
                let made = unsafe {
                    match lib {
                        Some(l) => l.0.LoadGraphicsPipeline(name, &desc),
                        None => dev.device.CreateGraphicsPipelineState(&desc),
                    }
                };
                (made, begun.elapsed())
            }
            Shape::Mesh { m, ms, ps } => {
                let mut s = mesh_stream::stream(self.root.raw(), ms, ps.as_deref(), &m.state);
                let sd = mesh_stream::desc(&mut s);
                stream(dev, lib, name, &sd)
            }
            Shape::Compute { c, cs } => {
                let desc = pre::compute_desc(self.root, cs, c);
                let begun = Instant::now();
                // SAFETY: as the graphics arm.
                let made = unsafe {
                    match lib {
                        Some(l) => l.0.LoadComputePipeline(name, &desc),
                        None => dev.device.CreateComputePipelineState(&desc),
                    }
                };
                (made, begun.elapsed())
            }
        }
    }
}

fn stream(dev: &Dev, lib: Option<&Lib>, name: PCWSTR, sd: &D3D12_PIPELINE_STATE_STREAM_DESC) -> (Made, Duration) {
    let begun = Instant::now();
    // SAFETY: the stream and everything it points at outlive the call.
    let made = unsafe {
        match lib {
            Some(l) => l.0.LoadPipeline(name, sd),
            None => dev.device2.CreatePipelineState(sd),
        }
    };
    (made, begun.elapsed())
}

// ---- statistics -----------------------------------------------------------

/// (private, working set) bytes of this process.
fn memory() -> (i64, i64) {
    let mut c = PROCESS_MEMORY_COUNTERS_EX { cb: std::mem::size_of::<PROCESS_MEMORY_COUNTERS_EX>() as u32, ..Default::default() };
    // SAFETY: pseudo handle of this process; `c` is live and of the size passed.
    unsafe { GetProcessMemoryInfo(GetCurrentProcess(), (&mut c as *mut PROCESS_MEMORY_COUNTERS_EX).cast::<PROCESS_MEMORY_COUNTERS>(), c.cb) }
        .expect("GetProcessMemoryInfo");
    (c.PrivateUsage as i64, c.WorkingSetSize as i64)
}

/// (local, non-local) video memory this process uses on `dev`'s adapter
/// (`QueryVideoMemoryInfo` `CurrentUsage`, node 0).
fn vram(dev: &Dev) -> (i64, i64) {
    let read = |group: DXGI_MEMORY_SEGMENT_GROUP| {
        let mut info = DXGI_QUERY_VIDEO_MEMORY_INFO::default();
        // SAFETY: live adapter; `info` is a live local.
        unsafe { dev.adapter.QueryVideoMemoryInfo(0, group, &mut info) }.expect("QueryVideoMemoryInfo");
        info.CurrentUsage as i64
    };
    (read(DXGI_MEMORY_SEGMENT_GROUP_LOCAL), read(DXGI_MEMORY_SEGMENT_GROUP_NON_LOCAL))
}

/// One line of per-PSO video memory: held over `before`, and what stays after release.
fn vram_line(kind: Kind, before: (i64, i64), live: (i64, i64), after: Option<(i64, i64)>, n: f64) -> String {
    let kib = |b: i64| b as f64 / 1024.0;
    let mut line = format!(
        "  {:<8} VRAM: local {:+.1} KiB/pso, non-local {:+.1} KiB/pso (local {:+.1} MiB total)",
        kind.label(),
        kib(live.0 - before.0) / n,
        kib(live.1 - before.1) / n,
        (live.0 - before.0) as f64 / 1048576.0,
    );
    if let Some(after) = after {
        let _ = write!(line, "; after release local {:+.1} MiB, non-local {:+.1} MiB", (after.0 - before.0) as f64 / 1048576.0, (after.1 - before.1) as f64 / 1048576.0);
    }
    line
}

/// p50/p90/p99/max/mean/sum in ms, and how many calls took over 1 ms and 8 ms.
fn summary(times: &[Duration]) -> String {
    if times.is_empty() {
        return "n 0".into();
    }
    let mut ms: Vec<f64> = times.iter().map(|d| d.as_secs_f64() * 1e3).collect();
    ms.sort_by(f64::total_cmp);
    let at = |p: f64| ms[((p / 100.0) * (ms.len() - 1) as f64).round() as usize];
    let sum: f64 = ms.iter().sum();
    format!(
        "n {:>5}  p50 {:>8.3}  p90 {:>8.3}  p99 {:>8.3}  max {:>9.3}  mean {:>8.3}  sum {:>9.1} ms  >1ms {:>5}  >8ms {:>5}",
        ms.len(),
        at(50.0),
        at(90.0),
        at(99.0),
        ms[ms.len() - 1],
        sum / ms.len() as f64,
        sum,
        ms.iter().filter(|&&t| t > 1.0).count(),
        ms.iter().filter(|&&t| t > 8.0).count(),
    )
}

/// Per-call rows for `measure.tsv`.
struct Rows(String);

impl Rows {
    fn add(&mut self, pass: &str, kind: Kind, index: usize, d: Duration) {
        let _ = writeln!(self.0, "{pass}\t{}\t{index}\t{:.1}", kind.label(), d.as_secs_f64() * 1e6);
    }
}

/// Runs `work` over `entries` on `workers` threads; answers per-entry times
/// (same order as `entries`, `None` for a failed create) and the wall time.
/// Each PSO is dropped by `work` on its creating thread.
fn parallel(entries: &[Entry<'_>], workers: usize, work: impl Fn(&Entry<'_>) -> Option<Duration> + Sync) -> (Vec<Option<Duration>>, Duration) {
    let next = AtomicUsize::new(0);
    let times = Mutex::new(vec![None; entries.len()]);
    let begun = Instant::now();
    std::thread::scope(|scope| {
        for _ in 0..workers.max(1) {
            scope.spawn(|| loop {
                let index = next.fetch_add(1, Ordering::Relaxed);
                let Some(e) = entries.get(index) else { break };
                let t = work(e);
                times.lock().unwrap_or_else(PoisonError::into_inner)[index] = t;
            });
        }
    });
    (times.into_inner().unwrap_or_else(PoisonError::into_inner), begun.elapsed())
}

fn by_kind(entries: &[Entry<'_>], times: &[Option<Duration>]) -> HashMap<Kind, Vec<Duration>> {
    let mut out: HashMap<Kind, Vec<Duration>> = HashMap::new();
    for (e, t) in entries.iter().zip(times) {
        if let Some(t) = t {
            out.entry(e.kind).or_default().push(*t);
        }
    }
    out
}

struct Setup {
    dev: Dev,
    records: Vec<Record>,
    shaders: StageStore,
}

fn setup() -> Setup {
    let dev = device();
    let shaders = open_stage_copy();
    let records = read_list();
    Setup { dev, records, shaders }
}

// ---- 1: warm --------------------------------------------------------------

enginehook_contract::test_card::card_test! {
because "it times the card's driver, with the product caches; before pso_bench_2_measure";
fn pso_bench_1_warm() {
    copy_caches();
    let s = setup();
    let roots = roots_of(&s.dev.device, &s.records);
    let entries = sample(&s.records, &roots, &s.shaders);
    assert!(!entries.is_empty(), "empty sample");
    let workers = env_usize("PSOBENCH_WORKERS", 4);
    // SAFETY: an empty blob makes an empty library.
    let lib = Lib(unsafe { s.dev.device1.CreatePipelineLibrary(&[]) }.expect("library"));
    let failed = AtomicUsize::new(0);
    let (times, wall) = parallel(&entries, workers, |e| {
        let (made, t) = e.make(&s.dev, None);
        match made {
            Ok(pso) => {
                // SAFETY: a live PSO of this device; distinct name per entry.
                if unsafe { lib.0.StorePipeline(PCWSTR(e.name.as_ptr()), &pso) }.is_err() {
                    failed.fetch_add(1, Ordering::Relaxed);
                }
                Some(t)
            }
            Err(_) => {
                failed.fetch_add(1, Ordering::Relaxed);
                None
            }
        }
    });
    println!("warm: {} pipelines on {workers} workers in {:.1} s, {} failed", entries.len(), wall.as_secs_f64(), failed.load(Ordering::Relaxed));
    let kinds = by_kind(&entries, &times);
    for kind in KINDS {
        println!("  first create (this exe, {workers} workers) {:<8} {}", kind.label(), summary(kinds.get(&kind).map_or(&[][..], Vec::as_slice)));
    }
    // SAFETY: library of this device.
    let mut blob = vec![0u8; unsafe { lib.0.GetSerializedSize() }];
    // SAFETY: `blob` is the size the library asked for.
    unsafe { lib.0.Serialize(&mut blob) }.expect("serialize");
    std::fs::write(bench_dir().join("bench.psolib"), &blob).expect("bench.psolib");
    println!("library blob: {} KiB for {} pipelines ({} B each)", blob.len() / 1024, entries.len(), blob.len() / entries.len());
}
}

// ---- 2: measure -----------------------------------------------------------

enginehook_contract::test_card::card_test! {
because "it times the card's driver, after pso_bench_1_warm in another process";
fn pso_bench_2_measure() {
    let s = setup();
    let roots = roots_of(&s.dev.device, &s.records);
    let entries = sample(&s.records, &roots, &s.shaders);
    assert!(!entries.is_empty(), "empty sample");
    let blob = std::fs::read(bench_dir().join("bench.psolib")).expect("bench.psolib (run pso_bench_1_warm first)");
    let begun = Instant::now();
    // SAFETY: a blob the warm phase serialized on this adapter and driver.
    let lib = Lib(unsafe { s.dev.device1.CreatePipelineLibrary(&blob) }.expect("library from blob"));
    println!("library open: {} KiB in {:.2} ms", blob.len() / 1024, begun.elapsed().as_secs_f64() * 1e3);
    let mut rows = Rows("pass\tkind\tindex\tus\n".into());
    let kib = |b: i64| b as f64 / 1024.0;

    // Pass A: first touch in this process. Even entries created, odd loaded
    // from the library; RAM held and release cost per kind.
    println!("pass A: first create / first library load in a new process (driver disk cache warm)");
    for kind in KINDS {
        let mut created = Vec::new();
        let mut loaded = Vec::new();
        let mut misses = 0;
        let mut held = Vec::new();
        let before = memory();
        let vbefore = vram(&s.dev);
        for (i, e) in entries.iter().enumerate().filter(|(_, e)| e.kind == kind) {
            let use_lib = i % 2 == 1;
            let (made, t) = e.make(&s.dev, use_lib.then_some(&lib));
            match made {
                Ok(pso) => {
                    held.push(pso);
                    if use_lib {
                        loaded.push(t);
                        rows.add("A-load", kind, i, t);
                    } else {
                        created.push(t);
                        rows.add("A-create", kind, i, t);
                    }
                }
                Err(_) => misses += 1,
            }
        }
        let live = memory();
        let vlive = vram(&s.dev);
        let n = held.len().max(1) as f64;
        let mut releases = Vec::with_capacity(held.len());
        for pso in held.drain(..) {
            let begun = Instant::now();
            drop(pso);
            releases.push(begun.elapsed());
        }
        let after = memory();
        let vafter = vram(&s.dev);
        println!("  {:<8} create  {}", kind.label(), summary(&created));
        println!("  {:<8} lib     {}  (misses {misses})", kind.label(), summary(&loaded));
        println!("  {:<8} release {}", kind.label(), summary(&releases));
        println!(
            "  {:<8} RAM: private {:+.1} KiB/pso, working set {:+.1} KiB/pso; after release private {:+.1} MiB, ws {:+.1} MiB",
            kind.label(),
            kib(live.0 - before.0) / n,
            kib(live.1 - before.1) / n,
            (after.0 - before.0) as f64 / 1048576.0,
            (after.1 - before.1) as f64 / 1048576.0,
        );
        println!("{}", vram_line(kind, vbefore, vlive, Some(vafter), n));
    }

    // Pass B: the same process creates every entry again (in-process warm).
    println!("pass B: re-create in the same process after release");
    for kind in KINDS {
        let mut times = Vec::new();
        let mut held = Vec::new();
        let before = memory();
        let vbefore = vram(&s.dev);
        for (i, e) in entries.iter().enumerate().filter(|(_, e)| e.kind == kind) {
            if let (Ok(pso), t) = e.make(&s.dev, None) {
                held.push(pso);
                times.push(t);
                rows.add("B-create", kind, i, t);
            }
        }
        let live = memory();
        let vlive = vram(&s.dev);
        let n = held.len().max(1) as f64;
        drop(held);
        let vafter = vram(&s.dev);
        println!("  {:<8} create  {}", kind.label(), summary(&times));
        println!("  {:<8} RAM: private {:+.1} KiB/pso, working set {:+.1} KiB/pso", kind.label(), kib(live.0 - before.0) / n, kib(live.1 - before.1) / n);
        println!("{}", vram_line(kind, vbefore, vlive, Some(vafter), n));
    }

    // Pass C: every entry from the library in the same process.
    println!("pass C: library load in the same process");
    for kind in KINDS {
        let mut times = Vec::new();
        let mut misses = 0;
        for (i, e) in entries.iter().enumerate().filter(|(_, e)| e.kind == kind) {
            match e.make(&s.dev, Some(&lib)) {
                (Ok(_pso), t) => {
                    times.push(t);
                    rows.add("C-load", kind, i, t);
                }
                (Err(_), _) => misses += 1,
            }
        }
        println!("  {:<8} lib     {}  (misses {misses})", kind.label(), summary(&times));
    }

    // Pass D: async-worker throughput, creates on several threads at once.
    let workers = env_usize("PSOBENCH_WORKERS", 4);
    let (times, wall) = parallel(&entries, workers, |e| match e.make(&s.dev, None) {
        (Ok(_pso), t) => Some(t),
        (Err(_), _) => None,
    });
    let done = times.iter().filter(|t| t.is_some()).count();
    println!(
        "pass D: {done} creates on {workers} workers in {:.1} ms ({:.0} PSO/s)",
        wall.as_secs_f64() * 1e3,
        done as f64 / wall.as_secs_f64().max(1e-9)
    );
    let kinds = by_kind(&entries, &times);
    for kind in KINDS {
        let t = kinds.get(&kind).map_or(&[][..], Vec::as_slice);
        for (i, d) in t.iter().enumerate() {
            rows.add("D-create", kind, i, *d);
        }
        println!("  {:<8} create  {}", kind.label(), summary(t));
    }
    std::fs::write(bench_dir().join("measure.tsv"), rows.0).expect("measure.tsv");
}
}

#[test]
fn spaced_picks_are_even_and_bounded() {
    assert_eq!(spaced(10, 5), vec![0, 2, 4, 6, 8]);
    assert_eq!(spaced(3, 5), vec![0, 1, 2]);
    assert!(spaced(74_000, 2400).windows(2).all(|w| w[0] < w[1]));
}

#[test]
fn summary_reports_percentiles() {
    let times: Vec<Duration> = (1..=100).map(Duration::from_millis).collect();
    let s = summary(&times);
    assert!(s.contains("p50   51.000") || s.contains("p50   50.000"), "{s}");
    assert!(s.contains("max   100.000"), "{s}");
    assert_eq!(summary(&[]), "n 0");
}
