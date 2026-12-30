//! Measuring build only (`enginehook_telemetry::enabled()`): the instance
//! constants pool's request mix and occupancy, to size its growth factor.
//!
//! - At the unit count (row `pool-units`) the product build installs the
//!   rounding call stub; a measuring build installs [`stub`] instead: per size
//!   class (256-byte blocks 1..=8, then 9 or more) it adds one request, the
//!   title's units `(size + 15) >> 4` and ours `((size + 0xFF) >> 8) << 4`
//!   with locked adds, then rounds as the product stub does and jumps back.
//! - Once a second a thread of ours reads those totals and the pool's bitmap
//!   (rows `pool-global`: limit and bitmap pointer) and writes one
//!   `[perf] constants-pool` line: the second's requests, title units, our
//!   units and their ratio, the live units against the limit (sampled each
//!   second: free bits counted) and the highest sample so far.
//!
//! Nothing reads these figures to decide anything.

use std::sync::Once;
use std::sync::atomic::{AtomicU64, Ordering::Relaxed};
use std::time::Duration;

use super::{pool, regions};
use crate::cpu_heaps::far_jump;

/// Size classes: 1..=8 blocks of 256 bytes, then 9 or more (index 8).
pub const CLASSES: usize = 9;
/// Per class: requests, title units, our units.
const FIELDS: usize = 3;

/// The totals the stub adds to, `[class][field]` flattened.
#[repr(C, align(64))]
pub struct Stats(pub [AtomicU64; CLASSES * FIELDS]);

pub static STATS: Stats = Stats([const { AtomicU64::new(0) }; CLASSES * FIELDS]);

/// The census stub for the unit count at `back - 8`: `push rax; push rcx;`
/// the class address, `lock inc` requests, `lock add` our and the title's
/// units, `pop rcx; pop rax;` then `rounding` (the product stub's three
/// instructions, without its `ret`) and `jmp [rip+0]` back to `back`.
/// `rax` and `rcx` are saved (`rcx` is the allocator's out pointer); the
/// flags are recomputed by `rounding` and the title's `test edx, edx`.
pub fn stub(back: usize, rounding: &[u8]) -> Vec<u8> {
    stub_for(STATS.0.as_ptr() as u64, back, rounding)
}

pub(super) fn stub_for(stats: u64, back: usize, rounding: &[u8]) -> Vec<u8> {
    let mut code = vec![0x50, 0x51, 0x48, 0xB8];
    code.extend_from_slice(&stats.to_le_bytes());
    code.extend_from_slice(&[
        0x48, 0x8D, 0x8A, 0xFF, 0x00, 0x00, 0x00, // lea rcx, [rdx+0FFh]
        0x48, 0xC1, 0xE9, 0x08, // shr rcx, 8: blocks
        0x48, 0xFF, 0xC9, // dec rcx: class
        0x48, 0x83, 0xF9, 0x08, // cmp rcx, 8
        0x76, 0x05, // jbe +5
        0xB9, 0x08, 0x00, 0x00, 0x00, // mov ecx, 8
        0x48, 0x6B, 0xC9, 0x18, // imul rcx, rcx, 24
        0x48, 0x01, 0xC8, // add rax, rcx
        0xF0, 0x48, 0xFF, 0x00, // lock inc qword [rax]
        0x48, 0x8D, 0x8A, 0xFF, 0x00, 0x00, 0x00, // lea rcx, [rdx+0FFh]
        0x48, 0xC1, 0xE9, 0x08, // shr rcx, 8
        0x48, 0xC1, 0xE1, 0x04, // shl rcx, 4: our units
        0xF0, 0x48, 0x01, 0x48, 0x10, // lock add [rax+10h], rcx
        0x48, 0x8D, 0x4A, 0x0F, // lea rcx, [rdx+0Fh]
        0x48, 0xC1, 0xE9, 0x04, // shr rcx, 4: the title's units
        0xF0, 0x48, 0x01, 0x48, 0x08, // lock add [rax+8], rcx
        0x59, 0x58, // pop rcx; pop rax
    ]);
    code.extend_from_slice(rounding);
    code.extend_from_slice(&far_jump(back));
    code
}

/// One class's totals: requests, title units, our units.
fn class(index: usize) -> [u64; FIELDS] {
    std::array::from_fn(|field| STATS.0[index * FIELDS + field].load(Relaxed))
}

/// The line of one second: `now - before` per class, the live sample and
/// the highest sample (units), against `limit`.
pub(super) fn line(before: &[[u64; FIELDS]], now: &[[u64; FIELDS]], live: Option<(u64, u64)>, peak: u64) -> String {
    use std::fmt::Write as _;
    let delta: Vec<[u64; FIELDS]> =
        before.iter().zip(now).map(|(b, n)| std::array::from_fn(|f| n[f].wrapping_sub(b[f]))).collect();
    let sum = |f: usize| delta.iter().map(|d| d[f]).sum::<u64>();
    let (requests, title, ours) = (sum(0), sum(1), sum(2));
    let ratio = if title == 0 { 0.0 } else { ours as f64 / title as f64 };
    let mut out = format!("constants-pool requests={requests} title_units={title} our_units={ours} ratio={ratio:.2}");
    match live {
        Some((live, limit)) if limit > 0 => {
            let pct = |units: u64| units as f64 * 100.0 / limit as f64;
            let _ = write!(out, " live={live}/{limit}({:.1}%) peak={peak}({:.1}%)", pct(live), pct(peak));
        }
        _ => out.push_str(" live=none"),
    }
    out.push_str(" classes=");
    for (index, d) in delta.iter().enumerate().filter(|(_, d)| d[0] != 0) {
        let name = if index + 1 == CLASSES { format!("{}+", CLASSES) } else { (index + 1).to_string() };
        let _ = write!(out, "[{name}:{}/{}/{}]", d[0], d[1], d[2]);
    }
    out
}

/// Live units now (limit minus free bits) and the limit, once the title
/// created the pool.
fn live() -> Option<(u64, u64)> {
    let facts = regions::FACTS.get()?;
    // SAFETY: the title's pool globals (verified rows): a u32 bit count and the
    // bitmap pointer the engine stores; read only.
    let (limit, bitmap) = unsafe {
        ((facts.pool_limit as *const u32).read_volatile(), (facts.pool_bitmap as *const usize).read_volatile())
    };
    if limit == 0 || bitmap == 0 {
        return None;
    }
    // SAFETY: the bitmap of `limit` bits the title allocated for the
    // process; the title flips its bits while we count (a sample).
    let words = unsafe { std::slice::from_raw_parts(bitmap as *const u32, (limit as usize).div_ceil(32)) };
    let (free, _) = pool::census(words, limit);
    Some((u64::from(limit) - free, u64::from(limit)))
}

/// Starts the once-a-second reporter (measuring build; once).
pub fn start() {
    static STARTED: Once = Once::new();
    STARTED.call_once(|| {
        let spawned = std::thread::Builder::new().name("constants-pool-census".into()).spawn(|| {
            let read = || (0..CLASSES).map(class).collect::<Vec<_>>();
            let (mut before, mut peak) = (read(), 0u64);
            loop {
                // The arena's blocks come and go within a frame: many samples.
                for _ in 0..100 {
                    std::thread::sleep(Duration::from_millis(10));
                    crate::title_capacity::blocks::sample();
                }
                let now = read();
                let sample = live();
                peak = peak.max(sample.map_or(0, |(live, _)| live));
                enginehook_contract::elog!(perf, info, "{}", line(&before, &now, sample, peak));
                if let Some(slots) = crate::title_capacity::slots::line() {
                    enginehook_contract::elog!(perf, info, "{slots}");
                }
                #[cfg(feature = "telemetry")]
                enginehook_contract::elog!(perf, info, "{}", crate::title_capacity::slots::records_line());
                if let Some(blocks) = crate::title_capacity::blocks::line() {
                    enginehook_contract::elog!(perf, info, "{blocks}");
                }
                before = now;
            }
        });
        if let Err(error) = spawned {
            enginehook_contract::elog!(perf, warn, "constants-pool census not started: {error}");
        }
    });
}
