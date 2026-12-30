//! What is known of the pipelines across sessions, in three files under the
//! pipeline store's folder ([`crate::log_file`]):
//!
//! | file | says | record |
//! |---|---|---|
//! | `recipes.log` | what the title ever asked for, and the root signatures | `[1][key u128][recipe]`, `[2][id u128][blob]`, `[3][mark]`, `[4][key u128][id u128]`: the record of the pre-create list that makes it |
//! | `used.log` | what a session drew with, in which form, and when; a variant under the key of its recipe | `[key u128][form bits u8][day u32]` |
//! | `prepared.<card>.<driver>.<generation>.log` | what the driver was asked to compile, and its answer; which record of the pre-create list is which of those | `[driver key u128][answer u8][name]`, `[record u128][6][driver key u128][walk u64]` |
//!
//! The keys and the recipes are the backend's: here they are 128 bits and
//! bytes. All three only grow, and the last record of a key holds. In play and
//! in the process that prepares, one thread writes ([`Writer`]): whoever tells
//! it something waits for nothing. A record is with the system as soon as the
//! thread has taken it, and on the disk within [`SYNC`].
//!
//! Losing the end of any of them costs work, never a wrong pipeline: a recipe is
//! recorded when it is asked for again, a use when it is drawn again, and what is not
//! known as prepared is prepared again.
//!
//! [`compact`] writes a file anew when more than a third of it says nothing any
//! more. Only the launcher calls it, before a game runs.

use std::borrow::Cow;
use std::collections::{HashMap, HashSet};
use std::io;
use std::path::{Path, PathBuf};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender, SyncSender};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use enginehook_contract::refusal::Refusal;
use enginehook_telemetry::{count, counters};

use crate::log_file::{self, Contents, Found, Header, LogFile, worth_rewriting};
use crate::refusals::{CACHE_FLUSH_ON_WRITER, CACHE_FLUSH_TIMEOUT, CACHE_IN_USE, CACHE_IO, CACHE_WRITER_STOPPED};

counters! {
    pub LOG_RECIPES = "pipeline/log-recipes";
    pub LOG_USES = "pipeline/log-uses";
    pub LOG_PREPARED = "pipeline/log-prepared";
    pub LOG_FAILED = "pipeline/log-write-failed";
}

const RECIPES: Header = Header { magic: *b"EHPRECIP", version: 1, belongs: 0 };
const USED: Header = Header { magic: *b"EHPUSED\0", version: 1, belongs: 0 };
const PREPARED: [u8; 8] = *b"EHPPREP\0";

pub const RECIPES_FILE: &str = "recipes.log";
pub const USED_FILE: &str = "used.log";

/// A record is on the disk this long after it was told, at the latest.
pub const SYNC: Duration = Duration::from_secs(2);
/// A use this many days before the last one recorded says nothing any more.
pub const KEEP_DAYS: u32 = 90;
/// A use is written again once the day on record is this old.
const REFRESH_DAYS: u32 = 7;

type Map<V> = HashMap<u128, V, foldhash::fast::RandomState>;

/// The days since 1970.
pub fn today() -> u32 {
    let since = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap_or_default();
    (since.as_secs() / 86_400) as u32
}

fn split_key(record: &[u8]) -> Option<(u128, &[u8])> {
    let (key, rest) = record.split_first_chunk::<16>()?;
    Some((u128::from_le_bytes(*key), rest))
}

fn keyed(tag: &[u8], key: u128, rest: &[u8]) -> Vec<u8> {
    [tag, &key.to_le_bytes(), rest].concat()
}

/// The contents of a log that may not be there.
fn look(path: &Path, header: &Header) -> io::Result<Contents> {
    Ok(match log_file::read(path, header)? {
        Found::Held(contents) => contents,
        Found::Missing | Found::Zeroed | Found::Other => Contents::default(),
    })
}

// ---- recipes ---------------------------------------------------------------

const RECIPE: u8 = 1;
const ROOT: u8 = 2;
const MARK: u8 = 3;
const LISTED: u8 = 4;
/// The kind and the key in front of a recipe's bytes.
const BODY: usize = 17;

/// What `recipes.log` says.
#[derive(Default)]
pub struct Recipes {
    contents: Contents,
    /// The record of each key.
    recipes: Map<usize>,
    roots: Map<usize>,
    marks: HashSet<Vec<u8>>,
    /// The record of each key, and what it names.
    listed: Map<(usize, u128)>,
    unread: usize,
}

impl Recipes {
    fn of(contents: Contents) -> Self {
        let mut all = Self::default();
        for (n, record) in contents.payloads().enumerate() {
            match record.split_first() {
                Some((&RECIPE, rest)) if rest.len() > 16 => split_key(rest).map(|(key, _)| all.recipes.insert(key, n)),
                Some((&ROOT, rest)) if rest.len() > 16 => split_key(rest).map(|(key, _)| all.roots.insert(key, n)),
                Some((&MARK, mark)) => {
                    all.marks.insert(mark.to_vec());
                    None
                }
                Some((&LISTED, rest)) if rest.len() == 32 => {
                    if let Some((key, id)) = split_key(rest) {
                        all.listed.insert(key, (n, u128::from_le_bytes(id.try_into().unwrap_or_default())));
                    }
                    None
                }
                _ => {
                    all.unread += 1;
                    None
                }
            };
        }
        all.contents = contents;
        all
    }

    /// Reads the file at `path`, wherever it is; `None` when it is not one of
    /// these.
    pub fn file(path: &Path) -> io::Result<Option<Self>> {
        Ok(match log_file::read(path, &RECIPES)? {
            Found::Held(contents) => Some(Self::of(contents)),
            Found::Missing | Found::Zeroed | Found::Other => None,
        })
    }

    /// Reads the file under `root`; empty when there is none.
    pub fn read(root: &Path) -> io::Result<Self> {
        look(&root.join(RECIPES_FILE), &RECIPES).map(Self::of)
    }

    fn body(&self, record: usize) -> &[u8] {
        self.contents.payload(record).get(BODY..).unwrap_or_default()
    }

    /// VINT, 2026-12-30. An initial walk can finish before any pipelines
    /// exist. Distinguish a growing log from a missing or damaged one.
    pub fn intact_after_import(&self, import: &str) -> bool {
        self.marked(import) && self.unread == 0 && self.contents.whole() && self.contents.tail == 0
    }

    /// Import marks and root signatures can precede the first pipeline.
    pub fn empty_after_import(&self, import: &str) -> bool {
        self.intact_after_import(import) && self.recipes.is_empty() && self.listed.is_empty()
    }

    /// Every recipe by its key, in the order they came.
    pub fn recipes(&self) -> impl ExactSizeIterator<Item = (u128, &[u8])> {
        let mut all: Vec<(usize, u128)> = self.recipes.iter().map(|(key, n)| (*n, *key)).collect();
        all.sort_unstable();
        all.into_iter().map(|(n, key)| (key, self.body(n)))
    }

    /// The bytes of every root signature and recipe, each with its key and its place
    /// in the file, in the order they came. Of one written twice, the last.
    pub fn bodies(&self) -> impl Iterator<Item = (u128, u64, &[u8])> {
        let last = |n: usize, record: &[u8]| {
            let of = match record[0] {
                RECIPE => &self.recipes,
                ROOT => &self.roots,
                _ => return None,
            };
            split_key(&record[1..]).map(|(key, _)| key).filter(|key| of.get(key) == Some(&n))
        };
        let all = self.contents.payloads().enumerate().filter_map(move |(n, record)| Some((last(n, record)?, n)));
        all.map(|(key, n)| (key, self.contents.start(n) + BODY as u64, self.body(n)))
    }

    pub fn recipe(&self, key: u128) -> Option<&[u8]> {
        self.recipes.get(&key).map(|n| self.body(*n))
    }

    pub fn root(&self, id: u128) -> Option<&[u8]> {
        self.roots.get(&id).map(|n| self.body(*n))
    }

    /// Every pipeline the title asked for, with the record of the pre-create
    /// list that makes it.
    pub fn listed(&self) -> impl ExactSizeIterator<Item = (u128, u128)> {
        self.listed.iter().map(|(key, (_, id))| (*key, *id))
    }

    /// Whether `mark` was written: something done once for this file.
    pub fn marked(&self, mark: &str) -> bool {
        self.marks.contains(mark.as_bytes())
    }

    fn live(&self) -> usize {
        self.recipes.len() + self.roots.len() + self.marks.len() + self.listed.len() + self.unread
    }
}

// ---- use -------------------------------------------------------------------

/// The four forms a pipeline has.
const FORMS: usize = 4;

/// What `used.log` says: for each key the last day of each form.
#[derive(Clone, Debug, Default)]
pub struct Used {
    days: Map<[u32; FORMS]>,
    records: usize,
}

impl Used {
    fn of(contents: &Contents) -> Self {
        let mut used = Self { records: contents.payloads().len(), ..Self::default() };
        for record in contents.payloads() {
            if let Some((key, &[forms, a, b, c, d])) = split_key(record) {
                used.take(key, forms, u32::from_le_bytes([a, b, c, d]));
            }
        }
        used
    }

    fn take(&mut self, key: u128, forms: u8, day: u32) {
        let days = self.days.entry(key).or_default();
        for (form, last) in days.iter_mut().enumerate() {
            if forms >> form & 1 != 0 {
                *last = day.max(*last);
            }
        }
    }

    pub fn read(root: &Path) -> io::Result<Self> {
        look(&root.join(USED_FILE), &USED).map(|contents| Self::of(&contents))
    }

    /// Whether no session has drawn with anything.
    pub fn is_empty(&self) -> bool {
        self.days.is_empty()
    }

    /// The first day that still counts: from the last day of play, not from
    /// today, so a pause of months forgets nothing.
    fn since(&self) -> u32 {
        self.days.values().flatten().max().map_or(0, |last| last.saturating_sub(KEEP_DAYS)).max(1)
    }

    /// The keys that count, each with the bits of its forms.
    pub fn wanted(&self) -> HashMap<u128, u8> {
        let since = self.since();
        let forms = |days: &[u32; FORMS]| days.iter().enumerate().filter(|(_, day)| **day >= since).fold(0, |bits, (form, _)| bits | 1 << form);
        self.days.iter().map(|(key, days)| (*key, forms(days))).filter(|(_, forms)| *forms != 0).collect()
    }

    /// The keys that count with the bits of their forms, the one used last first;
    /// those of one day by key.
    pub fn newest(&self) -> Vec<(u128, u8)> {
        let since = self.since();
        let last = |days: &[u32; FORMS]| days.iter().copied().max().unwrap_or(0);
        let mut all: Vec<(u32, u128)> = self.days.iter().filter(|(_, days)| last(days) >= since).map(|(key, days)| (last(days), *key)).collect();
        all.sort_unstable_by(|a, b| b.0.cmp(&a.0).then(a.1.cmp(&b.1)));
        let forms = |key: &u128| self.days[key].iter().enumerate().filter(|(_, day)| **day >= since).fold(0, |bits, (form, _)| bits | 1 << form);
        all.into_iter().map(|(_, key)| (key, forms(&key))).collect()
    }

    /// The records that say the same with the fewest: one for each key and day.
    fn payloads(&self) -> Vec<Vec<u8>> {
        let since = self.since();
        let mut keys: Vec<_> = self.days.iter().collect();
        keys.sort_unstable_by_key(|(key, _)| **key);
        let mut out = Vec::new();
        for (key, days) in keys {
            let mut left: Vec<u32> = days.iter().copied().filter(|day| *day >= since).collect();
            left.sort_unstable();
            left.dedup();
            for day in left {
                let forms = (0..FORMS).filter(|form| days[*form] == day).fold(0, |bits, form| bits | 1 << form);
                out.push(use_record(*key, forms, day));
            }
        }
        out
    }

    /// Whether a use of `key` in `form` on `day` has to be written.
    fn news(&self, key: u128, form: u8, day: u32) -> bool {
        let last = self.days.get(&key).map_or(0, |days| days[usize::from(form)]);
        last == 0 || last + REFRESH_DAYS <= day
    }
}

fn use_record(key: u128, forms: u8, day: u32) -> Vec<u8> {
    let [a, b, c, d] = day.to_le_bytes();
    keyed(&[], key, &[forms, a, b, c, d])
}

// ---- prepared --------------------------------------------------------------

/// What came of asking the driver for a pipeline.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Answer {
    /// It compiled it.
    Made,
    /// It refused it, by this name.
    Refused(String),
    /// The process ended in it.
    Crashed,
    /// It did not come back in time.
    TimedOut,
    /// It compiled it while the title played. That process may have ended before the
    /// driver saved it.
    MadeInPlay,
    /// A later process asked for it while the title played, and it came back at once:
    /// the driver had it. A compile in play takes this word back, a walk's not.
    Found,
}

impl Answer {
    /// Whether the driver has the code: a walk made it, or it was found there.
    pub const fn has(&self) -> bool {
        matches!(self, Answer::Made | Answer::Found)
    }
}

impl Answer {
    fn encode(&self, key: u128) -> Vec<u8> {
        let (tag, name) = match self {
            Answer::Made => (0, ""),
            Answer::Refused(name) => (1, name.as_str()),
            Answer::Crashed => (2, ""),
            Answer::TimedOut => (3, ""),
            Answer::MadeInPlay => (4, ""),
            Answer::Found => (5, ""),
        };
        keyed(&[], key, &[&[tag], name.as_bytes()].concat())
    }

    fn decode(record: &[u8]) -> Option<(u128, Self)> {
        let (key, rest) = split_key(record)?;
        let (tag, name) = rest.split_first()?;
        let answer = match tag {
            0 => Answer::Made,
            1 => Answer::Refused(String::from_utf8_lossy(name).into_owned()),
            2 => Answer::Crashed,
            3 => Answer::TimedOut,
            4 => Answer::MadeInPlay,
            5 => Answer::Found,
            _ => return None,
        };
        Some((key, answer))
    }
}

/// Whose compiled code a prepared log speaks of.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Driver {
    /// The card, as part of a file name.
    pub card: String,
    /// The driver's version, as Windows has it.
    pub version: u64,
    /// The generation of the driver's own cache.
    pub generation: String,
}

impl Driver {
    pub fn path(&self, root: &Path) -> PathBuf {
        root.join(format!("prepared.{}.{:016x}.{}.log", self.card, self.version, self.generation))
    }

    /// The driver whose log has the file name `name` ([`Driver::path`]).
    pub fn of_file(name: &str) -> Option<Self> {
        let mut parts = name.strip_prefix("prepared.")?.strip_suffix(".log")?.split('.');
        let (card, version, generation) = (parts.next()?, parts.next()?, parts.next()?);
        let version = u64::from_str_radix(version, 16).ok()?;
        parts.next().is_none().then(|| Self { card: card.into(), version, generation: generation.into() })
    }

    fn header(&self) -> Header {
        let name = format!("{}\n{:016x}\n{}", self.card, self.version, self.generation);
        Header { magic: PREPARED, version: 1, belongs: xxhash_rust::xxh3::xxh3_128(name.as_bytes()) }
    }
}

/// The tag of a link, where an answer has its own.
const LINK: u8 = 6;

/// The record `record` of the pre-create list is the driver key `key` in the build
/// `walk` (what a walk covers, as a number).
fn link_record(record: u128, key: u128, walk: u64) -> Vec<u8> {
    keyed(&[], record, &[&[LINK][..], &key.to_le_bytes(), &walk.to_le_bytes()].concat())
}

fn link_of(payload: &[u8]) -> Option<(u128, (u128, u64))> {
    let (record, rest) = split_key(payload)?;
    let (&LINK, rest) = rest.split_first()? else { return None };
    let (key, walk) = split_key(rest)?;
    Some((record, (key, u64::from_le_bytes(walk.try_into().ok()?))))
}

/// What a prepared log says: the driver's answers by driver key, and which driver
/// key each record of the pre-create list was when a walk, or the game after it,
/// rebuilt it. An earlier version's log has no links: it is read, and says of no
/// record that it was made.
#[derive(Clone, Debug, Default)]
pub struct Prepared {
    answers: Map<Answer>,
    /// By record: its driver key, and the build it has that key in.
    links: Map<(u128, u64)>,
    records: usize,
}

impl Prepared {
    fn of(contents: &Contents) -> Self {
        let mut prepared = Self { records: contents.payloads().len(), ..Self::default() };
        for payload in contents.payloads() {
            if let Some((record, link)) = link_of(payload) {
                prepared.links.insert(record, link);
            } else if let Some((key, answer)) = Answer::decode(payload) {
                prepared.answers.insert(key, answer);
            }
        }
        prepared
    }

    /// The driver key of the listed `record` in the build `walk`, when a walk of
    /// that build or the game after it rebuilt it.
    pub fn key_of(&self, record: u128, walk: u64) -> Option<u128> {
        self.links.get(&record).filter(|(_, of)| *of == walk).map(|(key, _)| *key)
    }

    /// Whether the driver has the code of the listed `record` as the build `walk`
    /// makes it: a fact of that record, whatever else was walked.
    pub fn made(&self, record: u128, walk: u64) -> bool {
        self.key_of(record, walk).is_some_and(|key| self.answers.get(&key).is_some_and(Answer::has))
    }

    /// Whether anything says which records the build `walk` had made.
    pub fn walked(&self, walk: u64) -> bool {
        self.links.values().any(|(_, of)| *of == walk)
    }

    /// The records that say the same with the fewest.
    fn payloads(&self, stays: impl Fn(&Answer) -> bool) -> Vec<Vec<u8>> {
        let answers = self.answers.iter().filter(|(_, answer)| stays(answer)).map(|(key, answer)| answer.encode(*key));
        answers.chain(self.links.iter().map(|(record, (key, walk))| link_record(*record, *key, *walk))).collect()
    }

    pub fn read(root: &Path, driver: &Driver) -> io::Result<Self> {
        look(&driver.path(root), &driver.header()).map(|contents| Self::of(&contents))
    }

    /// A completed empty walk writes the driver's header even though it
    /// has no links. A missing file or an interrupted append proves nothing.
    pub fn read_intact(root: &Path, driver: &Driver) -> io::Result<Option<Self>> {
        Ok(match log_file::read(&driver.path(root), &driver.header())? {
            Found::Held(c) if c.whole() && c.tail == 0 => Some(Self::of(&c)),
            _ => None,
        })
    }

    pub fn get(&self, key: u128) -> Option<&Answer> {
        self.answers.get(&key)
    }

    pub fn len(&self) -> usize {
        self.answers.len()
    }

    pub fn is_empty(&self) -> bool {
        self.answers.is_empty()
    }

    /// Whether the driver's cache is worth starting anew for `asked`, the
    /// driver keys of all that is asked for: it holds something, and at most a
    /// tenth of `asked`. What it holds is then nearly all code no one asks for.
    pub fn worth_a_new_generation(&self, asked: &HashSet<u128>) -> bool {
        let known = asked.iter().filter(|key| self.answers.contains_key(key)).count();
        !asked.is_empty() && self.len() * 2 >= asked.len() && known * 10 <= asked.len()
    }
}

/// What the driver compiles, as a name: the blobs of the stages (slot, blob),
/// the root signature's bytes, and the state in the backend's own encoding, which
/// has to name the code behind any stage the backend itself makes of the others.
/// No blob is read for it.
pub fn driver_key(stages: &[(u8, u128)], root: &[u8], state: &[u8]) -> u128 {
    let mut h = xxhash_rust::xxh3::Xxh3::new();
    h.update(&[stages.len() as u8]);
    for (slot, blob) in stages {
        h.update(&[*slot]);
        h.update(&blob.to_le_bytes());
    }
    h.update(&(root.len() as u64).to_le_bytes());
    h.update(root);
    h.update(state);
    h.digest128()
}

// ---- the writer ------------------------------------------------------------

enum Msg {
    Recipe(u128, Vec<u8>),
    Root(u128, Vec<u8>),
    Mark(Cow<'static, str>),
    Listed(u128, u128),
    Used(u128, u8, u32),
    Prepared(u128, Answer),
    Linked(u128, u128, u64),
    Flush(SyncSender<Result<(), Refusal>>),
}

/// The one thread that writes the files.
pub struct Writer {
    tx: Option<Sender<Msg>>,
    thread: Option<JoinHandle<()>>,
}

/// What the files said when they were opened.
pub struct Opened {
    pub recipes: Recipes,
    pub used: Used,
    pub prepared: Prepared,
}

fn refusal(error: &io::Error) -> Refusal {
    if error.kind() == io::ErrorKind::ResourceBusy { CACHE_IN_USE } else { CACHE_IO }
}

impl Writer {
    /// Opens the files under `root` and starts the thread; the prepared one is
    /// `driver`'s.
    ///
    /// Refusals: `cache-in-use` while another process writes them, `cache-io`.
    pub fn open(root: &Path, driver: Option<&Driver>) -> Result<(Self, Opened), Refusal> {
        let open = |path: &Path, header: &Header| LogFile::open(path, header).map_err(|error| refusal(&error));
        let (recipes_file, recipes) = open(&root.join(RECIPES_FILE), &RECIPES)?;
        let (used_file, used) = open(&root.join(USED_FILE), &USED)?;
        let (prepared_file, prepared) = driver.map(|driver| open(&driver.path(root), &driver.header())).transpose()?.unzip();
        let opened = Opened { recipes: Recipes::of(recipes), used: Used::of(&used), prepared: Prepared::of(&prepared.unwrap_or_default()) };
        let hashes = |map: &Map<usize>| map.iter().map(|(key, n)| (*key, crate::checksum(opened.recipes.body(*n)))).collect();
        let state = State {
            recipes: Out::new(recipes_file),
            used: Out::new(used_file),
            prepared: prepared_file.map(Out::new),
            seen: hashes(&opened.recipes.recipes),
            roots: hashes(&opened.recipes.roots),
            listed: opened.recipes.listed().collect(),
            uses: opened.used.clone(),
            answers: opened.prepared.answers.clone(),
            again: 0,
        };
        let (tx, rx) = mpsc::channel();
        let thread = std::thread::Builder::new().name("enginehook-pipeline-logs".into()).spawn(move || state.run(&rx)).map_err(|_| CACHE_IO)?;
        Ok((Self { tx: Some(tx), thread: Some(thread) }, opened))
    }

    fn send(&self, msg: Msg) {
        // Without the thread a record is lost, as when the PC stops.
        if let Some(tx) = &self.tx {
            let _ = tx.send(msg);
        }
    }

    /// The title asked for the recipe `key`. Written once.
    pub fn recipe(&self, key: u128, recipe: Vec<u8>) {
        self.send(Msg::Recipe(key, recipe));
    }

    /// The root signature that recipes name by `id`. Before those.
    pub fn root(&self, id: u128, blob: Vec<u8>) {
        self.send(Msg::Root(id, blob));
    }

    /// Writes down that something was done, behind all that was told before.
    pub fn mark(&self, mark: impl Into<Cow<'static, str>>) {
        self.send(Msg::Mark(mark.into()));
    }

    /// The record `id` of the pre-create list makes the pipeline `key`, which
    /// the title asked for.
    pub fn listed(&self, key: u128, id: u128) {
        self.send(Msg::Listed(key, id));
    }

    /// A draw used the pipeline `key` in `form` (0 to 3). Once per pipeline
    /// and session is enough.
    pub fn used(&self, key: u128, form: u8) {
        self.used_on(key, form, today());
    }

    /// [`Writer::used`] on `day` ([`today`]) instead of now: a use that another PC
    /// tells of.
    pub fn used_on(&self, key: u128, form: u8, day: u32) {
        debug_assert!(usize::from(form) < FORMS);
        self.send(Msg::Used(key, form, day));
    }

    /// The driver's answer for a driver key; of a writer that was given one.
    pub fn prepared(&self, key: u128, answer: Answer) {
        self.send(Msg::Prepared(key, answer));
    }

    /// The listed `record` is the driver key `key` in the build `walk`
    /// ([`Prepared::key_of`]). Written as told: whoever tells it has read the log.
    pub fn linked(&self, record: u128, key: u128, walk: u64) {
        self.send(Msg::Linked(record, key, walk));
    }

    /// Back once all that was told is on the disk, or by `deadline`
    /// (`cache-flush-timeout`).
    pub fn flush_until(&self, deadline: Instant) -> Result<(), Refusal> {
        if self.thread.as_ref().is_some_and(|thread| thread.thread().id() == std::thread::current().id()) {
            return Err(CACHE_FLUSH_ON_WRITER);
        }
        let (ack, done) = mpsc::sync_channel(1);
        self.send(Msg::Flush(ack));
        match done.recv_timeout(deadline.saturating_duration_since(Instant::now())) {
            Ok(result) => result,
            Err(RecvTimeoutError::Timeout) => Err(CACHE_FLUSH_TIMEOUT),
            Err(RecvTimeoutError::Disconnected) => Err(CACHE_WRITER_STOPPED),
        }
    }

    /// Registers the bounded flush for a `STRICT STOP` and the end of the
    /// title. Once, when it opens.
    pub fn flush_at_stop(&'static self, name: &'static str) {
        crate::flush_at_stop(name, |deadline| self.flush_until(deadline));
    }
}

impl Drop for Writer {
    fn drop(&mut self) {
        self.tx = None;
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

/// A file with what is to be written into it next.
struct Out {
    file: LogFile,
    next: Vec<Vec<u8>>,
    /// The system has records the disk may not have.
    dirty: bool,
}

impl Out {
    fn new(file: LogFile) -> Self {
        Self { file, next: Vec::new(), dirty: false }
    }

    /// Hands the records to the system. Those of a failed write stay for the
    /// next one.
    fn write(&mut self) -> io::Result<()> {
        if !self.next.is_empty() {
            self.file.append(self.next.iter().map(Vec::as_slice))?;
            self.next.clear();
            self.dirty = true;
        }
        Ok(())
    }

    fn sync(&mut self) -> io::Result<()> {
        if self.dirty {
            self.file.sync()?;
            self.dirty = false;
        }
        Ok(())
    }
}

struct State {
    recipes: Out,
    used: Out,
    prepared: Option<Out>,
    /// The hash of each recipe and root signature on record.
    seen: Map<u64>,
    roots: Map<u64>,
    listed: Map<u128>,
    uses: Used,
    answers: Map<Answer>,
    /// Compiles in play of what a finished walk had made, so far.
    again: u64,
}

/// Whether the `nth` compile in play of a pipeline a finished walk had made is
/// written out: the first 8, then each time the total doubles.
const fn told(nth: u64) -> bool {
    nth <= 8 || nth.is_power_of_two()
}

impl State {
    fn take(&mut self, msg: Msg, acks: &mut Vec<SyncSender<Result<(), Refusal>>>) {
        match msg {
            Msg::Recipe(key, recipe) => {
                let sum = crate::checksum(&recipe);
                if self.seen.insert(key, sum) != Some(sum) {
                    count!(LOG_RECIPES);
                    self.recipes.next.push(keyed(&[RECIPE], key, &recipe));
                }
            }
            Msg::Root(id, blob) => {
                let sum = crate::checksum(&blob);
                if self.roots.insert(id, sum) != Some(sum) {
                    self.recipes.next.push(keyed(&[ROOT], id, &blob));
                }
            }
            Msg::Mark(mark) => self.recipes.next.push([&[MARK], mark.as_bytes()].concat()),
            Msg::Listed(key, id) => {
                if self.listed.insert(key, id) != Some(id) {
                    count!(LOG_RECIPES);
                    self.recipes.next.push(keyed(&[LISTED], key, &id.to_le_bytes()));
                }
            }
            Msg::Used(key, form, day) => {
                if self.uses.news(key, form, day) {
                    count!(LOG_USES);
                    self.uses.take(key, 1 << form, day);
                    self.used.next.push(use_record(key, 1 << form, day));
                }
            }
            Msg::Prepared(key, answer) => {
                let had = self.answers.get(&key);
                // What a finished walk said is the surer word, and what was found is
                // no news of what a walk made.
                let less = matches!((&answer, had), (Answer::MadeInPlay | Answer::Found, Some(Answer::Made)));
                if less && answer == Answer::MadeInPlay && self.prepared.is_some() {
                    // The driver was to have it: it lost it, or took this long to find it.
                    self.again += 1;
                    if told(self.again) {
                        tracing::info!(key = %format_args!("{key:032x}"), nth = self.again, "pipeline log: the driver compiled in play what a finished walk had made");
                    }
                }
                if let Some(prepared) = &mut self.prepared
                    && had != Some(&answer)
                    && !less
                {
                    count!(LOG_PREPARED);
                    prepared.next.push(answer.encode(key));
                    self.answers.insert(key, answer);
                }
            }
            Msg::Linked(record, key, walk) => {
                if let Some(prepared) = &mut self.prepared {
                    count!(LOG_PREPARED);
                    prepared.next.push(link_record(record, key, walk));
                }
            }
            Msg::Flush(ack) => acks.push(ack),
        }
    }

    fn outs(&mut self) -> impl Iterator<Item = &mut Out> {
        [&mut self.recipes, &mut self.used].into_iter().chain(&mut self.prepared)
    }

    fn each(&mut self, f: impl Fn(&mut Out) -> io::Result<()>) -> Result<(), Refusal> {
        let mut result = Ok(());
        for out in self.outs() {
            if let Err(error) = f(out) {
                count!(LOG_FAILED);
                enginehook_telemetry::once! {
                    tracing::warn!(refusal = "pipeline-log-write", file = %out.file.path().display(), %error, "not written (first of the run); it is tried again");
                }
                result = Err(refusal(&error));
            }
        }
        result
    }

    fn run(mut self, rx: &Receiver<Msg>) {
        // Since when the system has something the disk may not have.
        let mut since: Option<Instant> = None;
        loop {
            let wait = since.map_or(Duration::from_secs(3600), |at| SYNC.saturating_sub(at.elapsed()));
            let mut acks = Vec::new();
            let mut ended = false;
            match rx.recv_timeout(wait) {
                Ok(msg) => {
                    self.take(msg, &mut acks);
                    while let Ok(msg) = rx.try_recv() {
                        self.take(msg, &mut acks);
                    }
                }
                Err(RecvTimeoutError::Timeout) => {}
                Err(RecvTimeoutError::Disconnected) => ended = true,
            }
            let mut result = self.each(Out::write);
            if self.outs().any(|out| out.dirty || !out.next.is_empty()) {
                since.get_or_insert_with(Instant::now);
            }
            if ended || !acks.is_empty() || since.is_some_and(|at| at.elapsed() >= SYNC) {
                result = result.and(self.each(Out::sync));
                // A disk that refuses is asked again after the same time.
                since = result.is_err().then(Instant::now);
            }
            for ack in acks {
                let _ = ack.send(result);
            }
            if ended {
                return;
            }
        }
    }
}

/// Writes `driver`'s answer for the driver key `key` into its prepared log under
/// `root`, for a process that has the logs not open. On the disk when it returns.
///
/// Refusals: as [`Writer::open`].
pub fn answered(root: &Path, driver: &Driver, key: u128, answer: &Answer) -> Result<(), Refusal> {
    let write = || {
        let (mut file, _) = LogFile::open(&driver.path(root), &driver.header())?;
        file.append([answer.encode(key).as_slice()])?;
        file.sync()
    };
    write().map_err(|error: io::Error| refusal(&error))
}

/// Takes out of `driver`'s prepared log under `root` what it says the driver
/// compiled: its cache was emptied. What the driver refused or died in stays, and
/// which record is which driver key: with the answers gone they say of none that
/// it was made.
///
/// Refusals: as [`Writer::open`].
pub fn forget_made(root: &Path, driver: &Driver) -> Result<(), Refusal> {
    let fail = |error: io::Error| refusal(&error);
    let prepared = Prepared::read(root, driver).map_err(fail)?;
    let failed = |answer: &Answer| !matches!(answer, Answer::Made | Answer::MadeInPlay | Answer::Found);
    if prepared.answers.values().all(failed) {
        return Ok(());
    }
    let stays = prepared.payloads(failed);
    anew(&driver.path(root), &driver.header(), stays.iter().map(Vec::as_slice)).map_err(fail)
}

// ---- compaction ------------------------------------------------------------

/// Writes each file under `root` anew of which more than a third says nothing
/// any more, and answers how many. For the launcher, with no game running:
/// a file somebody writes is refused (`cache-in-use`), the others are done.
pub fn compact(root: &Path, driver: Option<&Driver>) -> Result<usize, Refusal> {
    let fail = |error: io::Error| refusal(&error);
    let mut done = 0;
    let recipes = Recipes::read(root).map_err(fail)?;
    if worth_rewriting(recipes.contents.payloads().len(), recipes.live()) {
        let last = |n: usize, record: &[u8]| match (record[0], split_key(&record[1..])) {
            (RECIPE, Some((key, _))) => recipes.recipes.get(&key) == Some(&n),
            (ROOT, Some((key, _))) => recipes.roots.get(&key) == Some(&n),
            (LISTED, Some((key, _))) => recipes.listed.get(&key).is_some_and(|(last, _)| *last == n),
            _ => true,
        };
        let live = recipes.contents.payloads().enumerate().filter(|(n, record)| last(*n, record)).map(|(_, record)| record);
        anew(&root.join(RECIPES_FILE), &RECIPES, live).map_err(fail)?;
        done += 1;
    }
    let used = Used::read(root).map_err(fail)?;
    let payloads = used.payloads();
    if worth_rewriting(used.records, payloads.len()) {
        anew(&root.join(USED_FILE), &USED, payloads.iter().map(Vec::as_slice)).map_err(fail)?;
        done += 1;
    }
    if let Some(driver) = driver {
        let prepared = Prepared::read(root, driver).map_err(fail)?;
        if worth_rewriting(prepared.records, prepared.len() + prepared.links.len()) {
            let payloads = prepared.payloads(|_| true);
            anew(&driver.path(root), &driver.header(), payloads.iter().map(Vec::as_slice)).map_err(fail)?;
            done += 1;
        }
    }
    Ok(done)
}

/// [`log_file::rewrite`] of a file that nobody writes.
fn anew<'p>(path: &Path, header: &Header, payloads: impl IntoIterator<Item = &'p [u8]>) -> io::Result<()> {
    drop(LogFile::open(path, header)?);
    log_file::rewrite(path, header, payloads)
}

#[cfg(test)]
#[path = "pipeline_logs/tests.rs"]
mod tests;
