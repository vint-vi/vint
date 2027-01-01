//! Every text the launcher's own pages show, in one place: one function a
//! text, named by where it stands, called while a page is built. English
//! only; a later system for other languages changes the inside of these
//! functions and nothing else.
//!
//! Not here, because they are shared with the game's own menu or are not for
//! translation: the settings' names and help (`enginehook_settings`), the
//! names of keys and actions (`enginehook_keys::bindings`), the names of the
//! preparation's steps (`crate::progress`), log lines and the names of stops.
//! The texts of the files this change did not rewrite (`game_folder`, `disk`,
//! `driver_cache`, `old_shaders`, `last_error`, `options`, `pads`,
//! `page_prepare`, `app`) are still in those files.
//!
//! `room: N` on a function: the place holds about N letters at its size.

use std::fmt::Display;

use enginehook_host::layout;

pub(super) fn program_name() -> &'static str {
    "VINT Runner"
}

// The rail.

/// room: 22
pub(super) fn rail_play() -> &'static str {
    "Play"
}

pub(super) fn rail_settings() -> &'static str {
    "SETTINGS"
}

/// room: 22
pub(super) fn search_field() -> &'static str {
    "Search the settings"
}

/// The last entry of the list of upscalers. room: 28
pub(super) fn upscaler_guide_entry() -> &'static str {
    "DLSS, XeSS: read the guide"
}

/// Under the settings, once the guide is open.
pub(super) fn upscaler_guide_open() -> &'static str {
    "DLSS and XeSS are not part of EngineHook: you add them yourself. The guide that opened in Notepad says how."
}

// Buttons that stand in more than one place. room: 12 each.

pub(super) fn button_dismiss() -> &'static str {
    "Dismiss"
}

pub(super) fn button_open_log() -> &'static str {
    "Open log"
}

pub(super) fn button_open_file() -> &'static str {
    "Open file"
}

pub(super) fn button_copy() -> &'static str {
    "Copy"
}

pub(super) fn button_choose() -> &'static str {
    "Choose..."
}

/// room: 9
pub(super) fn button_change() -> &'static str {
    "Change"
}

pub(super) fn button_change_folder() -> &'static str {
    "Change..."
}

pub(super) fn button_default() -> &'static str {
    "Default"
}

pub(super) fn button_cancel() -> &'static str {
    "Cancel"
}

/// room: 14
pub(super) fn button_start_anyway() -> &'static str {
    "Start anyway"
}

/// room: 22
pub(super) fn button_back_to_defaults() -> &'static str {
    "Back to the defaults"
}

pub(super) fn button_delete() -> &'static str {
    "Delete"
}

/// room: 7
pub(super) fn button_reset() -> &'static str {
    "Reset"
}

pub(super) fn button_show() -> &'static str {
    "Show"
}

pub(super) fn button_hide() -> &'static str {
    "Hide"
}

pub(super) fn button_back() -> &'static str {
    "Back"
}

/// room: 20
pub(super) fn button_next() -> &'static str {
    "Next"
}

/// room: 18
pub(super) fn button_use_defaults() -> &'static str {
    "Use the defaults"
}

// The Play page.

/// room: 16
pub(super) fn play_button() -> &'static str {
    "Play"
}

pub(super) fn play_head_ready() -> &'static str {
    "Ready to play"
}

/// room: 40
pub(super) fn untested_title() -> &'static str {
    "These settings were not tested"
}

/// `preset` when the graphics are all of one. room: 240
pub(super) fn untested_text(count: usize, preset: Option<&str>) -> String {
    let differ = match count {
        1 => "1 graphics setting is not at its default".to_owned(),
        _ => format!("{count} graphics settings are not at their default"),
    };
    let which = preset.map_or_else(|| format!("{differ}."), |preset| format!("The preset \"{preset}\" is on: {differ}."));
    format!("{which} The game will most likely not work right with this. \"{}\" changes only these, then starts the game.", button_back_to_defaults())
}

pub(super) fn play_head_no_folder() -> &'static str {
    "Where is your copy of the game?"
}

pub(super) fn play_head_checking() -> &'static str {
    "Checking the game folder"
}

pub(super) fn play_head_bad_config() -> &'static str {
    "A settings file needs a correction"
}

pub(super) fn play_state_ready() -> &'static str {
    "The game's files are converted: it starts without that wait"
}

pub(super) fn play_state_first() -> &'static str {
    "The first start prepares the game before it opens. It takes long, once"
}

pub(super) fn play_state_short() -> &'static str {
    "Not enough free space for the first preparation: see Game files below"
}

pub(super) fn play_state_checking_drive() -> &'static str {
    "Checking the drive"
}

/// room: 20
pub(super) fn benchmark_button() -> &'static str {
    "Benchmark"
}

/// room: 20
pub(super) fn prepare_button() -> &'static str {
    "Prepare now"
}

/// room: 20
pub(super) fn open_logs_button() -> &'static str {
    "Open logs folder"
}

/// room: 20
pub(super) fn open_data_button() -> &'static str {
    "Open data folder"
}

pub(super) fn failure_no_reason() -> &'static str {
    "The log does not name a reason."
}

pub(super) fn failure_no_log() -> &'static str {
    "It ended before it wrote a log."
}

pub(super) fn misplaced_title() -> &'static str {
    "Error: the data folder cannot be there"
}

pub(super) fn benchmark_result() -> &'static str {
    "Benchmark result"
}

pub(super) fn benchmark_not_valid() -> &'static str {
    "Benchmark not valid"
}

pub(super) fn config_unusable() -> String {
    format!("Error: {} cannot be used", layout::CONFIG)
}

pub(super) fn game_folder_title() -> &'static str {
    "Game folder"
}

/// room: 12
pub(super) fn browse() -> &'static str {
    "Browse..."
}

/// room: 9
pub(super) fn browse_first() -> &'static str {
    "Browse"
}

/// Why a folder is locked, then what its state means.
pub(super) fn locked_then(why: &str, detail: &str) -> String {
    format!("{why}. {detail}")
}

pub(super) fn picture_title() -> &'static str {
    "Display"
}

pub(super) fn summary_frame_cap(value: impl Display) -> String {
    format!("Frame cap: {value}")
}

pub(super) fn summary_screen(value: impl Display) -> String {
    format!("Screen: {value}")
}

pub(super) fn summary_quality(value: impl Display) -> String {
    format!("Quality: {value}")
}

/// In place of the sizes, while a row of the picture is open.
pub(super) fn summary_open() -> &'static str {
    "Resolution and upscaler: what you left open is chosen at the next start"
}

/// The value of a row of the picture that nobody has chosen.
pub(super) fn the_game_chooses() -> &'static str {
    "The game chooses"
}

pub(super) fn the_game_chooses_help() -> &'static str {
    "Chosen at the next start of the game, for your monitor and graphics card"
}

pub(super) fn settings_not_used() -> &'static str {
    "Settings file not used"
}

pub(super) fn settings_not_used_detail() -> &'static str {
    "It has a mistake: the game would start with the defaults. The settings pages say where."
}

/// Under settings that no file holds yet.
pub(super) fn first_note() -> &'static str {
    "Chosen for this monitor at the first start"
}

pub(super) fn files_title() -> &'static str {
    "Game files"
}

pub(super) fn files_title_first() -> &'static str {
    "First start"
}

pub(super) fn checking_drive() -> &'static str {
    "Checking the drive"
}

pub(super) fn not_enough_space() -> &'static str {
    "Not enough free space"
}

pub(super) fn first_start_takes_long() -> &'static str {
    "It takes long: the files are converted and the shaders translated. You can stop it and go on at the next start."
}

/// room: 14
pub(super) fn clean_now() -> &'static str {
    "Clean now"
}

/// room: 14
pub(super) fn clean_cache() -> &'static str {
    "Clean cache"
}

// The settings.

pub(super) fn topic_not_supported() -> &'static str {
    "Not supported"
}

pub(super) fn settings_file_not_used(file: &str) -> String {
    format!("Error: {file} is not used")
}

pub(super) fn settings_correct_or_defaults() -> &'static str {
    "Correct it, or start again with the defaults."
}

/// room: 30
pub(super) fn go_to(setting: &str) -> String {
    format!("Go to {setting}")
}

/// room: 20
pub(super) fn delete_old_shaders() -> &'static str {
    "Delete old shaders"
}

/// room: 34
pub(super) fn press_a_key() -> &'static str {
    "Press a key, Esc to leave it"
}

/// room: 20
pub(super) fn press_again() -> &'static str {
    "Press again to do it"
}

pub(super) fn error_then(text: &str) -> String {
    format!("Error: {text}")
}

pub(super) fn settings_foot_first() -> String {
    format!("{}. A change is saved at once and keeps the other settings.", first_note())
}

pub(super) fn settings_foot() -> &'static str {
    "Changes are saved at once and hold from the next start of the game. The Delete key puts a row back to its default."
}

pub(super) fn key_not_readable() -> &'static str {
    "The game cannot read that key."
}

// The bar of hints. room: 14 each.

pub(super) fn key_enter() -> &'static str {
    "Enter"
}

pub(super) fn key_escape() -> &'static str {
    "Esc"
}

pub(super) fn key_delete() -> &'static str {
    "Del"
}

pub(super) fn hint_move() -> &'static str {
    "Move"
}

pub(super) fn hint_choose() -> &'static str {
    "Choose"
}

pub(super) fn hint_open() -> &'static str {
    "Open"
}

pub(super) fn hint_close() -> &'static str {
    "Close"
}

pub(super) fn hint_back() -> &'static str {
    "Back"
}

pub(super) fn hint_leave() -> &'static str {
    "Leave it"
}

pub(super) fn hint_up() -> &'static str {
    "Folder above"
}

pub(super) fn hint_take_folder() -> &'static str {
    "This folder"
}

pub(super) fn hint_themes() -> &'static str {
    "Themes"
}

pub(super) fn hint_theme() -> &'static str {
    "Other page"
}

pub(super) fn hint_change() -> &'static str {
    "Change"
}

pub(super) fn hint_list() -> &'static str {
    "All values"
}

pub(super) fn hint_switch() -> &'static str {
    "Switch"
}

pub(super) fn hint_new_key() -> &'static str {
    "New key"
}

pub(super) fn hint_default() -> &'static str {
    "Default"
}

pub(super) fn hint_full_screen() -> &'static str {
    "Full screen"
}

// The list of folders for a pad.

pub(super) fn browse_title_game() -> &'static str {
    "Choose the folder that holds game_scarlett_master.exe"
}

pub(super) fn browse_title_data() -> &'static str {
    "Choose the data folder"
}

pub(super) fn browse_title_cache() -> &'static str {
    "Choose the cache folder"
}

pub(super) fn browse_drives() -> &'static str {
    "The drives of this PC"
}

pub(super) fn browse_up() -> &'static str {
    "..  (the folder above)"
}

/// room: 20
pub(super) fn browse_game_here() -> &'static str {
    "The game is here"
}

pub(super) fn browse_unreadable() -> &'static str {
    "This folder cannot be read"
}

pub(super) fn browse_empty() -> &'static str {
    "No folders in here."
}

/// room: 32
pub(super) fn browse_take() -> &'static str {
    "Choose this folder"
}

/// room: 32
pub(super) fn browse_take_game() -> &'static str {
    "Choose this folder: game found"
}

// The first start's guide.

pub(super) fn guide_title() -> &'static str {
    "FIRST START"
}

/// room: 18
pub(super) fn guide_step_folder() -> &'static str {
    "Game folder"
}

/// room: 18
pub(super) fn guide_step_pc() -> &'static str {
    "This PC"
}

/// room: 18
pub(super) fn guide_step_prepare() -> &'static str {
    "Preparation"
}

pub(super) fn guide_step_of(step: usize, steps: usize) -> String {
    format!("Step {step} of {steps}")
}

/// room: 18
pub(super) fn guide_skip() -> &'static str {
    "Skip the guide"
}

pub(super) fn guide_folder_intro() -> &'static str {
    "EngineHook runs your own copy of the game. Choose the folder that holds game_scarlett_master.exe: it is only read, nothing in it is changed."
}

pub(super) fn guide_folder_drop() -> &'static str {
    "You can also write the path, or drop the folder on this window."
}

pub(super) fn guide_pc_intro() -> &'static str {
    "What the game needs, and what was found here. Nothing is changed on this page."
}

pub(super) fn guide_prepare_intro() -> &'static str {
    "Before the first game the files and shaders are made ready for this PC. This happens once; later starts only do what a new version needs."
}

pub(super) fn guide_prepare_running() -> &'static str {
    "This happens once. You can stop at any time and go on later: what is done is kept."
}

pub(super) fn guide_prepare_files() -> &'static str {
    "The game's files are converted into the cache folder, about 190 GB."
}

pub(super) fn guide_prepare_shaders() -> &'static str {
    "The shaders are translated and compiled for this graphics card."
}

pub(super) fn guide_prepare_once() -> &'static str {
    "It takes long, about 45 minutes on a fast PC and more on a slower one, and it happens once."
}

pub(super) fn guide_prepare_stop() -> &'static str {
    "You can stop it and close the window: the next start goes on from there."
}

/// room: 26
pub(super) fn guide_prepare_button() -> &'static str {
    "Start the preparation"
}

/// room: 30 each.
pub(super) fn pc_card() -> &'static str {
    "Graphics card"
}

pub(super) fn pc_card_features() -> &'static str {
    "Ray tracing and Resizable BAR"
}

pub(super) fn pc_processor() -> &'static str {
    "Processor"
}

pub(super) fn pc_memory() -> &'static str {
    "Memory"
}

pub(super) fn pc_space() -> &'static str {
    "Free space for the game data"
}

pub(super) fn pc_looking() -> &'static str {
    "Looking"
}

pub(super) fn pc_card_unknown() -> &'static str {
    "Windows does not name it"
}

pub(super) fn pc_at_the_start() -> &'static str {
    "Checked when the game starts, which names what is missing"
}

pub(super) fn pc_processor_good() -> &'static str {
    "Has what the program needs (AVX2)"
}

pub(super) fn pc_processor_bad() -> &'static str {
    "Too old (no AVX2)"
}

pub(super) fn pc_processor_old() -> &'static str {
    "The processor is too old for the game: it needs one with AVX2 (Intel Haswell, AMD Zen or newer). Nothing here can change that."
}

/// `for_nvidia`: this is the program for NVIDIA cards.
pub(super) fn pc_card_other_maker(maker: &str) -> String {
    format!("This is the program for {maker} cards and the main screen's graphics card is not one: use the program for your card. If the PC has two cards, the game's start says which one it takes.")
}

pub(super) fn gigabytes(count: u64) -> String {
    format!("{count} GB")
}

pub(super) fn pc_space_done() -> &'static str {
    "The game's files are converted already"
}

pub(super) fn pc_space_found(free: u64, needed: u64) -> String {
    format!("{free} GB free, about {needed} GB needed")
}

pub(super) fn pc_space_unknown(needed: u64) -> String {
    format!("About {needed} GB needed; the drive does not say what is free")
}

pub(super) fn pc_space_short(missing: u64) -> String {
    format!("The cache's drive is {missing} GB short. Free that much on it, or put the cache folder on another drive. You can go on, but the preparation would stop when the drive is full.")
}

/// room: 26
pub(super) fn pc_space_button() -> &'static str {
    "Choose the cache folder"
}
