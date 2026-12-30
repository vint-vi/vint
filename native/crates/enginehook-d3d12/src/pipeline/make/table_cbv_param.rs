//! The table views of a derived root signature.
//!
//! A translated stage reads a constant view it loads from a title descriptor
//! table at a constant entry as `b<entry>` in
//! [`table_cbv_space`]`(parameter)`, so the AMD compiler
//! reads it through the scalar constant cache instead of per-lane typed loads
//! (`enginehook_decompiler::engine::layout`). Read-only and written views at a
//! constant entry are `t<entry>` and `u<entry>` of the same space: their
//! descriptor is loaded from the table at a constant offset, with nothing to
//! work out per view. For each title **view** table parameter (CBV/SRV/UAV
//! ranges, the CBV/SRV/UAV heap), the host signature appends one descriptor
//! table with three unbounded ranges at `b0`, `t0` and `u0` of that space, all
//! from the table's first descriptor on; the list binds it with the title's own table handle beside the
//! table's base word (`console/list/dispatch.rs`), so entry `e` is descriptor
//! `e` of the table the title bound. Descriptors and data are volatile, as
//! the heap reads they replace: the engine may write a descriptor of a bound
//! table until the list executes.
//!
//! Which tables: the translator promotes from the facts it has (its program's
//! root layout names the parameter a table, its resource table names the
//! entry a CBV); it never sees the title signature (stage keys are
//! root-independent). The title's range *types* are not the shared fact: a
//! title table may declare only SRV ranges and still hold, at the entry the
//! program reads, the CBV the engine created there (console descriptors are
//! untyped; the heap read before this change read that same descriptor as a
//! CBV). The shared fact is "a descriptor table in the view heap", so every
//! such table gets the appended range, and translator and root agree by
//! construction. Entries the stage does not read are never accessed, which
//! volatile descriptors allow whatever view they hold. A sampler table (the
//! sampler heap) gets none: a CBV range cannot point there.
//!
//! Budget: one DWORD per appended table, after the view words, keeping one
//! DWORD for the quad-mask constant (`mask_param.rs`). A view table that no
//! longer fits gets none; a stage reading through it is the named refusal
//! `table-cbv-root-signature-full` at the PSO create, and a stage reading a
//! parameter that is no view table `table-cbv-param-not-a-view-table`
//! (`root_layout.rs`).
//!
//! Cost: computed once per title root signature; per bind one array read
//! and, for a promoted table, one host `SetGraphics/ComputeRootDescriptorTable`.

use enginehook_decompiler::engine::layout::TABLE_VIEW_SPACE;
use windows::Win32::Graphics::Direct3D12::{
    D3D12_DESCRIPTOR_RANGE1, D3D12_DESCRIPTOR_RANGE_FLAG_DATA_VOLATILE,
    D3D12_DESCRIPTOR_RANGE_FLAG_DESCRIPTORS_VOLATILE, D3D12_DESCRIPTOR_RANGE_TYPE_CBV, D3D12_DESCRIPTOR_RANGE_TYPE_SAMPLER,
    D3D12_DESCRIPTOR_RANGE_TYPE_SRV, D3D12_DESCRIPTOR_RANGE_TYPE_UAV,
    D3D12_ROOT_DESCRIPTOR_TABLE1,
    D3D12_ROOT_PARAMETER1, D3D12_ROOT_PARAMETER1_0, D3D12_ROOT_PARAMETER_TYPE_32BIT_CONSTANTS,
    D3D12_ROOT_PARAMETER_TYPE_DESCRIPTOR_TABLE,
};

/// The register space of the views in the table of title parameter `parameter`.
pub(in crate::pipeline) const fn table_cbv_space(parameter: u8) -> u32 {
    TABLE_VIEW_SPACE + parameter as u32
}

/// The D3D12 root-signature size limit, in DWORDs.
pub(in crate::pipeline) const MAX_ROOT_DWORDS: u32 = 64;
/// DWORDs kept for the quad-mask constant appended after this pass.
pub(in crate::pipeline) const MASK_RESERVE: u32 = 1;
/// A title parameter with no appended table.
const NONE: u8 = u8::MAX;
/// Title parameters a signature can hold (one DWORD each at least).
pub const TABLE_PARAMS: usize = 64;

/// For each title parameter index, the host parameter of its appended table
/// of views, or none. Read once per table bind.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct TableCbvParams([u8; TABLE_PARAMS]);

impl TableCbvParams {
    /// No appended table.
    pub const EMPTY: Self = Self([NONE; TABLE_PARAMS]);

    /// The host parameter bound beside title table parameter `title`.
    #[inline]
    pub fn of(&self, title: u32) -> Option<u32> {
        match self.0.get(title as usize) {
            Some(&p) if p != NONE => Some(u32::from(p)),
            _ => None,
        }
    }

    /// A map with the given title-to-host pairs, for tests that bind a
    /// promoted table without deriving a signature.
    #[cfg(test)]
    pub(crate) fn with(pairs: &[(u32, u8)]) -> Self {
        let mut map = Self::EMPTY;
        for &(title, host) in pairs {
            map.0[title as usize] = host;
        }
        map
    }
}

/// The DWORDs `params` cost.
pub(in crate::pipeline) fn cost(params: &[D3D12_ROOT_PARAMETER1]) -> u32 {
    params
        .iter()
        // SAFETY: the type names the constants arm.
        .map(|p| match p.ParameterType {
            D3D12_ROOT_PARAMETER_TYPE_32BIT_CONSTANTS => unsafe { p.Anonymous.Constants.Num32BitValues },
            D3D12_ROOT_PARAMETER_TYPE_DESCRIPTOR_TABLE => 1,
            _ => 2,
        })
        .sum()
}

/// Whether title parameter `p` is a view table: a descriptor table with
/// ranges and none of them samplers (D3D12 keeps sampler ranges in tables of
/// their own, bound in the sampler heap).
fn is_view_table(p: &D3D12_ROOT_PARAMETER1) -> bool {
    if p.ParameterType != D3D12_ROOT_PARAMETER_TYPE_DESCRIPTOR_TABLE {
        return false;
    }
    // SAFETY: the type names the table arm; its array has
    // `NumDescriptorRanges` entries owned by the deserializer.
    let table = unsafe { &p.Anonymous.DescriptorTable };
    if table.NumDescriptorRanges == 0 || table.pDescriptorRanges.is_null() {
        return false;
    }
    // SAFETY: as above.
    let ranges = unsafe { std::slice::from_raw_parts(table.pDescriptorRanges, table.NumDescriptorRanges as usize) };
    ranges.iter().all(|r| r.RangeType != D3D12_DESCRIPTOR_RANGE_TYPE_SAMPLER)
}

/// The ranges of one appended table: one for each class of view.
pub(in crate::pipeline) type Ranges = [D3D12_DESCRIPTOR_RANGE1; 3];

/// The ranges of each appended table, for the title parameters of
/// `title` that get one within the budget `params` leaves. The caller keeps
/// the returned ranges alive until the signature is serialized and passes
/// them to [`append`].
pub(in crate::pipeline) fn plan(title: &[D3D12_ROOT_PARAMETER1], params: &[D3D12_ROOT_PARAMETER1]) -> Vec<(u32, Ranges)> {
    let mut room = MAX_ROOT_DWORDS.saturating_sub(cost(params) + MASK_RESERVE);
    let mut out = Vec::new();
    for (index, p) in title.iter().enumerate().take(TABLE_PARAMS) {
        if room == 0 {
            break;
        }
        if !is_view_table(p) {
            continue;
        }
        room -= 1;
        out.push((index as u32, ranges_in(table_cbv_space(index as u8))));
    }
    out
}

/// The ranges of the appended table whose registers are in `space`.
fn ranges_in(space: u32) -> Ranges {
    let classes = [D3D12_DESCRIPTOR_RANGE_TYPE_CBV, D3D12_DESCRIPTOR_RANGE_TYPE_SRV, D3D12_DESCRIPTOR_RANGE_TYPE_UAV];
    classes.map(|class| D3D12_DESCRIPTOR_RANGE1 {
        RangeType: class,
        NumDescriptors: u32::MAX,
        BaseShaderRegister: 0,
        RegisterSpace: space,
        Flags: D3D12_DESCRIPTOR_RANGE_FLAG_DESCRIPTORS_VOLATILE | D3D12_DESCRIPTOR_RANGE_FLAG_DATA_VOLATILE,
        OffsetInDescriptorsFromTableStart: 0,
    })
}

/// The ranges host parameter `p` has in this build's form, when it is an
/// appended table an earlier build made with constant views alone (a pipeline
/// list keeps the signatures it was recorded with, `precreate::flavour`).
pub(in crate::pipeline) fn widened(p: &D3D12_ROOT_PARAMETER1) -> Option<Ranges> {
    if p.ParameterType != D3D12_ROOT_PARAMETER_TYPE_DESCRIPTOR_TABLE {
        return None;
    }
    // SAFETY: the type names the table arm.
    let table = unsafe { &p.Anonymous.DescriptorTable };
    if table.NumDescriptorRanges != 1 || table.pDescriptorRanges.is_null() {
        return None;
    }
    // SAFETY: the table has one range, owned by whoever owns `p`.
    let range = unsafe { &*table.pDescriptorRanges };
    let own = table_cbv_space(0)..=table_cbv_space(u8::MAX);
    (range.RangeType == D3D12_DESCRIPTOR_RANGE_TYPE_CBV && own.contains(&range.RegisterSpace)).then(|| ranges_in(range.RegisterSpace))
}

/// Appends one descriptor table per planned set of ranges, visible as its title
/// table, and answers the title-to-host index map. `ranges` must outlive the
/// serialization of `params`.
pub(in crate::pipeline) fn append(
    title: &[D3D12_ROOT_PARAMETER1],
    params: &mut Vec<D3D12_ROOT_PARAMETER1>,
    ranges: &[(u32, Ranges)],
) -> TableCbvParams {
    let mut map = TableCbvParams::EMPTY;
    for (title_index, ranges) in ranges {
        let host = params.len();
        map.0[*title_index as usize] = host as u8;
        params.push(D3D12_ROOT_PARAMETER1 {
            ParameterType: D3D12_ROOT_PARAMETER_TYPE_DESCRIPTOR_TABLE,
            Anonymous: D3D12_ROOT_PARAMETER1_0 {
                DescriptorTable: D3D12_ROOT_DESCRIPTOR_TABLE1 {
                    NumDescriptorRanges: ranges.len() as u32,
                    pDescriptorRanges: ranges.as_ptr(),
                },
            },
            ShaderVisibility: title[*title_index as usize].ShaderVisibility,
        });
    }
    map
}
