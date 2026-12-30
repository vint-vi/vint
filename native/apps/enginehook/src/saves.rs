//! `enginehook saves ...`: the copies of the saves, a restore, an import from
//! another program and the phone photos, from the command line; and what a
//! starting game does about them first ([`before_start`]). The launcher's
//! page calls the same functions (`enginehook-saves`).
//!
//! Every action that writes holds the data folder's lock, the one a starting
//! game takes: while the game runs they are refused with the lock's own words.

use std::path::{Path, PathBuf};

use anyhow::{Context, Result, anyhow};
use enginehook_host::{Config, layout};
use enginehook_hle::modules::xuser::XUID;
use enginehook_saves::copies::{self, Alone, Kind, Place};
use enginehook_saves::{import, photos};

const PROGRAM: &str = env!("CARGO_PKG_VERSION");

#[derive(clap::Subcommand, Clone, Debug)]
pub(crate) enum Action {
    /// The saves of the game, and the copies made of them.
    List,
    /// Makes a copy of the saves now.
    Copy,
    /// Puts a copy back; the saves of now are copied first.
    Restore { copy: String },
    /// Deletes one copy.
    DeleteCopy { copy: String },
    /// Looks for saves of other programs: in their usual folders, or in the folder given.
    Find { folder: Option<PathBuf> },
    /// Imports saves from a folder that `find` listed.
    Import {
        folder: PathBuf,
        /// The saves to import (`SARC0003`); none: every story save that passes.
        names: Vec<String>,
        /// Also over slots that hold a save of yours, after a copy of them.
        #[arg(long)]
        replace: bool,
    },
    /// Writes the phone's photos that are not there yet to the photos folder.
    Photos,
}

/// The titles that have a folder in the data folder.
fn places(config: &Config) -> Vec<Place> {
    let folders = std::fs::read_dir(config.data_dir.join(layout::SAVES)).into_iter().flatten().flatten();
    let ids = folders.filter_map(|e| e.file_name().into_string().ok()).filter(|id| id.len() == 8 && id.bytes().all(|b| b.is_ascii_hexdigit()));
    let mut places: Vec<Place> = ids.map(|id| Place::of(&config.data_dir, &id)).collect();
    places.sort_by(|a, b| a.title.cmp(&b.title));
    places
}

fn the_place(config: &Config) -> Result<Place> {
    places(config).into_iter().next().ok_or_else(|| anyhow!("saves-none: the game has not been started from this data folder yet, so there are no saves"))
}

/// The lock of the data folder, and the proof of it for the save functions.
fn alone(config: &Config) -> Result<(impl Sized + use<>, Alone)> {
    #[cfg(windows)]
    let lock = crate::play::hold(&config.data_dir).context("saves-game-running: close the game first")?;
    #[cfg(not(windows))]
    let lock = {
        let _ = config;
    };
    Ok((lock, Alone::with_the_data_folder_locked()))
}

/// Before the title runs, under the game's own lock: a restore that a crash
/// cut is ended, and the first start of another version of this program
/// copies the saves. A copy that cannot be made is said and does not stop the
/// game; a restore that cannot be ended does.
#[cfg_attr(not(windows), allow(dead_code))]
pub(crate) fn before_start(config: &Config) -> Result<()> {
    let alone = Alone::with_the_data_folder_locked();
    for place in places(config) {
        copies::settle(&place, &alone).map_err(|e| anyhow!("{e}"))?;
        match copies::before_new_version(&place, PROGRAM, &alone) {
            Ok(Some(copy)) => tracing::info!(copy = %copy.name, "saves: copied before the first start of this version"),
            Ok(None) => {}
            Err(e) => tracing::warn!(%e, "saves: no copy could be made before the first start of this version"),
        }
    }
    Ok(())
}

fn photos_folder(place: &Place) -> PathBuf {
    place.title.join(photos::FOLDER)
}

fn show(tree: &Path) {
    for found in import::scan(tree) {
        match &found.verdict {
            Ok(told) => println!("  {:<24} {:<32} {} {:>9} bytes", found.name, told.title, copies::stamp(told.saved_at), told.bytes),
            Err(refused) => println!("  {:<24} refused ({}): {}", found.name, refused.name(), refused.words()),
        }
    }
}

pub(crate) fn run(action: Action) -> Result<()> {
    let config = enginehook_host::data_folder::open_for(None)?;
    match action {
        Action::List => {
            let place = the_place(&config)?;
            println!("Saves:");
            match import::our_tree(&place, XUID) {
                Ok(tree) => show(&tree),
                Err(e) => println!("  {}", e.words()),
            }
            println!("Copies in {}:", place.copies.display());
            for copy in copies::list(&place) {
                println!("  {:<40} {:>4} files {:>10} bytes  program {}", copy.name, copy.files, copy.bytes, copy.program);
            }
            println!("Photos: {}", photos_folder(&place).display());
        }
        Action::Copy => {
            let (_lock, alone) = alone(&config)?;
            let copy = copies::make(&the_place(&config)?, Kind::Manual, PROGRAM, &alone).map_err(|e| anyhow!("{e}"))?;
            println!("Copied: {}", copy.name);
        }
        Action::Restore { copy } => {
            let (_lock, alone) = alone(&config)?;
            let before = copies::restore(&the_place(&config)?, &copy, PROGRAM, &alone).map_err(|e| anyhow!("{e}"))?;
            println!("Put back: {copy}");
            if let Some(before) = before {
                println!("The saves from before are in the copy {}", before.name);
            }
        }
        Action::DeleteCopy { copy } => {
            let (_lock, alone) = alone(&config)?;
            copies::delete(&the_place(&config)?, &copy, &alone).map_err(|e| anyhow!("{e}"))?;
            println!("Deleted: {copy}");
        }
        Action::Find { folder } => {
            let found = match folder {
                Some(folder) => import::trees(&folder).into_iter().map(|tree| ("folder", tree)).collect(),
                None => std::env::var_os("LOCALAPPDATA").map(|local| import::usual_places(Path::new(&local))).unwrap_or_default(),
            };
            if found.is_empty() {
                println!("No saves of another program were found.");
            }
            for (program, tree) in found {
                println!("{program}: {}", tree.display());
                show(&tree);
            }
        }
        Action::Import { folder, mut names, replace } => {
            let (_lock, alone) = alone(&config)?;
            if names.is_empty() {
                names = import::scan(&folder).into_iter().filter(|f| f.verdict.is_ok() && !f.settings()).map(|f| f.name).collect();
            }
            let done = import::import(&folder, &names, replace, &the_place(&config)?, XUID, PROGRAM, &alone).map_err(|e| anyhow!("{e}"))?;
            println!("Imported: {}", done.saves.join(", "));
            if let Some(copy) = done.copy {
                println!("Your saves from before are in the copy {copy}");
            }
        }
        Action::Photos => {
            let (_lock, _alone) = alone(&config)?;
            let place = the_place(&config)?;
            let tree = import::our_tree(&place, XUID).map_err(|e| anyhow!("{e}"))?;
            let written = photos::bring_out(&tree, &photos_folder(&place))?;
            println!("{written} new photos in {}", photos_folder(&place).display());
        }
    }
    Ok(())
}

/// The desktop launcher backs up this exact profile before Play. Refuse a
/// wrong title or a missing parent instead of starting with empty saves.
#[cfg(windows)]
pub(crate) fn share(root: &Path, title: u32, game: &Path) -> Result<std::fs::File> {
    use enginehook_host::policy;
    anyhow::ensure!(
        root.is_absolute() && title != 0 && root.ends_with(format!("{title:08X}/saves")),
        "Shared saves do not match this title"
    );
    let title_folder = root.parent().expect("title folder");
    policy::ensure_outside_repo(title_folder)?;
    anyhow::ensure!(!policy::in_game_folder(title_folder, game)?, "Keep saves outside the game");
    anyhow::ensure!(root.is_dir(), "VINT save folder is missing");
    use std::os::windows::fs::OpenOptionsExt as _;
    std::fs::OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(false)
        .share_mode(0)
        .open(title_folder.join("vint-saves.lock"))
        .context("Cannot lock the VINT profile. Close the other game or save operation first.")
}

#[cfg(all(windows, test))]
#[test]
fn shared_profile_uses_connected_storage_and_excludes_a_second_writer() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().join("VINT data/7952987A/saves");
    let game = dir.path().join("game");
    let mut title = enginehook_hle::runtime::Title {
        id: 0x7952_987a,
        storage: dir.path().join("native/storage"),
        ..Default::default()
    };
    assert_eq!(title.saves(), dir.path().join("native/saves"));
    assert!(share(&root, title.id, &game).is_err());
    std::fs::create_dir_all(&root).unwrap();
    assert!(share(&root, 1, &game).is_err());
    assert!(share(&root, title.id, dir.path()).is_err());
    let held = share(&root, title.id, &game).unwrap();
    assert!(share(&root, title.id, &game).is_err());
    title.connected = Some(root.clone());
    assert_eq!(title.saves(), root);
    assert_eq!(title.screenshots(), dir.path().join("native/screenshots"));
    drop(held);
    let lock = root.with_file_name("vint-saves.lock");
    assert_eq!(std::fs::metadata(&lock).unwrap().len(), 0);
    assert!(share(&root, title.id, &game).is_ok());
    assert_eq!(std::fs::metadata(lock).unwrap().len(), 0);
}
