//! What a run reads from the title for diagnostics: stacks, watched values, timers, patches.

#[cfg(feature = "diagnostics")]
use anyhow::Result;
#[cfg(feature = "diagnostics")]
use enginehook_host::layout;
#[cfg(windows)]
use enginehook_seam::sitetable::ImageIdentity;

/// Where a sampling profile goes: beside the run's log, else the log folder.
#[cfg(all(windows, any(feature = "diagnostics", feature = "telemetry")))]
pub(super) fn profile_dir(cfg: &enginehook_host::Config) -> Option<std::path::PathBuf> {
    let beside_log = std::env::var_os("ENGINEHOOK_LOG_FILE")
        .filter(|p| !p.is_empty())
        .and_then(|p| Some(std::path::PathBuf::from(p).parent()?.to_path_buf()))
        .filter(|dir| !dir.as_os_str().is_empty());
    beside_log.or_else(|| cfg.logs().ok())
}

#[cfg(all(windows, feature = "diagnostics"))]
pub(super) fn diagnostics(image: &enginehook_loader::LoadedImage, cfg: &enginehook_host::Config) {
    enginehook_loader::dump_stacks_on_schedule();
    enginehook_d3d12::measure::dred::on_removed(enginehook_loader::dump_stacks);
    enginehook_loader::profile_on_schedule(|| 0); // no frame phase source yet
    // A measuring build samples by thread role instead (one sampler runs).
    #[cfg(not(feature = "telemetry"))]
    enginehook_loader::sample_on_request(|| profile_dir(cfg));
    enginehook_hle::modules::audio::capture::start();
    watch(image.base(), image.info().size_of_image as usize);
    poke(image.base(), image.info().size_of_image as usize);
    let size = image.info().size_of_image as usize;
    let ranges = std::env::var("ENGINEHOOK_CRASH_SAVE").unwrap_or_default();
    let hex = |s: &str| usize::from_str_radix(s.trim().trim_start_matches("0x"), 16).ok();
    enginehook_loader::save_on_crash(
        ranges
            .split(',')
            .filter_map(|r| r.split_once(':'))
            .filter_map(|(rva, len)| Some((hex(rva)?, hex(len)?)))
            .filter(|&(rva, len)| rva.checked_add(len).is_some_and(|end| end <= size))
            .map(|(rva, len)| {
                let file = cfg.data_dir.join(layout::LOGS).join(format!("crash-{rva:x}.bin"));
                (image.base() + rva, len, file)
            })
            .collect(),
    );
}

#[cfg(all(windows, feature = "diagnostics"))]
fn watch(base: usize, size: usize) {
    let Ok(list) = std::env::var("ENGINEHOOK_WATCH") else {
        return;
    };
    let rvas: Vec<usize> = list
        .split(',')
        .filter_map(|r| usize::from_str_radix(r.trim().trim_start_matches("0x"), 16).ok())
        .filter(|&rva| rva.checked_add(4).is_some_and(|end| end <= size))
        .collect();
    std::thread::spawn(move || {
        let mut seen = vec![None; rvas.len()];
        loop {
            for (&rva, seen) in rvas.iter().zip(&mut seen) {
                let value = unsafe { ((base + rva) as *const u32).read_volatile() };
                if *seen != Some(value) {
                    eprintln!("EngineHook: title+{rva:#x} = {value:#x}");
                    *seen = Some(value);
                }
            }
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
    });
}

#[cfg(windows)]
pub(super) fn timers(base: usize, size: usize, observed: &ImageIdentity) {
    if std::env::var("ENGINEHOOK_TIMER_LOG").ok().as_deref() != Some("1") {
        return;
    }
    let title = match enginehook_loader::frame_rate::timers(observed) {
        Ok(title) => title,
        Err(why) => {
            eprintln!("EngineHook: the title's timers are not logged: {why}");
            return;
        }
    };
    if title.timers.iter().chain([&title.frame_us, &title.limiter_on]).any(|&rva| rva + 0x14 > size) {
        return;
    }
    std::thread::spawn(move || {
        let start = std::time::Instant::now();
        let u32_at = |rva: usize| {
            unsafe { ((base + rva) as *const u32).read_volatile() }
        };
        loop {
            std::thread::sleep(std::time::Duration::from_secs(1));
            let timers: Vec<String> = title
                .timers
                .iter()
                .map(|&t| {
                    let step = f32::from_bits(u32_at(t + 0xc));
                    format!("{} {} {step:.4} {}", u32_at(t), u32_at(t + 4), u32_at(t + 0x10))
                })
                .collect();
            eprintln!(
                "EngineHook: the title's timers at {} ms: frame_us {} limiter {}; timers (time ms, frames, step s, step ms): {}",
                start.elapsed().as_millis(),
                u32_at(title.frame_us),
                u32_at(title.limiter_on) & 0xff,
                timers.join(" | ")
            );
        }
    });
}

// Diagnostics only: the title's own 30 s watchdog reports a long stall as a crash
// and this told it to quit. Not part of the product build.
#[cfg(all(windows, feature = "diagnostics"))]
pub(super) fn quiet_title_watchdog(base: usize, size: usize, observed: &ImageIdentity) {
    if std::env::var_os("ENGINEHOOK_TITLE_WATCHDOG").is_some_and(|v| v == "1") {
        return;
    }
    let quit = enginehook_loader::title_rows::row("watchdog-trap", observed)
        .ok()
        .filter(|trap| unsafe { trap.is_in(base, size) })
        .and_then(|trap| trap.field("quit_rva").ok())
        .filter(|&quit| quit < size);
    let Some(quit) = quit else {
        eprintln!("EngineHook: the title's watchdog was not found where it is in the image this was made for: left alone");
        return;
    };
    eprintln!(
        "EngineHook: the title's 30 s watchdog is told to quit, so a long stall is not ended as a crash \
         (ENGINEHOOK_TITLE_WATCHDOG=1: left alone)"
    );
    let flag = base + quit;
    let started = std::thread::Builder::new().name("eh-watchdog-off".to_owned()).spawn(move || {
        loop {
            let byte = unsafe { &*(flag as *const std::sync::atomic::AtomicU8) };
            byte.fetch_or(1, std::sync::atomic::Ordering::SeqCst);
            std::thread::sleep(std::time::Duration::from_millis(500));
        }
    });
    if let Err(error) = started {
        eprintln!("EngineHook: the title's watchdog could not be told to quit: {error}");
    }
}

#[cfg(all(windows, feature = "diagnostics"))]
fn poke(base: usize, size: usize) {
    let Ok(list) = std::env::var("ENGINEHOOK_POKE") else {
        return;
    };
    let hex = |s: &str| usize::from_str_radix(s.trim().trim_start_matches("0x"), 16).ok();
    let pokes: Vec<(usize, u8)> = list
        .split(',')
        .filter_map(|p| p.split_once(':'))
        .filter_map(|(rva, byte)| Some((hex(rva)?, u8::try_from(hex(byte)?).ok()?)))
        .filter(|&(rva, _)| rva < size)
        .collect();
    std::thread::spawn(move || {
        loop {
            for &(rva, byte) in &pokes {
                unsafe { ((base + rva) as *mut u8).write_volatile(byte) };
            }
            std::thread::sleep(std::time::Duration::from_millis(500));
        }
    });
}

#[cfg(all(windows, feature = "diagnostics"))]
fn hex_str(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

#[cfg(all(windows, feature = "diagnostics"))]
pub(super) fn apply_title_patches(prepared: &mut enginehook_loader::PreparedImage, observed: &ImageIdentity) -> Result<()> {
    let mut patches = Vec::new();
    let mut names = Vec::new();
    let spec = std::env::var("ENGINEHOOK_TITLE_PATCH").unwrap_or_default();
    for one in spec.split(',').filter(|p| !p.trim().is_empty()) {
        let parts: Vec<&str> = one.split(':').collect();
        anyhow::ensure!(
            parts.len() == 3,
            "ENGINEHOOK_TITLE_PATCH entry is not <rva>:<old>:<new>: {one}"
        );
        let rva = u32::from_str_radix(parts[0].trim().trim_start_matches("0x"), 16)?;
        patches.push((rva, from_hex(parts[1])?, from_hex(parts[2])?));
        names.push("ENGINEHOOK_TITLE_PATCH".to_owned());
    }
    let skip = std::env::var("ENGINEHOOK_SKIP_TO_IIS").unwrap_or_default();
    for p in enginehook_loader::scenes::patches(skip.trim(), observed)? {
        patches.push(p);
        names.push("ENGINEHOOK_SKIP_TO_IIS".to_owned());
    }
    if patches.is_empty() {
        return Ok(());
    }
    prepared.patch(&patches)?;
    for ((rva, old, new), name) in patches.iter().zip(names) {
        println!(
            "title patch    +{rva:#x} {name}: {} -> {}",
            hex_str(old),
            hex_str(new)
        );
    }
    Ok(())
}

#[cfg(all(windows, feature = "diagnostics"))]
fn from_hex(s: &str) -> Result<Vec<u8>> {
    let s = s.trim();
    anyhow::ensure!(s.len().is_multiple_of(2), "odd hex length: {s}");
    (0..s.len())
        .step_by(2)
        .map(|i| u8::from_str_radix(&s[i..i + 2], 16).map_err(anyhow::Error::from))
        .collect()
}
