//! The sampling profiler by thread role (measuring build, on the same
//! `ENGINEHOOK_SAMPLER=1` request): what each kind of thread does, split into
//! title code, our code, the D3D12 runtime, the driver, other system code,
//! kernel calls and waits. The app names the threads ([`RoleOf`]); an unnamed
//! thread is not sampled.
//!
//! Every [`WINDOW`] the counts since the last window are appended to
//! `profile-roles.tsv` (one row per role) and `profile-stacks.tsv` (the top
//! functions of each role), then start again, so a report can keep the seconds
//! of gameplay. Windows carry the raw time stamp counter.
//!
//! A thread is suspended for a copy of its stack only when it ran since its
//! last sample: `QueryThreadCycleTime` tells, and a thread still in the wait it
//! was last seen in counts as waiting there.

use std::collections::HashMap;
use std::fmt::Write as _;

use windows_sys::Win32::System::WindowsProgramming::QueryThreadCycleTime;

use super::*;

mod focus;
mod ours;

/// The role of a thread id, `None` for a thread not to sample.
pub type RoleOf = fn(u32) -> Option<&'static str>;

const DEFAULT_HZ: u32 = 200;
const WINDOW: Duration = Duration::from_secs(10);
/// A thread that ran fewer cycles than this since its last sample did no more
/// than the suspension itself and a short wake.
const STILL: u64 = 40_000;
/// Rows of each table of each role in `profile-stacks.tsv`.
const ROWS: usize = 25;

/// Where a sample's time goes.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
enum Class {
    Title,
    Ours,
    D3d12,
    Driver,
    System,
    Kernel,
    Wait,
}

const CLASSES: [(Class, &str); 7] = [
    (Class::Title, "title"),
    (Class::Ours, "ours"),
    (Class::D3d12, "d3d12"),
    (Class::Driver, "driver"),
    (Class::System, "system"),
    (Class::Kernel, "kernel"),
    (Class::Wait, "wait"),
];

/// The class of a host module by file name.
fn of_module(file: &str) -> Class {
    let file = file.to_ascii_lowercase();
    if ["d3d12", "dxgi", "d3d11", "dxcore"].iter().any(|p| file.starts_with(p)) {
        Class::D3d12
    } else if ["amd", "ati", "nvwgf", "nvoglv", "igd"].iter().any(|p| file.starts_with(p)) {
        Class::Driver
    } else {
        Class::System
    }
}

/// What the instruction before a sampled `rip` says of the thread.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Leaf {
    Code,
    /// In a system call: not a wait.
    Syscall,
    /// In a wait system call, or in `mwaitx`.
    Wait,
}

fn leaf_of(before: [u8; 3], in_wait_stub: bool) -> Leaf {
    match before {
        _ if in_wait_stub => Leaf::Wait,
        [0x0f, 0x01, 0xfb] => Leaf::Wait,
        [_, 0x0f, 0x05] => Leaf::Syscall,
        _ => Leaf::Code,
    }
}

/// The class of a stack: its innermost frame outside the system modules owns
/// running time; `owners` are the frames' classes, innermost first.
fn class_of(leaf: Leaf, owners: impl IntoIterator<Item = Class>) -> Class {
    match leaf {
        Leaf::Wait => Class::Wait,
        Leaf::Syscall => Class::Kernel,
        Leaf::Code => owners.into_iter().find(|c| *c != Class::System).unwrap_or(Class::System),
    }
}

/// Address ranges of the system calls a waiting thread sits in.
fn wait_stubs() -> Vec<(u64, u64)> {
    use windows_sys::Win32::System::LibraryLoader::{GetModuleHandleA, GetProcAddress};
    /// Bytes of one system call stub.
    const STUB: u64 = 0x20;
    let names = [
        c"NtWaitForSingleObject",
        c"NtWaitForMultipleObjects",
        c"NtWaitForAlertByThreadId",
        c"NtWaitForKeyedEvent",
        c"NtDelayExecution",
        c"NtSignalAndWaitForSingleObject",
        c"NtRemoveIoCompletion",
        c"NtRemoveIoCompletionEx",
        c"NtWaitForWorkViaWorkerFactory",
        c"NtYieldExecution",
    ];
    // SAFETY: queries on the always-loaded ntdll with NUL-terminated names.
    let ntdll = unsafe { GetModuleHandleA(c"ntdll.dll".as_ptr().cast()) };
    names
        .iter()
        .filter_map(|name| unsafe { GetProcAddress(ntdll, name.as_ptr().cast()) })
        .map(|at| (at as usize as u64, at as usize as u64 + STUB))
        .collect()
}

/// The three bytes before `rip`, zeroes when unreadable.
fn before(rip: u64) -> [u8; 3] {
    let mut bytes = [0u8; 3];
    let mut read = 0;
    // SAFETY: a live out buffer; the call fails on an unreadable source.
    unsafe {
        ReadProcessMemory(GetCurrentProcess(), rip.wrapping_sub(3) as usize as *const c_void, bytes.as_mut_ptr().cast(), 3, &mut read)
    };
    bytes
}

fn cycles(thread: HANDLE) -> u64 {
    let mut cycles = 0;
    // SAFETY: a thread handle with query access and a live out value.
    unsafe { QueryThreadCycleTime(thread, &mut cycles) };
    cycles
}

fn tsc() -> u64 {
    // SAFETY: every x86-64 processor has it.
    unsafe { core::arch::x86_64::_rdtsc() }
}

struct Thread {
    handle: HANDLE,
    role: &'static str,
    /// Cycles at the last sample, and at the start of the window.
    seen: u64,
    window: u64,
    /// The stack of the last sample when it was a wait.
    waiting: Option<Box<[u64]>>,
}

#[derive(Default)]
struct RoleCounts {
    stacks: HashMap<(Class, Box<[u64]>), u64>,
    threads: usize,
    cycles: u64,
}

pub(super) struct RoleSampler {
    hz: u32,
    dir: PathBuf,
    role: RoleOf,
    threads: HashMap<u32, Thread>,
    counts: BTreeMap<&'static str, RoleCounts>,
    classes: HashMap<u64, Class>,
    waits: Vec<(u64, u64)>,
    buffers: Buffers,
    names: Names,
    /// The title functions looked at closely ([`focus`]); none: no such files.
    focus: Vec<(u64, u64)>,
    /// Parts of the names of this program's functions looked at closely ([`ours`]).
    ours: Vec<String>,
    window: u64,
    from: u64,
    rounds: u64,
    suspensions: u64,
    cost: Duration,
}

impl RoleSampler {
    fn new(hz: u32, dir: PathBuf, role: RoleOf, focus: Vec<(u64, u64)>, ours: Vec<String>) -> Self {
        Self {
            focus,
            ours,
            hz,
            dir,
            role,
            threads: HashMap::new(),
            counts: BTreeMap::new(),
            classes: HashMap::new(),
            waits: wait_stubs(),
            buffers: Buffers::new(),
            names: Names::new(),
            window: 0,
            from: tsc(),
            rounds: 0,
            suspensions: 0,
            cost: Duration::ZERO,
        }
    }

    /// Opens new threads, drops ended ones and takes role changes.
    fn list(&mut self) {
        let ids: HashSet<u32> = threads_but_this().into_iter().collect();
        let gone: Vec<u32> = self.threads.keys().copied().filter(|id| !ids.contains(id)).collect();
        for id in gone {
            self.drop_thread(id);
        }
        for id in ids {
            let Some(role) = (self.role)(id) else { continue };
            if self.threads.get(&id).is_some_and(|t| t.role == role) {
                continue;
            }
            self.drop_thread(id);
            // SAFETY: plain open of a thread of this process.
            let handle = unsafe { OpenThread(THREAD_SUSPEND_RESUME | THREAD_GET_CONTEXT | THREAD_QUERY_INFORMATION, 0, id) };
            if !handle.is_null() {
                let now = cycles(handle);
                self.threads.insert(id, Thread { handle, role, seen: now.wrapping_sub(STILL), window: now, waiting: None });
            }
        }
    }

    fn drop_thread(&mut self, id: u32) {
        if let Some(t) = self.threads.remove(&id) {
            let counts = self.counts.entry(t.role).or_default();
            counts.threads += 1;
            counts.cycles += cycles(t.handle).saturating_sub(t.window);
            // SAFETY: the handle `list` opened, closed once.
            unsafe { CloseHandle(t.handle) };
        }
    }

    fn round(&mut self) {
        let began = Instant::now();
        for t in self.threads.values_mut() {
            let now = cycles(t.handle);
            let still = now.saturating_sub(t.seen) < STILL;
            t.seen = now;
            let counts = self.counts.entry(t.role).or_default();
            if still && let Some(stack) = &t.waiting {
                *counts.stacks.entry((Class::Wait, stack.clone())).or_default() += 1;
                continue;
            }
            self.suspensions += 1;
            if !sample(t.handle, &mut self.buffers) {
                continue;
            }
            let frames = &self.buffers.frames;
            let rip = frames[0];
            let stub = self.waits.iter().any(|(begin, end)| (*begin..*end).contains(&rip));
            let classes = &mut self.classes;
            let class = class_of(
                leaf_of(before(rip), stub),
                frames.iter().map(|&at| *classes.entry(at).or_insert_with(|| of_address(at))),
            );
            let stack: Box<[u64]> = frames.as_slice().into();
            t.waiting = (class == Class::Wait).then(|| stack.clone());
            *counts.stacks.entry((class, stack)).or_default() += 1;
        }
        self.cost += began.elapsed();
        self.rounds += 1;
    }

    /// Appends the window to both tables and starts the next.
    fn write(&mut self, seconds: f64) -> std::io::Result<()> {
        let to = tsc();
        let ticks_per_ms = (to - self.from) as f64 / (seconds * 1e3).max(1e-9);
        for t in self.threads.values_mut() {
            let counts = self.counts.entry(t.role).or_default();
            counts.threads += 1;
            let now = cycles(t.handle);
            counts.cycles += now.saturating_sub(t.window);
            t.window = now;
        }
        let (mut roles, mut stacks) = (String::new(), String::new());
        let (mut focus_addresses, mut focus_stacks) = (String::new(), String::new());
        let mut ours_addresses = String::new();
        for (role, counts) in std::mem::take(&mut self.counts) {
            let samples: u64 = counts.stacks.values().sum();
            if samples == 0 {
                continue;
            }
            let _ = write!(
                roles,
                "{}\t{}\t{to}\t{role}\t{}\t{}\t{samples}\t{:.1}",
                self.window,
                self.from,
                counts.threads,
                self.rounds,
                counts.cycles as f64 / ticks_per_ms
            );
            for (class, _) in CLASSES {
                let n: u64 = counts.stacks.iter().filter(|((c, _), _)| *c == class).map(|(_, n)| n).sum();
                let _ = write!(roles, "\t{n}");
            }
            let _ = writeln!(
                roles,
                "\t{:.2}\t{:.2}",
                self.cost.as_secs_f64() * 100.0 / seconds.max(1e-9),
                self.buffers.held.as_secs_f64() * 1e6 / self.suspensions.max(1) as f64
            );
            for (table, rows) in self.tables(&counts, ROWS) {
                for (function, n) in rows {
                    let _ = writeln!(stacks, "{}\t{role}\t{table}\t{n}\t{samples}\t{}", self.window, clean_cell(&function));
                }
            }
            if !self.focus.is_empty() {
                self.focused(role, &counts, &mut focus_addresses, &mut focus_stacks);
            }
            if !self.ours.is_empty() {
                self.own_focused(role, &counts, &mut ours_addresses);
            }
        }
        append(&self.dir.join("profile-roles.tsv"), &roles)?;
        append(&self.dir.join("profile-stacks.tsv"), &stacks)?;
        if !self.focus.is_empty() {
            append(&self.dir.join(FOCUS_ADDRESSES), &focus_addresses)?;
            append(&self.dir.join(FOCUS_STACKS), &focus_stacks)?;
        }
        if !self.ours.is_empty() {
            append(&self.dir.join(OURS_ADDRESSES), &ours_addresses)?;
        }
        self.window += 1;
        self.rounds = 0;
        self.suspensions = 0;
        self.cost = Duration::ZERO;
        self.buffers.held = Duration::ZERO;
        self.from = tsc();
        Ok(())
    }

    /// `own` (running, by the function that owns the sample), `inside`
    /// (running, anywhere on the stack) and `wait` (waiting, by the innermost
    /// function outside the system).
    fn tables(&mut self, counts: &RoleCounts, rows: usize) -> [(&'static str, Vec<(String, u64)>); 3] {
        let mut own: HashMap<String, u64> = HashMap::new();
        let mut inside: HashMap<String, u64> = HashMap::new();
        let mut wait: HashMap<String, u64> = HashMap::new();
        for ((class, stack), n) in &counts.stacks {
            let names: Vec<String> = named(stack, &mut |a| self.names.of(a)).into_iter().map(|name| name.function).collect();
            let owner = stack
                .iter()
                .position(|at| self.classes.get(at).is_some_and(|c| *c != Class::System))
                .unwrap_or(0);
            if *class == Class::Wait {
                *wait.entry(names[owner].clone()).or_default() += n;
                continue;
            }
            *own.entry(names[owner].clone()).or_default() += n;
            let once: HashSet<&String> = names.iter().collect();
            for name in once {
                *inside.entry(name.clone()).or_default() += n;
            }
        }
        [("own", first(own, rows)), ("inside", first(inside, rows)), ("wait", first(wait, rows))]
    }

    /// The window's rows of the two focus files for one role: the running
    /// stacks of `counts` that pass through a focus range.
    fn focused(&mut self, role: &str, counts: &RoleCounts, addresses: &mut String, stacks: &mut String) {
        let mut found = focus::Addresses::new();
        let mut through = RoleCounts::default();
        let mut frames: Vec<Option<u64>> = Vec::with_capacity(DEPTH);
        for ((class, stack), n) in counts.stacks.iter().filter(|((class, _), _)| *class != Class::Wait) {
            frames.clear();
            frames.extend(stack.iter().enumerate().map(|(depth, &at)| {
                let at = if depth == 0 { at } else { at.saturating_sub(1) };
                crate::load::threads::title_image_at(at as usize).map(|image| at - image as u64)
            }));
            if focus::through(&self.focus, &frames) {
                focus::add(&self.focus, &frames, *n, &mut found);
                through.stacks.insert((*class, stack.clone()), *n);
            }
        }
        let samples: u64 = through.stacks.values().sum();
        for ((range, at, leaf), n) in found {
            let _ = writeln!(addresses, "{}\t{role}\t{range:#x}\t{at:#x}\t{}\t{n}\t{samples}", self.window, u8::from(leaf));
        }
        for (table, rows) in self.tables(&through, usize::MAX) {
            for (function, n) in rows {
                let _ = writeln!(stacks, "{}\t{role}\t{table}\t{n}\t{samples}\t{}", self.window, clean_cell(&function));
            }
        }
    }

    /// The window's rows of the file of this program's functions for one role.
    fn own_focused(&mut self, role: &str, counts: &RoleCounts, rows: &mut String) {
        use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
        // SAFETY: a null name asks for the program's own image, never freed.
        let image = unsafe { GetModuleHandleW(std::ptr::null()) } as usize as u64;
        let mut found = ours::Addresses::new();
        // Whether a frame is in this program's own image.
        let mut inside: HashMap<u64, bool> = HashMap::new();
        for ((_, stack), n) in counts.stacks.iter().filter(|((class, _), _)| *class != Class::Wait) {
            for (depth, &at) in stack.iter().enumerate() {
                // Not from `classes`: a round fills it only down to the frame
                // that owns the stack, and the frames further out count here.
                if !*inside.entry(at).or_insert_with(|| matches!(module_of(at), Some((_, true)))) {
                    continue;
                }
                let at = if depth == 0 { at } else { at.saturating_sub(1) };
                let name = self.names.of(at);
                if self.ours.iter().any(|part| name.function.contains(part.as_str())) {
                    ours::add(&mut found, name.function, at - image, depth == 0, name.line, *n);
                }
            }
        }
        for ((function, at, leaf), (n, line)) in found {
            let _ = writeln!(
                rows,
                "{}\t{role}\t{at:#x}\t{}\t{n}\t{}\t{}",
                self.window,
                u8::from(leaf),
                clean_cell(&line),
                clean_cell(&function)
            );
        }
    }

    pub(super) fn run(mut self) {
        raise_priority();
        let period = Duration::from_secs_f64(1.0 / f64::from(self.hz));
        let mut next = Instant::now();
        let mut list_at = next;
        let mut began = next;
        self.from = tsc();
        loop {
            let stopping = STOP.load(Ordering::SeqCst);
            let now = Instant::now();
            if stopping || now - began >= WINDOW {
                if let Err(e) = self.write((now - began).as_secs_f64()) {
                    tracing::warn!(dir = %self.dir.display(), error = %e, "the role profile was not written");
                }
                if stopping {
                    break;
                }
                began = Instant::now();
                next = began;
            }
            if now >= list_at {
                self.list();
                list_at = now + LIST_EVERY;
            }
            self.round();
            next += period;
            let now = Instant::now();
            if next > now {
                std::thread::sleep(next - now);
            } else {
                next = now;
            }
        }
        for t in self.threads.values() {
            // SAFETY: handles `list` opened, closed once: the loop ended.
            unsafe { CloseHandle(t.handle) };
        }
        DONE.store(true, Ordering::SeqCst);
    }
}

fn of_address(address: u64) -> Class {
    if crate::load::threads::title_image_at(address as usize).is_some() {
        return Class::Title;
    }
    match module_of(address) {
        Some((_, true)) => Class::Ours,
        Some((file, false)) => of_module(&file),
        // Title or hook code outside any module: our trampolines.
        None => Class::Ours,
    }
}

fn first(counts: HashMap<String, u64>, most: usize) -> Vec<(String, u64)> {
    let mut rows: Vec<(String, u64)> = counts.into_iter().collect();
    rows.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
    rows.truncate(most);
    rows
}

fn clean_cell(s: &str) -> String {
    s.replace(['\t', '\n', '\r'], " ")
}

fn append(path: &Path, text: &str) -> std::io::Result<()> {
    std::fs::OpenOptions::new().append(true).open(path)?.write_all(enginehook_contract::privacy::scrub(text).as_bytes())
}

const FOCUS_ADDRESSES: &str = "profile-focus-addresses.tsv";
const FOCUS_STACKS: &str = "profile-focus-stacks.tsv";
const OURS_ADDRESSES: &str = "profile-ours-addresses.tsv";
const OURS_HEADER: &str = "window\trole\taddress\tleaf\tsamples\tline\tfunction\n";

fn headers() -> [(&'static str, String); 2] {
    let classes: String = CLASSES.iter().map(|(_, name)| format!("\t{name}")).collect();
    [
        (
            "profile-roles.tsv",
            format!("window\ttsc_begin\ttsc_end\trole\tthreads\trounds\tsamples\tcpu_ms{classes}\tsampler_core_pct\theld_us\n"),
        ),
        ("profile-stacks.tsv", "window\trole\ttable\tsamples\trole_samples\tfunction\n".to_owned()),
    ]
}

/// Starts the role sampler into `dir()` when `ENGINEHOOK_SAMPLER=1`;
/// `ENGINEHOOK_SAMPLER_HZ` sets its rate, `ENGINEHOOK_SAMPLER_FOCUS` the title
/// functions it looks at closely ([`focus`]) and those of this program ([`ours`]).
pub fn sample_roles_on_request(dir: impl FnOnce() -> Option<PathBuf>, role: RoleOf) {
    let Some(dir) = requested(dir) else { return };
    let hz = std::env::var("ENGINEHOOK_SAMPLER_HZ").ok();
    let hz = if hz.is_some() { asked(hz.as_deref(), None).hz } else { DEFAULT_HZ };
    for (file, header) in headers() {
        if let Err(e) = std::fs::write(dir.join(file), header) {
            tracing::warn!(dir = %dir.display(), error = %e, "ENGINEHOOK_SAMPLER=1: not sampling");
            return;
        }
    }
    let focus = std::env::var("ENGINEHOOK_SAMPLER_FOCUS").unwrap_or_default();
    let (focus, ours) = (focus::ranges(&focus), ours::names(&focus));
    if !focus.is_empty() {
        let files = [
            (FOCUS_ADDRESSES, "window\trole\trange\taddress\tleaf\tsamples\tfocus_samples\n"),
            (FOCUS_STACKS, "window\trole\ttable\tsamples\tfocus_samples\tfunction\n"),
        ];
        for (file, header) in files {
            if let Err(e) = std::fs::write(dir.join(file), header) {
                tracing::warn!(dir = %dir.display(), error = %e, "ENGINEHOOK_SAMPLER_FOCUS: not sampling");
                return;
            }
        }
    }
    if !ours.is_empty()
        && let Err(e) = std::fs::write(dir.join(OURS_ADDRESSES), OURS_HEADER)
    {
        tracing::warn!(dir = %dir.display(), error = %e, "ENGINEHOOK_SAMPLER_FOCUS: not sampling");
        return;
    }
    tracing::info!(hz, ranges = focus.len(), ours = ours.len(), dir = %dir.display(), "role sampler on");
    launch(move || RoleSampler::new(hz, dir, role, focus, ours).run());
}

#[cfg(test)]
mod tests;
