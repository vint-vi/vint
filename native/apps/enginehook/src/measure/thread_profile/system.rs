//! What the whole PC did in each second, the game apart from everything else
//! (`system.tsv`): without it a slow second caused by another program reads
//! like one of the game's. Its own thread, once a second: one read of the
//! process list and one of the Windows counters.

use std::collections::HashMap;
use std::fmt::Write as _;

pub const HEADER: &str = "t_s\tpc_cpu_pct\tgame_cpu_pct\tothers_cpu_pct\tready_threads\tclock_pct\tdpc_pct\tdisk_read_mib_s\tdisk_write_mib_s\tdisk_queue\tothers_gpu_3d_pct\tothers_gpu_compute_pct\tfocused\ttop_others_cpu\ttop_others_gpu\n";

/// Programs named in a row.
const NAMED: usize = 4;
/// A program below this share of the PC is not named.
const NAMED_LEAST: f64 = 0.3;

/// One process at one instant, its processor time in 100 ns units.
#[derive(Clone, Debug, PartialEq)]
pub struct Process {
    pub name: String,
    pub created: u64,
    pub busy: u64,
}

/// The processes of an answer of `NtQuerySystemInformation(
/// SystemProcessInformation)` (x64 records: next at 0, creation time at 0x20,
/// user and kernel time at 0x28 and 0x30, image name at 0x38, id at 0x50).
/// `base` is the address the buffer was filled at. Process 0 is the idle time.
pub fn processes(buffer: &[u8], base: usize) -> HashMap<u64, Process> {
    let word = |at: usize| Some(u64::from_le_bytes(buffer.get(at..at + 8)?.try_into().ok()?));
    let (mut at, mut out) = (0usize, HashMap::new());
    while let (Some(next), Some(created), Some(user), Some(kernel), Some(length), Some(name), Some(id)) =
        (word(at), word(at + 0x20), word(at + 0x28), word(at + 0x30), word(at + 0x38), word(at + 0x40), word(at + 0x50))
    {
        let text = (name as usize).checked_sub(base).and_then(|start| buffer.get(start..start.checked_add(length as u16 as usize)?));
        let units: Vec<u16> = text.unwrap_or_default().as_chunks::<2>().0.iter().map(|c| u16::from_le_bytes(*c)).collect();
        out.insert(id, Process { name: String::from_utf16_lossy(&units), created, busy: user + kernel });
        match next as u32 as usize {
            0 => break,
            next => at += next,
        }
    }
    out
}

/// The processor use between two lists, in percent of all processors.
#[derive(Debug, Default, PartialEq)]
pub struct Cpu {
    pub pc: f64,
    pub game: f64,
    pub others: f64,
    pub top: Vec<(String, f64)>,
}

/// `seconds` lie between the lists of a PC with `logical` processors. A
/// process that started or ended in between counts in `pc` and `others` only.
pub fn cpu(before: &HashMap<u64, Process>, now: &HashMap<u64, Process>, own: u64, seconds: f64, logical: usize) -> Cpu {
    let share = |id: &u64| {
        let (old, new) = (before.get(id)?, now.get(id)?);
        (old.created == new.created).then(|| new.busy.saturating_sub(old.busy) as f64 / 1e5 / seconds / logical as f64)
    };
    let pc = (100.0 - share(&0).unwrap_or(0.0)).clamp(0.0, 100.0);
    let game = share(&own).unwrap_or(0.0);
    let others = now.iter().filter(|(id, _)| **id != 0 && **id != own).filter_map(|(id, p)| Some((p.name.as_str(), share(id)?)));
    Cpu { pc, game, others: (pc - game).max(0.0), top: largest(others) }
}

/// The largest programs, those of one name summed.
pub fn largest<'a>(shares: impl Iterator<Item = (&'a str, f64)>) -> Vec<(String, f64)> {
    let mut by_name: HashMap<&str, f64> = HashMap::new();
    for (name, share) in shares {
        *by_name.entry(if name.is_empty() { "?" } else { name }).or_default() += share;
    }
    let mut top: Vec<_> = by_name.into_iter().filter(|(_, share)| *share >= NAMED_LEAST).map(|(n, s)| (n.to_owned(), s)).collect();
    top.sort_by(|a, b| b.1.total_cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
    top.truncate(NAMED);
    top
}

/// The process and engine (0: 3D, 1: compute) of a `GPU Engine` instance,
/// `pid_<id>_luid_..._engtype_<kind>`.
pub fn engine(instance: &str) -> Option<(u64, usize)> {
    let id = instance.strip_prefix("pid_")?.split('_').next()?.parse().ok()?;
    let kind = instance.split_once("engtype_")?.1;
    let class = if kind.starts_with("3D") {
        0
    } else if kind.starts_with("Compute") {
        1
    } else {
        return None;
    };
    Some((id, class))
}

/// The Windows counters of a row, `None` for one this PC does not answer.
#[derive(Debug, Default)]
pub struct Counters {
    pub single: [Option<f64>; SINGLE.len()],
    pub gpu: [f64; 2],
    pub gpu_top: Vec<(String, f64)>,
}

/// The single counters in column order, with what divides them.
pub const SINGLE: [(&str, f64); 6] = [
    ("\\System\\Processor Queue Length", 1.0),
    ("\\Processor Information(_Total)\\% Processor Performance", 1.0),
    ("\\Processor Information(_Total)\\% DPC Time", 1.0),
    ("\\PhysicalDisk(_Total)\\Disk Read Bytes/sec", 1_048_576.0),
    ("\\PhysicalDisk(_Total)\\Disk Write Bytes/sec", 1_048_576.0),
    ("\\PhysicalDisk(_Total)\\Current Disk Queue Length", 1.0),
];

pub fn row(t: f64, cpu: &Cpu, counters: &Counters, focused: bool) -> String {
    let names = |top: &[(String, f64)]| {
        let named: Vec<_> = top.iter().map(|(name, share)| format!("{} {share:.1}", name.replace(['\t', '\n'], " "))).collect();
        if named.is_empty() { "-".to_owned() } else { named.join(", ") }
    };
    let mut out = format!("{t:.1}\t{:.1}\t{:.1}\t{:.1}", cpu.pc, cpu.game, cpu.others);
    for value in &counters.single {
        let _ = match value {
            Some(value) => write!(out, "\t{value:.1}"),
            None => write!(out, "\t"),
        };
    }
    let [graphics, compute] = counters.gpu;
    let _ = writeln!(out, "\t{graphics:.1}\t{compute:.1}\t{}\t{}\t{}", u8::from(focused), names(&cpu.top), names(&counters.gpu_top));
    out
}

#[cfg(windows)]
pub use live::start;

#[cfg(windows)]
mod live {
    use std::collections::HashMap;
    use std::io::Write;
    use std::path::Path;
    use std::time::{Duration, Instant};

    use windows_sys::Win32::UI::WindowsAndMessaging::{GetForegroundWindow, GetWindowThreadProcessId};

    use super::super::sys;
    use super::{Counters, HEADER, Process, SINGLE, cpu, engine, largest, processes, row};

    #[link(name = "pdh", kind = "raw-dylib")]
    unsafe extern "system" {
        fn PdhOpenQueryW(source: *const u16, user: usize, query: *mut isize) -> u32;
        fn PdhAddEnglishCounterW(query: isize, path: *const u16, user: usize, counter: *mut isize) -> u32;
        fn PdhCollectQueryData(query: isize) -> u32;
        fn PdhGetFormattedCounterValue(counter: isize, format: u32, kind: *mut u32, value: *mut Value) -> u32;
        fn PdhGetFormattedCounterArrayW(counter: isize, format: u32, bytes: *mut u32, count: *mut u32, items: *mut Item) -> u32;
    }

    /// `PDH_FMT_COUNTERVALUE` with a `double` value.
    #[repr(C)]
    #[derive(Default)]
    struct Value {
        status: u32,
        value: f64,
    }

    /// `PDH_FMT_COUNTERVALUE_ITEM_W` with a `double` value.
    #[repr(C)]
    struct Item {
        name: *const u16,
        value: Value,
    }

    /// `PDH_FMT_DOUBLE | PDH_FMT_NOCAP100`.
    const FORMAT: u32 = 0x0000_8200;
    const PDH_MORE_DATA: u32 = 0x8000_07D2;

    struct Query {
        query: isize,
        single: [Option<isize>; SINGLE.len()],
        engines: Option<isize>,
        buffer: Vec<u64>,
    }

    impl Query {
        fn open() -> Option<Self> {
            let mut query = 0isize;
            // SAFETY: a live out pointer; a null source names the live system.
            if unsafe { PdhOpenQueryW(std::ptr::null(), 0, &mut query) } != 0 {
                return None;
            }
            let add = |path: &str| {
                let path: Vec<u16> = path.encode_utf16().chain([0]).collect();
                let mut counter = 0isize;
                // SAFETY: a live query, a NUL-terminated path, a live out pointer.
                (unsafe { PdhAddEnglishCounterW(query, path.as_ptr(), 0, &mut counter) } == 0).then_some(counter)
            };
            let single = SINGLE.map(|(path, _)| add(path));
            let engines = add("\\GPU Engine(*)\\Utilization Percentage");
            // SAFETY: a live query; the first collect only primes the rates.
            unsafe { PdhCollectQueryData(query) };
            Some(Self { query, single, engines, buffer: Vec::new() })
        }

        fn read(&mut self, names: &HashMap<u64, Process>, own: u64) -> Counters {
            let mut out = Counters::default();
            // SAFETY: a live query.
            if unsafe { PdhCollectQueryData(self.query) } != 0 {
                return out;
            }
            for ((slot, counter), (_, divisor)) in out.single.iter_mut().zip(self.single).zip(SINGLE) {
                let mut value = Value::default();
                // SAFETY: a live counter and a live out pointer; no kind asked.
                let answered = counter.is_some_and(|c| unsafe { PdhGetFormattedCounterValue(c, FORMAT, std::ptr::null_mut(), &mut value) } == 0);
                *slot = (answered && value.status <= 1).then_some(value.value / divisor);
            }
            let mut shares: Vec<(&str, f64)> = Vec::new();
            for (id, class, share) in self.engines() {
                if id != own {
                    out.gpu[class] += share;
                    shares.push((names.get(&id).map_or("", |p| p.name.as_str()), share));
                }
            }
            out.gpu_top = largest(shares.into_iter());
            out
        }

        /// The use of every process and GPU engine, as [`engine`] names them.
        fn engines(&mut self) -> Vec<(u64, usize, f64)> {
            let Some(counter) = self.engines else { return Vec::new() };
            let (mut bytes, mut count) = (0u32, 0u32);
            // SAFETY: a live counter; a null buffer asks the size.
            if unsafe { PdhGetFormattedCounterArrayW(counter, FORMAT, &mut bytes, &mut count, std::ptr::null_mut()) } != PDH_MORE_DATA {
                return Vec::new();
            }
            self.buffer.clear();
            self.buffer.resize((bytes as usize).div_ceil(8) + 1, 0);
            // SAFETY: a buffer of at least `bytes` bytes, 8-aligned.
            if unsafe { PdhGetFormattedCounterArrayW(counter, FORMAT, &mut bytes, &mut count, self.buffer.as_mut_ptr().cast()) } != 0 {
                return Vec::new();
            }
            // SAFETY: PDH wrote `count` items at the buffer's start.
            let items = unsafe { std::slice::from_raw_parts(self.buffer.as_ptr().cast::<Item>(), count as usize) };
            let of = |item: &Item| {
                // SAFETY: a NUL-terminated name inside the same buffer.
                let name = unsafe { std::slice::from_raw_parts(item.name, (0..).take_while(|&k| *item.name.add(k) != 0).count()) };
                engine(&String::from_utf16_lossy(name)).map(|(id, class)| (id, class, item.value.value))
            };
            items.iter().filter(|i| i.value.status <= 1 && i.value.value > 0.0 && !i.name.is_null()).filter_map(of).collect()
        }
    }

    fn focused() -> bool {
        let mut id = 0u32;
        // SAFETY: no arguments; a null window answers thread 0 and leaves `id`.
        unsafe { GetWindowThreadProcessId(GetForegroundWindow(), &mut id) };
        id == std::process::id()
    }

    /// Starts the thread writing `dir/system.tsv`.
    pub fn start(dir: &Path, started: Instant) {
        let path = dir.join("system.tsv");
        let spawned = std::thread::Builder::new().name("telemetry-system".into()).spawn(move || match std::fs::File::create(&path) {
            Ok(file) => run(enginehook_contract::privacy::Lines::new(std::io::BufWriter::new(file)), started),
            Err(error) => eprintln!("telemetry: system.tsv not created: {error}"),
        });
        if let Err(error) = spawned {
            eprintln!("telemetry: system report not started: {error}");
        }
    }

    fn run(mut out: impl Write, started: Instant) {
        let own = u64::from(std::process::id());
        let logical = std::thread::available_parallelism().map_or(1, usize::from);
        let mut query = Query::open();
        let mut buffer = Vec::new();
        let mut list = || {
            sys::context_switches(&mut buffer);
            (Instant::now(), processes(&buffer, buffer.as_ptr() as usize))
        };
        let (mut last, mut before) = list();
        let _ = out.write_all(HEADER.as_bytes());
        loop {
            std::thread::sleep(Duration::from_secs(1));
            let (now, current) = list();
            let used = cpu(&before, &current, own, now.duration_since(last).as_secs_f64(), logical);
            let counters = query.as_mut().map(|q| q.read(&current, own)).unwrap_or_default();
            let t = now.duration_since(started).as_secs_f64();
            if out.write_all(row(t, &used, &counters, focused()).as_bytes()).and_then(|()| out.flush()).is_err() {
                return;
            }
            (last, before) = (now, current);
        }
    }
}
