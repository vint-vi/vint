//! Per-thread CPU and process-memory profiling of the measuring build
//! (`--features telemetry`). One reporter thread runs at 1 Hz, reads the OS
//! counters of every thread of the process (it never suspends or signals a
//! title thread), logs the busiest threads as one `[perf] threads` line and
//! appends every thread to `threads.tsv`, plus one `[perf] proc` memory line.
//! A pass over the address space (`mem-regions.tsv`) runs once at 40 s and at
//! the end, and every 30 s the private commit is split by owner
//! (`commit-owners.tsv`); once a second the owners' own books give the same
//! split without a walk (`memory.tsv`). This file holds the pure part (deltas, attribution, formatting,
//! region grouping); the Win32 queries live in `sys`.

use std::collections::HashMap;
use std::fmt::Write as _;

mod categories;
#[cfg(test)]
#[path = "thread_profile/tests/categories.rs"]
mod categories_tests;
mod commit;
#[cfg(windows)]
mod commit_pass;
#[cfg(windows)]
mod mem_pass;
#[cfg(windows)]
mod run;
#[cfg(windows)]
mod sys;
mod system;
#[cfg(test)]
#[path = "thread_profile/tests/system.rs"]
mod system_tests;
#[cfg(windows)]
mod staging;
#[cfg(test)]
#[path = "thread_profile/tests/commit.rs"]
mod commit_tests;
#[cfg(test)]
mod tests;

#[cfg(windows)]
pub use run::{role_name, start, stop};

/// The file name of the module that holds `address`.
#[cfg(windows)]
pub fn module_name(address: usize) -> Option<String> {
    sys::module_of(address).map(|(_, name)| name)
}

/// Threads shown in the log line; the tsv keeps all of them.
pub const TOP: usize = 12;

/// One thread's raw counters at one instant (times in 100 ns units).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Sample {
    pub tid: u32,
    pub name: String,
    pub start: usize,
    pub user: u64,
    pub kernel: u64,
    pub cycles: u64,
    pub switches: u64,
    pub priority: i32,
    pub mask: usize,
    /// Ideal logical processor (group 0), `None` when it cannot be read.
    pub ideal: Option<u16>,
}

/// One thread's rates over the last interval (per second).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Row {
    pub tid: u32,
    pub name: String,
    pub start: usize,
    pub cpu_ms: u64,
    pub user_ms: u64,
    pub kernel_ms: u64,
    pub cycles: u64,
    pub switches: u64,
    pub priority: i32,
    pub mask: usize,
    /// Ideal logical processor (group 0), `None` when it cannot be read.
    pub ideal: Option<u16>,
}

/// Where an address lies: the title image, a host module, or nowhere known.
#[derive(Clone, Debug)]
pub struct Places<'a> {
    pub title: Option<(usize, usize)>,
    pub module: Option<(usize, &'a str)>,
}

/// `title+0xRVA`, `<module>+0xRVA` or `0xADDR`.
pub fn attribute(addr: usize, places: &Places<'_>) -> String {
    if let Some((base, size)) = places.title {
        if addr >= base && addr - base < size {
            return format!("title+{:#x}", addr - base);
        }
    }
    if let Some((base, name)) = places.module {
        if addr >= base {
            return format!("{name}+{:#x}", addr - base);
        }
    }
    format!("{addr:#x}")
}

/// Rates of each current thread against the previous sample of the same tid
/// (a new thread counts from zero). `elapsed` is in seconds.
pub fn rates(previous: &HashMap<u32, Sample>, current: &[Sample], elapsed: f64) -> Vec<Row> {
    let elapsed = elapsed.max(1e-3);
    let per_second = |delta: u64| (delta as f64 / elapsed) as u64;
    let ms = |delta: u64| per_second(delta / 10_000);
    current
        .iter()
        .map(|now| {
            let before = previous.get(&now.tid).cloned().unwrap_or_default();
            let user = now.user.saturating_sub(before.user);
            let kernel = now.kernel.saturating_sub(before.kernel);
            Row {
                tid: now.tid,
                name: now.name.clone(),
                start: now.start,
                cpu_ms: ms(user + kernel),
                user_ms: ms(user),
                kernel_ms: ms(kernel),
                cycles: per_second(now.cycles.saturating_sub(before.cycles)),
                switches: per_second(now.switches.saturating_sub(before.switches)),
                priority: now.priority,
                mask: now.mask,
                ideal: now.ideal,
            }
        })
        .collect()
}

/// `3.1G`, `812M`, `12K` or the plain number.
pub fn short_count(value: u64) -> String {
    match value {
        v if v >= 1_000_000_000 => format!("{:.1}G", v as f64 / 1e9),
        v if v >= 1_000_000 => format!("{}M", v / 1_000_000),
        v if v >= 1_000 => format!("{}K", v / 1_000),
        v => v.to_string(),
    }
}

/// Keeps a label on one tsv/log field: no tabs, newlines or quotes.
pub fn clean(text: &str) -> String {
    text.chars()
        .map(|c| if c.is_control() || c == '"' { ' ' } else { c })
        .collect::<String>()
        .trim()
        .to_string()
}

/// The text shown as a thread's name: its description, else where it starts.
fn label(row: &Row, start: &str) -> String {
    match clean(&row.name) {
        name if name.is_empty() => start.to_string(),
        name => name,
    }
}

/// The per-second log line body: the `top` busiest threads and the sum of all
/// CPU in cores. `start_text` gives each row's attributed start address.
pub fn thread_line(t: f64, rows: &[Row], start_text: &dyn Fn(&Row) -> String, top: usize) -> String {
    let mut order: Vec<&Row> = rows.iter().collect();
    order.sort_by(|a, b| b.cpu_ms.cmp(&a.cpu_ms).then(a.tid.cmp(&b.tid)));
    let sum_ms: u64 = rows.iter().map(|r| r.cpu_ms).sum();
    let mut line = format!("threads t={t:.1} top=[");
    for (i, row) in order.iter().take(top).enumerate() {
        if i > 0 {
            line.push(' ');
        }
        let start = start_text(row);
        let _ = write!(
            line,
            "[tid={} name=\"{}\" cpu={}ms/s user={} kern={} cyc={} cs={} prio={} mask={:#x}]",
            row.tid,
            label(row, &start),
            row.cpu_ms,
            row.user_ms,
            row.kernel_ms,
            short_count(row.cycles),
            row.switches,
            row.priority,
            row.mask
        );
    }
    let _ = write!(line, "] sum={:.1}cores", sum_ms as f64 / 1000.0);
    line
}

/// Header of `threads.tsv`.
pub const THREADS_HEADER: &str = "t\ttid\tname\tstart\tcpu_ms_s\tuser_ms_s\tkern_ms_s\tcycles_s\tcs_s\tprio\tmask\tideal\trole\n";

/// One tsv line per thread for the second at `t`; `role` names a thread id.
pub fn thread_tsv(t: f64, rows: &[Row], start_text: &dyn Fn(&Row) -> String, role: &dyn Fn(u32) -> &'static str) -> String {
    let mut out = String::new();
    for row in rows {
        let _ = writeln!(
            out,
            "{t:.1}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{:#x}\t{}\t{}",
            row.tid,
            clean(&row.name),
            start_text(row),
            row.cpu_ms,
            row.user_ms,
            row.kernel_ms,
            row.cycles,
            row.switches,
            row.priority,
            row.mask,
            row.ideal.map_or_else(|| "-".to_string(), |p| p.to_string()),
            role(row.tid)
        );
    }
    out
}

/// Process memory counters in bytes.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct ProcMem {
    pub private: u64,
    pub working_set: u64,
    pub private_working_set: u64,
    pub peak_working_set: u64,
    pub commit_peak: u64,
}

/// `12.3G`, `440.0M`, `12K` or bytes.
pub fn bytes_text(value: u64) -> String {
    const K: f64 = 1024.0;
    let v = value as f64;
    if v >= K * K * K {
        format!("{:.1}G", v / (K * K * K))
    } else if v >= K * K {
        format!("{:.1}M", v / (K * K))
    } else if v >= K {
        format!("{:.0}K", v / K)
    } else {
        format!("{value}B")
    }
}

/// The per-second memory line body.
pub fn mem_line(mem: &ProcMem) -> String {
    format!(
        "proc private={} ws={} pws={} ws_peak={} commit_peak={}",
        bytes_text(mem.private),
        bytes_text(mem.working_set),
        bytes_text(mem.private_working_set),
        bytes_text(mem.peak_working_set),
        bytes_text(mem.commit_peak)
    )
}

/// One run of pages of the address space with the same attributes.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Region {
    pub base: usize,
    pub alloc_base: usize,
    pub size: usize,
    pub protect: u32,
    pub state: u32,
}

pub const STATE_COMMIT: u32 = 0x1000;
pub const STATE_RESERVE: u32 = 0x2000;
pub const STATE_FREE: u32 = 0x10000;

/// Size classes of the grouping.
pub fn bucket(size: usize) -> &'static str {
    const KB: usize = 1 << 10;
    const MB: usize = 1 << 20;
    match size {
        s if s < 64 * KB => "<64K",
        s if s < MB => "64K-1M",
        s if s < 16 * MB => "1M-16M",
        s if s < 64 * MB => "16M-64M",
        s if s < 256 * MB => "64M-256M",
        _ => ">=256M",
    }
}

/// `PAGE_*` protection as letters, e.g. `RW`, `RX`, `NOACCESS`.
pub fn protect_text(protect: u32) -> String {
    let base = match protect & 0xff {
        0x01 => "NOACCESS",
        0x02 => "R",
        0x04 => "RW",
        0x08 => "WC",
        0x10 => "X",
        0x20 => "RX",
        0x40 => "RWX",
        0x80 => "WCX",
        0 => "-",
        _ => "?",
    };
    let mut text = base.to_string();
    if protect & 0x100 != 0 {
        text.push_str("+GUARD");
    }
    // PAGE_NOCACHE / PAGE_WRITECOMBINE: the driver's video-memory commit
    // (D3D12 heaps) shows as RW+WC, apart from CPU memory.
    if protect & 0x200 != 0 {
        text.push_str("+NC");
    }
    if protect & 0x400 != 0 {
        text.push_str("+WC");
    }
    text
}

fn state_text(state: u32) -> &'static str {
    match state {
        STATE_COMMIT => "commit",
        STATE_RESERVE => "reserve",
        STATE_FREE => "free",
        _ => "?",
    }
}

/// Bytes of the resident pages `pages` (sorted page addresses) that lie in
/// `[base, base + size)`.
pub fn resident_in(pages: &[usize], base: usize, size: usize) -> u64 {
    let end = base.saturating_add(size);
    let first = pages.partition_point(|&p| p < base);
    let last = pages.partition_point(|&p| p < end);
    (last.saturating_sub(first) * RESIDENT_PAGE) as u64
}

/// The page size of the working-set entries.
pub const RESIDENT_PAGE: usize = 0x1000;

/// `mem-regions.tsv` body: `group` rows (bucket, protection, state, count,
/// total bytes, resident bytes) in size order, then the `top` largest regions
/// with their allocation base and owner. Only the regions given (the caller
/// passes MEM_PRIVATE). `pages` are the sorted resident page addresses;
/// `owners` names known allocation bases.
pub fn regions_tsv(regions: &[Region], top: usize, pages: &[usize], owners: &[(usize, &str)]) -> String {
    let mut groups: HashMap<(&'static str, String, &'static str), (u64, u64, u64)> = HashMap::new();
    for r in regions {
        let key = (bucket(r.size), protect_text(r.protect), state_text(r.state));
        let entry = groups.entry(key).or_default();
        entry.0 += 1;
        entry.1 += r.size as u64;
        entry.2 += resident_in(pages, r.base, r.size);
    }
    let mut rows: Vec<_> = groups.into_iter().collect();
    rows.sort_by(|a, b| b.1.1.cmp(&a.1.1).then(a.0.cmp(&b.0)));
    let mut out = String::from("kind\tbucket\tprotect\tstate\tcount\tbytes\tresident\talloc_base\towner\n");
    for ((bucket, protect, state), (count, bytes, resident)) in rows {
        let _ = writeln!(out, "group\t{bucket}\t{protect}\t{state}\t{count}\t{bytes}\t{resident}\t\t");
    }
    let mut largest: Vec<&Region> = regions.iter().collect();
    largest.sort_by(|a, b| b.size.cmp(&a.size).then(a.base.cmp(&b.base)));
    for r in largest.into_iter().take(top) {
        let owner = owners.iter().find(|(base, _)| *base == r.alloc_base).map_or("", |(_, name)| name);
        let _ = writeln!(
            out,
            "top\t{}\t{}\t{}\t1\t{}\t{}\t{:#x}\t{owner}",
            bucket(r.size),
            protect_text(r.protect),
            state_text(r.state),
            r.size,
            resident_in(pages, r.base, r.size),
            r.alloc_base
        );
    }
    out
}
