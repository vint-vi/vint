//! What a host root signature declares, and the check that a translated
//! stage binds only what it declares.
//!
//! The host signature is derived from the title's at its create
//! ([`super::derived_root`]): the title's parameters at their indices,
//! re-declared at the registers the translator reads them from
//! (`enginehook_decompiler::engine`: root views `b/t/u<i>` space 1, constants
//! `b<i>` space 2, table base words `b<i>` space 3, direct heap indexing).
//! A stage binding that signature does not declare is either a title
//! parameter the stage reads with another kind than the title declared, or a
//! host-owned binding with no title parameter behind it (host user-data
//! words, view metadata, immediate samplers, other host slots); each is named
//! here before the device call, which would only answer `E_INVALIDARG`.
//!
//! - The layout is decoded **once**, when the root signature is created, from
//!   the blob the title serialized (the host deserializer, no hand parse), and
//!   rides on the host object as private data, like the root key.
//! - The stage side is the emitted DXIL's own PSV0 binding table and SFI0
//!   heap-indexing flags: the translator's answer, read from its output.
//! - A binding the layout does not cover is named by [`unbound_shape`]
//!   (`shader-binding-not-in-root-signature` for a title parameter of another
//!   kind, `user-data-host-word-unported`, `view-words-root-signature-full`, `table-cbv-root-signature-full`,
//!   `amd-ext-root-signature-full`,
//!   `table-cbv-param-not-a-view-table`, `immediate-sampler-unported`, `host-slot-unported`); direct heap
//!   indexing without the root signature's heap flag is `root-signature-heap-indexing-missing`.
//!   Both log the stage, the binding, the layout and its DWORD use once per process.

use windows::core::{Interface, GUID};
use windows::Win32::Graphics::Direct3D12::{
    D3D12CreateVersionedRootSignatureDeserializer, ID3D12RootSignature,
    ID3D12VersionedRootSignatureDeserializer, D3D12_ROOT_PARAMETER_TYPE_32BIT_CONSTANTS,
    D3D12_ROOT_PARAMETER_TYPE_CBV, D3D12_ROOT_PARAMETER_TYPE_DESCRIPTOR_TABLE,
    D3D12_ROOT_PARAMETER_TYPE_SRV, D3D12_ROOT_PARAMETER_TYPE_UAV, D3D_ROOT_SIGNATURE_VERSION_1_1,
};

use crate::dxbc::{Container, FourCC};

use crate::error::{Error, Result, Step};

/// The private-data GUID the layout rides under on a host root signature.
const ROOT_LAYOUT_GUID: GUID = GUID::from_u128(0x5e1b_7c42_0d3a_4f6e_9b21_8a7c_3d4e_5f61);

/// D3D12 `D3D12_ROOT_SIGNATURE_FLAG_CBV_SRV_UAV_HEAP_DIRECTLY_INDEXED`.
const FLAG_RESOURCE_HEAP: u32 = 0x400;
/// D3D12 `D3D12_ROOT_SIGNATURE_FLAG_SAMPLER_HEAP_DIRECTLY_INDEXED`.
const FLAG_SAMPLER_HEAP: u32 = 0x800;
/// DXIL SFI0 feature bits for direct heap indexing: `ResourceDescriptorHeapIndexing`
/// `0x200_0000` and `SamplerDescriptorHeapIndexing` `0x400_0000`, the bits the
/// emitter writes into SFI0 (the container's feature word). Not
/// the emitter's internal `flags::RESOURCE_HEAP`/`SAMPLER_HEAP` (bits 30/31),
/// which never reach the container.
pub(in crate::pipeline) const SFI_RESOURCE_HEAP: u64 = 0x200_0000;
const SFI_SAMPLER_HEAP: u64 = 0x400_0000;
/// `D3D_SHADER_REQUIRES_RAYTRACING_TIER_1_1`: a ray query in the program.
#[cfg(feature = "diagnostics")]
pub(in crate::pipeline) const SFI_RAY_QUERY: u64 = 0x10_0000;

/// The visibility a compute stage checks with: compute ignores
/// `ShaderVisibility`, so every declaration is visible to it.
pub(in crate::pipeline) const ANY_STAGE: u32 = u32::MAX;

/// The `D3D12_SHADER_VISIBILITY` a plan stage reads declarations under.
pub(in crate::pipeline) const fn visibility(stage: super::super::ShaderStage) -> u32 {
    use super::super::ShaderStage;
    match stage {
        ShaderStage::Vertex => 1,
        ShaderStage::Hull => 2,
        ShaderStage::Domain => 3,
        ShaderStage::Geometry => 4,
        ShaderStage::Pixel => 5,
        ShaderStage::Mesh => 7,
        ShaderStage::Compute => ANY_STAGE,
    }
}

/// The register class a binding or a declaration is in.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u32)]
pub(in crate::pipeline) enum Class {
    Srv = 0,
    Uav = 1,
    Cbv = 2,
    Sampler = 3,
}

impl Class {
    const fn from_range(range: i32) -> Option<Self> {
        // `D3D12_DESCRIPTOR_RANGE_TYPE`: SRV 0, UAV 1, CBV 2, SAMPLER 3.
        match range {
            0 => Some(Class::Srv),
            1 => Some(Class::Uav),
            2 => Some(Class::Cbv),
            3 => Some(Class::Sampler),
            _ => None,
        }
    }

    /// The PSV0 resource type's class (`PSVResourceType`).
    const fn from_psv(kind: u32) -> Option<Self> {
        match kind {
            1 => Some(Class::Sampler),
            2 => Some(Class::Cbv),
            3..=5 | 11 => Some(Class::Srv),
            6..=9 | 12 => Some(Class::Uav),
            _ => None,
        }
    }
}

/// One register range a root signature declares to one visibility.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(in crate::pipeline) struct Declared {
    pub(in crate::pipeline) class: Class,
    pub(in crate::pipeline) space: u32,
    pub(in crate::pipeline) first: u32,
    /// `u32::MAX` for an unbounded table range.
    pub(in crate::pipeline) count: u32,
    /// `D3D12_SHADER_VISIBILITY` (0 = all).
    pub(in crate::pipeline) visibility: u32,
}

impl Declared {
    /// Whether this range, as `visibility` sees it, holds `binding`.
    pub(in crate::pipeline) fn covers(&self, binding: Binding, visibility: u32) -> bool {
        self.class == binding.class
            && self.space == binding.space
            && (self.visibility == 0 || visibility == ANY_STAGE || self.visibility == visibility)
            && binding.register >= self.first
            && (self.count == u32::MAX || binding.register - self.first < self.count)
    }
}

/// What one root signature declares.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(in crate::pipeline) struct RootLayout {
    pub(in crate::pipeline) flags: u32,
    /// The DWORDs the signature's parameters cost (constants their words,
    /// tables 1, root views 2; 64 at most).
    pub(in crate::pipeline) dwords: u32,
    pub(in crate::pipeline) declared: Vec<Declared>,
}

/// One binding a translated stage's DXIL names.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(in crate::pipeline) struct Binding {
    pub(in crate::pipeline) class: Class,
    pub(in crate::pipeline) space: u32,
    pub(in crate::pipeline) register: u32,
}

impl RootLayout {
    /// Decodes a serialized root signature with the host deserializer.
    /// `None` when the runtime cannot read it (the create would fail first).
    pub(in crate::pipeline) fn from_blob(blob: &[u8]) -> Option<Self> {
        let mut out: Option<ID3D12VersionedRootSignatureDeserializer> = None;
        // SAFETY: the blob lives for the call; the out pointer is a local
        // `Option<Interface>` of the IID passed.
        unsafe {
            D3D12CreateVersionedRootSignatureDeserializer(
                blob.as_ptr().cast(),
                blob.len(),
                &ID3D12VersionedRootSignatureDeserializer::IID,
                std::ptr::from_mut(&mut out).cast(),
            )
        }
        .ok()?;
        let deserializer = out?;
        // SAFETY: the description is owned by the deserializer, read before
        // it drops.
        let desc = unsafe { deserializer.GetRootSignatureDescAtVersion(D3D_ROOT_SIGNATURE_VERSION_1_1) }.ok()?;
        // SAFETY: version 1.1 was asked for, so `Desc_1_1` is the live arm.
        let desc = unsafe { &(*desc).Anonymous.Desc_1_1 };
        let mut layout = RootLayout { flags: desc.Flags.0 as u32, dwords: 0, declared: Vec::new() };
        let parameters = if desc.NumParameters == 0 {
            &[][..]
        } else {
            // SAFETY: the deserializer's array of `NumParameters` entries.
            unsafe { std::slice::from_raw_parts(desc.pParameters, desc.NumParameters as usize) }
        };
        layout.dwords = super::table_cbv_param::cost(parameters);
        for parameter in parameters {
            let visibility = parameter.ShaderVisibility.0 as u32;
            let mut view = |class, space, first| {
                layout.declared.push(Declared { class, space, first, count: 1, visibility });
            };
            // SAFETY: each arm reads the union member its parameter type names.
            unsafe {
                match parameter.ParameterType {
                    D3D12_ROOT_PARAMETER_TYPE_32BIT_CONSTANTS => {
                        let c = &parameter.Anonymous.Constants;
                        view(Class::Cbv, c.RegisterSpace, c.ShaderRegister);
                    }
                    D3D12_ROOT_PARAMETER_TYPE_CBV => {
                        let d = &parameter.Anonymous.Descriptor;
                        view(Class::Cbv, d.RegisterSpace, d.ShaderRegister);
                    }
                    D3D12_ROOT_PARAMETER_TYPE_SRV => {
                        let d = &parameter.Anonymous.Descriptor;
                        view(Class::Srv, d.RegisterSpace, d.ShaderRegister);
                    }
                    D3D12_ROOT_PARAMETER_TYPE_UAV => {
                        let d = &parameter.Anonymous.Descriptor;
                        view(Class::Uav, d.RegisterSpace, d.ShaderRegister);
                    }
                    D3D12_ROOT_PARAMETER_TYPE_DESCRIPTOR_TABLE => {
                        let table = &parameter.Anonymous.DescriptorTable;
                        let ranges = if table.NumDescriptorRanges == 0 {
                            &[][..]
                        } else {
                            std::slice::from_raw_parts(
                                table.pDescriptorRanges,
                                table.NumDescriptorRanges as usize,
                            )
                        };
                        for range in ranges {
                            let Some(class) = Class::from_range(range.RangeType.0) else { continue };
                            layout.declared.push(Declared {
                                class,
                                space: range.RegisterSpace,
                                first: range.BaseShaderRegister,
                                count: range.NumDescriptors,
                                visibility,
                            });
                        }
                    }
                    _ => {}
                }
            }
        }
        let samplers = if desc.NumStaticSamplers == 0 {
            &[][..]
        } else {
            // SAFETY: the deserializer's array of `NumStaticSamplers` entries.
            unsafe { std::slice::from_raw_parts(desc.pStaticSamplers, desc.NumStaticSamplers as usize) }
        };
        for sampler in samplers {
            layout.declared.push(Declared {
                class: Class::Sampler,
                space: sampler.RegisterSpace,
                first: sampler.ShaderRegister,
                count: 1,
                visibility: sampler.ShaderVisibility.0 as u32,
            });
        }
        Some(layout)
    }

    fn encode(&self) -> Vec<u32> {
        let mut words = Vec::with_capacity(2 + 5 * self.declared.len());
        words.push(self.flags);
        words.push(self.dwords);
        for d in &self.declared {
            words.extend([d.class as u32, d.space, d.first, d.count, d.visibility]);
        }
        words
    }

    fn decode(words: &[u32]) -> Option<Self> {
        let [flags, dwords, rest @ ..] = words else { return None };
        let (flags, dwords) = (*flags, *dwords);
        let mut declared = Vec::with_capacity(rest.len() / 5);
        for row in rest.chunks_exact(5) {
            let class = match row[0] {
                0 => Class::Srv,
                1 => Class::Uav,
                2 => Class::Cbv,
                3 => Class::Sampler,
                _ => return None,
            };
            declared.push(Declared { class, space: row[1], first: row[2], count: row[3], visibility: row[4] });
        }
        Some(RootLayout { flags, dwords, declared })
    }

    /// Attaches this layout to the host root signature it was decoded for.
    pub(in crate::pipeline) fn attach(&self, root: &ID3D12RootSignature) -> windows::core::Result<()> {
        let words = self.encode();
        // SAFETY: `root` is a live COM object; the runtime copies the bytes.
        unsafe {
            root.SetPrivateData(
                &ROOT_LAYOUT_GUID,
                (words.len() * 4) as u32,
                Some(words.as_ptr().cast()),
            )
        }
    }

    /// The layout attached to `root`, or `None` for a root signature this
    /// crate did not create.
    pub(in crate::pipeline) fn of(root: &ID3D12RootSignature) -> Option<Self> {
        let mut size = 0u32;
        // SAFETY: a size query with no buffer.
        unsafe { root.GetPrivateData(&ROOT_LAYOUT_GUID, &mut size, None) }.ok()?;
        let mut words = vec![0u32; (size as usize).div_ceil(4)];
        // SAFETY: the buffer holds `size` bytes.
        unsafe { root.GetPrivateData(&ROOT_LAYOUT_GUID, &mut size, Some(words.as_mut_ptr().cast())) }.ok()?;
        Self::decode(&words)
    }

    /// Whether a declaration visible to `visibility` covers `binding`.
    pub(in crate::pipeline) fn covers(&self, binding: Binding, visibility: u32) -> bool {
        self.declared.iter().any(|d| d.covers(binding, visibility))
    }
}

/// The bindings an emitted DXIL container's PSV0 lists, and its SFI0 flags.
pub(in crate::pipeline) fn stage_bindings(dxil: &[u8]) -> Option<(Vec<Binding>, u64)> {
    let parsed = Container::parse(dxil)?;
    let flags = parsed
        .part(FourCC::SFI0)
        .and_then(|part| part.data.get(..8))
        .map_or(0, |b| u64::from_le_bytes(b.try_into().expect("8 bytes")));
    let psv = parsed.part(FourCC::PSV0)?.data;
    let word = |at: usize| psv.get(at..at + 4).map(|b| u32::from_le_bytes(b.try_into().expect("4 bytes")));
    let info = word(0)? as usize;
    let count = word(4 + info)? as usize;
    let mut bindings = Vec::with_capacity(count);
    if count != 0 {
        let stride = word(8 + info)? as usize;
        if stride < 16 {
            return None;
        }
        for index in 0..count {
            let at = 12 + info + index * stride;
            let Some(class) = Class::from_psv(word(at)?) else { continue };
            let (space, lower, upper) = (word(at + 4)?, word(at + 8)?, word(at + 12)?);
            for register in lower..=upper.max(lower).min(lower.saturating_add(64)) {
                bindings.push(Binding { class, space, register });
            }
        }
    }
    Some((bindings, flags))
}

/// Refuses a translated stage that binds a register `root` does not declare
/// to `visibility`, or indexes a heap directly without the root's flag.
///
/// `root` must carry a layout (every [`super::super::RootSignature::create`] attaches
/// one); a root without it is `root-signature-layout-missing`. Host DXIL a
/// plan already holds is not checked: it was built against its own root.
pub(in crate::pipeline) fn check_stage(root: &ID3D12RootSignature, visibility: u32, dxil: &[u8], key: &[u8]) -> Result<()> {
    let refuse = |shape| Err(Error::Unsupported { step: Step::Pipeline, shape });
    let Some(layout) = RootLayout::of(root) else { return refuse("root-signature-layout-missing") };
    check_layout(&layout, visibility, dxil, key)
}

/// [`check_stage`] against a layout already read (the offline pair census
/// has the layout and no root-signature object).
pub(in crate::pipeline) fn check_layout(layout: &RootLayout, visibility: u32, dxil: &[u8], key: &[u8]) -> Result<()> {
    let refuse = |shape| Err(Error::Unsupported { step: Step::Pipeline, shape });
    let Some((bindings, flags)) = stage_bindings(dxil) else { return refuse("shader-bindings-unreadable") };
    if let Some(binding) = bindings.iter().find(|b| !layout.covers(**b, visibility)) {
        let shape = unbound_shape(*binding, layout);
        report(shape, visibility, Some(*binding), layout, key);
        return refuse(shape);
    }
    let heap = (flags & SFI_RESOURCE_HEAP != 0 && layout.flags & FLAG_RESOURCE_HEAP == 0)
        || (flags & SFI_SAMPLER_HEAP != 0 && layout.flags & FLAG_SAMPLER_HEAP == 0);
    if heap {
        report("root-signature-heap-indexing-missing", visibility, None, layout, key);
        return refuse("root-signature-heap-indexing-missing");
    }
    Ok(())
}

/// The name of a stage binding `layout` does not declare: the translator's
/// host-owned bindings with no title parameter behind them are each named for
/// what is missing; anything else is a title parameter the stage reads with
/// another kind (or index) than the title declared.
pub(in crate::pipeline) fn unbound_shape(binding: Binding, layout: &RootLayout) -> &'static str {
    use enginehook_decompiler::engine::layout::{ROOT_VIEW_SPACE, TABLE_VIEW_SPACE, VIEW_WORDS};
    match (binding.class, binding.space, binding.register) {
        // Console user-data words the title never binds (view addresses and
        // biases, dispatch size, memory base, root addresses).
        (Class::Cbv, 0, 0) => "user-data-host-word-unported",
        // The view words (`descriptor/view_word.rs`): every derived
        // signature declares them unless the title's left no 2 DWORDs.
        (Class::Srv, s, r) if (s, r) == (VIEW_WORDS.space, VIEW_WORDS.index) => "view-words-root-signature-full",
        // The limited mesh draw's record address (`mesh_limit_param.rs`):
        // only a pipeline on a signature that carries it has the variant.
        (Class::Srv, ROOT_VIEW_SPACE, super::super::variant::mesh_limit_param::REGISTER) => "mesh-limit-root-signature-full",
        // A view of a table (`table_cbv_param.rs`) the signature does not
        // carry: a title view table it had no DWORD left for, or a parameter
        // that is no view table.
        (_, s, _) if (TABLE_VIEW_SPACE..TABLE_VIEW_SPACE + 256).contains(&s) => table_cbv_shape(s - TABLE_VIEW_SPACE, layout),
        // The AMD driver-extension UAV (`derived_root.rs` `append_amd_ext`):
        // the signature had no DWORD left for it.
        (Class::Uav, super::derived_root::AMD_EXT_SPACE, 0) => "amd-ext-root-signature-full",
        // Every graphics stage reads the quad-mask constant in every draw
        // (`console/list/quad_mask.rs`); the signature had no DWORD left.
        (Class::Cbv, enginehook_decompiler::engine::layout::QUAD_MASK_SPACE, 0) if crate::gpu_build::MASK_IN_EVERY_STAGE => {
            "row-zero-root-signature-full"
        }
        // The program's own immediate samplers.
        (Class::Sampler, 0, _) => "immediate-sampler-unported",
        // Other host slots (memory, faults, sampled marks, view addresses,
        // TLAS list): above any title parameter index the title uses.
        (_, ROOT_VIEW_SPACE, r) if r >= 128 => "host-slot-unported",
        _ => "shader-binding-not-in-root-signature",
    }
}

/// Why the views of title parameter `param`'s table are not carried. Every
/// title view table gets them while the budget lasts, keeping one DWORD for
/// the quad-mask constant (`table_cbv_param.rs`, `mask_param.rs`), so the
/// budget ran out exactly when the finished signature holds all 64 DWORDs: a
/// table base word (`b<param>` in the table space) there is the budget. Any
/// other parameter (no table, or a sampler table) cannot carry a view.
fn table_cbv_shape(param: u32, layout: &RootLayout) -> &'static str {
    use super::table_cbv_param::MAX_ROOT_DWORDS;
    use enginehook_decompiler::engine::layout::TABLE_SPACE;
    let table = layout.covers(Binding { class: Class::Cbv, space: TABLE_SPACE, register: param }, ANY_STAGE);
    if table && layout.dwords >= MAX_ROOT_DWORDS {
        "table-cbv-root-signature-full"
    } else {
        "table-cbv-param-not-a-view-table"
    }
}

#[cold]
fn report(shape: &'static str, visibility: u32, binding: Option<Binding>, layout: &RootLayout, key: &[u8]) {
    enginehook_telemetry::once! {
        let key: String = key.iter().map(|b| format!("{b:02x}")).collect();
        tracing::error!(
            seam = "console/device",
            shape,
            visibility,
            shader_key = %key,
            binding = ?binding,
            root_flags = format_args!("{:#x}", layout.flags).to_string(),
            root_dwords = layout.dwords,
            root_declares = ?layout.declared,
            "translated stage binds outside the derived title root signature"
        );
    }
}

#[cfg(test)]
#[path = "tests/root_layout.rs"]
mod tests;
