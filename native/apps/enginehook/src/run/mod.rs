use std::path::Path;

use anyhow::{Context, Result};
use enginehook_host::layout;

#[cfg(any(windows, test))]
mod archives;
#[cfg(any(windows, test))]
mod late_dlls;
#[cfg(windows)]
mod probes;
#[cfg(windows)]
mod prompts;

#[cfg(windows)]
pub(crate) use archives::{archive_check_off, damaged_archives, file_check_off, missing_archives};
#[cfg(windows)]
use archives::{check_archives, check_package_files, check_startup_archive};
#[cfg(windows)]
use late_dlls::{LateDlls, LoaderLock, absent_title_dlls, title_dll};
#[cfg(all(windows, feature = "telemetry"))]
use probes::profile_dir;
#[cfg(windows)]
use probes::timers;
#[cfg(all(windows, feature = "diagnostics"))]
use probes::{apply_title_patches, diagnostics, quiet_title_watchdog};
#[cfg(windows)]
use prompts::live_prompts;

/// The build of the game with this hash. One EngineHook was not made for has no
/// hooks: it is refused here, before hours of preparation for it.
pub(crate) fn known_build(hash: &str) -> Result<&'static enginehook_game::KnownBuild> {
    enginehook_game::identify(hash).with_context(|| {
        let known: Vec<String> = enginehook_game::KNOWN_BUILDS.iter().map(|b| format!("{} (BLAKE3 {})", b.label, b.blake3)).collect();
        format!("EngineHook does not know this version of the game: its program file has BLAKE3 {hash}. It works with {}", known.join(", "))
    })
}


fn title_executable(given: &Path) -> Result<std::path::PathBuf> {
    if !given.is_dir() {
        anyhow::ensure!(given.exists(), "{} does not exist: give the title's executable, or the folder it is in", given.display());
        return Ok(given.to_path_buf());
    }
    let mut exes: Vec<std::path::PathBuf> = std::fs::read_dir(given)
        .with_context(|| format!("listing {}", given.display()))?
        .filter_map(|e| e.ok().map(|e| e.path()))
        .filter(|p| p.is_file() && p.extension().is_some_and(|x| x.eq_ignore_ascii_case("exe")))
        .collect();
    exes.sort();
    let game = |p: &std::path::PathBuf| {
        p.file_name().is_some_and(|n| n.to_string_lossy().to_ascii_lowercase().starts_with("game"))
    };
    if exes.len() > 1 && exes.iter().filter(|p| game(p)).count() == 1 {
        exes.retain(game);
    }
    match exes.as_slice() {
        [one] => Ok(one.clone()),
        [] => anyhow::bail!(
            "{} is a folder with no executable in it: give the title's executable, or the folder it is in",
            given.display()
        ),
        _ => anyhow::bail!("{} is a folder with {} executables in it: give the title's own", given.display(), exes.len()),
    }
}

/// What a run is, in the first line of its log and in each entry of
/// `crashes.log`: a benchmark ends the story by itself, so its crashes are
/// read apart from those of play.
pub(crate) const PLAY: &str = "play";
pub(crate) const BENCHMARK: &str = "benchmark";

// VINT, 2026-12-31. Snapshot the launcher's picture choices once for Play
// and benchmark. Recreating a device must not change the selected options.
#[cfg(windows)]
fn configure_picture() {
    const VINT_THEME_BG: &str = "VINT_THEME_BG";
    const VINT_THEME_ACCENT: &str = "VINT_THEME_ACCENT";
    const VINT_EXPOSURE: &str = "VINT_EXPOSURE";
    const VINT_FSR_FG_VERSION: &str = "VINT_FSR_FG_VERSION";
    enginehook_d3d12::picture::configure(enginehook_d3d12::picture::Options {
        background: std::env::var(VINT_THEME_BG).ok(),
        accent: std::env::var(VINT_THEME_ACCENT).ok(),
        exposure: std::env::var(VINT_EXPOSURE).ok(),
        generation: std::env::var(VINT_FSR_FG_VERSION).ok(),
    });
}

#[cfg(windows)]
pub fn run(
    exe: &Path,
    strict: bool,
    execute: bool,
    flight: Option<crate::benchmark::Flight>,
) -> Result<()> {
    with_vise(exe, strict, execute, flight, None, None)
}

// VINT, 2026-12-30. Only supervised play can opt into the bundled menus.
#[cfg(windows)]
pub(super) fn with_vise(
    exe: &Path,
    strict: bool,
    execute: bool,
    flight: Option<crate::benchmark::Flight>,
    vise: Option<crate::vise::Mode>,
    saves: Option<&Path>,
) -> Result<()> {
    use std::sync::Arc;
    use enginehook_hle::{HleResolver, HostPolicy};
    use enginehook_loader::{BindReport, UnimplementedPolicy, WithTitleDlls};

    // Before the first site can fire: a panic in a handler is an abort at the
    // `extern "system"` boundary, and this is what names it (payload, place,
    // thread, backtrace) in the log and on stderr first. Installed here, at
    // the top of a run, so no site installed below can fire unrecorded.
    enginehook_seam::panic::install();
    configure_picture();
    // Before the caches open and register theirs: the save goes first.
    enginehook_hle::modules::xgamesave::flush_at_stop();
    // The stall watchdog: a run that stops making progress stops by name
    // (`seam=watchdog`) with every thread's stack, our waits and the book.
    #[cfg(windows)]
    enginehook_loader::register_stall_report();
    if execute {
        // The stall screen PNG goes beside the run log.
        if let Some(dir) = enginehook_host::logging::log_dir() {
            enginehook_contract::screen::set_dir(dir);
        }
        enginehook_contract::watchdog::start();
    }

    if execute {
        // A PC title's main thread may stop pumping messages for seconds
        // (a cold pipeline compile): no "Not responding" ghost replacing
        // the title's window. Before the title creates any window.
        #[cfg(windows)]
        // SAFETY: no arguments, no failure; process-wide, once.
        unsafe {
            windows_sys::Win32::UI::WindowsAndMessaging::DisableProcessWindowsGhosting()
        };
    }
    enginehook_hle::modules::lifecycle::wait_for_previous();
    let cfg = enginehook_host::Config::load()?;

    if enginehook_hle::modules::audio::output::has_playback_device() == Some(false) {
        use enginehook_hle::modules::audio::output::NO_OUTPUT_NOTICE;
        for (i, line) in NO_OUTPUT_NOTICE.iter().enumerate() {
            println!("{}{line}", if i == 0 { "audio          " } else { "               " });
        }
    }
    let found = title_executable(exe)?;
    let exe = found.as_path();
    if let Some(dir) = exe.parent().filter(|dir| !dir.as_os_str().is_empty()) {
        enginehook_host::privacy::game(dir);
    }
    let original = std::fs::read(exe).with_context(|| format!("reading {}", exe.display()))?;
    if execute {
        crate::play::check_build()?;
    }
    let original_size = original.len() as u64;
    let prepared = enginehook_loader::prepare(&original)?;
    let hash = prepared.original_hash.to_hex();
    let observed = enginehook_seam::sitetable::ImageIdentity {
        blake3: hash.to_string(),
        sha256: String::new(),
        size: Some(original_size),
    };
    let build = if execute { Some(known_build(&hash)?) } else { enginehook_game::identify(&hash) };
    match build {
        Some(build) => {
            println!("build          {} ({hash})", build.label);
            if execute {
                let title_dir = exe.parent().filter(|d| !d.as_os_str().is_empty()).unwrap_or(Path::new("."));
                check_archives(title_dir, build.archives)?;
                check_startup_archive(&title_dir.join(build.startup_archive))?;
            }
        }
        None => println!("build          unknown ({hash})"),
    }
    if let Some(build) = build {
        let skip = file_check_off().then_some("1");
        let title_dir = exe.parent().filter(|d| !d.as_os_str().is_empty()).unwrap_or(Path::new("."));
        check_package_files(build, title_dir, execute, skip)?;
    }
    #[cfg(all(windows, feature = "diagnostics"))]
    let prepared = {
        let mut patched = prepared;
        apply_title_patches(&mut patched, &observed)?;
        patched
    };

    let images = cfg.cache_subdir(layout::IMAGES)?;
    // Before the title is mapped: its library writes the entry point of a
    // title that is there already.
    #[cfg(all(windows, feature = "camera-bench"))]
    let bench = execute.then(crate::camera_bench::Bench::load);
    let image = enginehook_loader::load(&prepared, &images)?;
    drop(prepared);
    drop(original);
    enginehook_hle::runtime::set_main_image(image.base());
    enginehook_hle::runtime::set_image_path(image.base(), exe);
    println!(
        "mapped at      {:#x} (preferred {:#x})",
        image.base(),
        image.info().image_base
    );
    let resolver = HleResolver::new(if strict {
        HostPolicy::none()
    } else {
        HostPolicy::default()
    });
    let wanted = |dll: &str| title_dll(&resolver.host, dll);
    // A bare file name has an empty parent, not none.
    let title_dir = exe.parent().filter(|d| !d.as_os_str().is_empty()).unwrap_or(Path::new("."));
    let manifest =
        std::fs::read_to_string(title_dir.join("MicrosoftGame.config")).unwrap_or_default();
    let title = enginehook_hle::runtime::Title::from_manifest(&manifest);
    let id = layout::title(title.id);
    let storage = layout::title_saves(Path::new(""), &id).join(layout::LOCAL_STORAGE);
    let storage = cfg.data_subdir(&storage.to_string_lossy())?;
    println!(
        "title          {:08X}, storage {} ({} MB)",
        title.id,
        storage.display(),
        title.storage_bytes >> 20
    );
    enginehook_hle::modules::files::mount_at('G', title_dir);
    enginehook_hle::modules::files::protect(title_dir);
    let temp = cfg.cache_subdir(layout::TEMP)?.join(&id);
    std::fs::create_dir_all(&temp).with_context(|| format!("creating {}", temp.display()))?;
    enginehook_hle::modules::files::mount_at('T', &temp);
    crate::native_host::mount_title_drives(title_dir.to_path_buf(), temp.clone());
    let _save_guard = saves.map(|root| crate::saves::share(root, title.id, title_dir)).transpose()?;
    enginehook_hle::runtime::set_title(enginehook_hle::runtime::Title {
        storage,
        connected: saves.map(Path::to_owned),
        ..title
    });
    #[cfg(feature = "diagnostics")]
    if let Some(label) = std::env::var("ENGINEHOOK_SAVE_PROBE")
        .ok()
        .map(|value| value.trim().to_owned())
        .filter(|value| !value.is_empty())
    {
        let line = enginehook_hle::modules::xgamesave::write_probe(
            &enginehook_hle::runtime::title().saves(),
            &label,
        );
        println!("save probe     {line}");
        if std::env::var_os("ENGINEHOOK_SAVE_PROBE_EXIT").is_some_and(|value| !value.is_empty()) {
            return Ok(());
        }
    }
    let dlls = enginehook_loader::load_title_dlls(image.info(), title_dir, &images, &wanted)?;
    for (name, dll) in &dlls {
        println!("title dll      {name} at {:#x}", dll.base());
        enginehook_hle::runtime::set_image_path(dll.base(), &title_dir.join(name));
    }
    let imported: Vec<&str> = image
        .info()
        .imports
        .iter()
        .map(|m| m.dll.as_str())
        .collect();
    let mapped: Vec<&str> = dlls.iter().map(|(name, _)| name.as_str()).collect();
    let absent = absent_title_dlls(&imported, &mapped, &wanted);
    if !absent.is_empty() {
        let message = format!(
            "{} not in {}, and neither the host nor EngineHook provides {}: the package is \
             incomplete; copy every file of the package next to the executable",
            absent.join(", "),
            title_dir.display(),
            if absent.len() == 1 { "it" } else { "them" },
        );
        println!("missing dlls   {message}");
        if execute {
            anyhow::bail!("the title's own DLLs are missing: {message}");
        }
    }

    let policy = UnimplementedPolicy::Trap;
    let host = crate::native_host::HostExports { inner: &resolver };
    let with_dlls = WithTitleDlls { inner: &host, dlls: &dlls };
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
    #[cfg(windows)]
    if execute {
        enginehook_hle::modules::gameinput::follow_bindings(cfg.data_dir.join(layout::KEYS));
        live_prompts(&image, build);
    }
    #[cfg(all(windows, feature = "diagnostics"))]
    if execute && enginehook_loader::frame_rate::max_step_on() {
        let size = image.info().size_of_image as usize;
        match unsafe { enginehook_loader::frame_rate::apply_max_step(image.base(), size, &observed) } {
            Ok(()) => println!("game speed: the timers' longest step 250 ms, full speed down to 4 fps"),
            Err(why) => println!("game speed: the title's own longest step ({why})"),
        }
    }
    #[cfg(all(windows, feature = "diagnostics"))]
    if execute && enginehook_loader::save_capture::folder().is_some() {
        let size = image.info().size_of_image as usize;
        let set = unsafe { enginehook_loader::save_capture::apply(image.base(), size, &observed) };
        println!("save capture: {}", if set { "on" } else { "off (not this build of the title)" });
    }
    #[cfg(all(windows, feature = "diagnostics"))]
    if execute {
        let size = image.info().size_of_image as usize;
        let held = unsafe { enginehook_loader::detail::hold_asked(image.base(), size, &observed) };
        println!("detail: {held} values kept");
    }
    if !execute {
        println!("not executing (pass --execute to start the title)");
        return Ok(());
    }
    enginehook_loader::report_crashes();
    crate::measure::counters_dump::start(&cfg.logs()?.join(layout::CRASHES), if flight.is_some() { BENCHMARK } else { PLAY });
    #[cfg(windows)]
    enginehook_hle::modules::lifecycle::before_end(crate::measure::counters_dump::ended);
    enginehook_hle::runtime::use_console_timers();
    unsafe { enginehook_hle::mousehook::install(image.base()) };
    #[cfg(feature = "diagnostics")]
    diagnostics(&image, &cfg);
    #[cfg(all(windows, feature = "telemetry"))]
    enginehook_loader::sample_roles_on_request(|| profile_dir(&cfg), crate::measure::thread_profile::role_name);
    timers(image.base(), image.info().size_of_image as usize, &observed);
    #[cfg(not(feature = "diagnostics"))]
    if std::env::var_os("ENGINEHOOK_CAPTURE").is_some() {
        eprintln!("EngineHook: ENGINEHOOK_CAPTURE is set, but this build has no diagnostics feature: nothing is captured");
    }
    #[cfg(all(windows, feature = "diagnostics"))]
    quiet_title_watchdog(image.base(), image.info().size_of_image as usize, &observed);
    let late = LateDlls {
        host: resolver.host.clone(),
        title_dir: title_dir.to_owned(),
        cache_dir: images,
        policy,
        mapped: std::sync::Mutex::new(dlls.clone()),
        lock: LoaderLock::default(),
    };
    enginehook_hle::runtime::set_title_dll_loader(Box::new(move |file| {
        late.load(file, show).map_err(|e| format!("{e:#}"))
    }));
    let _awake = if enginehook_hle::awake::asked() {
        match enginehook_hle::awake::hold() {
            Some(held) => {
                println!("display        the screen stays on while the title runs");
                Some(held)
            }
            None => {
                println!("display        the screen could not be held on: the power plan's timeouts apply");
                None
            }
        }
    } else {
        println!("display        the power plan's own screen timeout (ENGINEHOOK_KEEP_AWAKE=0)");
        None
    };
    // EngineHook's seams go in last, after every patch family that moves or
    // rewrites the title's instructions, and before the title runs: no thread
    // executes a site yet. A refusal stops the boot by name.
    #[cfg(windows)]
    {
        let cache = cfg.cache_subdir(layout::CONVERTED)?;
        if let Err(refusal) = enginehook_adapter::title_settings::overlay::start(&cfg.data_dir) {
            enginehook_contract::refusal::stop("settings/start", refusal);
        }
        crate::frame_log::install(cfg.logs()?);
        // Before the preparation: what stops here would stop after it too.
        if let Err(refusal) = enginehook_adapter::boot::install_memory(image.base(), &observed) {
            enginehook_contract::refusal::stop("boot/install", refusal);
        }
        // The title's device, the converted files, the shaders and the
        // pipelines, before the title starts (first window, only when a
        // stage has work); then the stores open for play.
        crate::prepare::boot(cfg.logs()?, &cache, title_dir, exe, &hash.to_string());
        enginehook_hle::runtime::ahead_of_other_programs();
        if flight.is_some() {
            crate::benchmark::lift_frame_limits();
        }
        if let Err(refusal) = enginehook_adapter::boot::install(image.base(), &observed, &cache, vise.is_some()) {
            enginehook_contract::refusal::stop("boot/install", refusal);
        }
        // VINT, 2026-12-30. Observe the verified title's joins after the
        // worker sleep protocol has been installed. Only a named A/B trial can assist.
        #[cfg(all(feature = "telemetry", windows, target_arch = "x86_64"))]
        if observed.blake3 == enginehook_hle::joinwake::BUILD {
            use enginehook_adapter::job_wake;
            job_wake::join::start();
            enginehook_telemetry::hitch::observe_join(|| {
                let wake = enginehook_telemetry::ab_on!("join-wake", false);
                enginehook_hle::joinwake::sample(job_wake::sleep_mask, wake.then_some(job_wake::join::assist))
            });
        }
        title_controls();
        // A photo the player deletes in the phone's gallery: its picture file follows.
        enginehook_adapter::photo_delete::tell(enginehook_saves::photos::player_deleted);
        if let Some(flight) = flight {
            flight.install(image.base(), &observed);
        }
        println!("enginehook      seams installed");
        enginehook_contract::boot_step::end();
    }
    // Every place of ours is written, no instruction of the title has run.
    #[cfg(all(windows, feature = "camera-bench"))]
    if let Some(bench) = bench {
        bench.hand_over(image.base(), image.info().size_of_image);
    }
    // The guard joins VISE on every exit, before releasing the mapped image.
    let image = Arc::new(image);
    let _menus = vise.map(|mode| {
        crate::vise::start(&cfg.data_dir, mode, &observed.blake3, image.base(), image.info().size_of_image as usize)
    }).transpose()?;
    let main = unsafe { Arc::clone(&image).spawn_main(dlls)? };
    let code = main
        .join()
        .map_err(|_| anyhow::anyhow!("title main thread panicked"))??;
    crate::measure::counters_dump::finish(code);

    Ok(())
}

/// Joins the keys to the title's own controls.
#[cfg(windows)]
fn title_controls() {
    use enginehook_adapter::title_controls;
    use enginehook_hle::modules::gameinput;
    title_controls::watch(gameinput::LAYOUT_CONTROLS);
    title_controls::ask(gameinput::ASKED);
    title_controls::look_for(gameinput::INTERACTIONS);
    title_controls::reel_with(gameinput::REEL_CONTROLS);
    gameinput::use_title_controls(gameinput::TitleControls {
        want: title_controls::want,
        buttons: title_controls::buttons,
        asked: title_controls::asked,
        steer: title_controls::steer,
        reel_asks: title_controls::reel_asks,
        first_person: enginehook_adapter::first_person::press,
        partner: title_controls::partner,
        offered: || {
            let offered = title_controls::offered();
            (offered.named, offered.buttons)
        },
    });
}


#[cfg(test)]
#[path = "tests.rs"]
mod run_tests;

#[cfg(not(windows))]
pub fn run(_: &Path, _: bool, _: bool, _: Option<()>) -> Result<()> {
    anyhow::bail!("running titles requires Windows")
}
