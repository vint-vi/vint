//! The one pre-create list, read by every build flavour in its own form.
//!
//! A record names its shader stages by the console source, which no flavour
//! changes, and its root signature by the host blob, which they do change
//! (`crate::pipeline::make::derived_root`, `mask_param`):
//!
//! | build | what its root signatures have |
//! |---|---|
//! | `amd` | the AGS table after the view words, when it fits |
//! | `nvidia` | every root view volatile, the mask constant seen by all stages |
//!
//! So a list recorded by one flavour named root signatures no create of
//! another asks for: the walk made pipelines nobody used, and the title
//! compiled its own in play. The reader therefore puts each root signature in
//! this build's form ([`form`]) and each record on it ([`view`]), as it makes
//! this host's stage keys. The file keeps what was recorded.
//!
//! The form is known exactly while the signature has DWORDs to spare: what
//! the derivation appends then depends on nothing else. Of a fuller one
//! nothing is guessed: it is read as recorded, or left out when it
//! carries another flavour's mark. An `nvidia` signature has lost the title's
//! own promises, so no other flavour can read it.
//!
//! An earlier build of any flavour gave the appended tables of views constant
//! views alone (`crate::pipeline::make::table_cbv_param`); this one's stages find every
//! class of view there. Such a signature is read with all three ranges, at the
//! same cost in DWORDs.
//!
//! A file two flavours of an earlier version recorded into holds most pipelines
//! twice. The import drops the second record of each ([`once`]).
//!
//! The measuring builds up to 2.1 could append a counter UAV as the last
//! parameter ([`COUNTER_SLOT`]); it is taken off here.

use std::borrow::Cow;
use std::collections::{HashMap, HashSet};

use crate::pipeline::make::derived_root::AMD_EXT_SPACE;
use enginehook_decompiler::engine::layout::{QUAD_MASK_SPACE, ROOT_VIEW_SPACE, VIEW_WORDS};
use windows::Win32::Graphics::Direct3D12::*;
use windows::core::Interface;

use super::list::{self, Id, List, Record, Root};
use crate::gpu_build::{AGS, ROOT_DATA_VOLATILE};
use crate::pipeline::serialize_versioned_root_signature;
use crate::pipeline::make::table_cbv_param::{cost, widened};

/// The most DWORDs a signature costs, the AGS table included, for its form in
/// the other flavours to be certain: the last parameter the derivation may
/// append (2 DWORDs) still had room, so none was left out.
const CERTAIN_DWORDS: u32 = 62;

/// The root UAV that measuring builds up to 2.1 appended: no build does now.
const COUNTER_SLOT: u32 = 249;

/// A root signature as a build of another kind would have made it.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) struct Form {
    pub(super) ags: bool,
    pub(super) nvidia: bool,
}

/// This build's.
pub(super) const OWN: Form = Form { ags: AGS, nvidia: ROOT_DATA_VOLATILE };

fn is_ags(p: &D3D12_ROOT_PARAMETER1) -> bool {
    if p.ParameterType != D3D12_ROOT_PARAMETER_TYPE_DESCRIPTOR_TABLE {
        return false;
    }
    // SAFETY: the type names the table arm.
    let table = unsafe { &p.Anonymous.DescriptorTable };
    // SAFETY: a table's ranges are the deserializer's; one entry is there.
    table.NumDescriptorRanges == 1 && unsafe { (*table.pDescriptorRanges).RegisterSpace } == AMD_EXT_SPACE
}

fn is_mask(p: &D3D12_ROOT_PARAMETER1) -> bool {
    // SAFETY: the type names the constants arm.
    p.ParameterType == D3D12_ROOT_PARAMETER_TYPE_32BIT_CONSTANTS && unsafe { p.Anonymous.Constants.RegisterSpace } == QUAD_MASK_SPACE
}

fn is_view(p: &D3D12_ROOT_PARAMETER1, kind: D3D12_ROOT_PARAMETER_TYPE, slot: u32) -> bool {
    // SAFETY: `kind` names the descriptor arm.
    p.ParameterType == kind && unsafe { (p.Anonymous.Descriptor.RegisterSpace, p.Anonymous.Descriptor.ShaderRegister) } == (ROOT_VIEW_SPACE, slot)
}

/// Whether `blob` is of the `nvidia` flavour: no other can read it.
fn nvidia_only(blob: &[u8]) -> bool {
    form(blob, Form { ags: false, nvidia: false }).is_none() && form(blob, Form { ags: false, nvidia: true }).is_some()
}

/// The host signature `blob` in the form `want`; `None` when it is another
/// flavour's and what `want` has instead cannot be told. A blob without a
/// flavour's mark (a local signature, a full one, one the runtime does not
/// read) is answered as it is.
pub(super) fn form(blob: &[u8], want: Form) -> Option<Cow<'_, [u8]>> {
    let as_is = Some(Cow::Borrowed(blob));
    let mut out: Option<ID3D12VersionedRootSignatureDeserializer> = None;
    // SAFETY: the blob lives for the call; the out pointer is a local
    // `Option<Interface>` of the IID passed.
    let read = unsafe {
        D3D12CreateVersionedRootSignatureDeserializer(
            blob.as_ptr().cast(),
            blob.len(),
            &ID3D12VersionedRootSignatureDeserializer::IID,
            std::ptr::from_mut(&mut out).cast(),
        )
    };
    let (Ok(()), Some(deserializer)) = (read, out) else { return as_is };
    // SAFETY: the description lives as long as the deserializer.
    let Ok(desc) = (unsafe { deserializer.GetRootSignatureDescAtVersion(D3D_ROOT_SIGNATURE_VERSION_1_1) }) else { return as_is };
    // SAFETY: version 1.1 makes `Desc_1_1` the live arm.
    let desc = unsafe { &(*desc).Anonymous.Desc_1_1 };
    if desc.Flags.contains(D3D12_ROOT_SIGNATURE_FLAG_LOCAL_ROOT_SIGNATURE) || desc.NumParameters == 0 || desc.NumStaticSamplers != 0 {
        return as_is;
    }
    // SAFETY: the deserializer's array of `NumParameters` entries.
    let mut params = unsafe { std::slice::from_raw_parts(desc.pParameters, desc.NumParameters as usize) }.to_vec();
    // Last of all, so its absence moves nothing.
    let counter = params.last().is_some_and(|p| is_view(p, D3D12_ROOT_PARAMETER_TYPE_UAV, COUNTER_SLOT));
    if counter {
        params.pop();
    }
    let table = params.iter().position(is_ags);
    let mask = params.iter().position(is_mask);
    let words = params.iter().position(|p| is_view(p, D3D12_ROOT_PARAMETER_TYPE_SRV, VIEW_WORDS.index));
    // The full ranges of each table an earlier build made with constant views
    // alone, alive until the signature is serialized.
    let wide: Vec<_> = params.iter().enumerate().filter_map(|(at, p)| Some((at, widened(p)?))).collect();
    if table.is_none() && mask.is_none() && words.is_none() && wide.is_empty() {
        // Not one the derivation made: no form to change.
        return as_is;
    }
    let nvidia = mask.is_some_and(|at| params[at].ShaderVisibility == D3D12_SHADER_VISIBILITY_ALL);
    let have = Form { ags: table.is_some(), nvidia };
    if have == want && !counter && wide.is_empty() {
        return as_is;
    }
    if nvidia && !want.nvidia {
        return None;
    }
    for (at, ranges) in &wide {
        params[*at].Anonymous.DescriptorTable =
            D3D12_ROOT_DESCRIPTOR_TABLE1 { NumDescriptorRanges: ranges.len() as u32, pDescriptorRanges: ranges.as_ptr() };
    }
    let certain = cost(&params) + u32::from(table.is_none()) <= CERTAIN_DWORDS;
    // The table's range, alive until the signature is serialized.
    let range = D3D12_DESCRIPTOR_RANGE1 {
        RangeType: D3D12_DESCRIPTOR_RANGE_TYPE_UAV,
        NumDescriptors: 1,
        BaseShaderRegister: 0,
        RegisterSpace: AMD_EXT_SPACE,
        Flags: D3D12_DESCRIPTOR_RANGE_FLAG_NONE,
        OffsetInDescriptorsFromTableStart: 0,
    };
    let mut changed = counter || !wide.is_empty();
    match (table, words) {
        (Some(_), _) if !want.ags && !certain => return None,
        (Some(at), _) if !want.ags => {
            params.remove(at);
            changed = true;
        }
        (None, Some(words)) if want.ags && certain => {
            let table = D3D12_ROOT_PARAMETER1 {
                ParameterType: D3D12_ROOT_PARAMETER_TYPE_DESCRIPTOR_TABLE,
                Anonymous: D3D12_ROOT_PARAMETER1_0 {
                    DescriptorTable: D3D12_ROOT_DESCRIPTOR_TABLE1 { NumDescriptorRanges: 1, pDescriptorRanges: &range },
                },
                ShaderVisibility: D3D12_SHADER_VISIBILITY_ALL,
            };
            params.insert(words + 1, table);
            changed = true;
        }
        _ => {}
    }
    if want.nvidia && !nvidia && mask.is_some() {
        changed = true;
        for p in &mut params {
            if is_mask(p) {
                p.ShaderVisibility = D3D12_SHADER_VISIBILITY_ALL;
            } else if [D3D12_ROOT_PARAMETER_TYPE_CBV, D3D12_ROOT_PARAMETER_TYPE_SRV, D3D12_ROOT_PARAMETER_TYPE_UAV].contains(&p.ParameterType) {
                p.Anonymous.Descriptor.Flags = D3D12_ROOT_DESCRIPTOR_FLAG_DATA_VOLATILE;
            }
        }
    }
    if !changed {
        return as_is;
    }
    let host = D3D12_VERSIONED_ROOT_SIGNATURE_DESC {
        Version: D3D_ROOT_SIGNATURE_VERSION_1_1,
        Anonymous: D3D12_VERSIONED_ROOT_SIGNATURE_DESC_0 {
            Desc_1_1: D3D12_ROOT_SIGNATURE_DESC1 {
                NumParameters: params.len() as u32,
                pParameters: params.as_ptr(),
                NumStaticSamplers: 0,
                pStaticSamplers: std::ptr::null(),
                Flags: desc.Flags,
            },
        },
    };
    Some(Cow::Owned(serialize_versioned_root_signature(&host).ok()?))
}

/// The root signatures of a list that are not in this build's form.
#[derive(Clone, Debug, Default)]
pub(in crate::pipeline) struct Roots {
    want: Form,
    /// Recorded key -> this build's; `None`: another flavour's alone.
    to: HashMap<u128, Option<u128>>,
}

impl Roots {
    /// Of `records`, for this build.
    pub(super) fn of<'r>(records: impl IntoIterator<Item = &'r Record>) -> Self {
        Self::in_form(records, OWN)
    }

    pub(super) fn in_form<'r>(records: impl IntoIterator<Item = &'r Record>, want: Form) -> Self {
        let mut to = HashMap::new();
        for record in records {
            let Record::Root(root) = record else { continue };
            match form(&root.blob, want) {
                Some(Cow::Borrowed(_)) => {}
                Some(Cow::Owned(blob)) => {
                    to.insert(root.key, Some(xxhash_rust::xxh3::xxh3_128(&blob)));
                }
                None => {
                    to.insert(root.key, None);
                }
            }
        }
        Self { want, to }
    }

    /// Puts `record` on this build's root signature; false when it is another
    /// flavour's alone.
    pub(in crate::pipeline) fn apply(&self, record: &mut Record) -> bool {
        let at = match record {
            Record::Graphics(g) => &mut g.root,
            Record::Compute(c) => &mut c.root,
            Record::Mesh(m) => &mut m.root,
            Record::Root(root) => {
                return match self.to.get(&root.key) {
                    None => true,
                    Some(None) => false,
                    Some(Some(key)) => {
                        let Some(blob) = form(&root.blob, self.want).map(Cow::into_owned) else { return false };
                        *root = Root { key: *key, blob, ..*root };
                        true
                    }
                };
            }
        };
        match self.to.get(at) {
            None => true,
            Some(Some(key)) => {
                *at = *key;
                true
            }
            Some(None) => false,
        }
    }

    /// The recipe of `record` in this build's form. A root signature, and a
    /// record of another flavour alone, keep their own.
    pub(super) fn id(&self, record: &Record) -> Id {
        let moved = match record.root() {
            Some(root) if matches!(self.to.get(&root), Some(Some(_))) => {
                let mut record = record.clone();
                self.apply(&mut record);
                Some(record.id())
            }
            _ => None,
        };
        moved.unwrap_or_else(|| record.id())
    }
}

/// Puts every record of `list` in this build's form, each pipeline once, and
/// fills in the ids. Another flavour's own are left out, and the masked
/// variants this build makes in another form ([`list::superseded`]).
pub(super) fn view(list: &mut List) {
    let roots = Roots::of(&list.records);
    list.recorded_roots = list.records.iter().filter(|r| matches!(r, Record::Root(_))).map(Record::name).collect();
    let count = list.records.len();
    let mut seen = HashSet::with_capacity(count);
    let places = std::mem::take(&mut list.places);
    let keys = std::mem::replace(&mut list.keys, Vec::with_capacity(count));
    let records = std::mem::replace(&mut list.records, Vec::with_capacity(count));
    for ((mut record, place), key) in records.into_iter().zip(places).zip(keys) {
        if !roots.apply(&mut record) {
            list.foreign += 1;
            continue;
        }
        if list::superseded(&record) {
            continue;
        }
        let id = record.id();
        if !seen.insert(id) {
            if let Id::Pso(id) = id {
                list.repeated += 1;
                list.again.push((key, id));
            }
            continue;
        }
        list.records.push(record);
        list.places.push(place);
        list.keys.push(key);
        list.ids.push(id);
    }
    list.roots = roots;
}

/// Which of `records` an import keeps, so that each pipeline is there once: the
/// record written first, unless only the `nvidia` flavour can read it and another
/// one every flavour can. Root signatures all stay.
pub(super) fn once(records: &[Record]) -> Vec<bool> {
    let roots = Roots::of(records);
    let closed: HashSet<u128> = records
        .iter()
        .filter_map(|r| match r {
            Record::Root(root) if nvidia_only(&root.blob) => Some(root.key),
            _ => None,
        })
        .collect();
    let open = |record: &Record| record.root().is_none_or(|root| !closed.contains(&root));
    let mut kept: HashMap<Id, usize> = HashMap::with_capacity(records.len());
    for (at, record) in records.iter().enumerate() {
        let first = kept.entry(roots.id(record)).or_insert(at);
        if !open(&records[*first]) && open(record) {
            *first = at;
        }
    }
    let mut stay = vec![false; records.len()];
    kept.into_values().for_each(|at| stay[at] = true);
    stay
}

#[cfg(test)]
#[path = "flavour_tests.rs"]
mod tests;
