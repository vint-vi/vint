//! The reporter thread: once a second it samples every thread, logs the
//! busiest and appends all to `threads.tsv` and logs the process memory. The
//! `telemetry-memory` build also walks the address space, at 40 s, at stop and
//! in between: a walk holds the heap's lock and the title can stand still for
//! more than a second, so the other measuring builds never run one.

use std::collections::HashMap;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::OnceLock;
use std::time::{Duration, Instant};

trait Known {
    fn into_some_known(self) -> Option<(usize, String)>;
}
impl Known for (usize, String) {
    fn into_some_known(self) -> Option<(usize, String)> {
        (self.0 != 0).then_some(self)
    }
}

use enginehook_telemetry::roles::{self, Scanner};

use super::{Places, Row, Sample, THREADS_HEADER, TOP, attribute, categories, commit_pass, mem_line, mem_pass, rates, sys, thread_line, thread_tsv};

/// The first address-space pass runs this long after start.
const FIRST_PASS_AT: Duration = Duration::from_secs(40);

/// Whether this build walks the address space.
const MEMORY: bool = cfg!(feature = "telemetry-memory");

static STOPPED: AtomicBool = AtomicBool::new(false);
static REGIONS_FILE: OnceLock<PathBuf> = OnceLock::new();
static COMMIT_FILES: OnceLock<commit_pass::Files> = OnceLock::new();
static STARTED: OnceLock<Instant> = OnceLock::new();
static FINAL_PASS: AtomicBool = AtomicBool::new(false);

/// Starts the reporter writing `threads.tsv` and `memory.tsv` into `dir`, the
/// one writing `system.tsv`, and
/// with `telemetry-memory` also `mem-regions.tsv`, `commit-owners.tsv`,
/// `heap-owners.tsv` and `heap-sites.tsv`.
pub fn start(dir: &Path) {
    let started = *STARTED.get_or_init(Instant::now);
    super::system::start(dir, started);
    if MEMORY {
        let _ = COMMIT_FILES.set(commit_pass::create(dir));
        let _ = REGIONS_FILE.set(dir.join("mem-regions.tsv"));
    }
    let memory_file = dir.join("memory.tsv");
    categories::create(&memory_file);
    let threads_file = dir.join("threads.tsv");
    let spawned = std::thread::Builder::new()
        .name("telemetry-threads".into())
        .spawn(move || report(&threads_file, &memory_file));
    if let Err(error) = spawned {
        eprintln!("telemetry: thread profiler not started: {error}");
    }
}

/// Ends the reporter and writes the final address-space pass, once.
pub fn stop() {
    STOPPED.store(true, Ordering::Release);
    if MEMORY && !FINAL_PASS.swap(true, Ordering::AcqRel) {
        if let Some(path) = REGIONS_FILE.get() {
            mem_pass::write(path);
        }
        let mut processes = Vec::new();
        sys::context_switches(&mut processes);
        commit(sys::thread_ids().len(), true, true, &processes);
    }
}

/// One commit breakdown, now.
fn commit(threads: usize, heap_summary: bool, asked: bool, processes: &[u8]) {
    if let (Some(files), Some(started)) = (COMMIT_FILES.get(), STARTED.get()) {
        let _kept = enginehook_telemetry::hitch::work("telemetry/memory-pass", 0);
        commit_pass::write(files, started.elapsed().as_secs_f64(), threads, heap_summary, asked, processes);
    }
}

/// The role scanner's name for a thread, `None` for a thread it does not know
/// or that is neither the title's nor ours.
pub fn role_name(tid: u32) -> Option<&'static str> {
    roles::role_of(tid).filter(|role| *role != roles::Role::Other).map(roles::Role::name)
}

/// The scanner over the loaded title, once the adapter verified its rows.
fn role_scanner(title: (usize, usize)) -> Option<Scanner> {
    let facts = enginehook_adapter::thread_roles::facts()?.clone();
    Some(Scanner::new(roles::Facts { title, ..facts }, sys::own_image()))
}

/// Every thread's counters now; `buffer` keeps the system's process list.
fn samples(buffer: &mut Vec<u8>) -> Vec<Sample> {
    let switches = sys::context_switches(buffer);
    sys::thread_ids()
        .into_iter()
        .filter_map(sys::sample)
        .map(|mut s| {
            s.switches = switches.get(&s.tid).copied().unwrap_or(0);
            s
        })
        .collect()
}

fn report(threads_file: &Path, memory_file: &Path) {
    let mut tsv = std::fs::File::create(threads_file).ok().map(|file| enginehook_contract::privacy::Lines::new(std::io::BufWriter::new(file)));
    if let Some(file) = tsv.as_mut() {
        let _ = file.write_all(THREADS_HEADER.as_bytes());
    }
    let started = Instant::now();
    let mut last = started;
    let mut modules: HashMap<usize, (usize, String)> = HashMap::new();
    let mut buffer = Vec::new();
    // The first second's rates count from here, not from each thread's start.
    let mut previous: HashMap<u32, Sample> = samples(&mut buffer).into_iter().map(|s| (s.tid, s)).collect();
    let mut first_pass_done = false;
    let mut next_commit = started + commit_pass::EVERY;
    let mut next_early = started + commit_pass::EVERY_EARLY;
    // The scanner suspends a thread to name it: never the one it runs on.
    let own = sys::own_thread();
    let mut scanner: Option<Scanner> = None;
    while !STOPPED.load(Ordering::Acquire) {
        std::thread::sleep(Duration::from_secs(1));
        if STOPPED.load(Ordering::Acquire) {
            break;
        }
        let now = Instant::now();
        let elapsed = now.duration_since(last).as_secs_f64();
        last = now;
        let t = now.duration_since(started).as_secs_f64();

        let current = samples(&mut buffer);
        let rows = rates(&previous, &current, elapsed);
        let title = sys::title_range();
        if scanner.is_none() {
            scanner = title.and_then(role_scanner);
        }
        if let Some(scanner) = scanner.as_mut() {
            scanner.scan(current.iter().filter(|s| s.tid != own).map(|s| (s.tid, s.name.as_str(), s.start)));
        }
        let mut start_text = |row: &Row| -> String {
            let module = if title.is_some_and(|(base, size)| row.start >= base && row.start - base < size) {
                None
            } else {
                modules
                    .entry(row.start)
                    .or_insert_with(|| sys::module_of(row.start).unwrap_or((0, String::new())))
                    .clone()
                    .into_some_known()
            };
            let places = Places { title, module: module.as_ref().map(|(b, n)| (*b, n.as_str())) };
            attribute(row.start, &places)
        };
        let texts: HashMap<u32, String> = rows.iter().map(|r| (r.tid, start_text(r))).collect();
        let lookup = |row: &Row| texts.get(&row.tid).cloned().unwrap_or_default();
        enginehook_contract::elog!(perf, info, "{}", thread_line(t, &rows, &lookup, TOP));
        if let Some(file) = tsv.as_mut() {
            let _ = file.write_all(thread_tsv(t, &rows, &lookup, &|tid| role_name(tid).unwrap_or("other")).as_bytes());
            let _ = file.flush();
        }
        if let Some(mem) = sys::process_memory() {
            enginehook_contract::elog!(perf, info, "{}", mem_line(&mem));
            categories::write(memory_file, t, &mem, &buffer);
        }
        let first_pass = MEMORY && !first_pass_done && started.elapsed() >= FIRST_PASS_AT;
        let whole = MEMORY && (now >= next_commit || first_pass);
        if whole || (MEMORY && now >= next_early && started.elapsed() < commit_pass::EARLY) {
            next_early = now + commit_pass::EVERY_EARLY;
            if whole {
                next_commit = now + commit_pass::EVERY;
            }
            commit(current.len(), first_pass, whole, &buffer);
        }
        previous = current.into_iter().map(|s| (s.tid, s)).collect();
        if first_pass {
            first_pass_done = true;
            if let Some(path) = REGIONS_FILE.get() {
                mem_pass::write(path);
            }
        }
    }
}
