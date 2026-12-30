//! What memory a descriptor reaches: a byte range of a buffer or a set of
//! subresources, from the native description it was made with. And how the
//! ranges of many descriptors become the few buffers a capture keeps.

use std::collections::BTreeSet;

use windows::Win32::Graphics::Direct3D12::{
    D3D12_CONSTANT_BUFFER_VIEW_DESC, D3D12_DEPTH_STENCIL_VIEW_DESC, D3D12_RENDER_TARGET_VIEW_DESC, D3D12_SHADER_RESOURCE_VIEW_DESC,
    D3D12_SRV_DIMENSION_BUFFER, D3D12_UAV_DIMENSION_BUFFER, D3D12_UNORDERED_ACCESS_VIEW_DESC,
};

use super::registry::{self, Descriptor, Kind, Resource};
use crate::descriptor::shape::{self, REST, ViewDesc};

/// A slot the program reads through that nobody wrote, or whose writer this
/// build does not note.
pub const UNKNOWN_SLOT: &str = "capture-descriptor-unknown";
/// The slot holds another kind of descriptor than the program reads.
pub const SLOT_KIND: &str = "capture-descriptor-kind";
/// The view's resource is gone.
pub const DEAD: &str = "capture-descriptor-resource-dead";
/// A multisampled texture (no copy reads its samples).
pub const MULTISAMPLED: &str = "capture-texture-multisampled";
/// A view shape with no row here.
pub const SHAPE: &str = "capture-view-shape";
/// A GPU address no live buffer holds.
pub const ADDRESS: &str = "capture-address-unknown";
/// Views that share memory at element sizes no one buffer can hold.
pub const ALIAS: &str = "capture-buffer-alias-unaligned";

/// What one descriptor reaches.
#[derive(Clone)]
pub enum Extent {
    Null,
    /// Bytes `start..end` of the buffer; `element`: the view's element size.
    Buffer { resource: Resource, start: u64, end: u64, element: u64 },
    Texture { resource: Resource, subresources: Vec<u32> },
}

fn live(d: &Descriptor) -> Result<Option<Resource>, String> {
    if d.resource == 0 {
        return Ok(None);
    }
    registry::resource(d.resource, d.generation).map(Some).ok_or_else(|| format!("{DEAD} ({})", registry::gone(d)))
}

fn elements(resource: Option<Resource>, first: u64, count: u32, element: Result<shape::Element, &'static str>) -> Result<Extent, String> {
    let Some(resource) = resource else { return Ok(Extent::Null) };
    let element = element.map_err(|why| format!("{SHAPE}: {why}"))?.bytes();
    let width = resource.desc.Width;
    let start = (first * element).min(width);
    let end = (start + u64::from(count) * element).min(width);
    Ok(Extent::Buffer { resource, start, end, element })
}

fn texture<D: ViewDesc>(resource: Option<Resource>, desc: &D, all_planes: bool) -> Result<Extent, String> {
    let Some(resource) = resource else { return Ok(Extent::Null) };
    let span = shape::span(desc).ok_or(SHAPE)?;
    if span.multisampled || resource.desc.SampleDesc.Count > 1 {
        return Err(MULTISAMPLED.to_owned());
    }
    let mips = u32::from(resource.desc.MipLevels);
    let clamp = |first: u32, count: u32, total: u32| first.min(total)..if count == REST { total } else { first.saturating_add(count).min(total) };
    let slices = resource.slices();
    // A 3D view's slices are depth slices of one subresource.
    let slice_range = if span.resource == shape::RES_3D { 0..1 } else { clamp(span.slice_first, span.slice_count, slices) };
    let planes = if all_planes {
        0..resource.planes
    } else {
        let plane = shape::format_plane(span.format).unwrap_or(span.plane).min(resource.planes - 1);
        plane..plane + 1
    };
    let mut subresources = Vec::new();
    for plane in planes {
        for slice in slice_range.clone() {
            for mip in clamp(span.mip_first, span.mip_count, mips) {
                subresources.push(mip + slice * mips + plane * mips * slices);
            }
        }
    }
    Ok(Extent::Texture { resource, subresources })
}

/// What `d` reaches.
pub fn extent(d: &Descriptor) -> Result<Extent, String> {
    // SAFETY (every `unraw` and union read): the registry stored the kind
    // with the description it was noted from, and the dimension names the arm.
    unsafe {
        match d.kind {
            Kind::Srv => {
                let desc: D3D12_SHADER_RESOURCE_VIEW_DESC = registry::unraw(&d.desc);
                if desc.ViewDimension == D3D12_SRV_DIMENSION_BUFFER {
                    let b = desc.Anonymous.Buffer;
                    return elements(live(d)?, b.FirstElement, b.NumElements, shape::buffer_element(desc.Format.0, b.Flags.0, b.StructureByteStride));
                }
                texture(live(d)?, &desc, false)
            }
            Kind::Uav => {
                let desc: D3D12_UNORDERED_ACCESS_VIEW_DESC = registry::unraw(&d.desc);
                if desc.ViewDimension == D3D12_UAV_DIMENSION_BUFFER {
                    let b = desc.Anonymous.Buffer;
                    return elements(live(d)?, b.FirstElement, b.NumElements, shape::buffer_element(desc.Format.0, b.Flags.0, b.StructureByteStride));
                }
                texture(live(d)?, &desc, false)
            }
            Kind::Cbv => {
                let desc: D3D12_CONSTANT_BUFFER_VIEW_DESC = registry::unraw(&d.desc);
                if desc.BufferLocation == 0 {
                    return Ok(Extent::Null);
                }
                address(desc.BufferLocation, Some(u64::from(desc.SizeInBytes)), 256)
            }
            Kind::Rtv => texture(live(d)?, &registry::unraw::<D3D12_RENDER_TARGET_VIEW_DESC>(&d.desc), false),
            Kind::Dsv => texture(live(d)?, &registry::unraw::<D3D12_DEPTH_STENCIL_VIEW_DESC>(&d.desc), true),
            Kind::Sampler => Err(SLOT_KIND.to_owned()),
        }
    }
}

/// The buffer range at GPU address `va`: `bytes` of it, or all that follows
/// (a root view has no size of its own).
pub fn address(va: u64, bytes: Option<u64>, element: u64) -> Result<Extent, String> {
    let (resource, start) = registry::buffer_at(va).ok_or_else(|| ADDRESS.to_owned())?;
    let width = resource.desc.Width;
    let end = bytes.map_or(width, |bytes| (start + bytes).min(width));
    Ok(Extent::Buffer { resource, start, end, element })
}

/// One buffer range in its heap's space.
#[derive(Clone, Debug)]
pub struct Piece {
    pub heap: usize,
    pub start: u64,
    pub end: u64,
    pub element: u64,
    pub written: bool,
}

/// One kept buffer: bytes `base..end` of a heap (`base` can lie before the
/// heap's start: padding that keeps every view's first element whole).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Cluster {
    pub heap: usize,
    pub base: i64,
    pub end: u64,
    pub written: bool,
}

/// Ranges closer than this share a buffer.
const GAP: u64 = 4096;
/// Placement every kept buffer keeps (constant views need it).
const ALIGN: i64 = 256;

/// The fewest buffers that hold `pieces`, with ranges that overlap in memory
/// in the same one.
pub fn clusters(pieces: &[Piece]) -> Result<Vec<Cluster>, String> {
    let mut order: Vec<&Piece> = pieces.iter().collect();
    order.sort_by_key(|p| (p.heap, p.start, p.end));
    let mut out: Vec<(Cluster, BTreeSet<(u64, u64)>)> = Vec::new();
    for p in order {
        // Where the view starts, modulo its element, is all the base needs.
        let rule = (p.element.max(1), p.start % p.element.max(1));
        match out.last_mut() {
            Some((c, rules)) if c.heap == p.heap && p.start <= c.end + GAP => {
                c.end = c.end.max(p.end);
                c.written |= p.written;
                rules.insert(rule);
            }
            _ => out.push((Cluster { heap: p.heap, base: p.start as i64, end: p.end, written: p.written }, BTreeSet::from([rule]))),
        }
    }
    out.into_iter()
        .map(|(mut c, rules)| {
            let first = c.base.div_euclid(ALIGN) * ALIGN;
            let fits = |base: &i64| rules.iter().all(|(element, rest)| base.rem_euclid(*element as i64) as u64 == *rest);
            c.base = (0..1 << 16).map(|k| first - k * ALIGN).find(fits).ok_or(ALIAS)?;
            Ok(c)
        })
        .collect()
}

/// The cluster that holds `start` of `heap`, and the offset in it.
pub fn locate(clusters: &[Cluster], heap: usize, start: u64) -> Option<(usize, u64)> {
    clusters
        .iter()
        .position(|c| c.heap == heap && start as i64 >= c.base && start <= c.end)
        .map(|at| (at, (start as i64 - clusters[at].base) as u64))
}

/// `ranges` sorted and merged (for one buffer or one heap space).
pub fn merged(mut ranges: Vec<(u64, u64)>) -> Vec<(u64, u64)> {
    ranges.retain(|(start, end)| start < end);
    ranges.sort_unstable();
    let mut out: Vec<(u64, u64)> = Vec::new();
    for (start, end) in ranges {
        match out.last_mut() {
            Some(last) if start <= last.1 => last.1 = last.1.max(end),
            _ => out.push((start, end)),
        }
    }
    out
}

/// `ranges` without the parts `held` covers (both merged).
pub fn without(ranges: &[(u64, u64)], held: &[(u64, u64)]) -> Vec<(u64, u64)> {
    let mut out = Vec::new();
    for &(mut start, end) in ranges {
        for &(from, to) in held {
            if to <= start || from >= end {
                continue;
            }
            if from > start {
                out.push((start, from));
            }
            start = start.max(to);
        }
        if start < end {
            out.push((start, end));
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn piece(heap: usize, start: u64, end: u64, element: u64) -> Piece {
        Piece { heap, start, end, element, written: false }
    }

    #[test]
    fn ranges_merge_and_subtract() {
        let all = merged(vec![(8, 16), (0, 4), (4, 8), (32, 32), (40, 48)]);
        assert_eq!(all, [(0, 16), (40, 48)]);
        assert_eq!(without(&all, &[(4, 6), (44, 100)]), [(0, 4), (6, 16), (40, 44)]);
        assert_eq!(without(&all, &[]), all);
    }

    /// Every view of a kept buffer starts on a whole element, whatever the
    /// element sizes, and shared memory stays shared.
    #[test]
    fn clusters_keep_first_elements_whole() {
        let pieces = [piece(1, 65536 + 24, 65536 + 240, 12), piece(1, 65536, 65536 + 256, 256), piece(1, 1 << 30, (1 << 30) + 16, 16), piece(2, 0, 4, 4)];
        // 65560 is not a multiple of 12: the view counts from its own buffer.
        let found = clusters(&pieces).expect("clusters");
        assert_eq!(found.len(), 3);
        for p in &pieces {
            let (at, offset) = locate(&found, p.heap, p.start).expect("held");
            assert_eq!(offset % p.element, 0, "{p:?} in {:?}", found[at]);
            assert!(p.end <= found[at].end);
            assert_eq!(found[at].base.rem_euclid(ALIGN), 0);
        }
    }

    /// Two views one byte apart at the same element size cannot both start
    /// whole: refused, not rounded.
    #[test]
    fn clusters_refuse_a_contradiction() {
        assert_eq!(clusters(&[piece(1, 0, 64, 16), piece(1, 8, 64, 16)]).unwrap_err(), ALIAS);
    }
}
