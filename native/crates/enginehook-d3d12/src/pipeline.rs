//! Pipelines: root signatures and pipeline state objects from portable plans.
//!
//! [`RootSignature::create`] turns a serialized root-signature blob on a node
//! mask into an `ID3D12RootSignature`. [`Pipeline::create_graphics`] and
//! [`Pipeline::create_compute`] turn a [`GraphicsPipelinePlan`] or
//! [`ComputePipelinePlan`] into an `ID3D12PipelineState` through
//! `CreateGraphicsPipelineState` / `CreateComputePipelineState`. A plan carries
//! only value-side facts — shader bytecode and stages, input elements, state
//! values, formats, sample description, node mask and flags — and never a raw
//! pointer or a D3D12 description with pointers inside.
//!
//! # Contract
//!
//! - **Result**: the caller receives a root signature or PSO it can bind
//!   ([`RootSignature`], [`Pipeline`]) or a named [`Error`]. The observation is
//!   the host object existing when the create returns `Ok`, or the refusal
//!   name.
//! - **Decision**: the host calls that know the objects are
//!   `ID3D12Device::CreateRootSignature` for a [`RootSignaturePlan`] and
//!   `ID3D12Device::CreateGraphicsPipelineState` /
//!   `ID3D12Device::CreateComputePipelineState` for the two pipeline plans.
//!   Each fills the D3D12 description from the plan's own fields; no field the
//!   plan leaves out is filled by a default.
//! - **Object**: the root signature is the plan's serialized blob created on
//!   `plan.node_mask`. A graphics pipeline is the stages the plan names
//!   (vertex, pixel and the supported geometry stage), its input layout,
//!   blend state, sample mask, rasterizer state, depth-stencil state, strip-cut
//!   value, topology, render-target formats, depth format, sample description,
//!   node mask and flags. A compute pipeline is its one compute stage on the
//!   plan's node mask and flags. The host object is one
//!   `ID3D12RootSignature` or one `ID3D12PipelineState`.
//! - **Allocation**: one `ID3D12RootSignature` is owned by [`RootSignature`];
//!   one `ID3D12PipelineState` is owned by [`Pipeline`]. The plan borrows the
//!   root signature and the shader bytecode until create returns; the COM
//!   references release when their owning value drops.
//! - **Completion**: creation is synchronous; a returned value names a
//!   finished host object and no asynchronous work is involved.
//! - **Retirement**: the object is dropped with its owning value. There is no
//!   generation, no shared owner and no retirement queue. The disk tier
//!   ([`install_disk_cache`]) remembers compiled PSOs and translated stages
//!   across runs; it never owns a live object the caller holds.
//! - **Failure**: every invalid or unported plan is [`Error::Unsupported`] with
//!   a stable lowercase-hyphen shape — `root-signature-empty` at
//!   [`Step::RootSignature`], and at [`Step::Pipeline`]:
//!   `shader-bytecode-empty`, `shader-stage-duplicate`,
//!   `graphics-stage-missing`, `stage-not-in-pipeline`,
//!   `shader-stage-unported`, `semantic-name-nul`, `sample-count-zero`,
//!   `sample-count-unsupported`, `sample-quality-nonzero`,
//!   `render-targets-out-of-range`, `render-target-padding`,
//!   `depth-without-dsv`, `stream-output-unported`, `cached-pso-unported`,
//!   `mesh-input-layout`, `mesh-with-geometry`, `mesh-with-vertex`,
//!   `mesh-stage-routing`, `mesh-stage-untranslated` (a console mesh stage with
//!   no translation), the `mesh-link-*` names, the
//!   `shader-read-*`, `shader-write-*` and `shader-translate-*` names for a
//!   stage the translator cannot build,
//!   `cached-record-empty`/`cached-*-desc-unported`, and
//!   `shader-container-unknown`. A failing host call is [`Error::Hr`] at the
//!   matching step. Nothing is created and nothing is stood in for.
//!
//! # Root signature from the title's serialized blob
//!
//! [`RootSignaturePlan::from_serialized`] takes the serialized blob the title's `CreateRootSignature` slot
//! receives (the title's function already built and serialized it) and proves the host blob header before a device
//! call. No console bytecode is decoded in this crate: an empty, short or foreign-magic blob is
//! `root-signature-empty` / `root-signature-version` before the host is asked.
//!
//! # Decode boundary
//!
//! The adapter decodes the engine record once, above this backend, into these
//! plans: it names the stage list, input elements, state values, formats,
//! sample description, flags and root signature. This module never re-inspects
//! the engine record, a shader container or a caller address to choose a case;
//! it reads only the plan fields. A shape the plan vocabulary cannot name is a
//! named refusal at decode, not a case here. Shader translation happens before
//! the plan: the bytecode a plan carries is already the final host shader.
//!
//! # Shader bytecode
//!
//! [`ShaderBytecode::container`] is the seam's own fact: the stage's bytes are the console shader container
//! (`DXBC` with an `ACCC`/`XDAT` program, or the compressed `0xDCE7` record), not host DXIL. A stage with the flag
//! clear already carries the final host shader and is used as-is. Console bytes are never passed to D3D12.
//!
//! The mesh path has one extra pass, documented on `Pipeline::create_mesh`: a
//! console mesh is first translated by itself, and a program whose outputs
//! D3D12 has no room for (`stage::translator::NEEDS_LINK`) is then translated with only
//! the outputs its pixel stage reads. A mesh stage the plan already holds as host DXIL
//! is final: used as it stands, never translated, linked or measured.
//!
//! A translator answer is a named refusal: `shader-read-container` (bytes that
//! are no container, or one without a program for a PC), `shader-read-code`,
//! `shader-read-unsupported`, `shader-read-broken`, `shader-improve-broken`,
//! `shader-repair`, `shader-form`, `shader-effect-not-found`,
//! `shader-write-unsupported`, `shader-write-broken`,
//! `shader-mesh-outputs-too-large`; and of this module
//! `shader-translate-compressed` (the `0xDCE7` record the title inflates),
//! `shader-translate-stage-mismatch` and `shader-translate-no-dxil`. A stage whose container kind the seam did not
//! record is `shader-container-unknown`, never sniffed from a magic. Nothing is
//! guessed and no stage is dropped.
//!
//! # Deliberately unported
//!
//! A mesh pipeline (the measured `mesh,pixel` create) is supported: it is
//! created through the host pipeline-state stream, which is the only host form
//! with a mesh field. Hull and domain stages exist in the stage vocabulary so a
//! decoded stage is named rather than dropped, and are refused
//! `shader-stage-unported` because the emitter has no host hull or domain
//! stage; amplification has no emitter stage either and is refused at decode.
//! Stream output and cached PSO are plan fields so a request is refused by name
//! (`stream-output-unported`, `cached-pso-unported`) rather than passed to
//! D3D12 as an empty description or silently dropped. Geometry is built as the
//! geometry stage.

use std::ffi::CString;

use windows::Win32::Graphics::Direct3D::ID3DBlob;
use windows::Win32::Graphics::Direct3D12::{
    D3D12_BLEND_DESC, D3D12_CACHED_PIPELINE_STATE, D3D12_COMPUTE_PIPELINE_STATE_DESC,
    D3D12_DEPTH_STENCIL_DESC, D3D12_DEPTH_STENCIL_DESC1, D3D12_GRAPHICS_PIPELINE_STATE_DESC,
    D3D12_INPUT_CLASSIFICATION, D3D12_INPUT_ELEMENT_DESC, D3D12_INPUT_LAYOUT_DESC,
    D3D12_INDEX_BUFFER_STRIP_CUT_VALUE, D3D12_PIPELINE_STATE_FLAGS,
    D3D12_PIPELINE_STATE_SUBOBJECT_TYPE,
    D3D12_PRIMITIVE_TOPOLOGY_TYPE, D3D12_PRIMITIVE_TOPOLOGY_TYPE_TRIANGLE, D3D12_RASTERIZER_DESC,
    D3D12_SHADER_BYTECODE, D3D12_STREAM_OUTPUT_DESC, D3D12_VERSIONED_ROOT_SIGNATURE_DESC,
    D3D12SerializeVersionedRootSignature, ID3D12Device, ID3D12Device2, ID3D12PipelineState,
    ID3D12RootSignature,
};
use windows::Win32::Graphics::Dxgi::Common::{
    DXGI_FORMAT, DXGI_FORMAT_UNKNOWN, DXGI_SAMPLE_DESC,
};
use windows::core::{Interface, PCSTR};
#[cfg(test)]
use windows::Win32::Graphics::Direct3D12::D3D12_RT_FORMAT_ARRAY;

use crate::dxbc::{Container, FourCC};
use crate::error::{hr, Error, Result, Step};

/// Serializes a versioned root-signature description into the host blob bytes
/// through `D3D12SerializeVersionedRootSignature`.
///
/// This is the device-free host serializer export: no device object is
/// created or needed. A failing serialize or an empty blob is
/// [`Error::Unsupported`] at [`Step::RootSignature`] named
/// `root-signature-serialize-failed`.
pub fn serialize_versioned_root_signature(
    desc: &D3D12_VERSIONED_ROOT_SIGNATURE_DESC,
) -> Result<Vec<u8>> {
    let failed = || Error::Unsupported {
        step: Step::RootSignature,
        shape: "root-signature-serialize-failed",
    };
    let mut blob: Option<ID3DBlob> = None;
    let mut error: Option<ID3DBlob> = None;
    // SAFETY: `desc` and every array its pointers name are borrowed for this
    // call; the host serializer writes owned COM blobs into the out slots.
    unsafe { D3D12SerializeVersionedRootSignature(desc, &mut blob, Some(&mut error)) }
        .map_err(|_| failed())?;
    let blob = blob.ok_or_else(failed)?;
    // SAFETY: the blob COM object is alive until `blob` drops and the bytes are
    // copied out before then.
    let bytes = unsafe {
        std::slice::from_raw_parts(blob.GetBufferPointer().cast::<u8>(), blob.GetBufferSize())
    };
    if bytes.is_empty() {
        return Err(failed());
    }
    Ok(bytes.to_vec())
}

/// A plan for one root signature.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct RootSignaturePlan<'a> {
    /// The serialized root-signature blob.
    pub blob: &'a [u8],
    /// The console pointer the blob names, when the plan came from a decoded
    /// console stream. `None` for a blob the plan owns outright.
    pub console_pointer: Option<u64>,
    /// The node mask the root signature is created on.
    pub node_mask: u32,
}

/// The `DXBC` container magic every serialized root signature starts with.
pub const SERIALIZED_CONTAINER_MAGIC: [u8; 4] = *b"DXBC";

/// The `RTS0` part a serialized root signature carries (the host serializer's
/// part for a versioned root signature).
pub const ROOT_SIGNATURE_PART: [u8; 4] = *b"RTS0";

/// The `DXBC` header length before the part offset table.
const CONTAINER_HEADER_BYTES: usize = 0x20;

impl<'a> RootSignaturePlan<'a> {
    /// The plan for the title's serialized root-signature blob on one node.
    ///
    /// The blob is the one the title's `CreateRootSignature` slot receives; the
    /// title's function already serialized it with
    /// `D3D12SerializeVersionedRootSignature`, so it is the host form. An empty
    /// blob is `root-signature-empty` and a blob that is not a `DXBC` container
    /// with a non-empty `RTS0` part is `root-signature-version`; both are
    /// [`Error::Unsupported`] at [`Step::RootSignature`] before the host is asked.
    /// Nothing is decoded from console bytecode here: the title's compact bytecode
    /// never reaches this crate.
    pub fn from_serialized(blob: &'a [u8]) -> Result<Self> {
        let plan = RootSignaturePlan {
            blob,
            console_pointer: None,
            node_mask: 0,
        };
        plan.check()?;
        Ok(plan)
    }

    /// The plan for the blob a decoded console stream's root-signature pointer
    /// names.
    ///
    /// `pointer` is the stream's `+0x08` value; a zero pointer, a blob the
    /// pointer does not name, or a blob `from_serialized` refuses is a named
    /// refusal. The adapter proves that `blob` is the memory at `pointer`
    /// before calling; the plan carries the pointer so the seam keeps the
    /// identity it decoded.
    pub fn from_serialized_at(blob: &'a [u8], pointer: u64) -> Result<Self> {
        if pointer == 0 {
            return Err(Error::Unsupported {
                step: Step::RootSignature,
                shape: "root-signature-missing",
            });
        }
        if blob.is_empty() {
            return Err(Error::Unsupported {
                step: Step::RootSignature,
                shape: "root-signature-unresolved",
            });
        }
        let mut plan = RootSignaturePlan::from_serialized(blob)?;
        plan.console_pointer = Some(pointer);
        Ok(plan)
    }

    /// Checks the plan before the host is asked.
    ///
    /// An empty blob is [`Error::Unsupported`] at [`Step::RootSignature`]
    /// named `root-signature-empty`; a blob that is not a whole `DXBC`
    /// container or has no non-empty `RTS0` part (truncated, foreign, another
    /// shader container) is `root-signature-version`. Nothing is passed to the
    /// host.
    pub fn check(&self) -> Result<()> {
        if self.blob.is_empty() {
            return Err(Error::Unsupported {
                step: Step::RootSignature,
                shape: "root-signature-empty",
            });
        }
        if !serialized_root_signature(self.blob) {
            return Err(Error::Unsupported {
                step: Step::RootSignature,
                shape: "root-signature-version",
            });
        }
        Ok(())
    }
}

/// True when `blob` is a whole `DXBC` container whose `RTS0` part is present
/// and non-empty.
///
/// The check is structural: the header, the part table inside the declared
/// container size, and one `RTS0` entry whose payload is non-empty. It reads
/// no part content, so it cannot invent a description.
pub fn serialized_root_signature(blob: &[u8]) -> bool {
    if blob.len() < CONTAINER_HEADER_BYTES || blob[..4] != SERIALIZED_CONTAINER_MAGIC {
        return false;
    }
    let total = u32_at(blob, 0x18) as usize;
    if total < CONTAINER_HEADER_BYTES || total > blob.len() {
        return false;
    }
    let blob = &blob[..total];
    let count = u32_at(blob, 0x1C) as usize;
    if count == 0 || CONTAINER_HEADER_BYTES + count * 4 > blob.len() {
        return false;
    }
    let table_end = CONTAINER_HEADER_BYTES + count * 4;
    for index in 0..count {
        let offset = u32_at(blob, CONTAINER_HEADER_BYTES + index * 4) as usize;
        if offset < table_end || offset + 8 > blob.len() {
            return false;
        }
        let part_size = u32_at(blob, offset + 4) as usize;
        if offset + 8 + part_size > blob.len() {
            return false;
        }
        if blob[offset..offset + 4] == ROOT_SIGNATURE_PART && part_size != 0 {
            return true;
        }
    }
    false
}

fn u32_at(bytes: &[u8], at: usize) -> u32 {
    u32::from_le_bytes([bytes[at], bytes[at + 1], bytes[at + 2], bytes[at + 3]])
}

/// One host root signature, created from its serialized blob.
///
/// The value owns the one `ID3D12RootSignature` COM reference; it is released
/// when this value drops.
#[derive(Debug, PartialEq, Eq)]
pub struct RootSignature {
    root: ID3D12RootSignature,
}

impl RootSignature {
    /// Creates the root signature `plan` names on `device` through
    /// `ID3D12Device::CreateRootSignature`.
    ///
    /// An empty blob is refused as `root-signature-empty` before the host
    /// call; a failing host call is [`Error::Hr`] at [`Step::RootSignature`].
    pub fn create(device: &ID3D12Device, plan: &RootSignaturePlan<'_>) -> Result<Self> {
        plan.check()?;
        // SAFETY: `device` is a live D3D12 device and `plan.blob` is a
        // non-empty serialized root signature that lives for this call; the
        // call creates one root signature on the plan's node mask.
        let root: ID3D12RootSignature = hr(Step::RootSignature, unsafe {
            device.CreateRootSignature::<ID3D12RootSignature>(plan.node_mask, plan.blob)
        })?;
        // The blob's key rides on the object, so a PSO built on this root
        // signature (also through `borrowed`) names it in its driver key.
        hr(Step::RootSignature, make::driver_key::attach_root_key(&root, plan.blob))?;
        // The pre-create list keeps the blob once, under the same key.
        prepare::precreate::record_root(make::driver_key::root_key(&root), plan.node_mask, plan.blob);
        // Diagnostics builds keep every root signature beside the failed
        // stages, named by its key, so a failed create replays offline.
        #[cfg(feature = "diagnostics")]
        {
            let key = make::driver_key::root_key(&root);
            if let Some(dir) = enginehook_host::data_folder::dump_dir(enginehook_host::layout::FAILED_STAGES) {
                let _ = std::fs::write(dir.join(format!("rs-{key:032x}.bin")), plan.blob);
            }
        }
        // What the blob declares rides on the object too: a PSO create checks
        // its translated stages against it before the device call
        // (`root_layout`). The runtime just accepted the blob, so a layout the
        // deserializer cannot read is a named refusal, never a skipped check.
        let layout = make::root_layout::RootLayout::from_blob(plan.blob).ok_or(Error::Unsupported {
            step: Step::RootSignature,
            shape: "root-signature-layout-unreadable",
        })?;
        hr(Step::RootSignature, layout.attach(&root))?;
        #[cfg(feature = "shader-capture")]
        crate::measure::capture::note_root(&root, plan.blob);
        Ok(RootSignature { root })
    }

    /// A second reference to a host root signature the caller holds.
    ///
    /// The console stream's `+0x08` names the engine's root-signature object,
    /// not a blob: the native path resolves that object to the host signature
    /// it already created, and this makes the plan's own reference so the plan
    /// outlives neither object.
    pub fn borrowed(host: &ID3D12RootSignature) -> Self {
        RootSignature { root: host.clone() }
    }

    /// The host root signature handle, for a host API that binds one.
    pub fn raw(&self) -> &ID3D12RootSignature {
        &self.root
    }
}

/// The shader stages a plan can name.
///
/// Mesh is present because the old host build proved the title uses
/// `mesh,pixel` pipelines, but mesh pipelines are refused by name in this
/// increment. Hull and domain are present so a decoded stage is named rather
/// than dropped, and are refused `shader-stage-unported`. Amplification is not
/// present: the old host build does not prove the title uses it.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum ShaderStage {
    /// The vertex shader stage.
    Vertex,
    /// The pixel shader stage.
    Pixel,
    /// The geometry shader stage.
    Geometry,
    /// The hull (tessellation control) shader stage.
    Hull,
    /// The domain (tessellation evaluation) shader stage.
    Domain,
    /// The compute shader stage.
    Compute,
    /// The mesh shader stage.
    Mesh,
}

impl ShaderStage {
    /// The stage's stable name, as a report prints it.
    pub const fn name(self) -> &'static str {
        match self {
            ShaderStage::Vertex => "vertex",
            ShaderStage::Pixel => "pixel",
            ShaderStage::Geometry => "geometry",
            ShaderStage::Hull => "hull",
            ShaderStage::Domain => "domain",
            ShaderStage::Compute => "compute",
            ShaderStage::Mesh => "mesh",
        }
    }
}

/// The kind of container a stage's bytes are, as the seam that read them
/// knows it.
///
/// The decoder names this from the subobject that carried the stage, never by
/// inspecting the payload: a console stage slot holds console bytecode whatever
/// bytes happen to be in it, and a plan built from host DXIL says so. A seam
/// that cannot say which is [`ShaderContainer::Unknown`], refused
/// `shader-container-unknown` rather than guessed from a magic.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ShaderContainer {
    /// The console shader container: `stage::translator::translate` is
    /// its only host form.
    Console,
    /// Host DXIL the plan already holds: passed to the device unchanged, never
    /// translated. A mesh stage in this form is final: the plan states it needs
    /// neither translation nor the link, so its bytes are never measured
    /// against the link budget to choose a case.
    HostDxil,
    /// The seam did not record which kind this is.
    Unknown,
}

/// One shader stage's bytecode and the kind of container it is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ShaderBytecode<'a> {
    /// Which stage this bytecode is.
    pub stage: ShaderStage,
    /// The bytecode bytes the plan carries. Never empty for a valid plan.
    pub bytes: &'a [u8],
    /// The container kind the seam recorded.
    pub container: ShaderContainer,
}

impl ShaderBytecode<'_> {
    /// True when the bytes are the console container, so the create must
    /// translate them.
    pub fn needs_translation(&self) -> bool {
        self.container == ShaderContainer::Console
    }
}

/// One input-layout element, safe plan-side facts only.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct InputElement<'a> {
    /// The semantic name, without a terminating NUL.
    pub semantic_name: &'a str,
    /// The semantic index.
    pub semantic_index: u32,
    /// The element's component format.
    pub format: DXGI_FORMAT,
    /// The input slot the element comes from.
    pub input_slot: u32,
    /// The byte offset inside the input slot.
    pub aligned_byte_offset: u32,
    /// Per-vertex or per-instance data.
    pub input_slot_class: D3D12_INPUT_CLASSIFICATION,
    /// The instance step rate for per-instance data.
    pub instance_data_step_rate: u32,
}

/// One stream-output declaration, as a plan states it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct StreamOutputElement<'a> {
    /// The stream index.
    pub stream: u32,
    /// The semantic name, without a terminating NUL.
    pub semantic_name: &'a str,
    /// The semantic index.
    pub semantic_index: u32,
    /// The first output component.
    pub start_component: u8,
    /// How many components are written.
    pub component_count: u8,
    /// The output slot written.
    pub output_slot: u8,
}

/// Stream-output state a plan names.
///
/// Stream output is not ported in this increment; any `Some` in
/// [`GraphicsPipelinePlan::stream_output`] is refused `stream-output-unported`
/// before the host is asked, never replaced by an empty stream-output
/// description.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct StreamOutputPlan<'a> {
    /// The stream-output element declarations.
    pub elements: &'a [StreamOutputElement<'a>],
    /// The buffer strides for the stream-output slots.
    pub buffer_strides: &'a [u32],
    /// Which stream index is rasterized.
    pub rasterized_stream: u32,
}

/// A graphics pipeline state object's plan.
///
/// The plan carries the safe value-side facts of
/// `D3D12_GRAPHICS_PIPELINE_STATE_DESC`; it holds no raw pointer and no D3D12
/// description struct with pointers inside. `stream_output` and `cached_pso`
/// are present so a request for either is refused by name instead of being
/// silently passed as an empty struct.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct GraphicsPipelinePlan<'a> {
    /// The root signature the pipeline binds. Not optional: a null root
    /// signature cannot be named by this type.
    pub root_signature: &'a RootSignature,
    /// The pipeline's shader stages.
    pub stages: &'a [ShaderBytecode<'a>],
    /// The input-layout elements.
    pub input_layout: &'a [InputElement<'a>],
    /// The blend state.
    pub blend_state: D3D12_BLEND_DESC,
    /// The sample mask.
    pub sample_mask: u32,
    /// The rasterizer state.
    pub rasterizer_state: D3D12_RASTERIZER_DESC,
    /// The depth-stencil state.
    pub depth_stencil_state: D3D12_DEPTH_STENCIL_DESC,
    /// The index-buffer strip-cut value.
    pub strip_cut_value: D3D12_INDEX_BUFFER_STRIP_CUT_VALUE,
    /// The primitive topology type.
    pub topology: D3D12_PRIMITIVE_TOPOLOGY_TYPE,
    /// How many render-target formats `render_target_formats` uses.
    pub num_render_targets: u32,
    /// The render-target formats, in attachment order.
    pub render_target_formats: [DXGI_FORMAT; 8],
    /// The depth-stencil format, or `DXGI_FORMAT_UNKNOWN`.
    pub dsv_format: DXGI_FORMAT,
    /// The sample count and quality.
    pub sample_desc: DXGI_SAMPLE_DESC,
    /// The node mask.
    pub node_mask: u32,
    /// The pipeline state flags.
    pub flags: D3D12_PIPELINE_STATE_FLAGS,
    /// Stream-output state the plan names, refused when present.
    pub stream_output: Option<StreamOutputPlan<'a>>,
    /// A cached pipeline-state blob the plan names, refused when present.
    pub cached_pso: Option<&'a [u8]>,
    /// The pixel stage's translation inputs read at the seam.
    pub pixel: PixelForm,
    /// The console pipeline draws rectangle lists (topology type
    /// `D3D12XBOX_PRIMITIVE_TOPOLOGY_TYPE_RECT`): `topology` is the host
    /// triangle type and the create adds the host geometry stage
    /// (`stage::translator::rectangle_list`) that completes each
    /// rectangle from its three corners.
    pub rect_list: bool,
    /// The stream enables the depth-bounds test (`D3D12_DEPTH_STENCIL_DESC1`
    /// `DepthBoundsTestEnable`; the bounds come from `OMSetDepthBounds`).
    /// `D3D12_GRAPHICS_PIPELINE_STATE_DESC` has no field for it, so such a
    /// plan is created from the host pipeline-state stream.
    pub depth_bounds: bool,
}

impl GraphicsPipelinePlan<'_> {
    /// Checks the plan's own consistency before the host is asked.
    ///
    /// Refusals at [`Step::Pipeline`]: `stream-output-unported`,
    /// `cached-pso-unported`, `shader-bytecode-empty`,
    /// `shader-container-unknown` when the seam did not record the container
    /// kind, `shader-stage-duplicate`, `shader-stage-unported` (hull/domain),
    /// `stage-not-in-pipeline` (compute), `mesh-with-vertex`,
    /// `mesh-with-geometry`, `mesh-input-layout` (a layout the mesh program
    /// reads), then
    /// `graphics-stage-missing` when neither a vertex nor a mesh stage is
    /// named,
    /// `semantic-name-nul` for an input semantic name containing NUL,
    /// `sample-count-zero`, `sample-count-unsupported`,
    /// `sample-quality-nonzero`, `render-targets-out-of-range`,
    /// `render-target-padding` for a non-`DXGI_FORMAT_UNKNOWN` format past
    /// `num_render_targets`, and `depth-without-dsv` when depth or stencil is
    /// enabled without a depth-stencil format. Nothing is filled in or
    /// dropped. A rectangle-list plan is refused as `rect-list-topology`
    /// unless its host type is triangles, and `rect-list-with-geometry` /
    /// `rect-list-with-mesh` beside a title geometry or mesh stage (the host
    /// stage takes the geometry slot).
    pub fn check(&self) -> Result<()> {
        if self.pixel.mask_early && !(self.pixel.quad_mask && variant::masked::mask_early(true, &self.depth_stencil_state)) {
            return Err(refusal(variant::masked::EARLY_WRITES));
        }
        if self.rect_list {
            if self.topology != D3D12_PRIMITIVE_TOPOLOGY_TYPE_TRIANGLE {
                return Err(refusal("rect-list-topology"));
            }
            for shader in self.stages {
                match shader.stage {
                    ShaderStage::Geometry => return Err(refusal("rect-list-with-geometry")),
                    ShaderStage::Mesh => return Err(refusal("rect-list-with-mesh")),
                    _ => {}
                }
            }
        }
        check_graphics(
            self.stages,
            self.input_layout,
            self.sample_desc,
            self.stream_output,
            self.cached_pso,
            self.num_render_targets,
            &self.render_target_formats,
            self.dsv_format,
            self.depth_stencil_state,
        )
    }
}

/// A compute pipeline state object's plan.
///
/// The plan carries one final compute stage and the value-side fields of
/// `D3D12_COMPUTE_PIPELINE_STATE_DESC`; it holds no raw pointer and no D3D12
/// description struct with pointers inside. `cached_pso` is present so a
/// cached request is refused by name instead of being silently passed as an
/// empty struct.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ComputePipelinePlan<'a> {
    /// The root signature the pipeline binds. Not optional: a null root
    /// signature cannot be named by this type.
    pub root_signature: &'a RootSignature,
    /// The compute shader stage.
    pub stage: ShaderBytecode<'a>,
    /// The node mask.
    pub node_mask: u32,
    /// The pipeline state flags.
    pub flags: D3D12_PIPELINE_STATE_FLAGS,
    /// A cached pipeline-state blob the plan names, refused when present.
    pub cached_pso: Option<&'a [u8]>,
}

impl ComputePipelinePlan<'_> {
    /// Checks the plan's own consistency before the host is asked.
    ///
    /// Refusals at [`Step::Pipeline`]: `cached-pso-unported`,
    /// `shader-bytecode-empty`, `mesh-shader-unported` (a mesh stage in a
    /// compute plan does not belong to a compute pipeline; there is no host
    /// compute form of it) and `stage-not-in-pipeline` for any stage other
    /// than compute.
    pub fn check(&self) -> Result<()> {
        check_compute(self.stage, self.cached_pso)
    }
}

/// Which cache slot a cached-pipeline request names.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CachedKind {
    /// Slot `0x1C8`: the graphics pipeline cache (`0x108`-byte record).
    Graphics,
    /// Slot `0x218`: the compute pipeline cache (`0x48`-byte record).
    Compute,
}

/// A cached-pipeline request.
///
/// The console passes an engine-serialized cache record, not a desktop
/// description. The plan carries the record's kind and size so the refusal
/// names the slot and the unproved schema, and nothing is read as a desktop
/// struct.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct CachedPipelinePlan<'a> {
    /// Which cache slot the request came from.
    pub kind: CachedKind,
    /// The engine's record bytes, unread.
    pub record: &'a [u8],
}

impl CachedPipelinePlan<'_> {
    /// Checks the plan before the host is asked.
    ///
    /// Every kind is refused today, and the name carries the shape:
    /// `cached-graphics-0x108-record-schema` (`0x1C8`, the engine's `0x108`-byte
    /// graphics cache record) and `cached-compute-0x48-record-schema` (`0x218`,
    /// the `0x48`-byte compute cache record). An empty record is
    /// `cached-record-empty`.
    pub fn check(&self) -> Result<()> {
        if self.record.is_empty() {
            return Err(refusal("cached-record-empty"));
        }
        Err(refusal(match self.kind {
            CachedKind::Graphics => "cached-graphics-0x108-record-schema",
            CachedKind::Compute => "cached-compute-0x48-record-schema",
        }))
    }
}

/// The mesh pipeline-state stream's field list, as the create packs it.
///
/// The create's own local struct has this exact shape; this copy exists so the
/// packing can be asserted without a device, and the two are kept in step by
/// the layout test.
#[cfg(test)]
#[repr(C)]
#[allow(dead_code)]
struct MeshStreamFields {
    root: Sub<*mut std::ffi::c_void>,
    ms: Sub<D3D12_SHADER_BYTECODE>,
    ps: Sub<D3D12_SHADER_BYTECODE>,
    blend: Sub<D3D12_BLEND_DESC>,
    mask: Sub<u32>,
    raster: Sub<D3D12_RASTERIZER_DESC>,
    depth: Sub<D3D12_DEPTH_STENCIL_DESC1>,
    targets: Sub<D3D12_RT_FORMAT_ARRAY>,
    dsv: Sub<DXGI_FORMAT>,
    samples: Sub<DXGI_SAMPLE_DESC>,
    topology: Sub<D3D12_PRIMITIVE_TOPOLOGY_TYPE>,
    node_mask: Sub<u32>,
    flags: Sub<D3D12_PIPELINE_STATE_FLAGS>,
}

/// One host pipeline state object.
///
/// The value owns the one `ID3D12PipelineState` COM reference; it is released
/// when this value drops.
pub struct Pipeline {
    pso: ID3D12PipelineState,
    /// Its key in the process's book ([`book`]); `None` when its plan has none.
    inputs: Option<u128>,
}

pub mod make;
mod stage;
pub(crate) mod variant;
pub mod prepare;
pub mod measure;
pub(crate) use prepare::burst::{title_create_answered, title_presented};
pub use prepare::burst::{frame, in_play};
pub(crate) use prepare::disk::adapter_ids;
pub use prepare::disk::{driver_cache_generation, flush_disk_cache, install_disk_cache, prepare_driver_cache, reread_driver_cache, shaders_version, walk_listed};
pub use prepare::driver_files::{DRIVER_CACHE_OVER, DRIVER_CACHE_UNREAD, DriverFile, FULL_ENTRIES, driver_files};
pub use stage::savings::{set_shader_savings, shader_saving_names, UNKNOWN as SHADER_SAVING_UNKNOWN};
pub use prepare::old_sets::{ShaderSets, delete_old_shader_sets, shader_sets};
#[cfg(any(feature = "telemetry", feature = "diagnostics", feature = "shader-capture"))]
pub(crate) use make::derived_root::AMD_EXT_SPACE;
pub use make::derived_root::{derive_root_signature, NO_WORDS_PARAM};
pub use make::table_cbv_param::TableCbvParams;
pub use variant::mask_param::{append_mask_param, NO_MASK_PARAM};
pub use variant::limited::LimitedVariant;
pub use variant::limited::COUNTERS as LIMITED_COUNTERS;
pub use variant::mesh_limit_param::{append_mesh_limit_param, NO_MESH_LIMIT_PARAM};
pub use variant::masked_job::Failed as MaskedFailed;
pub use variant::masked::{pixel_shader_force, with_pixel_shader, MaskedVariant, PixelForm};
pub(crate) use make::driver_key::root_key;
pub use prepare::precreate::Report as PrecreateReport;
pub use prepare::precreate::shipped::{Made as ShippedMade, ShippedList, make as make_shipped_list, show as show_shipped_list};
pub use prepare::preparation::{Inspection, Preparation, Unprepared};
pub use prepare::prewarm::{PREWARM_WALK_PANIC, PipelineWalk, merge_extra_lists, prewarm_stage_keys};
pub use prepare::precompile::{
    listed_forms_pending, precompile_forms, precompile_stages, FormsReport, precompile_workers, precompiled, Pass, PrecompileReport, Watch,
    PRECOMPILE_CANCELLED, PRECOMPILE_PANIC, PRECOMPILE_UNPACK,
    EffectProgram, effect_programs, find_effect_programs, leave_out_effects, precompile_effects,
};
pub use variant::interface::{INTERFACE_MASK, interface_programs};
pub use variant::interface::COUNTERS as INTERFACE_COUNTERS;
/// The screen effects a program can be made without.
pub use enginehook_decompiler::effects::Effects;
pub use stage::stage_key::{source_key, stage_key};
/// The pipeline counter lists, for the app's counter dump.
pub use make::book::COUNTERS as BOOK_COUNTERS;
pub use prepare::compiling::COUNTERS as COMPILE_COUNTERS;
pub(crate) use prepare::compiling::{compiles_done, compiling_now, take_longest_compile_ms};
pub(crate) use prepare::used_first::second_read;
pub use stage::mesh_memo::COUNTERS as MESH_MEMO_COUNTERS;
pub use make::ids::COUNTERS as STAGE_ID_COUNTERS;
pub use prepare::precompile::COUNTERS as PRECOMPILE_COUNTERS;
pub use prepare::precreate::COUNTERS as PRECREATE_COUNTERS;
pub use stage::stages::COUNTERS as STAGE_COUNTERS;
pub use stage::stage_store::COUNTERS as STAGE_STORE_COUNTERS;
pub use stage::replace::COUNTERS as REPLACE_COUNTERS;
pub use variant::masked::COUNTERS as MASKED_COUNTERS;
pub use variant::masked_job::COUNTERS as MASKED_JOB_COUNTERS;
pub use prepare::scheduler::COUNTERS as SCHEDULER_COUNTERS;
#[cfg(any(feature = "telemetry", feature = "diagnostics"))]
pub(crate) use measure::reads::{Read, Reads};
pub use variant::variants::COUNTERS as VARIANT_COUNTERS;
pub use stage::translate::set_host_device;
pub(crate) use stage::translate::exact_view_starts;
#[cfg(all(test, feature = "amd"))]
pub(crate) use stage::translate::host_forms;
#[cfg(test)]
pub(crate) use stage::translate::with_test_device;
use stage::translate::*;
pub use make::state::*;
pub use make::objects::*;
pub use make::objects::COUNTERS as OBJECT_COUNTERS;
use make::check::*;
#[cfg(test)]
mod tests;
