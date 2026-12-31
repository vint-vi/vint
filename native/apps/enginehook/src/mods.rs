//! The mods folder at the start of the game, and the author's check of one
//! mod. The folder's rules are `enginehook-mods`; the guide is
//! `docs/modding.md`. Nothing here touches the game's folder.

use std::path::Path;

use anyhow::Result;
use enginehook_mods::manifest::Target;
use enginehook_mods::Layer;

#[cfg(windows)]
pub(crate) mod desktop;

/// `enginehook --check-mod <path>` is the command `check-mod <path>`.
pub(crate) const CHECK_OPTION: &str = "--check-mod";
pub(crate) const CHECK_COMMAND: &str = "check-mod";

/// The kinds of file this program replaces in the running title. A layer is
/// named here when its seam is installed; the
/// files of the others are read, checked and named as not used yet.
pub(crate) const SERVED: &[Layer] = &[Layer::Data];

/// The seams of [`SERVED`], as the report names them.
#[cfg(windows)]
const SEAMS: &[&str] = &[enginehook_adapter::mod_files::SEAM];

/// The mods folder of a start that has mods in use: its mark is taken away
/// when the title ends in order ([`at_end`]).
#[cfg(windows)]
static IN_USE: std::sync::OnceLock<std::path::PathBuf> = std::sync::OnceLock::new();

/// Reads the player's mods before the title starts: the log names every mod
/// in use and every one left out, with the reason; the same goes into the
/// folder's own report. The data files of the mods in use are handed to their
/// seam. No mods folder: nothing is read, written or installed.
#[cfg(windows)]
pub(crate) fn at_start(data_dir: &Path) {
    use enginehook_mods::{Mode, held, report};
    let dir = data_dir.join(enginehook_mods::DIR);
    if !dir.is_dir() {
        return;
    }
    if let Err(e) = desktop::check_folder(&dir).and_then(|_| held::settle(&dir).map_err(Into::into)) {
        tracing::warn!("mods: the folder or load order could not be checked ({e}); mods stay off for this start");
        return;
    }
    let target = Target::this_program();
    let mut scan = enginehook_mods::scan(&dir, &target, &Mode { unpack: true, no_mods: false, served: SERVED });
    // Do not arm a hook unless the next launch can detect an interrupted run.
    if !scan.index.data.is_empty() {
        let ids: Vec<String> = scan.active().map(|m| m.manifest.id.clone()).collect();
        if let Err(e) = held::starting(&dir, &ids) {
            tracing::warn!("mods: could not write the crash marker ({e}); mods stay off for this start");
            return;
        }
        drop(IN_USE.set(dir.clone()));
    }
    let installed = !scan.index.data.is_empty() && data::hand_over(&dir, &mut scan);
    for line in report::log_lines(&scan) {
        tracing::info!("{line}");
    }
    for sentence in scan.sentences() {
        tracing::warn!("mods: {sentence}");
    }
    if scan.mods.is_empty() {
        return;
    }
    if let Err(e) = report::write(&dir, &scan, &target, if installed { SEAMS } else { &[] }) {
        tracing::warn!("mods: the report could not be written ({e})");
    }
    if !installed {
        at_end();
    }
}

/// The title ended in order (it returned, or the player closed it): the start
/// with mods was a good one. A start that stops on the way never comes here,
/// and the next one holds the mods off.
#[cfg(windows)]
pub(crate) fn at_end() {
    if let Some(dir) = IN_USE.get()
        && let Err(e) = enginehook_mods::held::ended_in_order(dir)
    {
        tracing::warn!("mods: the mark of this start could not be taken away ({e})");
    }
}

/// The author's check: every line to the console, and a failing exit code
/// when the mod would not be used as it is.
pub(crate) fn check(path: &Path) -> Result<()> {
    let checked = enginehook_mods::check::check(path, &Target::this_program());
    for line in &checked.lines {
        println!("{line}");
    }
    anyhow::ensure!(checked.good, "the mod would not be used as it is");
    Ok(())
}

/// The data files of the mods in use, as their seam takes them.
#[cfg(windows)]
mod data {
    use std::collections::BTreeMap;
    use std::io::Read;
    use std::os::windows::fs::MetadataExt;
    use std::path::Path;

    use enginehook_adapter::mod_files::{File, Folder, MAX_PATH, Mount};
    use enginehook_mods::texts::{self, Said};
    use enginehook_mods::{Scan, layout};

    /// One file of the table: where the title will open it and what it is.
    enum Taken {
        File { folder: String, file: File },
        Not(Said),
    }

    /// `path` under the mods folder as the title names it on `drive`, without
    /// its last parts `tail` (the file's name under the mount): the folder of
    /// the mod's files for one mount.
    fn folder_of(mods_dir: &Path, path: &Path, drive: char, tail: &[&str]) -> Option<String> {
        let parts: Vec<&str> = path.strip_prefix(mods_dir).ok()?.iter().map(|p| p.to_str()).collect::<Option<_>>()?;
        let kept = parts.len().checked_sub(tail.len()).filter(|&kept| kept > 0)?;
        // The title opens the folder's path followed by its own name for the
        // file: a file kept under another name could not be opened.
        if !parts[kept..].iter().zip(tail).all(|(part, name)| part.eq_ignore_ascii_case(name)) {
            return None;
        }
        Some(format!("{}:/{}", drive.to_ascii_lowercase(), parts[..kept].join("/")))
    }

    fn take(mods_dir: &Path, drive: char, shown: &str, key: &str, path: &Path) -> Taken {
        let named = || Said::new(texts::DATA_NOT_READ).with("mod", shown).with("file", format!("data/{key}"));
        let Some((_, rest)) = key.split_once('/') else { return Taken::Not(named().with("what", "it lies beside the mount folders, not in one")) };
        let Some(folder) = folder_of(mods_dir, path, drive, &rest.split('/').collect::<Vec<_>>()) else {
            return Taken::Not(named().with("what", "in the mod it has another name than the one the game opens"));
        };
        if folder.len() + 1 + rest.len() > MAX_PATH {
            return Taken::Not(Said::new(texts::DATA_PATH_LONG).with("mod", shown).with("file", format!("data/{key}")));
        }
        // Cached ZIP contents can be changed after unpacking. Refuse a link
        // or junction anywhere between this file and the checked mods root.
        for entry in path.ancestors().take_while(|&p| p != mods_dir) {
            if entry.symlink_metadata().is_ok_and(|m| m.file_attributes() & 0x400 != 0) {
                return Taken::Not(named().with("what", "the path contains a link or junction"));
            }
        }
        let mut head = [0u8; 4];
        let read = std::fs::File::open(path).and_then(|mut f| {
            let attributes = f.metadata()?.file_attributes();
            let got = f.read(&mut head)?;
            Ok((attributes, got))
        });
        match read {
            Err(e) => Taken::Not(named().with("what", e.to_string())),
            Ok((_, got)) if layout::packed(&head[..got]).is_some() => {
                let kind = layout::packed(&head[..got]).unwrap_or_default();
                Taken::Not(Said::new(texts::FILE_PACKED).with("mod", shown).with("file", format!("data/{key}")).with("kind", kind))
            }
            Ok((attributes, _)) => Taken::File { folder, file: File { key: rest.to_owned(), attributes } },
        }
    }

    /// Builds the seam's plan from the table of data files and gives it over;
    /// a file the title could not be handed is named and left out. Whether
    /// the seam has a plan.
    pub(super) fn hand_over(mods_dir: &Path, scan: &mut Scan) -> bool {
        let refuse = |scan: &mut Scan, what: String| {
            scan.notes.push(Said::new(texts::NO_DRIVE).with("what", what));
            false
        };
        // The title's own drives are pinned after this (`run`): never theirs.
        let Some(drive) = enginehook_hle::modules::files::mount(mods_dir).filter(|d| !matches!(d, 'G' | 'T')) else {
            return refuse(scan, "no drive letter is free for the mods folder".to_owned());
        };
        // Mount name, then the mod's place in the player's order, then its folder.
        let mut mounts: BTreeMap<String, BTreeMap<(usize, String), Vec<File>>> = BTreeMap::new();
        let mut keys: Vec<&String> = scan.index.data.keys().collect();
        keys.sort();
        let mut said = Vec::new();
        for key in keys {
            let source = &scan.index.data[key];
            let Some(rank) = scan.order.iter().position(|&i| i == source.owner) else { continue };
            match take(mods_dir, drive, &scan.mods[source.owner].shown(), key, &source.path) {
                Taken::Not(sentence) => said.push((source.owner, sentence)),
                Taken::File { folder, file } => {
                    let mount = key.split('/').next().unwrap_or_default().to_owned();
                    mounts.entry(mount).or_default().entry((rank, folder)).or_default().push(file);
                }
            }
        }
        for (owner, sentence) in said {
            scan.mods[owner].said.push(sentence);
        }
        let plan: Vec<Mount> = mounts
            .into_iter()
            .map(|(mount, folders)| Mount {
                prefix: format!("{mount}:/"),
                folders: folders.into_iter().map(|((rank, folder), files)| Folder { owner: scan.mods[scan.order[rank]].manifest.id.clone(), folder, files }).collect(),
            })
            .collect();
        if plan.is_empty() {
            return false;
        }
        match enginehook_adapter::mod_files::plan(plan) {
            Ok(()) => true,
            Err(refusal) => refuse(scan, format!("their list was refused ({})", refusal.name())),
        }
    }
}
