//! Diagnostics builds only: what each upload value recorded.
//!
//! A stalled or removed copy queue names a value, not its work. This keeps
//! the last records (value, engine, the resources they name with their shape,
//! staged bytes) and prints those of the values asked for, with
//! the stall report and the GPU waits report (`gpu_waits`). A report index,
//! never read to make a product decision.

use std::collections::VecDeque;
use std::fmt::Write as _;
use std::sync::{Mutex, PoisonError};

use windows::Win32::Graphics::Direct3D12::ID3D12Resource;
use windows::core::Interface;

use super::upload_order::Engine;

/// Records kept, newest last: tens of seconds of a loading burst.
const KEPT: usize = 1 << 18;
/// Records one value prints at most, per engine.
const SHOWN: usize = 64;

/// A resource as a record names it.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) struct Shape {
    pub object: usize,
    pub dimension: i32,
    pub width: u64,
    pub height: u32,
    pub depth: u16,
    pub mips: u16,
    pub format: i32,
}

impl Shape {
    /// # Safety
    /// `raw` is 0 or a live `ID3D12Resource` for the call.
    unsafe fn of(raw: usize) -> Self {
        let pointer = raw as *mut core::ffi::c_void;
        // SAFETY: by this function's contract; borrowed, never released.
        let Some(resource) = (unsafe { ID3D12Resource::from_raw_borrowed(&pointer) }) else { return Self::default() };
        // SAFETY: a live resource's immutable description.
        let d = unsafe { resource.GetDesc() };
        Self {
            object: raw,
            dimension: d.Dimension.0,
            width: d.Width,
            height: d.Height,
            depth: d.DepthOrArraySize,
            mips: d.MipLevels,
            format: d.Format.0,
        }
    }
}

#[derive(Clone, Copy, Debug)]
pub(super) struct Record {
    pub value: u64,
    pub ticket: u64,
    pub engine: Engine,
    /// The record only reads `touches`.
    pub reads: bool,
    pub touches: Shape,
    pub orders: Shape,
    pub bytes: u64,
}

static RECORDS: Mutex<VecDeque<Record>> = Mutex::new(VecDeque::new());

/// Notes one record.
///
/// # Safety
/// `touches` and `orders` are 0 or live resources for the call.
pub(super) unsafe fn note(value: u64, ticket: u64, engine: Engine, reads: bool, touches: usize, orders: usize, bytes: u64) {
    // SAFETY: by this function's contract.
    let (touches, orders) = unsafe { (Shape::of(touches), Shape::of(orders)) };
    let mut records = RECORDS.lock().unwrap_or_else(PoisonError::into_inner);
    if records.len() == KEPT {
        records.pop_front();
    }
    records.push_back(Record { value, ticket, engine, reads, touches, orders, bytes });
}

/// The records of `values`, one line each, in ticket order per engine (pure).
pub(super) fn lines<'a>(records: impl Iterator<Item = &'a Record>, values: &[u64]) -> String {
    let mut found: Vec<&Record> = records.filter(|r| values.contains(&r.value)).collect();
    // Stable: records of one list keep their order.
    found.sort_by_key(|r| (r.value, r.engine != Engine::Direct, r.ticket));
    let mut out = String::new();
    for group in found.chunk_by(|a, b| a.value == b.value && a.engine == b.engine) {
        let head = group[0];
        let _ = writeln!(out, "upload value={} queue={:?} records={}", head.value, head.engine, group.len());
        for r in group.iter().take(SHOWN) {
            let _ = write!(out, "  ticket={} bytes={:#x}", r.ticket, r.bytes);
            for (name, s) in [(if r.reads { "from" } else { "to" }, r.touches), ("with", r.orders)] {
                if s.object != 0 {
                    let _ = write!(
                        out,
                        " {name}={:#x}(dim={} {:#x}x{}x{} mips={} fmt={})",
                        s.object, s.dimension, s.width, s.height, s.depth, s.mips, s.format
                    );
                }
            }
            out.push('\n');
        }
    }
    if out.is_empty() {
        let _ = writeln!(out, "upload values {values:?}: no record kept (signalled only, or older than the trace)");
    }
    out
}

/// Logs the records of `values`. Skipped when another thread is noting one.
#[cold]
pub(crate) fn print(values: &[u64]) {
    let Ok(records) = RECORDS.try_lock() else {
        tracing::error!("upload trace busy");
        return;
    };
    let text = lines(records.iter(), values);
    drop(records);
    for line in text.lines() {
        tracing::error!("{line}");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_value_prints_its_direct_records_first_and_no_other_value() {
        let record = |value, ticket, engine, object| Record {
            value,
            ticket,
            engine,
            reads: false,
            touches: Shape { object, dimension: 1, width: 0x100, height: 1, depth: 1, mips: 1, format: 0 },
            orders: Shape::default(),
            bytes: 0x100,
        };
        let all = [record(7, 3, Engine::Copy, 0xA0), record(7, 4, Engine::Direct, 0xB0), record(8, 5, Engine::Copy, 0xC0)];
        let out = lines(all.iter(), &[7]);
        assert!(out.starts_with("upload value=7 queue=Direct records=1\n"), "{out}");
        assert!(out.contains("queue=Copy records=1\n  ticket=3 bytes=0x100 to=0xa0("), "{out}");
        assert!(!out.contains("0xc0"), "{out}");
        assert!(lines(all.iter(), &[9]).contains("no record kept"));
    }
}
