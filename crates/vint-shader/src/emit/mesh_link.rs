//! Mesh output limits apply to a whole group. The standalone translation
//! must retain every varying for arbitrary consumers. Once a pipeline has a
//! specific pixel shader, its unreferenced attributes can be removed from
//! both ends of that one link, retaining every group, vertex and primitive.
//! Neither a cached standalone shader nor its resource layout changes.

use super::container::{MESH_OUTPUT_LIMIT, SigElement};
use super::{HostShader, shader::Shader, signature, translate, translate_quad_masked};
use crate::{Container, FourCC, HwStage, dxbc::u32_at};
use std::cell::RefCell;

/// The two immutable bytecodes passed to CreatePipelineState. The ordinary
/// pipeline blob key includes both, in stage order.
pub struct Linked {
    pub mesh: Vec<u8>,
    pub pixel: Vec<u8>,
    pub bytes_before: u64,
    pub bytes_after: u64,
}

// A cheap test on the emitted container, including a disk-cache hit. No
// front-end decode or semantic string allocation for an ordinary pipeline.
pub fn output_bytes(dxil: &[u8]) -> Option<u64> {
    let c = Container::parse(dxil).ok()?;
    let info = c.part(FourCC::PSV0)?.data;
    let sizes = u32_at(info, 16).ok()?;
    let bytes = |kind, count: u32| {
        let part = c.part(kind)?.data;
        let n = u32_at(part, 0).ok()? as usize;
        let offset = u32_at(part, 4).ok()? as usize;
        let mut sum = 0;
        for row in part
            .get(offset..)?
            .get(..n.checked_mul(32)?)?
            .chunks_exact(32)
        {
            sum += u64::from((row[24] & 15).count_ones());
        }
        Some(4 * sum * u64::from(count).next_multiple_of(32))
    };
    Some(bytes(FourCC::OSG1, sizes & 0xffff)? + bytes(FourCC::PSG1, sizes >> 16)?)
}

pub fn oversized(dxil: &[u8]) -> bool {
    output_bytes(dxil).is_some_and(|size| size > MESH_OUTPUT_LIMIT)
}

fn same(a: &SigElement, b: &SigElement) -> bool {
    a.kind == 0
        && b.kind == 0
        && a.row.is_some()
        && a.name.eq_ignore_ascii_case(&b.name)
        && (a.index, a.row, a.col, a.cols, a.comp) == (b.index, b.row, b.col, b.cols, b.comp)
}

fn unused(mesh: &[u8], pixel: &[u8], trim: bool, pack: bool) -> Option<Vec<SigElement>> {
    let ms = Container::parse(mesh).ok()?;
    let ps = Container::parse(pixel).ok()?;
    unused_fields(
        ms.part(FourCC::OSG1)?.data,
        ps.part(FourCC::ISG1)?.data,
        trim,
        pack,
    )
}

fn unused_fields(output: &[u8], part: &[u8], trim: bool, pack: bool) -> Option<Vec<SigElement>> {
    let outputs = signature(output).ok()?;
    let first = u32_at(part, 4).ok()? as usize;
    let mut omit = Vec::new();
    for (i, mut input) in signature(part).ok()?.into_iter().enumerate() {
        // ISG1's mask is physical. Remove only a suffix unless both
        // ends will remap surviving columns within this element.
        let at = first + 32 * i;
        let mask = *part.get(at + 24)?;
        let read = *part.get(at + 25)?;
        if mask == 0
            || mask > 15
            || read & !mask != 0
            || mask != ((1 << input.cols) - 1) << input.col
        {
            return None;
        }
        input.usage = read >> input.col;
        if (read == 0 || (trim && width(input.usage) < input.cols) || (pack && read != mask))
            && outputs.iter().filter(|e| same(e, &input)).count() == 1
        {
            omit.push(input);
        }
    }
    (!omit.is_empty()).then_some(omit)
}

fn width(usage: u8) -> u8 {
    (u8::BITS - usage.leading_zeros()) as u8
}

// As with quad-mask lowering, all fallback translation forms in this call
// must see the same choice. Only direct, synchronous re-emission enters it.
type Plan = (Vec<SigElement>, bool);
thread_local! {
    static OMIT: RefCell<Option<Plan>> = const { RefCell::new(None) };
}

struct Restore(Option<Plan>);
impl Drop for Restore {
    fn drop(&mut self) {
        OMIT.replace(self.0.take());
    }
}

fn remove(shader: &mut Shader, omit: &[SigElement], pack: bool) -> bool {
    let (pixel, fields) = if shader.pixel {
        (true, &mut shader.inputs)
    } else if shader.mesh.is_some() {
        (false, &mut shader.outputs)
    } else {
        return false;
    };
    let mut ids = Vec::with_capacity(fields.len());
    let mut seen = vec![false; omit.len()];
    let mut next = 0;
    for e in fields.iter() {
        if !(1..=4).contains(&e.cols) {
            return false;
        }
        let mut mask = (1u8 << e.cols) - 1;
        if let Some(i) = omit.iter().position(|o| same(o, e)) {
            // A sample-frequency declaration can affect pixel execution
            // even without an explicit input read.
            if seen[i] || (pixel && (e.usage != omit[i].usage || matches!(e.interp, 6 | 7))) {
                return false;
            }
            seen[i] = true;
            mask = if pack {
                omit[i].usage
            } else {
                (1 << width(omit[i].usage)) - 1
            };
            if mask == 0 {
                ids.push(None);
                continue;
            }
        }
        ids.push(Some((next, mask)));
        next += 1;
    }
    if !seen.iter().all(|s| *s) || !shader.m.link_signature(pixel, &ids) {
        return false;
    }
    let mut iter = ids.iter();
    fields.retain_mut(|e| {
        let Some((_, mask)) = *iter.next().unwrap() else {
            return false;
        };
        let cols = mask.count_ones() as u8;
        if cols < e.cols {
            // Keep each stage's own usage (some mesh writes may be
            // absent) in the same order as its remapped DXIL operations.
            let mut usage = 0;
            for col in 0..e.cols {
                let bit = 1u8 << col;
                if e.usage & mask & bit != 0 {
                    usage |= 1 << (mask & (bit - 1)).count_ones();
                }
            }
            e.cols = cols;
            e.usage = usage;
        }
        true
    });
    true
}

pub(super) fn apply(shader: &mut Shader) -> bool {
    OMIT.with_borrow(|omit| {
        omit.as_ref()
            .is_none_or(|(omit, pack)| remove(shader, omit, *pack))
    })
}

fn reemit(original: &HostShader, src: &[u8], quad: bool) -> Option<Vec<u8>> {
    let mut next = if quad {
        translate_quad_masked(src)
    } else {
        translate(src)
    }
    .ok()?;
    let bytes = std::mem::take(&mut next.dxil);
    let mut old = original.clone();
    old.dxil.clear();
    // Includes every host binding, sampler, user word and table rule.
    (old == next && bytes != original.dxil).then_some(bytes)
}

/// Link a mesh shader with its actual pixel consumer. Supply the
/// original source containers and their matching, unreplaced host shaders.
/// A failure to prove an exact match leaves the independent programs alone.
/// Oversized programs always use the original whole-element repair.
pub fn link(
    mesh: &HostShader,
    mesh_src: &[u8],
    pixel: &HostShader,
    pixel_src: &[u8],
    quad: bool,
    trim: bool,
    pack: bool,
) -> Option<Linked> {
    if mesh.stage != HwStage::Ms || pixel.stage != HwStage::Ps {
        return None;
    }
    let bytes_before = output_bytes(&mesh.dxil)?;
    let ordinary = bytes_before <= MESH_OUTPUT_LIMIT;
    if ordinary && !trim {
        return None;
    }
    let pack = ordinary && pack;
    let omit = unused(&mesh.dxil, &pixel.dxil, ordinary, pack)?;
    let _restore = Restore(OMIT.replace(Some((omit, pack))));
    let ms = reemit(mesh, mesh_src, false)?;
    let ps = reemit(pixel, pixel_src, quad)?;
    let bytes_after = output_bytes(&ms)?;
    (bytes_after <= MESH_OUTPUT_LIMIT && bytes_after < bytes_before).then_some(Linked {
        mesh: ms,
        pixel: ps,
        bytes_before,
        bytes_after,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn attribute(index: u32) -> SigElement {
        SigElement {
            name: "TEXCOORD".into(),
            index,
            kind: 0,
            comp: 9,
            interp: 2,
            row: Some(8),
            col: (2 * index) as u8,
            cols: 2,
            usage: 0,
            half: false,
        }
    }

    #[test]
    fn links_only_whole_matching_unused_varyings() {
        let mut ps = Shader::new(true);
        let dead = attribute(0);
        let mut live = attribute(1);
        live.usage = 1;
        ps.inputs = vec![dead.clone(), live.clone()];
        let mut wrong = dead.clone();
        wrong.col = 1;
        assert!(!remove(&mut ps, &[wrong], false));
        assert!(!remove(&mut ps, &[attribute(1)], false));
        ps.inputs[0].interp = 6;
        assert!(!remove(&mut ps, std::slice::from_ref(&dead), false));
        ps.inputs[0].interp = 2;
        let mut system = dead.clone();
        system.kind = 3;
        assert!(!same(&system, &system));
        assert!(remove(&mut ps, &[dead], false));
        assert_eq!(ps.inputs, [live]);
    }

    #[test]
    fn trim_preserves_physical_columns_and_internal_holes() {
        let mut first = attribute(0);
        first.cols = 4;
        first.usage = 0b0101;
        let mut packed = attribute(1);
        packed.row = Some(9);
        packed.usage = 1;
        let mut system = attribute(0);
        system.kind = 3;
        system.row = Some(10);
        let inputs = vec![first, packed, system];
        let mut outputs = inputs.clone();
        for e in &mut outputs {
            e.usage = (1 << e.cols) - 1;
        }
        let ps_part = super::super::container::signature(&inputs, true);
        let ms_part = super::super::container::signature(&outputs, false);
        assert!(unused_fields(&ms_part, &ps_part, false, false).is_none());
        let trim = unused_fields(&ms_part, &ps_part, true, false).unwrap();
        assert_eq!(trim.len(), 2);
        let mut ps = Shader::new(true);
        ps.inputs = inputs;
        let mut ms = Shader::new(false);
        ms.outputs = outputs;
        ms.mesh = Some(super::super::shader::Mesh {
            max_vertices: 128,
            max_primitives: 128,
            topology: 2,
        });
        assert!(remove(&mut ps, &trim, false));
        assert!(remove(&mut ms, &trim, false));
        for fields in [&ps.inputs, &ms.outputs] {
            assert_eq!((fields[0].col, fields[0].cols), (0, 3));
            assert_eq!((fields[1].col, fields[1].cols), (2, 1));
            assert_eq!((fields[2].col, fields[2].cols), (0, 2));
        }
        assert_eq!(ps.inputs[0].usage, 0b101);
        assert_eq!(ms.outputs[0].usage, 0b111);
        assert_eq!(ms.outputs[1].usage, 1);
    }

    #[test]
    fn pack_keeps_semantics_and_compacts_only_matched_columns() {
        for mask in [0b1000, 0b1010, 0b1011, 0b1101] {
            let mut field = attribute(0);
            field.cols = 4;
            field.usage = mask;
            let mut ps = Shader::new(true);
            ps.inputs.push(field.clone());
            let mut ms = Shader::new(false);
            ms.mesh = Some(super::super::shader::Mesh {
                max_vertices: 128,
                max_primitives: 128,
                topology: 2,
            });
            field.usage = 15;
            ms.outputs.push(field);
            let input = super::super::container::signature(&ps.inputs, true);
            let output = super::super::container::signature(&ms.outputs, false);
            assert!(unused_fields(&output, &input, true, false).is_none());
            let omit = unused_fields(&output, &input, true, true).unwrap();
            assert!(remove(&mut ps, &omit, true));
            assert!(remove(&mut ms, &omit, true));
            let cols = mask.count_ones() as u8;
            for field in [&ps.inputs[0], &ms.outputs[0]] {
                assert_eq!((field.row, field.col, field.cols), (Some(8), 0, cols));
                assert_eq!(field.usage, (1 << cols) - 1);
                assert_eq!(field.interp, 2);
            }
        }
    }

    #[test]
    fn linked_translation_never_changes_the_next_standalone_translation() {
        let mut ps = Shader::new(true);
        ps.inputs = vec![attribute(0)];
        {
            let _restore = Restore(OMIT.replace(Some((vec![attribute(0)], false))));
            assert!(apply(&mut ps));
            assert!(ps.inputs.is_empty());
        }
        ps.inputs = vec![attribute(0)];
        assert!(apply(&mut ps));
        assert_eq!(ps.inputs, [attribute(0)]);
    }
}
