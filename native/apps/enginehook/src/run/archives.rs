//! The checks of the game's files before a run: the archives and the package's files.

use std::path::Path;

use anyhow::{Context, Result};

#[cfg(windows)]
pub(super) fn check_startup_archive(path: &Path) -> Result<()> {
    use std::io::Read;
    let mut magic = [0; 4];
    std::fs::File::open(path).and_then(|mut file| file.read_exact(&mut magic)).with_context(|| {
        format!(
            "cannot read the startup archive {}: the title stops at its start without it. \
             Check that this file from your package is there and readable",
            path.display()
        )
    })?;
    anyhow::ensure!(
        magic == *b"9FPR",
        "{} is not an RPF9 archive (it starts with {magic:02X?}): the title stops at its start with it. \
         Restore it from your package",
        path.display()
    );
    Ok(())
}

#[cfg(windows)]
const ARCHIVE_CHECK_ENV: &str = "ENGINEHOOK_ARCHIVE_CHECK";

#[cfg(windows)]
pub(crate) fn archive_check_off() -> bool {
    std::env::var(ARCHIVE_CHECK_ENV).is_ok_and(|v| v.trim() == "0")
}

#[cfg(windows)]
pub(crate) fn damaged_archives(title_dir: &Path) -> Vec<std::path::PathBuf> {
    use std::io::Read;
    let is_rpf = |p: &Path| p.extension().is_some_and(|e| e.eq_ignore_ascii_case("rpf"));
    let beside = std::fs::read_dir(title_dir).into_iter().flatten().flatten().map(|e| e.path());
    let pack = walkdir::WalkDir::new(title_dir.join("pack")).into_iter().flatten().map(|e| e.into_path());
    let mut damaged: Vec<std::path::PathBuf> = beside
        .chain(pack)
        .filter(|p| is_rpf(p) && p.is_file())
        .filter(|p| {
            let mut magic = [0; 4];
            !std::fs::File::open(p).and_then(|mut f| f.read_exact(&mut magic)).is_ok_and(|()| magic == *b"9FPR")
        })
        .collect();
    damaged.sort();
    damaged
}

#[cfg(windows)]
pub(crate) fn missing_archives(title_dir: &Path, names: &[&str]) -> Vec<(String, Vec<String>)> {
    let present: Vec<String> = std::fs::read_dir(title_dir)
        .into_iter()
        .flatten()
        .flatten()
        .filter(|e| e.path().is_file())
        .filter_map(|e| e.file_name().into_string().ok())
        .collect();
    names
        .iter()
        .filter(|name| !title_dir.join(name).is_file())
        .map(|name| {
            let stem = name.strip_suffix(".rpf").unwrap_or(name).to_ascii_lowercase();
            let mut alike: Vec<String> = present
                .iter()
                .filter(|p| {
                    let p = p.to_ascii_lowercase();
                    p.starts_with(&stem) && p.ends_with(".rpf")
                })
                .cloned()
                .collect();
            alike.sort();
            ((*name).to_owned(), alike)
        })
        .collect()
}

#[cfg(windows)]
pub(super) fn check_archives(title_dir: &Path, names: &[&str]) -> Result<()> {
    if archive_check_off() {
        return Ok(());
    }
    let missing: Vec<String> = missing_archives(title_dir, names)
        .into_iter()
        .map(|(name, alike)| match alike.as_slice() {
            [] => name,
            _ => format!("{name} (there is {}: rename it if it is that archive)", alike.join(", ")),
        })
        .collect();
    anyhow::ensure!(
        missing.is_empty(),
        "{} of the game's archives are not beside {}: {}. The title stops without them. Put the \
         package's archives in the folder of game_scarlett_master.exe (`--set {ARCHIVE_CHECK_ENV}=0` \
         starts anyway)",
        missing.len(),
        title_dir.display(),
        missing.join("; ")
    );
    let damaged = damaged_archives(title_dir);
    let names: Vec<String> =
        damaged.iter().map(|p| p.strip_prefix(title_dir).unwrap_or(p).display().to_string()).collect();
    anyhow::ensure!(
        names.is_empty(),
        "{} of the game's archives do not start as RPF9 archives, so they are damaged (often blocks \
         zeroed by an interrupted or resumed download): {}. The title stops on them later, at an \
         address that names nothing. Restore them from your package (`--set {ARCHIVE_CHECK_ENV}=0` \
         starts anyway)",
        names.len(),
        names.join(", ")
    );
    Ok(())
}

#[cfg(any(windows, test))]
const SKIP_FILE_CHECK_ENV: &str = "ENGINEHOOK_SKIP_FILE_CHECK";

#[cfg(any(windows, test))]
pub(crate) fn file_check_off() -> bool {
    std::env::var(SKIP_FILE_CHECK_ENV).is_ok_and(|v| v == "1")
}

#[cfg(any(windows, test))]
pub(super) fn check_package_files(
    build: &'static enginehook_game::KnownBuild,
    dir: &Path,
    execute: bool,
    skip: Option<&str>,
) -> Result<()> {
    let check = enginehook_game::check_package(build, dir);
    let shown = |path: &str| {
        path.split('/')
            .fold(dir.to_path_buf(), |p, part| p.join(part))
            .display()
            .to_string()
    };
    for (file, size) in &check.other_size {
        println!(
            "package files  {} is {size} bytes, not {} as in a copy that runs: if the title stops while loading, check this file",
            shown(file.path),
            file.size
        );
    }
    if check.missing.is_empty() {
        return Ok(());
    }
    let list: Vec<String> = check
        .missing
        .iter()
        .map(|f| format!("{} is not there: without it {}", shown(f.path), f.without))
        .collect();
    let message = format!(
        "the game's files are incomplete, or from another packaging than this executable: {}. \
         Verify the game's files, or copy them again",
        list.join("; ")
    );
    println!("missing files  {message}");
    if execute && skip != Some("1") {
        anyhow::bail!("{message} ({SKIP_FILE_CHECK_ENV}=1 runs it anyway)");
    }
    Ok(())
}
