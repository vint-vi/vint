use std::path::Path;

use anyhow::{Context, Result};

use crate::{Console, RunArgs, Unimplemented};

pub fn run(args: &RunArgs) -> Result<()> {
    use std::sync::Arc;
    use vint_hle::{HleResolver, HostPolicy};
    use vint_loader::{BindReport, UnimplementedPolicy, WithTitleDlls};

    let exe = args.exe.as_path();
    let console = args.console;

    // A title that relaunched itself: the old process must be gone first.
    vint_hle::modules::lifecycle::wait_for_previous();
    let cfg = vint_core::Config::load()?;
    let original = std::fs::read(exe).with_context(|| format!("reading {}", exe.display()))?;
    let prepared = vint_loader::prepare(&original)?;
    let hash = prepared.original_hash.to_hex();
    let build = vint_game::identify(&hash);
    match build {
        Some(build) => println!("build          {} ({hash})", build.label),
        None => println!("build          unknown ({hash})"),
    }

    let images = cfg.cache_subdir("images")?;
    crate::open_shaders(&cfg)?;
    // DirectStorage's decoded results, beside the translations.
    vint_hle::modules::dstorage::use_cache(cfg.cache_subdir("dstorage")?);
    let image = vint_loader::load(&prepared, &images)?;
    // The title's watchdog is fed while a draw or dispatch waits for its
    // pipeline (`vint_gpu::pipeline`, "wait for every pipeline").
    if let Some(heartbeat) = vint_loader::watchdog_heartbeat(image.base(), &prepared.original_hash)
    {
        vint_hle::modules::d3d12x::feed_watchdog_at(heartbeat);
    }
    // The program is mapped from the copy `load` wrote: the file's bytes
    // and their patched copy are not read again, and were held for the
    // whole run (two blocks of 114.7 MB each for the title, in
    // physical memory: one run's memory map).
    drop(prepared);
    drop(original);
    vint_hle::runtime::set_main_image(image.base());
    vint_hle::runtime::set_image_size(image.base(), image.info().size_of_image as usize);
    vint_hle::runtime::set_image_path(image.base(), exe);
    if args.execute {
        crate::mods::load_ultrawide();
    }
    vint_gpu_close_hook();
    vint_hle::settings::reset_test_thread();
    // Game speed above 30 frames a second: the title's timers step at least 1/rate of its own frame-rate setting
    // (30), so every faster frame still moved game time 33 ms (2x speed at 60). The read of that rate returns 1000
    // ("no limit"): each step is the real time since the last frame (at most 1/15 s, the title's own cap), so game
    // time follows the clock at any frame rate. `VINT_SIM_STEP=title` leaves the title's.
    #[cfg(windows)]
    if args.execute && std::env::var("VINT_SIM_STEP").as_deref() != Ok("title") {
        use vint_loader::frame_rate::{Kind, SITES, apply};
        let size = image.info().size_of_image as usize;
        let sim: Vec<_> = SITES
            .into_iter()
            .filter(|s| s.kind == Kind::SimRate)
            .collect();
        // SAFETY: the image stays mapped and nothing of it has run yet.
        let done = unsafe { apply(image.base(), size, 1000, &sim) };
        println!(
            "game speed     the timers' step follows real time at any frame rate ({:?})",
            done
        );
        timers(image.base(), size);
    }
    if args.execute {
        patch_ui_size_check(&image);
    }
    vint_hle::modules::kernel::set_title_args(exe, &args.title_args);
    println!(
        "mapped at      {:#x} (preferred {:#x})",
        image.base(),
        image.info().image_base
    );
    let resolver = HleResolver::new(if args.strict {
        HostPolicy::none()
    } else {
        HostPolicy::default()
    });
    let wanted = |dll: &str| title_dll(&resolver.host, dll);
    let title_dir = exe.parent().unwrap_or(Path::new("."));
    // A missing manifest leaves id 0 and no storage quota.
    let manifest =
        std::fs::read_to_string(title_dir.join("MicrosoftGame.config")).unwrap_or_default();
    let title = vint_hle::runtime::Title::from_manifest(&manifest);
    let storage = cfg.data_subdir(&format!("{:08X}/storage", title.id))?;
    println!(
        "title          {:08X}, storage {} ({} MB)",
        title.id,
        storage.display(),
        title.storage_bytes >> 20
    );
    // The console's fixed drives: the package as `G:`, temporary files `T:`.
    vint_hle::modules::files::mount_at('G', title_dir);
    let temp = cfg.data_subdir(&format!("{:08X}/temp", title.id))?;
    vint_hle::modules::files::mount_at('T', &temp);
    vint_hle::runtime::set_title(vint_hle::runtime::Title { storage, ..title });
    vint_hle::console::set(match console {
        Console::SeriesX => vint_hle::console::Console::SeriesX,
        Console::SeriesS => vint_hle::console::Console::SeriesS,
    });
    println!("console        {}", vint_hle::console::current().name());
    vint_hle::cardmem::ask(args.card_budget.map(|mb| mb << 20));
    let dlls = vint_loader::load_title_dlls(image.info(), title_dir, &images, &wanted)?;
    for (name, dll) in &dlls {
        println!("title dll      {name} at {:#x}", dll.base());
        vint_hle::runtime::set_image_path(dll.base(), &title_dir.join(name));
    }

    let policy = match args.unimplemented {
        Unimplemented::Trap => UnimplementedPolicy::Trap,
        Unimplemented::Zero => UnimplementedPolicy::ReturnZero,
    };
    let with_dlls = WithTitleDlls {
        inner: &resolver,
        dlls: &dlls,
    };
    let show = |name: &str, report: BindReport| {
        println!(
            "bound          {name}: {} hle, {} host, {} title, {} missing",
            report.hle,
            report.host,
            report.title,
            report.missing.len()
        );
        for m in &report.missing {
            println!("  missing      {}!{}", m.dll, m.symbol);
        }
    };
    for (name, dll) in &dlls {
        show(name, dll.bind_imports(&with_dlls, policy)?);
    }
    let exe_name = exe.file_name().unwrap_or_default().to_string_lossy();
    show(&exe_name, image.bind_imports(&with_dlls, policy)?);
    if !args.execute {
        println!("not executing (pass --execute to start the title)");
        return Ok(());
    }
    // Native PlayStation button prompts (Cross / Circle / Square / Triangle / L1-R2 / Touchpad)
    // and PC Keyboard key-cap prompts:
    //   VINT_PROMPTS=auto (default): PlayStation prompts if a DualSense/DS4 pad is connected
    //   VINT_PROMPTS=playstation|ps|dualsense: force PlayStation prompts
    //   VINT_PROMPTS=keys|keycaps|keyboard|kb: force PC keyboard key-cap prompts
    //   VINT_PROMPTS=xbox: keep stock Xbox prompts
    {
        let prompts_env = std::env::var("VINT_PROMPTS").ok();
        let env_lc = prompts_env
            .as_deref()
            .map(|s| s.trim().to_ascii_lowercase());
        let style = match env_lc.as_deref() {
            Some("xbox") => None,
            Some("playstation" | "ps" | "dualsense") => {
                Some(vint_game::prompts::Style::PlayStation)
            }
            Some("keys" | "keycaps" | "keyboard" | "kb") => {
                Some(vint_game::prompts::Style::KeyCaps)
            }
            _ if vint_hle::modules::gameinput::playstation_pad_present() => {
                Some(vint_game::prompts::Style::PlayStation)
            }
            _ => None,
        };
        // Key caps name the keys `bindings.ini` binds (first choice of each control) as the
        // player's layout prints them, not the stand-in pad's fixed keys.
        if style == Some(vint_game::prompts::Style::KeyCaps) {
            vint_game::prompts::use_bound_keys(vint_hle::modules::gameinput::prompt_keys());
            // The driver seat's keys, where several act otherwise: icons are swapped to them live while driving
            // (`vint_hle::iconswap`).
            vint_game::prompts::use_driving_keys(
                vint_hle::modules::gameinput::prompt_keys_driving(),
            );
            vint_game::prompts::use_printed_letters(vint_hle::modules::gameinput::printed_letters());
        }
        if let Some(style) = style {
            let label = match style {
                vint_game::prompts::Style::PlayStation => "PlayStation symbols",
                vint_game::prompts::Style::KeyCaps => "Keyboard key caps",
            };
            if let Some(b) = build {
                match unsafe { vint_game::prompts::hook::install(&image, b.key_prompts, style) } {
                    Ok(()) => {
                        println!("prompts        {label}: hook placed");
                        // Key caps: the driver seat's keys shown live by swapping icon numbers.
                        if style == vint_game::prompts::Style::KeyCaps {
                            // SAFETY: the mapped, bound image; no title thread runs yet.
                            unsafe { vint_hle::iconswap::install(image.base()) };
                        }
                    }
                    Err(refused) => println!("prompts        {label}: {refused}"),
                }
            }
        }
        vint_hle::modules::gameinput::install_dualsense_triggers();
    }
    // Release DualSense adaptive triggers and stop pad rumble if `run` returns
    // normally or unwinds after startup (ported from the upstream implementation).
    struct PadReleaseGuard;
    impl Drop for PadReleaseGuard {
        fn drop(&mut self) {
            vint_hle::modules::gameinput::shutdown();
        }
    }
    let _pad_release = PadReleaseGuard;
    // Which processors title threads run on, before anything starts one.
    vint_hle::modules::placement::start();
    // Vignette off by default: its values made neutral around the post-processing build (game build 1.0.2.1).
    vint_hle::screenfx::from_env();
    // SAFETY: the mapped, bound image; no title thread runs yet.
    unsafe { vint_hle::screenfx::install(&hash, image.base()) };
    // The settings file before the hooks that read it.
    vint_hle::settings::load(vint_hle::runtime::title().settings_file());
    if let Some(res) = vint_hle::settings::requested_resolution() {
        crate::hooks::ui_pool_for_resolution(
            &hash,
            image.base(),
            matches!(console, Console::SeriesS),
            res,
        );
    }
    vint_loader::report_crashes();
    vint_loader::log_crashes_to(temp.with_file_name("crashes.log"));
    vint_hle::modules::kernel::report_host_aborts();
    vint_hle::runtime::use_console_timers();
    // Every thread's stack when the title stops for good (the stall observer).
    vint_hle::modules::d3d12x::stacks_at_stall(vint_loader::dump_stacks);
    #[cfg(feature = "diagnostics")]
    diagnostics();
    // Before any hook: it aims the title's instructions at moved arrays, and a detour's copy of some would not follow.
    crate::subrender::recording_threads(&hash, image.base());
    bvh_builder(&image, &hash)?;
    crate::hooks::constant_uploads(&hash, image.base());
    crate::hooks::fence_wait(&hash, image.base());
    crate::hooks::capacities(&hash, image.base());
    crate::hooks::range_allocator(&hash, image.base());
    crate::pieces::install(&hash, image.base()).map_err(anyhow::Error::msg)?;
    crate::hooks::stream_pager(&hash, image.base(), args.stream_budget.map(|mb| mb << 20))
        .map_err(anyhow::Error::msg)?;
    crate::mips::install(&hash, image.base()).map_err(anyhow::Error::msg)?;
    crate::hooks::streamed_final(&hash, image.base());
    crate::hooks::render_phases(&hash, image.base());
    crate::hooks::render_phases_create(&hash, image.base());
    crate::hooks::reflex(&hash, image.base());
    crate::hooks::global_tables(&hash, image.base());
    crate::hooks::descriptor_tables(&hash, image.base());
    crate::hooks::wcheap_final(&hash, image.base());
    // The moving benchmark (`VINT_DRIVE_BENCH=1`; unset: nothing installed or started).
    // SAFETY: the image is mapped at its base and no title code runs yet.
    unsafe { vint_hle::benchfly::install(image.base()) };
    dlss(&hash, &image)?;
    crate::hooks::view_pool_free(&hash, image.base());
    crate::hooks::stream_band_choice(&hash, image.base());
    crate::hooks::settings(&hash, image.base());
    crate::hooks::first_person(&hash, image.base());
    crate::hooks::camera_turn_limit(&hash, image.base());
    crate::hooks::rain_height_range(&hash, image.base());
    // Weather and season cycle fixes (VINT_WEATHER_FIX=0 turns them off).
    crate::weather::install(&hash, image.base());
    crate::copyback::install(&hash, image.base()).map_err(anyhow::Error::msg)?;
    #[cfg(feature = "diagnostics")]
    crate::hooks::mip_counts(&hash, image.base());
    #[cfg(feature = "diagnostics")]
    crate::hooks::speech(&hash, image.base());
    crate::hooks::video_planes(&hash, image.base());
    crate::heap_events::heap_events(&hash, image.base());
    let late = LateDlls {
        host: resolver.host.clone(),
        title_dir: title_dir.to_owned(),
        cache_dir: images,
        policy,
        mapped: std::sync::Mutex::new(dlls.clone()),
        lock: LoaderLock::default(),
    };
    vint_hle::runtime::set_title_dll_loader(Box::new(move |file| {
        late.load(file, show).map_err(|e| format!("{e:#}"))
    }));
    // Native 1:1 mouse camera aiming, map drag/zoom, and pause/shop menu cursor
    // hooks (active when `VINT_MNK != 0` and `VINT_NATIVE_MOUSE != 0`).
    // SAFETY: `image` is mapped and no title thread runs yet.
    unsafe { vint_hle::mousehook::install(image.base()) };
    // Waking the title's job workers at its main thread's joins (`VINT_JOIN_WAKE`, off by default).
    // SAFETY: as above.
    unsafe { vint_hle::joinwake::install(&hash, image.base()) };
    // SAFETY: imports are bound; from here on we run title code.
    let main =
        unsafe { Arc::new(image).spawn_main(dlls, vint_hle::modules::placement::title_thread)? };
    let code = main
        .join()
        .map_err(|_| anyhow::anyhow!("title main thread panicked"))??;
    println!("title exited with {code}");
    Ok(())
}

/// The title asserts if more than 2 MiB of the UI pool remains unused.
/// Unknown images are valid inputs too. Check that the full sequence is in
/// mapped code before asking the loader to compare the instruction bytes.
fn patch_ui_size_check(image: &vint_loader::LoadedImage) {
    const RVA: u32 = 0x247_af25;
    const EXPECTED: [u8; 9] = [0x48, 0x3d, 0xff, 0xff, 0x1f, 0x00, 0x76, 0x01, 0xcc];
    let info = image.info();
    if !mapped_code(
        &info.sections,
        info.size_of_image,
        RVA,
        EXPECTED.len() as u32,
    ) {
        tracing::debug!("size check not patched: outside mapped code");
        return;
    }
    let mut replacement = EXPECTED;
    replacement[8] = 0x90;
    // SAFETY: the whole range is in the mapped image and no title thread runs yet.
    match unsafe {
        vint_loader::callhook::patch_bytes(image.base() + RVA as usize, &EXPECTED, &replacement)
    } {
        Ok(()) => println!("size check     its int3 is a nop"),
        Err(e) => tracing::debug!("size check not patched: {e}"),
    }
}

fn mapped_code(sections: &[vint_pe::SectionInfo], size: u32, rva: u32, len: u32) -> bool {
    const READ_EXECUTE: u32 = 0x6000_0000;
    rva.checked_add(len).is_some_and(|end| end <= size)
        && sections.iter().any(|section| {
            let extent = match section.virtual_size {
                0 => section.file_size,
                n => n.min(section.file_size),
            };
            section.characteristics & READ_EXECUTE == READ_EXECUTE
                && rva
                    .checked_sub(section.rva)
                    .and_then(|offset| offset.checked_add(len))
                    .is_some_and(|end| end <= extent)
        })
}

/// The title's calls into the console's ray-tracing structure builder
/// (`XboxBvhBuilder.dll`) go to `vint_gpu::bvh`, which answers the prebuild with the host's
/// sizes and the build, rehydrate and copy calls with host structures alone (the prebuild with
/// the DLL's own when the host has no ray tracing), and the title's structure memory is the
/// layer's buffers (`crate::hooks::bvh_memory`). Only if all four imports are there and both
/// memory functions are detoured; else no import is touched (a detour placed runs the function
/// as it was), and nothing builds the title's structures.
fn bvh_builder(image: &vint_loader::LoadedImage, hash: &str) -> Result<()> {
    use vint_hle::bvh;
    const DLL: &str = "xboxbvhbuilder";
    const PREBUILD: &str = "?GetRaytracingAccelerationStructurePrebuildInfo@XboxBvhBuilder@@";
    let imports = [
        (PREBUILD, bvh::prebuild as *const () as usize),
        (
            "?BuildRaytracingAccelerationStructureBatched2X@XboxBvhBuilder@@",
            bvh::build as *const () as usize,
        ),
        (
            "?RehydrateRaytracingAccelerationStructureBatched2X@XboxBvhBuilder@@",
            bvh::rehydrate as *const () as usize,
        ),
        (
            "?CopyRaytracingAccelerationStructure@XboxBvhBuilder@@",
            bvh::copy as *const () as usize,
        ),
    ];
    // All four first: one missing, or bound to nothing (the prebuild's is called without host
    // ray tracing), leaves every slot as it was.
    let bound = |symbol: &str| {
        image
            .bound_import(DLL, symbol)
            .is_some_and(|(_, at)| at != 0)
    };
    if let Some((missing, _)) = imports.iter().find(|(symbol, _)| !bound(symbol)) {
        tracing::warn!(
            "hook: none for the ray-tracing structure builder: no bound import {missing}"
        );
        return Ok(());
    }
    if !crate::hooks::bvh_memory(hash, image.base()) {
        tracing::warn!(
            "hook: none for the ray-tracing structure builder: its structure memory's functions are not detoured"
        );
        return Ok(());
    }
    let mut console_prebuild = 0;
    for (symbol, entry) in imports {
        let original = image.hook_import(DLL, symbol, entry)?;
        if symbol == PREBUILD {
            console_prebuild = original.unwrap_or(0);
        }
        tracing::debug!("hook: {symbol} (host ray tracing)");
    }
    bvh::now_hooked(console_prebuild);
    Ok(())
}

/// Unless `VINT_UPSCALER=off`: the title's FidelityFX upscaler is answered
/// by DLSS, FSR or XeSS (`vint_gpu::dlss`, `vint_gpu::fsr`): the four
/// FidelityFX imports go to the layer and the title's upscaler pick is
/// detoured to the FidelityFX path. Everything is checked first (the build's
/// hooks, imports and the upscalers on the host device). If none is available,
/// leave the title as it is.
fn dlss(hash: &str, image: &vint_loader::LoadedImage) -> Result<()> {
    use vint_hle::dlss;
    if !dlss::wanted() {
        return Ok(());
    }
    let not_used = |why: &str| {
        println!("dlss           not used: {why}");
        dlss::not_used(why);
    };
    const DLL: &str = "amd_fidelityfx_loader_xbox";
    let Some(mode) = vint_game::hooks::hooks(hash).and_then(|h| h.upscaler_mode) else {
        not_used("no hooks for this build (the upscaler's pick)");
        return Ok(());
    };
    let imports = [
        (
            "ffxCreateContext",
            dlss::create_context as *const () as usize,
        ),
        (
            "ffxDestroyContext",
            dlss::destroy_context as *const () as usize,
        ),
        ("ffxDispatch", dlss::dispatch as *const () as usize),
        ("ffxQuery", dlss::query as *const () as usize),
    ];
    if let Some((missing, _)) = imports
        .iter()
        .find(|(symbol, _)| image.bound_import(DLL, symbol).is_none())
    {
        not_used(&format!("no import {missing}"));
        return Ok(());
    }
    // Prepare each upscaler independently so any available provider can run.
    let mut ready = false;
    for (upscaler, name, prepared) in [
        (dlss::DLSS, "DLSS", dlss::prepare()),
        (dlss::FSR, "FSR", vint_hle::fsr::prepare()),
        (dlss::XESS, "XeSS", vint_hle::xess::prepare()),
    ] {
        match prepared {
            Ok(line) => {
                println!("dlss           {name}: {line}");
                ready = true;
            }
            Err(why) => {
                println!("dlss           {name} not there: {why}");
                dlss::missing(upscaler, &why);
            }
        }
    }
    if !ready {
        not_used("none of DLSS, FSR or XeSS is available");
        return Ok(());
    }
    // The imports first: only the FidelityFX path calls them, and it is not
    // taken until the pick is detoured. The console's FidelityFX code is
    // never called.
    for (symbol, entry) in imports {
        image.hook_import(DLL, symbol, entry)?;
        tracing::debug!("hook: {symbol} (VINT_UPSCALER)");
    }
    if crate::hooks::upscaler_mode(image.base(), &mode) {
        // Frame generation goes by the upscaler dispatch's inputs.
        crate::hooks::camera_source(hash, image.base());
        // Each generator's answer: NGX's where DLSS's prepare made it
        // ready, AMD's where its runtime loads (`vint_hle::ffx::prepare`).
        for line in vint_hle::dlssfg::prepare() {
            println!("dlss           {line}");
        }
    }
    Ok(())
}

/// The debugging aids (README): scheduled stack dumps.
#[cfg(feature = "diagnostics")]
fn diagnostics() {
    vint_loader::dump_stacks_on_schedule();
    vint_hle::modules::audio::timing_probe();
}

/// DLLs the host or our runtime provide are never taken from the title.
fn title_dll(host: &vint_hle::HostPolicy, dll: &str) -> bool {
    !host.allows(dll) && !vint_hle::registry().iter().any(|m| m.serves(dll))
}

/// Title DLLs the title loads itself (`LoadLibrary`) that nothing imports,
/// e.g. The title's upscaler behind its FidelityFX loader.
struct LateDlls {
    host: vint_hle::HostPolicy,
    title_dir: std::path::PathBuf,
    cache_dir: std::path::PathBuf,
    policy: vint_loader::UnimplementedPolicy,
    /// Every title DLL mapped so far, to bind new ones against.
    mapped: std::sync::Mutex<Vec<(String, vint_loader::LoadedImage)>>,
    lock: LoaderLock,
}

impl LateDlls {
    /// Every `LoadLibrary` of the title comes here first. Returns a title
    /// image called `file`, mapping it and the title DLLs it needs first,
    /// binding them and running their `DllMain` on the calling thread, as
    /// the Windows loader would; `None` if `file` is no title image.
    fn load(
        &self,
        file: &str,
        show: impl Fn(&str, vint_loader::BindReport),
    ) -> Result<Option<usize>> {
        use vint_hle::runtime::{forget_image, image_named, set_image_path};
        // Waits while another thread initialises a DLL; a `DllMain` that
        // loads another DLL re-enters.
        self.lock.hold(|| {
            if let Some(base) = image_named(file) {
                return Ok(Some(base));
            }
            let new = {
                let mut mapped = self.mapped.lock().unwrap_or_else(|e| e.into_inner());
                let wanted = |dll: &str| title_dll(&self.host, dll) && image_named(dll).is_none();
                let new =
                    vint_loader::load_title_dll(file, &self.title_dir, &self.cache_dir, &wanted)?;
                let hle = vint_hle::HleResolver::new(self.host.clone());
                let old = vint_loader::WithTitleDlls {
                    inner: &hle,
                    dlls: &mapped,
                };
                let resolver = vint_loader::WithTitleDlls {
                    inner: &old,
                    dlls: &new,
                };
                // Publish the group together. Otherwise a later bind error leaves
                // paths visible for DLLs which have never been attached.
                let bound = new.iter().try_for_each(|(name, dll)| {
                    println!(
                        "title dll      {name} at {:#x} (loaded by the title)",
                        dll.base()
                    );
                    let report = dll
                        .bind_imports(&resolver, self.policy)
                        .with_context(|| format!("binding {name}"))?;
                    show(name, report);
                    Ok::<_, anyhow::Error>(())
                });
                if let Err(error) = bound {
                    for (_, dll) in new.into_iter().rev() {
                        // SAFETY: these images have not been published or attached.
                        unsafe { dll.unload() };
                    }
                    return Err(error);
                }
                // Visible before their DllMains run, which may load more.
                for (name, dll) in &new {
                    set_image_path(dll.base(), &self.title_dir.join(name));
                }
                mapped.extend(new.iter().cloned());
                new
            };
            let failed = new.iter().enumerate().find_map(|(i, (name, dll))| {
                // SAFETY: bound above, dependencies attached first.
                let attached = unsafe { dll.attach() };
                attached
                    .err()
                    .map(|e| (i, e.context(format!("attaching {name}"))))
            });
            let Some((i, error)) = failed else {
                return Ok(new.last().map(|(_, dll)| dll.base()));
            };
            // As `LoadLibrary` does when a `DllMain` fails: detach what this
            // load attached (the failed one too) and unmap all of it.
            let bases: Vec<_> = new.iter().map(|(_, d)| d.base()).collect();
            self.mapped
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .retain(|(_, d)| !bases.contains(&d.base()));
            for (_, done) in new[..=i].iter().rev() {
                // SAFETY: attached (or failing to) on this thread just now.
                unsafe { done.detach() };
            }
            for (_, dll) in new.into_iter().rev() {
                forget_image(dll.base());
                // SAFETY: detached, and no title code holds it yet.
                unsafe { dll.unload() };
            }
            Err(error)
        })
    }
}

/// The Windows loader lock's shape: one thread at a time, re-entered by
/// the thread that holds it.
#[derive(Default)]
struct LoaderLock {
    owner: std::sync::Mutex<(Option<std::thread::ThreadId>, usize)>,
    free: std::sync::Condvar,
}

impl LoaderLock {
    fn hold<T>(&self, f: impl FnOnce() -> T) -> T {
        let me = std::thread::current().id();
        let lock = || self.owner.lock().unwrap_or_else(|e| e.into_inner());
        {
            let mut owner = lock();
            while owner.0.is_some_and(|o| o != me) {
                owner = self.free.wait(owner).unwrap_or_else(|e| e.into_inner());
            }
            *owner = (Some(me), owner.1 + 1);
        }
        let result = f();
        let mut owner = lock();
        owner.1 -= 1;
        if owner.1 == 0 {
            owner.0 = None;
            self.free.notify_one();
        }
        result
    }
}

/// Closing vint's own presenting window (Alt+F4, its close button, a close message) ends the title cleanly.
fn vint_gpu_close_hook() {
    vint_hle::set_on_close(vint_hle::modules::lifecycle::closed_by_user);
    vint_hle::set_cursor_wanted(vint_hle::modules::lifecycle::cursor_wanted);
}

/// Debugging aid: `VINT_TIMER_LOG=1` logs the title's timers once a
/// second (`vint_loader::frame_rate`): its frame time and limiter flag,
/// and each timer's two times, step in seconds and in milliseconds. Whether
/// game time keeps to the wall clock at any frame rate is read from these.
#[cfg(windows)]
fn timers(base: usize, size: usize) {
    use vint_loader::frame_rate::{FRAME_US, LIMITER_ON, TIMERS};
    if std::env::var("VINT_TIMER_LOG").ok().as_deref() != Some("1") {
        return;
    }
    if TIMERS
        .iter()
        .chain([&FRAME_US, &LIMITER_ON])
        .any(|&rva| rva + 0x14 > size)
    {
        return;
    }
    std::thread::spawn(move || {
        let start = std::time::Instant::now();
        let u32_at = |rva: usize| {
            // SAFETY: inside the mapped image (checked above), title data.
            unsafe { ((base + rva) as *const u32).read_volatile() }
        };
        loop {
            std::thread::sleep(std::time::Duration::from_secs(1));
            let timers: Vec<String> = TIMERS
                .iter()
                .map(|&t| {
                    let step = f32::from_bits(u32_at(t + 0xc));
                    format!(
                        "{} {} {step:.4} {}",
                        u32_at(t),
                        u32_at(t + 4),
                        u32_at(t + 0x10)
                    )
                })
                .collect();
            eprintln!(
                "vint: the title's timers at {} ms: frame_us {} limiter {} frames {}; timers (time ms, frames, step s, step ms): {}",
                start.elapsed().as_millis(),
                u32_at(FRAME_US),
                u32_at(LIMITER_ON) & 0xff,
                0,
                timers.join(" | ")
            );
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn patch_requires_a_complete_readable_code_range() {
        let mut section = vint_pe::SectionInfo {
            name: ".text".into(),
            rva: 100,
            virtual_size: 20,
            file_offset: 32,
            file_size: 32,
            characteristics: 0x6000_0020,
        };
        let fits = |s: &vint_pe::SectionInfo, size, start| {
            mapped_code(std::slice::from_ref(s), size, start, 9)
        };
        assert!(fits(&section, 120, 111));
        assert!(!fits(&section, 119, 111));
        assert!(!fits(&section, 160, 112));
        assert!(!fits(&section, 160, 99));
        assert!(!fits(&section, u32::MAX, u32::MAX - 2));
        section.characteristics = 0x4000_0040;
        assert!(!fits(&section, 120, 111));
    }
}
