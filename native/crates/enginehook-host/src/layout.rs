//! Every folder and file name EngineHook gives its own files, in one place.
//!
//! ```text
//! EngineHook/            the program's folder
//!   enginehook.exe       and its runtime DLLs
//!   pipelines.list       the pipelines to prepare at a first start; optional
//!   enginehook.toml      optional: other places for data, cache or game
//!   data/                everything the program writes
//!     saves/<title id>/  the title's saves
//!     cache/
//!     logs/              logs, crash records, telemetry
//!     benchmark/         results of the benchmark, and its runs' own data folder
//!   game/                the user's own copy of the game, only read
//! ```
//!
//! A program in cargo's `target` keeps all but itself in [`PLAY`], beside the
//! source code ([`crate::policy::play_folder`]).
//!
//! The settings file in `data/` is named by its own crate
//! (`enginehook_settings::file::FILE_NAME`).

use std::path::{Path, PathBuf};

/// Beside the source code: stands for the program's folder when the program
/// is started from cargo's `target`, which `cargo clean` deletes.
pub const PLAY: &str = "EngineHook-play";
/// The list of pipelines a release brings beside the program, only read.
pub const PIPELINE_LIST: &str = "pipelines.list";
/// The settings file beside the program.
pub const CONFIG: &str = "enginehook.toml";
/// The data folder beside the program.
pub const DATA: &str = "data";
/// The game folder beside the program.
pub const GAME: &str = "game";
/// The title's executable in the game folder.
pub const GAME_EXE: &str = "game_scarlett_master.exe";

/// In the data folder.
pub const SAVES: &str = "saves";
pub const CACHE: &str = "cache";
pub const LOGS: &str = "logs";

/// In `saves/<title id>`: the title's persistent local storage (its `X:`)...
pub const LOCAL_STORAGE: &str = "storage";
/// ...and its connected storage (XGameSave), both saves.
pub const CONNECTED_STORAGE: &str = "saves";

/// In the cache: the converted files, the prepared images, the title's `T:`.
pub const CONVERTED: &str = "enginehook";
pub const IMAGES: &str = "images";
pub const TEMP: &str = "temp";
/// In the cache: the names our driver shader caches had.
pub const DRIVER_NAMES: &str = "driver-cache-names.txt";

/// In the data folder: the benchmark's results, and the data folder of its own
/// that each of its runs starts anew.
pub const BENCHMARK: &str = "benchmark";
pub const BENCHMARK_RUN: &str = "run";
pub const BENCHMARK_RESULTS: &str = "results";

/// In the logs.
pub const CRASHES: &str = "crashes.log";
pub const FAILED_STAGES: &str = "failed-stages";
pub const PROBE_STAGES: &str = "probe-stages";

/// The inherited launcher settings, in the data folder.
pub const LAUNCHER_SETTINGS: &str = "enginehook-settings.txt";
/// The keyboard and mouse bindings, in the data folder (`enginehook-keys`, `bindings`).
pub const KEYS: &str = "enginehook-keys.ini";

/// A title's folder name: its id, eight hexadecimal digits.
pub fn title(id: u32) -> String {
    format!("{id:08X}")
}

/// `saves/<title id>` in the data folder.
pub fn title_saves(data: &Path, id: &str) -> PathBuf {
    data.join(SAVES).join(id)
}
