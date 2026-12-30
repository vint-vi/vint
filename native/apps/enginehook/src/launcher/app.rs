//! What the launcher knows and does, without its window: the folders, the
//! settings, the check of the game folder, the start. Every change is saved
//! at once, in the file that owns it; a file that cannot be read is shown and
//! left alone.

use std::path::{Path, PathBuf};

use anyhow::{Context, Result};
use enginehook_d3d12::pipeline::ShaderSets;
use enginehook_keys::bindings::Action;
use enginehook_host::config::{Chosen, file::Folder};
use enginehook_host::{Config, data_folder, layout};
use enginehook_settings::file;
use enginehook_settings::model::Settings;
use enginehook_settings::untested::Untested;

use super::child::{self, Failure, Running};
use super::disk::Room;
use super::driver_cache::{self, DriverCache};
use super::game_folder::{self, Hashed, State};
use super::old_shaders::{self, OldShaders};
use super::keys::KeyFile;
use super::options::Item;
use super::pads::{self, PadFile};
use super::pc::Pc;
use super::session::{Kind, Outcome, Session};
use crate::benchmark::{self, Folders, Summary};

/// What a look at the disks found.
#[derive(Clone, Debug)]
pub(super) struct Look {
    pub game: State,
    pub room: Room,
    pub hashed: Option<Hashed>,
    pub shaders: Result<ShaderSets, String>,
    /// What the PC has; `None`: nobody asked.
    pub pc: Option<Pc>,
}

/// What a look needs; it runs on a thread of its own.
pub(super) struct Question {
    game: PathBuf,
    chosen: bool,
    cache: PathBuf,
    hashed: Option<Hashed>,
}

impl Question {
    pub fn answer(mut self) -> Look {
        let game = game_folder::check(&self.game, self.chosen, &mut self.hashed);
        Look { game, room: Room::of(&self.cache), hashed: self.hashed, shaders: old_shaders::look(&self.cache), pc: Some(Pc::look()) }
    }
}

/// A line about the last thing done.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct Notice {
    pub bad: bool,
    pub title: &'static str,
    pub text: String,
}

impl Notice {
    pub fn new(bad: bool, text: String) -> Notice {
        Notice { bad, title: if bad { "Error: this could not be done" } else { "Done" }, text }
    }
}

/// The folders of ours cannot be where they are.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct Misplaced {
    pub text: String,
    /// The folder the player can choose anew here, when that is the way on.
    pub choose: Option<Folder>,
}

impl Misplaced {
    fn of(config: &Config) -> Option<Misplaced> {
        if let Ok(Some(found)) = data_folder::in_game(config, &config.game()) {
            return Some(Misplaced { text: found.text, choose: found.can_choose.then_some(found.folder) });
        }
        data_folder::check_place(config).err().map(|e| Misplaced { text: format!("{e:#}"), choose: None })
    }
}

pub(super) struct App {
    /// The folders, or why the settings file for them was refused.
    pub config: Result<Config, String>,
    /// Why nothing may be written to them: looked at with the configuration,
    /// not at each drawing, because it asks the disks.
    pub misplaced: Option<Misplaced>,
    /// The game's settings, or why their file was refused.
    pub settings: Result<Settings, String>,
    /// What a player without a settings file starts with. The rows of the
    /// picture are open there: the game decides them at its next start, when it
    /// has asked the card, and the launcher never does.
    pub defaults: Settings,
    /// There is no settings file yet.
    pub first: bool,
    pub pads: PadFile,
    pub keys: KeyFile,
    /// The letters as this keyboard prints them, by their place.
    pub printed: [u8; 26],
    /// The main monitor in real pixels.
    pub monitor: Option<(u32, u32)>,
    pub game: State,
    pub room: Option<Room>,
    /// What the PC has, for the first start's guide.
    pub pc: Option<Pc>,
    hashed: Option<Hashed>,
    pub failure: Option<Failure>,
    pub notice: Option<Notice>,
    /// Play was pressed with graphics nobody tested, and the page asks.
    pub asks: bool,
    /// The benchmark that has just ended.
    pub result: Option<Summary>,
    /// The child that prepares now.
    pub preparing: Option<Session>,
    pub shaders: OldShaders,
    pub driver_cache: DriverCache,
}

impl App {
    pub fn load() -> App {
        App::of(Config::load())
    }

    pub(super) fn of(config: Result<Config>) -> App {
        let mut app = App {
            config: config.map_err(|e| format!("{e:#}")),
            misplaced: None,
            settings: Ok(Settings::default()),
            defaults: Settings::before_first_start(),
            first: true,
            pads: PadFile::default(),
            keys: KeyFile::default(),
            printed: enginehook_hle::modules::gameinput::printed_letters(),
            monitor: super::screen::main_monitor(),
            game: State::Checking,
            room: None,
            pc: None,
            hashed: None,
            failure: None,
            notice: None,
            asks: false,
            result: None,
            preparing: None,
            shaders: OldShaders::default(),
            driver_cache: DriverCache::default(),
        };
        app.load_settings();
        app
    }

    /// Everything read again: the player may have edited a file meanwhile.
    pub fn reload(&mut self) {
        self.config = Config::load().map_err(|e| format!("{e:#}"));
        self.monitor = super::screen::main_monitor();
        self.load_settings();
    }

    pub fn load_settings(&mut self) {
        self.misplaced = self.config.as_ref().ok().and_then(Misplaced::of);
        let Ok(config) = &self.config else { return };
        let path = settings_file(config);
        // Only a file that is surely not there is none: an unreadable one is
        // an error to show.
        self.first = matches!(path.try_exists(), Ok(false));
        self.settings = if self.first { Ok(self.defaults.clone()) } else { file::load(&path).map_err(|e| e.to_string()) };
        match PadFile::load(&config.data_dir.join(layout::LAUNCHER_SETTINGS)) {
            Ok(pads) => self.pads = pads,
            Err(e) => return self.say(true, format!("{e:#}")),
        }
        match KeyFile::load(&config.data_dir.join(layout::KEYS)) {
            Ok(keys) => {
                self.keys = keys;
                if let Some(first) = self.keys.wrong.first() {
                    let text = format!("{}, {first}. The default is used there.", layout::KEYS);
                    self.say(true, text);
                }
            }
            Err(e) => self.say(true, format!("{e:#}")),
        }
    }

    /// Gives `action` the key `to` in place of its first (`None`: its
    /// default keys again) and saves it.
    pub fn set_key(&mut self, action: Action, to: Option<u8>) {
        if Item::Key(action).locked(self).is_some() {
            return;
        }
        let saved = self.config.as_ref().map_err(|e| anyhow::anyhow!("{e}")).and_then(|config| {
            data_folder::check_place(config)?;
            let path = config.data_dir.join(layout::KEYS);
            match to {
                Some(key) => self.keys.with_first(&path, action, key),
                None => self.keys.with_default(&path, action),
            }
        });
        match saved {
            Ok(keys) => (self.keys, self.notice) = (keys, None),
            Err(e) => self.say(true, format!("Not saved: {e:#}")),
        }
    }

    pub(super) fn say(&mut self, bad: bool, text: String) {
        self.notice = Some(Notice::new(bad, text));
    }

    /// The settings the game would start with.
    pub fn settings_or_default(&self) -> &Settings {
        self.settings.as_ref().unwrap_or(&self.defaults)
    }

    pub fn question(&self) -> Option<Question> {
        let config = self.config.as_ref().ok()?;
        Some(Question {
            game: config.game(),
            chosen: config.game_dir.is_some(),
            cache: config.cache_dir.clone(),
            hashed: self.hashed.clone(),
        })
    }

    pub fn looked(&mut self, look: Look) {
        self.game = look.game;
        self.room = Some(look.room);
        self.hashed = look.hashed;
        self.shaders.sets = Some(look.shaders);
        self.pc = look.pc.or(self.pc.take());
    }

    /// Why a folder cannot be changed here.
    pub fn folder_locked(&self, folder: Folder) -> Option<String> {
        match self.config.as_ref().map(|c| c.chosen(folder)) {
            Ok(Chosen::Env(name)) => Some(format!("Set by the environment variable {name}. Change it there")),
            Ok(_) => None,
            Err(_) => Some("The settings file must be corrected first".to_owned()),
        }
    }

    /// Names `folder` in `enginehook.toml` (`None`: the default again).
    pub fn set_folder(&mut self, folder: Folder, to: Option<&Path>) {
        let Ok(config) = &self.config else { return };
        let to = match (folder, to) {
            (Folder::Game, Some(given)) => Some(game_folder::meant(given)),
            (_, to) => to.map(Path::to_path_buf),
        };
        let was = config.folder(folder);
        if to.as_ref().is_some_and(|to| *to == was) && (folder != Folder::Game || config.game_dir.is_some()) {
            return;
        }
        match config.set_folder(folder, to.as_deref()) {
            Ok(next) => {
                let now = next.folder(folder);
                self.config = Ok(next);
                self.game = State::Checking;
                self.shaders = OldShaders::default();
                self.driver_cache = DriverCache::default();
                (self.notice, self.asks) = (None, false);
                self.load_settings();
                if folder != Folder::Game && now != was {
                    self.say(false, format!("Nothing was moved. What is in {} stays there: copy it to the new folder if you need it.", was.display()));
                }
            }
            Err(e) => self.say(true, format!("{e:#}")),
        }
    }

    /// Takes choice `at` of `item` and saves it.
    pub fn choose(&mut self, item: Item, at: usize) {
        if item.locked(self).is_some() {
            return;
        }
        let saved = match item {
            Item::Pad(option) => self.save_pad(option.key, option.choices.get(at).and_then(|c| c.1)),
            Item::SkipIntro => self.save_pad(pads::SKIP_INTRO, (at == 1).then_some("1")),
            _ => {
                let next = self.settings.is_ok().then(|| item.chosen(self, at)).flatten();
                // The same again is no change: it must not make a file that
                // the first start then finds.
                let changed = next.filter(|next| self.settings.as_ref().ok() != Some(next));
                changed.map_or(Ok(()), |next| self.save_settings(next))
            }
        };
        match saved {
            Ok(()) => self.notice = None,
            Err(e) => self.say(true, format!("Not saved: {e:#}")),
        }
    }

    /// One choice on or back, round the ends. A mixed preset goes to the
    /// first or the last.
    pub fn step(&mut self, item: Item, forward: bool) {
        let count = item.choices(self).len();
        if count > 0 {
            let next = match (item.current(self), forward) {
                (Some(at), true) => (at + 1) % count,
                (Some(at), false) => (at + count - 1) % count,
                (None, true) => 0,
                (None, false) => count - 1,
            };
            self.choose(item, next);
        }
    }

    /// Puts `item` back to its default: a setting of the title's to the title.
    pub fn reset(&mut self, item: Item) {
        match item {
            Item::Setting(field) if field.of_the_title() => self.change(|settings| settings.reset(field)),
            _ => {
                if let Some(at) = item.default_choice(self) {
                    self.choose(item, at);
                }
            }
        }
    }

    /// Makes a change of its own to the settings and saves it.
    pub fn change(&mut self, change: impl FnOnce(&mut Settings)) {
        let Ok(now) = &self.settings else { return };
        let mut next = now.clone();
        change(&mut next);
        if next != *now {
            match self.save_settings(next) {
                Ok(()) => self.notice = None,
                Err(e) => self.say(true, format!("Not saved: {e:#}")),
            }
        }
    }

    fn save_settings(&mut self, next: Settings) -> Result<()> {
        let config = self.config.as_ref().map_err(|e| anyhow::anyhow!("{e}"))?;
        data_folder::check_place(config)?;
        file::save(&settings_file(config), &next).map_err(|e| anyhow::anyhow!("{e}"))?;
        self.settings = Ok(next);
        self.first = false;
        Ok(())
    }

    fn save_pad(&mut self, key: &str, value: Option<&str>) -> Result<()> {
        let config = self.config.as_ref().map_err(|e| anyhow::anyhow!("{e}"))?;
        data_folder::check_place(config)?;
        let mut next = self.pads.clone();
        next.set(key, value);
        next.save(&config.data_dir.join(layout::LAUNCHER_SETTINGS))?;
        self.pads = next;
        Ok(())
    }

    /// The player asked for the defaults in place of a settings file that
    /// cannot be read. The old one is kept beside it.
    pub fn replace_settings(&mut self) {
        let Ok(config) = &self.config else { return };
        let path = settings_file(config);
        let kept = (1..).map(|i| path.with_extension(format!("ini.old{i}"))).find(|p| !p.exists());
        let done = data_folder::check_place(config).and_then(|()| kept.context("a name for the old file")).and_then(|kept| {
            std::fs::rename(&path, &kept).with_context(|| format!("renaming {}", path.display()))?;
            self.save_settings(self.defaults.clone())?;
            Ok(kept)
        });
        match done {
            Ok(kept) => {
                let name = kept.file_name().unwrap_or_default().to_string_lossy().into_owned();
                self.say(false, format!("The defaults are in use. Your old file is still there as {name}."));
            }
            Err(e) => self.say(true, format!("{e:#}")),
        }
    }

    /// The settings file, for a player who has to correct it.
    pub fn settings_path(&self) -> Option<PathBuf> {
        self.config.as_ref().ok().map(settings_file)
    }

    /// Why Play cannot be pressed.
    pub fn blocked(&self) -> Option<String> {
        if self.config.is_err() {
            return Some("enginehook.toml must be corrected first".to_owned());
        }
        if self.misplaced.is_some() {
            return Some("The data folder cannot be there".to_owned());
        }
        if self.shaders.deleting {
            return Some("Deleting the old shaders".to_owned());
        }
        match &self.game {
            State::NotChosen => Some("Choose the game folder first".to_owned()),
            State::Checking => Some("Checking the game folder".to_owned()),
            state if state.starts() => None,
            state => Some(format!("{}: see above", state.title())),
        }
    }

    /// The graphics a start would run with and nobody tested.
    pub fn untested(&self) -> Option<Untested> {
        self.settings.as_ref().ok().and_then(Settings::untested)
    }

    /// Puts those back to the title's own; `false`: not saved, and the page
    /// says why.
    pub fn leave_untested(&mut self) -> bool {
        self.asks = false;
        self.change(Settings::leave_untested);
        self.untested().is_none()
    }

    /// Starts the game, or its preparation alone; `news` is called on another
    /// thread when [`App::follow`] has something to see. `false`: nothing was
    /// started, and the page says why.
    pub fn start(&mut self, program: &Path, kind: Kind, news: impl Fn() + Send + 'static) -> bool {
        if self.blocked().is_some() || self.preparing.is_some() {
            return false;
        }
        let Ok(config) = &self.config else { return false };
        let session = crate::play::check_build().and_then(|()| data_folder::open()).and_then(|_| config.logs()).and_then(|logs| {
            // The benchmark has a data folder of its own, with its log.
            let logs = if kind == Kind::Benchmark { Folders::of(&config.data_dir).logs() } else { logs };
            let game = if kind.is_the_game() { PathBuf::new() } else { config.game_exe()? };
            let mut command = child::command(program, kind, &game, &self.pads.for_the_game());
            driver_cache::release();
            // The preparation alone starts no title.
            let title_args = if kind == Kind::Play { self.pads.title_args() } else { &[] };
            Session::start(&mut command, title_args, kind, logs, news).with_context(|| format!("starting {}", program.display()))
        });
        (self.failure, self.notice, self.asks, self.result, self.driver_cache) = (None, None, false, None, DriverCache::default());
        let what = match kind {
            Kind::Play => "The game",
            Kind::Benchmark => "The benchmark",
            Kind::Prepare | Kind::Pipelines | Kind::Clean => "The preparation",
        };
        self.preparing = session.map_err(|e| self.say(true, format!("{what} was not started: {e:#}"))).ok();
        self.preparing.is_some()
    }

    /// Takes how the preparation ended, once it has. A game that starts comes
    /// back; for the rest the Play page is there again and says it.
    pub fn follow(&mut self) -> Option<Running> {
        let outcome = self.preparing.as_ref()?.take_outcome()?;
        self.preparing = None;
        match outcome {
            Outcome::Playing(running) => return Some(running),
            Outcome::Prepared => self.say(false, "Everything is prepared. The game starts without this wait.".to_owned()),
            Outcome::Stopped => {
                let text = "The preparation was stopped. What is done is kept: the next start continues from there.".to_owned();
                self.notice = Some(Notice { title: "Stopped", ..Notice::new(false, text) });
            }
            Outcome::Failed(failure) => self.failure = Some(failure),
        }
        None
    }

    /// The preparation that just ended goes on in another process: start it.
    pub fn goes_on(&mut self) -> bool {
        self.failure.take_if(|failure| failure.starts_again()).is_some()
    }

    /// The newest result of the benchmark, to tell a new one from it.
    pub fn newest_result(&self) -> Option<PathBuf> {
        let config = self.config.as_ref().ok()?;
        benchmark::newest(&Folders::of(&config.data_dir).results)
    }

    /// A benchmark has ended well; `before` was the newest result until then.
    pub fn benchmark_ended(&mut self, before: Option<PathBuf>) {
        match self.newest_result().filter(|now| Some(now) != before.as_ref()).map(Summary::read) {
            Some(Ok(result)) => self.result = Some(result),
            Some(Err(e)) => self.say(true, format!("The benchmark's result cannot be read: {e}")),
            None => {
                let text = "The game was closed before the end of the benchmark: there is no result.".to_owned();
                self.notice = Some(Notice { title: "Benchmark stopped", ..Notice::new(false, text) });
            }
        }
    }

    /// The folders whose old shader sets go, when they may.
    pub fn delete_old_shaders(&mut self) -> Option<(PathBuf, PathBuf)> {
        if let Some(misplaced) = &self.misplaced {
            let text = misplaced.text.clone();
            self.say(true, text);
            return None;
        }
        let config = self.config.as_ref().ok().filter(|_| self.shaders.has_old() && !self.shaders.deleting)?;
        let folders = (config.data_dir.clone(), config.cache_dir.clone());
        (self.shaders.confirm, self.shaders.deleting, self.notice) = (false, true, None);
        Some(folders)
    }

    pub fn old_shaders_deleted(&mut self, answer: Result<String, String>) {
        self.shaders.deleting = false;
        self.say(answer.is_err(), answer.unwrap_or_else(|why| why));
    }

    #[cfg(test)]
    pub fn for_test() -> App {
        let program = std::env::temp_dir().join("enginehook-launcher-tests");
        App::of(Ok(Config {
            data_dir: program.join("data"),
            cache_dir: program.join("data").join("cache"),
            file: program.join(layout::CONFIG),
            program_dir: program,
            ..Config::default()
        }))
    }
}

fn settings_file(config: &Config) -> PathBuf {
    config.data_dir.join(file::FILE_NAME)
}

#[cfg(test)]
#[path = "app_tests.rs"]
mod tests;
