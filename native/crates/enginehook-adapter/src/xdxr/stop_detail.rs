//! The stop of a refused batched build or rehydrate: every GPU address the
//! refused entry carries, as hex fields of the `STRICT STOP` line.
//!
//! A hex field of a stop is looked up by the book's report
//! (`enginehook_contract::refusal::addresses`, `device::memory_report`): an
//! address inside a live booked resource names its entry, one inside a
//! destroyed resource names its creator, its release and the clocks it was
//! destroyed at. Nothing here runs on a build that is recorded: the refused
//! entry travels in the error value and the fields are made at the stop.

use enginehook_contract::accel::AccelGeometry;
use enginehook_contract::refusal::{ADDRESSES_MOST, Field, Refusal, Value, hex, stop_with};

use super::decode::Level;
use super::{Planned, SCRATCH, SEAM};

/// A refused batched build or rehydrate: the refusal, its named detail and,
/// once the entry is decoded, the entry it refused.
pub(super) struct Refused {
    pub refusal: Refusal,
    pub detail: &'static str,
    /// The entry's index in the batch and the decoded entry.
    pub at: Option<(u32, Planned)>,
}

impl Refused {
    /// A refusal that names no entry (the batch itself, or an entry that did
    /// not decode).
    pub(super) fn plain(refusal: Refusal) -> Self {
        Self { refusal, detail: "-", at: None }
    }

    pub(super) fn named(refusal: Refusal, detail: &'static str) -> Self {
        Self { refusal, detail, at: None }
    }

    /// The same refusal, for entry `index`.
    pub(super) fn at(mut self, index: usize, planned: &Planned) -> Self {
        self.at = Some((index as u32, *planned));
        self
    }
}

/// The geometries whose buffers have their own field keys.
const NAMED: usize = 6;
const VERTEX: [&str; NAMED] =
    ["vertex_buffer0", "vertex_buffer1", "vertex_buffer2", "vertex_buffer3", "vertex_buffer4", "vertex_buffer5"];
const INDEX: [&str; NAMED] =
    ["index_buffer0", "index_buffer1", "index_buffer2", "index_buffer3", "index_buffer4", "index_buffer5"];
/// The title's sources of a geometry the build decodes first (quantized
/// positions, packed indices): booked buffers of the title, unlike the
/// decoded outputs above them.
const VERTEX_SOURCE: [&str; NAMED] =
    ["vertex_source0", "vertex_source1", "vertex_source2", "vertex_source3", "vertex_source4", "vertex_source5"];
const INDEX_SOURCE: [&str; NAMED] =
    ["index_source0", "index_source1", "index_source2", "index_source3", "index_source4", "index_source5"];
const AABBS: [&str; NAMED] =
    ["aabb_buffer0", "aabb_buffer1", "aabb_buffer2", "aabb_buffer3", "aabb_buffer4", "aabb_buffer5"];

/// The stop fields of `refused`. `geometries` is the batch's decoded
/// geometry list (the entry's own start at its `start`; shorter when the
/// refusal came before they were all read).
pub(super) fn fields(
    export: &'static str,
    count: u32,
    refused: &Refused,
    geometries: &[AccelGeometry],
) -> Vec<Field<'static>> {
    let mut out: Vec<Field<'static>> = vec![
        ("export", Value::Name(export)),
        ("count", Value::U(count.into())),
        ("detail", Value::Name(refused.detail)),
    ];
    let Some((index, planned)) = &refused.at else {
        return out;
    };
    out.push(("entry", Value::U(u64::from(*index))));
    out.push(("flags", Value::U(planned.flags.into())));
    // Hex from here on: the report looks up the first `ADDRESSES_MOST`.
    // The destination and the scratch are always shown, null included.
    out.push(("dest", hex(planned.entry.dest)));
    out.push(("scratch", hex(planned.entry.scratch)));
    let mut addresses = 2;
    let mut address = |out: &mut Vec<Field<'static>>, key: &'static str, value: u64| {
        if value != 0 && addresses < ADDRESSES_MOST {
            addresses += 1;
            out.push((key, hex(value)));
        }
    };
    address(&mut out, "source", planned.entry.source);
    address(&mut out, "compacted_size_dest", planned.compacted_size.unwrap_or(0));
    match planned.level {
        Level::Top { instance_descs, count } => {
            address(&mut out, "instance_descs", instance_descs);
            out.push(("instances", Value::U(count.into())));
        }
        Level::Bottom { count, .. } => {
            let own = geometries.get(planned.start..).unwrap_or(&[]);
            let own = &own[..own.len().min(count as usize)];
            for (i, geometry) in own.iter().take(NAMED).enumerate() {
                match geometry {
                    AccelGeometry::Triangles(t) => {
                        address(&mut out, VERTEX[i], t.vertex_buffer);
                        address(&mut out, VERTEX_SOURCE[i], t.decode.positions.map_or(0, |p| p.vertices));
                        address(&mut out, INDEX[i], t.index.map_or(0, |index| index.buffer));
                        address(&mut out, INDEX_SOURCE[i], t.decode.indices.map_or(0, |p| p.buffer));
                    }
                    AccelGeometry::Aabbs(a) => address(&mut out, AABBS[i], a.buffer),
                }
            }
            out.push(("geometries", Value::U(count.into())));
        }
    }
    out
}

/// Stops the seam with `refused` and its entry's addresses. The geometries
/// are the ones the refused call decoded on this thread.
#[cold]
#[inline(never)]
#[track_caller]
pub(super) fn stop(export: &'static str, count: u32, refused: &Refused) -> ! {
    let fields = SCRATCH.with(|scratch| match scratch.try_borrow() {
        Ok(scratch) => fields(export, count, refused, &scratch.geometries),
        Err(_) => fields(export, count, refused, &[]),
    });
    stop_with(SEAM, refused.refusal, &fields)
}
