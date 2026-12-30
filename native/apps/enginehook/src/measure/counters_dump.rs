//! Counter dump of the measuring build (`--features telemetry`): the totals of
//! every reachable EngineHook counter, written to `counters.tsv` next to the
//! run's other files when the title exits, when a strict stop panics and
//! every [`on::PERIOD`] while it runs (a capped or killed run never exits
//! cleanly), plus one frame-window report file. Off the frame path: it runs once at the end
//! and the reporter thread formats the windows. Counters measure; they prove
//! nothing about a seam being native.

use std::path::Path;

/// Starts the crash log (`crashes_log`, whose entries name the `run`) and, in a telemetry build, the counter
/// dump beside it. Call before the title runs.
pub fn start(crashes_log: &Path, run: &'static str) {
    enginehook_loader::log_crashes_to(crashes_log.to_path_buf(), run);
    #[cfg(feature = "telemetry")]
    on::start(crashes_log.parent().unwrap_or(crashes_log));
}

/// The title's main thread ended with `code`: dump the counters and say so.
/// Also ends the host's timer-resolution request (`boot::teardown`).
pub fn finish(code: impl std::fmt::Display) {
    #[cfg(windows)]
    enginehook_adapter::boot::teardown();
    #[cfg(windows)]
    crate::mods::at_end();
    flush_stores();
    #[cfg(feature = "telemetry")]
    on::dump();
    println!("title exited with {code}");
}

/// The host ends the title (window closed, relaunch, title `ExitProcess`):
/// the same end-of-title work as [`finish`], without a main-thread code.
/// Registered with `enginehook_hle::modules::lifecycle::before_end`.
pub fn ended() {
    #[cfg(windows)]
    enginehook_adapter::boot::teardown();
    #[cfg(windows)]
    crate::mods::at_end();
    flush_stores();
    #[cfg(feature = "telemetry")]
    on::dump();
}

/// Only the measurements of [`ended`], for an end that leaves little time.
#[cfg(feature = "camera-bench")]
pub fn measurements() {
    #[cfg(feature = "telemetry")]
    on::dump();
}

/// The events counted so far under `name`; `None` for a name no list has,
/// which is a mistake of the caller's and never a count of 0.
#[cfg(feature = "telemetry")]
pub fn events(name: &str) -> Option<u64> {
    on::events(name)
}

/// Writes what the caches still hold behind their writers: on both ends of
/// the title the process is ended without running the statics' destructors.
fn flush_stores() {
    let report = enginehook_contract::sink::flush_stores(enginehook_contract::sink::END_FLUSH_BUDGET);
    if report.busy || report.stores.iter().any(|(_, did)| *did != enginehook_contract::sink::Flushed::Done) {
        tracing::warn!(stores = %report, "a cache was not flushed at the end of the title");
    }
}

#[cfg(feature = "telemetry")]
mod on {
    use std::io::Write;
    use std::path::{Path, PathBuf};
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::{Mutex, OnceLock};

    use enginehook_telemetry::Counter;

    static OUT: OnceLock<PathBuf> = OnceLock::new();
    static WRITING: Mutex<()> = Mutex::new(());
    /// When the counters started, on both clocks.
    static BEGAN: OnceLock<(std::time::Instant, u64)> = OnceLock::new();
    /// One dump per trigger: several threads can panic at once (every strict
    /// stop panics) and the exit path follows; each trigger writes only once.
    static AT_PANIC: AtomicBool = AtomicBool::new(false);
    static AT_EXIT: AtomicBool = AtomicBool::new(false);
    /// The running totals are rewritten this often, so a run that is killed
    /// keeps its counters up to the last period.
    pub(super) const PERIOD: std::time::Duration = std::time::Duration::from_secs(10);

    /// Every list the product's crates declare: `no_declared_list_is_missing`
    /// reads the sources and names one that is not here.
    fn all() -> Vec<&'static Counter> {
        let lists: &[&[&'static Counter]] = &[
            enginehook_adapter::buffer::COUNTERS,
            enginehook_adapter::buffer::cpu_write::COUNTERS,
            enginehook_adapter::buffer::cpu_copy::COUNTERS,
            enginehook_adapter::buffer::first_word::COUNTERS,
            enginehook_adapter::map_instances::COUNTERS,
            enginehook_adapter::texture::lock::COUNTERS,
            enginehook_d3d12::resource::cpu_write::COUNTERS,
            enginehook_d3d12::texture::cpu::COUNTERS,
            enginehook_d3d12::texture::COUNTERS,
            enginehook_adapter::cpu_heaps::COUNTERS,
            enginehook_adapter::descriptors::COUNTERS,
            enginehook_adapter::dstorage::COUNTERS,
            enginehook_adapter::dstorage::title::COUNTERS,
            enginehook_adapter::dstorage::textures::COUNTERS,
            enginehook_adapter::dstorage::texture_store::stored::COUNTERS,
            enginehook_adapter::dstorage::title::reread::COUNTERS,
            enginehook_adapter::dstorage::textures::ahead::COUNTERS,
            enginehook_adapter::dstorage::textures::given_up::COUNTERS,
            enginehook_adapter::dstorage::title::trace::COUNTERS,
            enginehook_adapter::device::COUNTERS,
            enginehook_adapter::device::fence_wait::COUNTERS,
            enginehook_adapter::device::update::COUNTERS,
            enginehook_adapter::device::frame::COUNTERS,
            enginehook_adapter::device::collector::COUNTERS,
            enginehook_adapter::frame_begin::COUNTERS,
            enginehook_adapter::no_pool::COUNTERS,
            enginehook_adapter::pacing::COUNTERS,
            enginehook_adapter::root_srv::COUNTERS,
            enginehook_adapter::indirect_mesh::COUNTERS,
            enginehook_adapter::texture::COUNTERS,
            enginehook_adapter::texture::plane::COUNTERS,
            enginehook_adapter::texture::photo::COUNTERS,
            enginehook_adapter::texture::linear_image::COUNTERS,
            enginehook_adapter::texture::plane_gate::COUNTERS,
            enginehook_adapter::streamed_chunks::COUNTERS,
            enginehook_adapter::streamed_chunks::what_if::COUNTERS,
            enginehook_adapter::cpu_alloc_sites::COUNTERS,
            enginehook_adapter::cpu_alloc_sites::arena_buffer::COUNTERS,
            enginehook_adapter::cpu_alloc_sites::audio::COUNTERS,
            enginehook_adapter::cpu_alloc_sites::fxdb::COUNTERS,
            enginehook_adapter::cpu_alloc_sites::scratch::COUNTERS,
            enginehook_d3d12::console::list::COUNTERS,
            enginehook_d3d12::console::list::shading_rate::COUNTERS,
            enginehook_d3d12::console::list::mesh_limit::COUNTERS,
            enginehook_d3d12::console::list::depth_copy::COUNTERS,
            enginehook_d3d12::resource::UPLOAD_ORDER_COUNTERS,
            enginehook_adapter::title_controls::COUNTERS,
            enginehook_adapter::title_counts::geometry_reads::COUNTERS,
            enginehook_d3d12::console::labels::COUNTERS,
            enginehook_d3d12::console::allocator_data::COUNTERS,
            enginehook_d3d12::console::queue::CLOCK_COUNTERS,
            enginehook_d3d12::console::queue::AHEAD_COUNTERS,
            enginehook_d3d12::console::fence::COUNTERS,
            enginehook_hle::modules::apu::COUNTERS,
            enginehook_hle::modules::audio::COUNTERS,
            enginehook_hle::modules::dsp::COUNTERS,
            enginehook_hle::modules::files::COUNTERS,
            enginehook_hle::modules::gameinput::COUNTERS,
            enginehook_d3d12::storage::COUNTERS,
            enginehook_d3d12::machine::memory::os_memory::COUNTERS,
            enginehook_d3d12::workers::COUNTERS,
            enginehook_d3d12::descriptor::fill::COUNTERS,
            enginehook_d3d12::descriptor::node_view::COUNTERS,
            enginehook_d3d12::descriptor::node_uav::COUNTERS,
            enginehook_d3d12::descriptor::view::COUNTERS,
            enginehook_d3d12::descriptor::write::COUNTERS,
            enginehook_d3d12::descriptor::view_word::COUNTERS,
            enginehook_d3d12::present::lane::COUNTERS,
            enginehook_d3d12::pipeline::BOOK_COUNTERS,
            enginehook_d3d12::pipeline::COMPILE_COUNTERS,
            enginehook_d3d12::pipeline::MESH_MEMO_COUNTERS,
            enginehook_d3d12::pipeline::LIMITED_COUNTERS,
            enginehook_d3d12::pipeline::STAGE_ID_COUNTERS,
            enginehook_d3d12::pipeline::PRECOMPILE_COUNTERS,
            enginehook_d3d12::pipeline::PRECREATE_COUNTERS,
            enginehook_d3d12::pipeline::STAGE_COUNTERS,
            enginehook_d3d12::pipeline::STAGE_STORE_COUNTERS,
            enginehook_d3d12::pipeline::REPLACE_COUNTERS,
            enginehook_d3d12::pipeline::MASKED_COUNTERS,
            enginehook_d3d12::pipeline::MASKED_JOB_COUNTERS,
            enginehook_d3d12::pipeline::SCHEDULER_COUNTERS,
            enginehook_d3d12::pipeline::VARIANT_COUNTERS,
            enginehook_d3d12::pipeline::INTERFACE_COUNTERS,
            enginehook_d3d12::pipeline::OBJECT_COUNTERS,
            enginehook_d3d12::pipeline::measure::first_use::COUNTERS,
            enginehook_d3d12::console::device::PSO_CREATE_COUNTERS,
            enginehook_d3d12::resource::alloc::COUNTERS,
            enginehook_d3d12::resource::backend::COUNTERS,
            enginehook_d3d12::resource::buffer_view::COUNTERS,
            enginehook_d3d12::resource::buffer_copy::COUNTERS,
            enginehook_d3d12::resource::buffer_readback::COUNTERS,
            enginehook_d3d12::texture::gpu_detile::COUNTERS,
            enginehook_d3d12::resource::recycle::COUNTERS,
            enginehook_d3d12::resource::release::COUNTERS,
            enginehook_d3d12::resource::stage::COUNTERS,
            enginehook_d3d12::resource::upload::COUNTERS,
            enginehook_d3d12::resource::upload_queues::COUNTERS,
            enginehook_d3d12::resource::upload::LOOK_COUNTERS,
            enginehook_d3d12::resource::upload_queues::RIDE_COUNTERS,
            enginehook_d3d12::residency::RESERVE_COUNTERS,
            enginehook_d3d12::texture::companion::COUNTERS,
            enginehook_d3d12::texture::clear::COUNTERS,
            enginehook_d3d12::queue::COUNTERS,
            enginehook_d3d12::fence::COUNTERS,
            enginehook_d3d12::measure::gpu_time::COUNTERS,
            enginehook_adapter::xdxr::COUNTERS,
            enginehook_adapter::xdxr::rehydrate_dest::COUNTERS,
            enginehook_adapter::xdxr::hit_positions::COUNTERS,
            enginehook_adapter::bvh_memory::COUNTERS,
            enginehook_adapter::packed_bvh::COUNTERS,
            enginehook_core::resources::BOOK_COUNTERS,
            enginehook_core::resources::RETAINED_COUNTERS,
            enginehook_core::resources::GIVEN_UP_COUNTERS,
            enginehook_adapter::descriptors::constants::COUNTERS,
            enginehook_adapter::descriptors::regions::COUNTERS,
            enginehook_adapter::device::display_mode::COUNTERS,
            enginehook_adapter::device::keys::COUNTERS,
            enginehook_adapter::device::labels::COUNTERS,
            enginehook_adapter::device::marker::COUNTERS,
            enginehook_adapter::device::timestamps::COUNTERS,
            enginehook_adapter::dstorage::piece_store::pieces::COUNTERS,
            enginehook_adapter::dstorage::piece_store::gpu::COUNTERS,
            enginehook_adapter::file_handles::COUNTERS,
            enginehook_adapter::mod_files::COUNTERS,
            enginehook_adapter::job_wake::COUNTERS,
            enginehook_adapter::early_submit::COUNTERS,
            enginehook_adapter::recorder_priority::COUNTERS,
            #[cfg(windows)]
            enginehook_adapter::record_phases::COUNTERS,
            #[cfg(windows)]
            enginehook_adapter::first_list::COUNTERS,
            #[cfg(windows)]
            enginehook_adapter::rt_gather::COUNTERS,
            #[cfg(all(windows, target_arch = "x86_64"))]
            enginehook_adapter::occlusion_raster::COUNTERS,
            enginehook_adapter::wide_clear::COUNTERS,
            enginehook_adapter::pipeline_jobs::COUNTERS,
            enginehook_adapter::pipeline_deferred::COUNTERS,
            enginehook_telemetry::creates::COUNTERS,
            enginehook_telemetry::zeroed::COUNTERS,
            enginehook_adapter::fsr4::COUNTERS,
            enginehook_adapter::loading_screens::COUNTERS,
            enginehook_adapter::interface_requests::COUNTERS,
            enginehook_d3d12::antilag::COUNTERS,
            enginehook_adapter::output_size::COUNTERS,
            enginehook_adapter::upscaler::COUNTERS,
            enginehook_adapter::pipeline_order::COUNTERS,
            enginehook_adapter::profile_override::COUNTERS,
            enginehook_adapter::texture::latest::COUNTERS,
            enginehook_adapter::texture::producer::COUNTERS,
            enginehook_adapter::texture::slot_clear::COUNTERS,
            enginehook_adapter::texture::slot_readback::COUNTERS,
            enginehook_adapter::texture::staged::COUNTERS,
            enginehook_adapter::title_settings::COUNTERS,
            enginehook_adapter::xdxr::arena_geometry::COUNTERS,
            enginehook_adapter::xdxr::static_indices::COUNTERS,
            enginehook_d3d12::console::native_allocators::COUNTERS,
            enginehook_d3d12::console::list::quad_mask::COUNTERS,
            enginehook_d3d12::descriptor::immediate::COUNTERS,
            enginehook_d3d12::descriptor::sampler::COUNTERS,
            enginehook_d3d12::present::pacer::COUNTERS,
            enginehook_d3d12::texture::readback::COUNTERS,
            enginehook_d3d12::texture::residency::COUNTERS,
            enginehook_d3d12::console::device::SLOT_COUNTERS,
            enginehook_d3d12::console::device::FRAME_COUNTERS,
            enginehook_d3d12::console::device::LAYOUT_COUNTERS,
            enginehook_d3d12::console::list::CUT_COUNTERS,
            enginehook_d3d12::console::list::HANDED_COUNTERS,
            enginehook_d3d12::console::list::UNSET_ARGS_COUNTERS,
            enginehook_d3d12::resource::UPLOAD_ALLOCATOR_COUNTERS,
            enginehook_d3d12::resource::UPLOAD_LANE_COUNTERS,
            enginehook_cache::COUNTERS,
            enginehook_cache::MERGE_COUNTERS,
            enginehook_cache::SEALED_COUNTERS,
            enginehook_cache::STORE_COUNTERS,
            enginehook_cache::WRITER_COUNTERS,
            enginehook_cache::pipeline_logs::COUNTERS,
            enginehook_cache::set_store::COUNTERS,
            #[cfg(feature = "chunk-probe")]
            enginehook_adapter::streamed_chunks::PROBE_COUNTERS,
            #[cfg(feature = "diagnostics")]
            enginehook_d3d12::texture::readback::trace::COUNTERS,
        ];
        lists.iter().flat_map(|list| list.iter().copied()).chain(enginehook_adapter::content_source::counters()).collect()
    }

    /// Registers the counters, starts the 60-frame window reporter into
    /// `dir/frames.tsv` and the per-frame writer into `dir/frame-times.tsv`,
    /// and chains the dump into the panic hook (a strict stop
    /// panics). Call after the crash log took the hook, before the title runs.
    pub(super) fn start(dir: &Path) {
        let _ = BEGAN.set((std::time::Instant::now(), enginehook_telemetry::stamp()));
        let counters = all();
        enginehook_telemetry::register(&counters);
        match enginehook_telemetry::FileSink::create(&dir.join("frames.tsv")) {
            Ok(sink) => enginehook_telemetry::start(60, Box::new(sink)),
            Err(error) => eprintln!("telemetry: frames.tsv not created: {error}"),
        }
        if let Err(error) = enginehook_telemetry::frame_times::start(&dir.join("frame-times.tsv")) {
            eprintln!("telemetry: frame-times.tsv not created: {error}");
        }
        enginehook_telemetry::ab::set_dir(dir);
        enginehook_telemetry::perf::start(perf_fields(), |line| {
            enginehook_contract::elog!(perf, info, "{line}");
        });
        crate::measure::lock_report::start(dir);
        crate::measure::frame_cpu_report::start(dir);
        #[cfg(windows)]
        crate::measure::thread_profile::start(dir);
        #[cfg(windows)]
        enginehook_telemetry::stall::start(&dir.join("stalls.tsv"), title_place, |line| {
            enginehook_contract::elog!(perf, info, "{line}");
        });
        #[cfg(windows)]
        {
            enginehook_telemetry::hitch::set_video_memory(enginehook_d3d12::residency::watched_local);
            let emit = |line: &str| enginehook_contract::elog!(perf, info, "{line}");
            if let Err(error) = enginehook_telemetry::hitch::start(dir, title_place, emit) {
                eprintln!("telemetry: hitch report not started: {error}");
            }
        }
        enginehook_d3d12::measure::gpu_time::set_programs_file(dir.join("gpu-programs.tsv"));
        enginehook_d3d12::measure::gpu_time::set_passes_file(dir.join("gpu-passes.tsv"));
        enginehook_d3d12::measure::gpu_time::set_lists_file(dir.join("gpu-lists.tsv"));
        enginehook_d3d12::measure::gpu_time::set_timeline_files(dir);
        enginehook_d3d12::measure::gpu_time::set_cull_file(dir.join("gpu-cull.tsv"));
        enginehook_d3d12::measure::gpu_time::set_mesh_file(dir.join("gpu-mesh.tsv"));
        enginehook_d3d12::measure::gpu_time::set_work_files(dir);
        #[cfg(windows)]
        enginehook_d3d12::present::screen_watch::set_file(dir.join("screen.tsv"));
        enginehook_adapter::descriptors::arena_census::start(dir.join("arena-census.tsv"));
        enginehook_d3d12::descriptor::shared_census::start(dir.join("shared-tables.tsv"));
        if let Err(error) = enginehook_telemetry::reload::start(&dir.join("reload-trace.bin"), reload_room) {
            eprintln!("telemetry: reload-trace.bin not started: {error}");
        }
        enginehook_d3d12::machine::memory::memory_detail::set_file(dir.join("mem-detail.tsv"));
        enginehook_d3d12::machine::memory::target_log::set_file(dir.join("mem-targets.tsv"));
        enginehook_d3d12::machine::memory::target_use::set_file(dir.join("target-uses.tsv"));
        enginehook_adapter::title_counts::budgets::start(dir.join("title-budgets.tsv"));
        #[cfg(windows)]
        enginehook_adapter::record_phases::start(dir.join("record-phases.tsv"));
        #[cfg(windows)]
        enginehook_adapter::first_list::start(dir.join("first-list-inputs.tsv"));
        #[cfg(windows)]
        enginehook_adapter::rt_gather::start(dir.join("rt-gather.tsv"));
        enginehook_d3d12::pipeline::measure::first_use::start(dir);
        if cfg!(feature = "telemetry-memory") {
            enginehook_d3d12::resource::alloc::trace::set_file(&dir.join("alloc-trace.bin"));
        }
        let _ = OUT.set(dir.join("counters.tsv"));
        println!(
            "telemetry      counters {} profile={}",
            dir.join("counters.tsv").display(),
            env!("ENGINEHOOK_BUILD")
        );
        enginehook_contract::elog!(perf, info, "build profile={}", env!("ENGINEHOOK_BUILD"));
        let periodic = std::thread::Builder::new().name("telemetry-counters".into()).spawn(|| loop {
            std::thread::sleep(PERIOD);
            if AT_EXIT.load(Ordering::Acquire) {
                return;
            }
            write_totals();
        });
        if let Err(error) = periodic {
            eprintln!("telemetry: periodic counter dump not started: {error}");
        }
        let previous = std::panic::take_hook();
        // Totals first: the previous hook (crash log) may end the process
        // (fail-fast on a strict stop) and never return.
        std::panic::set_hook(Box::new(move |info| {
            dump_once(&AT_PANIC);
            previous(info);
        }));
    }

    /// The card's budget and use, the limit and use the title is told, and
    /// the title's budget and use for people's textures.
    fn reload_room() -> Option<[u64; 6]> {
        let [used, budget] = enginehook_d3d12::residency::watched_local()?;
        let gauge = &enginehook_core::budget::GAUGE;
        let [people, worn] = enginehook_adapter::title_counts::sets_budget();
        Some([budget, used, gauge.budget(), gauge.title_used(), people, worn])
    }

    /// A title address as the stall watchdog names it: `title+0x<rva>
    /// va=0x<va>`, the form of every other report.
    #[cfg(windows)]
    fn title_place(address: usize) -> Option<String> {
        enginehook_seam::stack::title_rva(address).map(|(rva, va)| format!("title+{rva:#x} va={va:#x}"))
    }

    /// The per-second `[perf]` line: the frame phases, then these rates.
    fn perf_fields() -> Vec<enginehook_telemetry::perf::Field> {
        use enginehook_adapter::device::fence_wait::FENCE_WAITS;
        use enginehook_d3d12::console::list::{
            BARRIERS, BINDS, DISPATCHES, DRAWS, DRAWS_INDEXED, EXECUTE_INDIRECTS, PIPELINE_REPEATS, ROOT_SIGNATURE_REPEATS,
            TABLE_REBINDS,
        };
        use enginehook_adapter::xdxr;
        use enginehook_d3d12::measure::gpu_time;
        use enginehook_d3d12::queue::SUBMITS;
        use enginehook_d3d12::resource::upload::UPLOAD_BYTES;
        use enginehook_telemetry::perf::{Field, Show};
        // The hot-path counts exist only in the full tier (`telemetry-full`);
        // the partial line leaves them out rather than show zeros.
        let hot = enginehook_telemetry::full().then(|| {
            [
                Field { label: "binds", counters: vec![&BINDS], show: Show::Sampled },
                // Binds naming what the list already holds (the host call is
                // still made): the same pipeline, the same root signature, a
                // promoted view table with the same handle. Measures only.
                Field { label: "pso-repeats", counters: vec![&PIPELINE_REPEATS], show: Show::Events },
                Field { label: "rootsig-repeats", counters: vec![&ROOT_SIGNATURE_REPEATS], show: Show::Events },
                Field { label: "table-rebinds", counters: vec![&TABLE_REBINDS], show: Show::Events },
                Field { label: "draws", counters: vec![&DRAWS, &DRAWS_INDEXED, &EXECUTE_INDIRECTS], show: Show::Events },
                Field { label: "dispatches", counters: vec![&DISPATCHES], show: Show::Events },
            ]
        });
        hot.into_iter().flatten().chain([
            Field { label: "barriers", counters: vec![&BARRIERS], show: Show::Events },
            Field { label: "executes/lists", counters: vec![&SUBMITS], show: Show::Units },
            Field { label: "uploads", counters: vec![&UPLOAD_BYTES], show: Show::Bytes },
            Field { label: "fence-waits", counters: vec![&FENCE_WAITS], show: Show::Timed },
            // GPU busy time per queue kind (timed executes / GPU ms in the
            // second; compute sums the four queues) and inside the injected
            // acceleration work (`enginehook_d3d12::measure::gpu_time`).
            Field { label: "gpu-direct", counters: vec![&gpu_time::GPU_DIRECT], show: Show::Nanos },
            Field { label: "gpu-compute", counters: vec![&gpu_time::GPU_COMPUTE], show: Show::Nanos },
            Field {
                label: "gpu-accel",
                counters: vec![&gpu_time::GPU_ACCEL_DECODE, &gpu_time::GPU_ACCEL_BLAS, &gpu_time::GPU_ACCEL_REFIT, &gpu_time::GPU_ACCEL_TLAS, &gpu_time::GPU_ACCEL_REHYDRATE],
                show: Show::Nanos,
            },
            Field { label: "gpu-untimed", counters: vec![&gpu_time::GPU_UNTIMED], show: Show::Events },
            Field { label: "blas", counters: vec![&xdxr::BLAS_BUILDS], show: Show::Bytes },
            Field { label: "blas-updates", counters: vec![&xdxr::BLAS_UPDATES], show: Show::Bytes },
            Field { label: "blas-rehydrate", counters: vec![&xdxr::REHYDRATE_BLAS], show: Show::Bytes },
        ])
        .collect()
    }

    pub(super) fn events(name: &str) -> Option<u64> {
        all().into_iter().find(|c| c.name() == name).map(|c| c.totals().events)
    }

    /// Writes the totals at the title's exit, once.
    pub(super) fn dump() {
        #[cfg(windows)]
        crate::measure::thread_profile::stop();
        #[cfg(windows)]
        enginehook_telemetry::stall::stop();
        dump_once(&AT_EXIT);
    }

    fn dump_once(flag: &AtomicBool) {
        if !flag.swap(true, Ordering::AcqRel) {
            write_totals();
            enginehook_d3d12::pipeline::measure::first_use::flush();
        }
    }

    /// Writes the totals since start, one counter per line, sorted by name.
    /// Formatting happens here and nowhere on the frame path.
    fn write_totals() {
        let Some(path) = OUT.get() else { return };
        let _guard = WRITING
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let mut rows: Vec<_> = all().into_iter().map(|c| (c.name(), c.totals())).collect();
        if let Some((at, ticks)) = BEGAN.get() {
            // What the `ticks` column is worth: this many in `units` ns.
            let ns = at.elapsed().as_nanos() as u64;
            let ticks = enginehook_telemetry::stamp().saturating_sub(*ticks);
            rows.push(("telemetry/clock", enginehook_telemetry::Totals { events: 1, units: ns, ticks, slow: 0 }));
        }
        rows.sort_by_key(|row| row.0);
        // Written beside and renamed over: a kill mid-write leaves the last
        // complete dump, never a truncated one.
        let staging = path.with_extension("tsv.part");
        let Ok(mut file) = std::fs::File::create(&staging) else {
            return;
        };
        let written = file.write_all(render(&rows).as_bytes()).and_then(|()| file.flush());
        drop(file);
        if written.is_ok() {
            let _ = std::fs::rename(&staging, path);
        }
    }

    fn render(rows: &[(&str, enginehook_telemetry::Totals)]) -> String {
        let mut out = String::from("counter\tevents\tunits\tticks\n");
        for (name, t) in rows {
            out.push_str(&format!("{name}\t{}\t{}\t{}\n", t.events, t.units, t.ticks));
        }
        out
    }

    #[cfg(test)]
    mod tests {
        use super::*;
        use enginehook_telemetry::Totals;

        #[test]
        fn render_is_tab_separated_with_a_header() {
            let rows = [("a/b", Totals { events: 3, units: 9, ticks: 7, slow: 0 })];
            assert_eq!(render(&rows), "counter\tevents\tunits\tticks\na/b\t3\t9\t7\n");
        }

        #[test]
        fn each_trigger_dumps_once_even_from_many_threads() {
            static FLAG: AtomicBool = AtomicBool::new(false);
            let wins: usize = (0..16)
                .map(|_| std::thread::spawn(|| !FLAG.swap(true, Ordering::AcqRel)))
                .collect::<Vec<_>>()
                .into_iter()
                .map(|t| t.join().unwrap() as usize)
                .sum();
            assert_eq!(wins, 1);
        }

        /// Declared but not in the dump, with the reason. A list that gets in
        /// has to leave this one.
        const NOT_DUMPED: [(&str, &str); 5] = [
            ("pipeline/precreate-unrecorded", "private to `pipeline::prepare::precreate`"),
            ("pipeline/rect-list-stage", "private to `pipeline`"),
            ("shader/translate-hit", "private to `emit`: the crate's files key the translated shaders"),
            ("chunk-probe/protected", "the chunk probe's build only"),
            ("texture/readback-write-layout-candidates", "the diagnostics build only"),
        ];

        /// Every `counters! { .. }` of the sources: its file and names. The
        /// telemetry crate's own are examples and tests.
        fn declared() -> Vec<(PathBuf, Vec<String>)> {
            let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
            let mut out = Vec::new();
            for folder in ["apps", "crates"] {
                for entry in walkdir::WalkDir::new(root.join(folder)).into_iter().filter_map(Result::ok) {
                    let own = entry.path().components().any(|c| c.as_os_str() == "enginehook-telemetry");
                    if own || entry.path().extension().is_none_or(|e| e != "rs") {
                        continue;
                    }
                    let text = std::fs::read_to_string(entry.path()).unwrap();
                    for body in text.split("counters! {").skip(1) {
                        // Names are the literals after `=`; comments are not read.
                        let body = body.split("\n}").next().unwrap_or(body);
                        let code = body.lines().map(|l| l.split("//").next().unwrap_or("")).take_while(|l| l.trim() != "}");
                        let names: Vec<_> = code.filter_map(|l| Some(l.split_once("= \"")?.1.split_once("\";")?.0.to_string())).collect();
                        if !names.is_empty() {
                            out.push((entry.path().to_path_buf(), names));
                        }
                    }
                }
            }
            out
        }

        #[test]
        fn no_declared_list_is_missing() {
            let dumped: std::collections::HashSet<_> = all().iter().map(|c| c.name()).collect();
            let declared = declared();
            assert!(declared.len() > 100, "only {} lists read from the sources", declared.len());
            let mut missing = Vec::new();
            for (file, names) in &declared {
                let absent: Vec<_> = names.iter().filter(|n| !dumped.contains(n.as_str())).collect();
                let excused = NOT_DUMPED.iter().any(|(first, _)| *first == names[0]);
                if !absent.is_empty() && !excused {
                    missing.push(format!("{}: {absent:?}", file.display()));
                }
            }
            assert!(missing.is_empty(), "declared but not in the dump:\n{}", missing.join("\n"));
            let diagnostic = cfg!(feature = "diagnostics") || cfg!(feature = "chunk-probe");
            let stale: Vec<_> = NOT_DUMPED.iter().filter(|(name, _)| dumped.contains(name)).collect();
            assert!(diagnostic || stale.is_empty(), "in the dump and still excused: {stale:?}");
        }

        #[test]
        fn the_registered_lists_have_unique_names() {
            let mut names: Vec<_> = all().iter().map(|c| c.name()).collect();
            let n = names.len();
            names.sort_unstable();
            names.dedup();
            assert_eq!(names.len(), n, "a counter name is declared twice");
        }
    }
}
