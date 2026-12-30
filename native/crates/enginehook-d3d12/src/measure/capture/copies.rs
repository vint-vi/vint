//! Copies of buffer ranges and texture subresources to memory the CPU reads,
//! recorded in one go on a list of the caller's queue. Used by the capture
//! (before and after the title's call) and by the replay (its results).

use std::mem::ManuallyDrop;

use windows::Win32::Graphics::Direct3D12::{
    D3D12_BARRIER_ACCESS_COMMON, D3D12_BARRIER_LAYOUT, D3D12_BARRIER_LAYOUT_COMMON, D3D12_BARRIER_LAYOUT_COMPUTE_QUEUE_GENERIC_READ,
    D3D12_BARRIER_LAYOUT_COPY_SOURCE, D3D12_BARRIER_LAYOUT_DIRECT_QUEUE_GENERIC_READ, D3D12_BARRIER_LAYOUT_GENERIC_READ, D3D12_BARRIER_SYNC_ALL, D3D12_GLOBAL_BARRIER,
    D3D12_HEAP_TYPE_READBACK, D3D12_PLACED_SUBRESOURCE_FOOTPRINT, D3D12_RANGE, D3D12_RESOURCE_DESC, D3D12_RESOURCE_FLAG_NONE,
    D3D12_RESOURCE_STATE_COPY_DEST, D3D12_TEXTURE_BARRIER_FLAG_NONE, D3D12_TEXTURE_COPY_LOCATION, D3D12_TEXTURE_COPY_LOCATION_0,
    D3D12_TEXTURE_COPY_TYPE_PLACED_FOOTPRINT, D3D12_TEXTURE_COPY_TYPE_SUBRESOURCE_INDEX, ID3D12Device, ID3D12GraphicsCommandList7,
    ID3D12Resource,
};

use crate::resource::buffer::committed_buffer;
use crate::texture::layout;

/// One staging buffer holds at most this much, and one buffer copy covers at
/// most this much of a range.
const CHUNK: u64 = 256 << 20;
/// `D3D12_TEXTURE_DATA_PLACEMENT_ALIGNMENT`.
const TEXTURE_ALIGN: u64 = 512;
/// The host refused the memory the copies land in.
pub const STAGING: &str = "capture-readback-memory";

/// How one subresource lies in a staging buffer, and packed.
#[derive(Clone, Copy, Debug)]
pub struct Print {
    pub placed: D3D12_PLACED_SUBRESOURCE_FOOTPRINT,
    pub rows: u32,
    pub row_bytes: u64,
    pub bytes: u64,
}

impl Print {
    pub fn of(device: &ID3D12Device, desc: &D3D12_RESOURCE_DESC, subresource: u32) -> Self {
        let mut p = Self { placed: D3D12_PLACED_SUBRESOURCE_FOOTPRINT::default(), rows: 0, row_bytes: 0, bytes: 0 };
        // SAFETY: a live device, an initialised description and local out slots.
        unsafe {
            device.GetCopyableFootprints(desc, subresource, 1, 0, Some(&mut p.placed), Some(&mut p.rows), Some(&mut p.row_bytes), Some(&mut p.bytes));
        }
        p
    }

    fn depth(&self) -> usize {
        self.placed.Footprint.Depth.max(1) as usize
    }

    /// Bytes of the packed form: the rows without their padding.
    pub fn packed(&self) -> usize {
        self.row_bytes as usize * self.rows as usize * self.depth()
    }

    /// The rows (`staged offset`, `packed offset`).
    fn rows(&self) -> impl Iterator<Item = (usize, usize)> + '_ {
        let (pitch, rows) = (self.placed.Footprint.RowPitch as usize, self.rows as usize);
        (0..rows * self.depth()).map(move |row| (row * pitch, row * self.row_bytes as usize))
    }

    pub fn pack(&self, staged: &[u8]) -> Vec<u8> {
        let row = self.row_bytes as usize;
        let mut out = vec![0; self.packed()];
        for (from, to) in self.rows() {
            out[to..to + row].copy_from_slice(&staged[from..from + row]);
        }
        out
    }

    pub fn unpack(&self, packed: &[u8], staged: &mut [u8]) {
        let row = self.row_bytes as usize;
        for (to, from) in self.rows() {
            staged[to..to + row].copy_from_slice(&packed[from..from + row]);
        }
    }
}

/// A texture side of a copy: `print` at `offset` of a staging buffer.
pub fn staged(buffer: &ID3D12Resource, print: &Print, offset: u64) -> D3D12_TEXTURE_COPY_LOCATION {
    let mut placed = print.placed;
    placed.Offset = offset;
    D3D12_TEXTURE_COPY_LOCATION {
        pResource: borrow(buffer),
        Type: D3D12_TEXTURE_COPY_TYPE_PLACED_FOOTPRINT,
        Anonymous: D3D12_TEXTURE_COPY_LOCATION_0 { PlacedFootprint: placed },
    }
}

/// Subresource `index` of `texture` as a side of a copy.
pub fn subresource(texture: &ID3D12Resource, index: u32) -> D3D12_TEXTURE_COPY_LOCATION {
    D3D12_TEXTURE_COPY_LOCATION {
        pResource: borrow(texture),
        Type: D3D12_TEXTURE_COPY_TYPE_SUBRESOURCE_INDEX,
        Anonymous: D3D12_TEXTURE_COPY_LOCATION_0 { SubresourceIndex: index },
    }
}

fn borrow(resource: &ID3D12Resource) -> ManuallyDrop<Option<ID3D12Resource>> {
    // SAFETY: a borrowed interface pointer; `ManuallyDrop` never releases it.
    unsafe { std::mem::transmute_copy::<ID3D12Resource, ManuallyDrop<Option<ID3D12Resource>>>(resource) }
}

/// Every earlier write is visible to everything after.
pub fn full_barrier(list: &ID3D12GraphicsCommandList7) {
    let all = D3D12_GLOBAL_BARRIER {
        SyncBefore: D3D12_BARRIER_SYNC_ALL,
        SyncAfter: D3D12_BARRIER_SYNC_ALL,
        AccessBefore: D3D12_BARRIER_ACCESS_COMMON,
        AccessAfter: D3D12_BARRIER_ACCESS_COMMON,
    };
    layout::record_global(list, &all);
}

/// Moves each `(texture, subresource, from, to)`.
pub fn move_layouts(list: &ID3D12GraphicsCommandList7, moves: &[(&ID3D12Resource, u32, D3D12_BARRIER_LAYOUT, D3D12_BARRIER_LAYOUT)]) {
    let barriers: Vec<_> = moves
        .iter()
        .filter(|(_, _, from, to)| from != to)
        .map(|(texture, sub, from, to)| layout::barrier(texture, *from, *to, layout::one(*sub), D3D12_TEXTURE_BARRIER_FLAG_NONE))
        .collect();
    layout::record(list, &barriers);
}

/// The layout a texture resting in `rest` is copied out of. A layout that
/// already admits copy reads stays, so a list of another queue that reads the
/// texture at the same time never sees it move.
fn copy_from(rest: D3D12_BARRIER_LAYOUT) -> D3D12_BARRIER_LAYOUT {
    const STAY: [D3D12_BARRIER_LAYOUT; 4] = [
        D3D12_BARRIER_LAYOUT_COMMON,
        D3D12_BARRIER_LAYOUT_GENERIC_READ,
        D3D12_BARRIER_LAYOUT_DIRECT_QUEUE_GENERIC_READ,
        D3D12_BARRIER_LAYOUT_COMPUTE_QUEUE_GENERIC_READ,
    ];
    if STAY.contains(&rest) { rest } else { D3D12_BARRIER_LAYOUT_COPY_SOURCE }
}

enum Item {
    Buffer { source: ID3D12Resource, offset: u64, bytes: u64 },
    Texture { source: ID3D12Resource, index: u32, layout: D3D12_BARRIER_LAYOUT, print: Print },
}

/// A set of copies, planned before any memory is made.
#[derive(Default)]
pub struct Copies {
    items: Vec<(Item, usize, u64)>,
    chunks: Vec<u64>,
    /// Item runs, one per `add`.
    adds: Vec<std::ops::Range<usize>>,
    staging: Vec<ID3D12Resource>,
}

impl Copies {
    fn place(&mut self, bytes: u64) -> (usize, u64) {
        let aligned = bytes.next_multiple_of(TEXTURE_ALIGN);
        match self.chunks.last_mut() {
            Some(used) if *used + aligned <= CHUNK => {
                let at = *used;
                *used += aligned;
                (self.chunks.len() - 1, at)
            }
            _ => {
                self.chunks.push(aligned);
                (self.chunks.len() - 1, 0)
            }
        }
    }

    /// Bytes planned so far.
    pub fn bytes(&self) -> u64 {
        self.chunks.iter().sum()
    }

    /// `bytes` of `source` from `offset`; answers the copy's index.
    pub fn buffer(&mut self, source: &ID3D12Resource, offset: u64, bytes: u64) -> usize {
        let first = self.items.len();
        let mut done = 0;
        while done < bytes {
            let part = (bytes - done).min(CHUNK);
            let (chunk, at) = self.place(part);
            self.items.push((Item::Buffer { source: source.clone(), offset: offset + done, bytes: part }, chunk, at));
            done += part;
        }
        self.adds.push(first..self.items.len());
        self.adds.len() - 1
    }

    /// Subresource `index` of `source`, which rests in `layout`.
    pub fn texture(&mut self, source: &ID3D12Resource, index: u32, layout: D3D12_BARRIER_LAYOUT, print: Print) -> usize {
        let (chunk, at) = self.place(print.bytes);
        self.items.push((Item::Texture { source: source.clone(), index, layout, print }, chunk, at));
        self.adds.push(self.items.len() - 1..self.items.len());
        self.adds.len() - 1
    }

    /// Makes the staging buffers and records every copy, between two full
    /// barriers. The textures return to their layouts.
    pub fn record(&mut self, device: &ID3D12Device, list: &ID3D12GraphicsCommandList7) -> Result<(), String> {
        self.staging = self
            .chunks
            .iter()
            .map(|bytes| committed_buffer(device, D3D12_HEAP_TYPE_READBACK, D3D12_RESOURCE_STATE_COPY_DEST, *bytes, D3D12_RESOURCE_FLAG_NONE))
            .collect::<crate::Result<_>>()
            .map_err(|e| format!("{STAGING}: {} MiB: {e}", self.bytes() >> 20))?;
        full_barrier(list);
        let textures = |back: bool| -> Vec<_> {
            self.items
                .iter()
                .filter_map(|(item, _, _)| match item {
                    Item::Texture { source, index, layout, .. } if back => Some((source, *index, copy_from(*layout), *layout)),
                    Item::Texture { source, index, layout, .. } => Some((source, *index, *layout, copy_from(*layout))),
                    Item::Buffer { .. } => None,
                })
                .collect()
        };
        move_layouts(list, &textures(false));
        for (item, chunk, at) in &self.items {
            let to = &self.staging[*chunk];
            // SAFETY: an open list; live resources; every range lies inside
            // its resource and its staging buffer (planned above).
            unsafe {
                match item {
                    Item::Buffer { source, offset, bytes } => list.CopyBufferRegion(to, *at, source, *offset, *bytes),
                    Item::Texture { source, index, print, .. } => {
                        list.CopyTextureRegion(&staged(to, print, *at), 0, 0, 0, &subresource(source, *index), None);
                    }
                }
            }
        }
        move_layouts(list, &textures(true));
        full_barrier(list);
        Ok(())
    }

    /// The bytes of each copy, in `add` order, once the list has run.
    /// Textures are packed.
    pub fn read(&self) -> Result<Vec<Vec<u8>>, String> {
        let mapped: Vec<&[u8]> = self
            .staging
            .iter()
            .zip(&self.chunks)
            .map(|(buffer, bytes)| {
                let mut at = std::ptr::null_mut();
                // SAFETY: a readback buffer of `bytes`; it stays mapped until
                // `self` drops it.
                unsafe {
                    buffer.Map(0, Some(&D3D12_RANGE { Begin: 0, End: *bytes as usize }), Some(&mut at)).map_err(|e| format!("{STAGING}: {e}"))?;
                    Ok(std::slice::from_raw_parts(at.cast::<u8>(), *bytes as usize))
                }
            })
            .collect::<Result<_, String>>()?;
        Ok(self
            .adds
            .iter()
            .map(|run| {
                let mut out = Vec::new();
                for (item, chunk, at) in &self.items[run.clone()] {
                    let from = &mapped[*chunk][*at as usize..];
                    match item {
                        Item::Buffer { bytes, .. } => out.extend_from_slice(&from[..*bytes as usize]),
                        Item::Texture { print, .. } => out = print.pack(from),
                    }
                }
                out
            })
            .collect())
    }
}
