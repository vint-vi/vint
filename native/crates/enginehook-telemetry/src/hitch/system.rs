//! What the system counts about the processes: read a few times a second on
//! the reporter thread, never on the frame path.

use windows_sys::Wdk::System::SystemInformation::NtQuerySystemInformation;
use windows_sys::Win32::System::ProcessStatus::{K32GetProcessMemoryInfo, PROCESS_MEMORY_COUNTERS};
use windows_sys::Win32::System::Threading::{GetCurrentProcess, GetCurrentProcessId};

const SYSTEM_PROCESS_INFORMATION: i32 = 5;
const LENGTH_MISMATCH: i32 = 0xC000_0004_u32 as i32;

/// One process at one reading.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Process {
    pub pid: u32,
    pub name: String,
    /// Kernel and user time, in 100 ns.
    pub cpu: u64,
    pub hard_faults: u32,
    pub read: u64,
    pub written: u64,
}

/// Every process, and the context switches of this one's threads.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Reading {
    /// TSC when the list was read.
    pub at: u64,
    pub own: u32,
    pub processes: Vec<Process>,
    pub switches: Vec<(u32, u32)>,
}

/// Page faults since the process started and the resident bytes.
#[inline]
pub fn memory() -> Option<(u32, u64)> {
    // SAFETY: plain data, for which zeroes is a value.
    let mut counters: PROCESS_MEMORY_COUNTERS = unsafe { std::mem::zeroed() };
    let size = size_of::<PROCESS_MEMORY_COUNTERS>() as u32;
    // SAFETY: the process's own pseudo handle and a live out structure of `size` bytes.
    let ok = unsafe { K32GetProcessMemoryInfo(GetCurrentProcess(), &mut counters, size) } != 0;
    ok.then_some((counters.PageFaultCount, counters.WorkingSetSize as u64))
}

/// One reading into `buffer` (grown as needed).
pub fn read(buffer: &mut Vec<u64>) -> Option<Reading> {
    let mut needed = 0u32;
    for _ in 0..4 {
        let bytes = (buffer.len() * 8) as u32;
        // SAFETY: `buffer` is writable for `bytes` bytes.
        let status = unsafe { NtQuerySystemInformation(SYSTEM_PROCESS_INFORMATION, buffer.as_mut_ptr().cast(), bytes, &mut needed) };
        if status == LENGTH_MISMATCH {
            buffer.resize((needed as usize + (128 << 10)) / 8, 0);
            continue;
        }
        if status < 0 {
            return None;
        }
        let base = buffer.as_ptr() as usize;
        // SAFETY: the bytes of a live `Vec<u64>`.
        let list = unsafe { std::slice::from_raw_parts(buffer.as_ptr().cast::<u8>(), buffer.len() * 8) };
        // SAFETY: no arguments.
        let own = unsafe { GetCurrentProcessId() };
        return Some(Reading { at: crate::clock::ticks(), ..parse(list, base, own) });
    }
    None
}

/// Reads the system's process list (x64: records of 0x100 bytes followed by
/// 0x50 bytes per thread). `base`: the address the list was written to, which
/// its name pointers count from.
pub fn parse(list: &[u8], base: usize, own: u32) -> Reading {
    let u32_at = |at: usize| list.get(at..at + 4).map_or(0, |b| u32::from_le_bytes([b[0], b[1], b[2], b[3]]));
    let u64_at = |at: usize| u64::from(u32_at(at)) | u64::from(u32_at(at + 4)) << 32;
    let mut out = Reading { own, ..Reading::default() };
    let mut at = 0;
    while at + 0x100 <= list.len() {
        let pid = u64_at(at + 0x50) as u32;
        let length = (u32_at(at + 0x38) & 0xffff) as usize;
        let name = (u64_at(at + 0x40) as usize)
            .checked_sub(base)
            .and_then(|from| list.get(from..from.checked_add(length)?))
            .map(|b| String::from_utf16_lossy(&b.chunks_exact(2).map(|c| u16::from_le_bytes([c[0], c[1]])).collect::<Vec<_>>()))
            .unwrap_or_default();
        // Process 0 is the time no thread ran.
        if pid != 0 {
            out.processes.push(Process {
                pid,
                name,
                cpu: u64_at(at + 0x28) + u64_at(at + 0x30),
                hard_faults: u32_at(at + 0x10),
                read: u64_at(at + 0xe8),
                written: u64_at(at + 0xf0),
            });
        }
        if pid == own {
            let threads = u32_at(at + 4) as usize;
            let records = (0..threads).map(|n| at + 0x100 + n * 0x50).take_while(|r| r + 0x50 <= list.len());
            out.switches = records.map(|r| (u64_at(r + 0x30) as u32, u32_at(r + 0x40))).collect();
        }
        match u32_at(at) {
            0 => break,
            next => at += next as usize,
        }
    }
    out
}

/// The name a report gives a process: a part of Windows by its name, any
/// other only as a program, since what a person runs is theirs. The process
/// number beside it lets them look it up.
pub fn shown(name: &str) -> &str {
    const WINDOWS: [&str; 16] = [
        "System", "Registry", "Memory Compression", "Secure System", "csrss.exe", "dwm.exe", "svchost.exe", "services.exe", "lsass.exe",
        "explorer.exe", "SearchIndexer.exe", "MsMpEng.exe", "audiodg.exe", "WmiPrvSE.exe", "TiWorker.exe", "conhost.exe",
    ];
    if WINDOWS.iter().any(|known| name.eq_ignore_ascii_case(known)) { name } else { "program" }
}

/// What changed between two readings: hard faults and context switches of
/// this process, and the others that used 5% of a core or moved 1 MiB.
pub fn between(a: &Reading, b: &Reading, ticks_per_ms: f64) -> super::text::Machine {
    let window_ms = b.at.saturating_sub(a.at) as f64 / ticks_per_ms;
    let before = |pid: u32| a.processes.iter().find(|p| p.pid == pid);
    let hard = |r: &Reading| r.processes.iter().find(|p| p.pid == r.own).map(|p| p.hard_faults);
    let mib = |new: u64, old: u64| new.saturating_sub(old) as f64 / (1 << 20) as f64;
    let mut others: Vec<super::text::Other> = b
        .processes
        .iter()
        .filter(|p| p.pid != b.own)
        .filter_map(|p| {
            let old = before(p.pid).filter(|old| old.name == p.name).cloned().unwrap_or_default();
            // A process that started in between counts from its start.
            let other = super::text::Other {
                name: shown(&p.name).to_owned(),
                pid: p.pid,
                cpu_ms: p.cpu.saturating_sub(old.cpu) as f64 / 1e4,
                read_mib: mib(p.read, old.read),
                written_mib: mib(p.written, old.written),
            };
            (other.cpu_ms >= window_ms * 0.05 || other.read_mib + other.written_mib >= 1.0).then_some(other)
        })
        .collect();
    others.sort_by(|x, y| (y.cpu_ms + y.read_mib + y.written_mib).total_cmp(&(x.cpu_ms + x.read_mib + x.written_mib)));
    others.truncate(8);
    super::text::Machine {
        hard_faults: hard(a).zip(hard(b)).map(|(a, b)| b.wrapping_sub(a)),
        window_ms,
        switches: b
            .switches
            .iter()
            .filter_map(|(tid, n)| a.switches.iter().find(|(t, _)| t == tid).map(|(_, old)| (*tid, n.wrapping_sub(*old))))
            .collect(),
        others,
        ..super::text::Machine::default()
    }
}
