use super::super::*;

/// The engine-visible root-signature object.
///
/// The title stores the pointer this create returns in its root-signature tree
/// and passes it back to `CreateGraphicsPipelineState` and the list's
/// `SetGraphicsRootSignature`. The object base is the box's first field
/// (`+0x00` vtable, `+0x08` refcount) and the host `ID3D12RootSignature` is
/// held at `+0x10`, so a slot that is handed this pointer reads the host
/// object from one documented offset. The reference is owned: the final
/// `Release` drops the box and releases the host signature with it.
#[repr(C)]
pub struct RootSignatureObject {
    /// `+0x00`: the object base (vtable, refcount).
    pub(crate) object: crate::object::Object,
    /// `+0x10`: the host root signature this object owns.
    pub(crate) host: ID3D12RootSignature,
    /// The index of the masked variant's quad-mask root constant the create
    /// appended after the engine's parameters, or [`super::super::NO_MASK_PARAM`].
    pub(crate) mask_param: u32,
    /// The index of the view-words root SRV the derived signature carries,
    /// or [`super::super::NO_WORDS_PARAM`].
    pub(crate) words_param: u32,
    /// The host parameter of each title table's constant views
    /// ([`super::table_cbv_param`]).
    pub(crate) table_cbvs: super::super::TableCbvParams,
    /// The index of the limited mesh draw's record address, or
    /// [`super::super::NO_MESH_LIMIT_PARAM`].
    pub(crate) mesh_limit_param: u32,
    /// The parameters declared and never bound ([`super::super::measure::reads`]).
    #[cfg(feature = "telemetry")]
    pub(crate) placeholders: u64,
}

// The header the object base publishes is this value's first field.
unsafe impl crate::object::HasObjectHeader for RootSignatureObject {}

/// The host root signature's offset inside [`RootSignatureObject`].
pub const ROOT_SIGNATURE_HOST_OFFSET: usize = 0x10;

const _: () = assert!(std::mem::offset_of!(RootSignatureObject, object) == 0);
const _: () = assert!(std::mem::offset_of!(RootSignatureObject, host) == ROOT_SIGNATURE_HOST_OFFSET);

impl RootSignatureObject {
    /// Wraps one host root signature the object now owns; `mask_param` is
    /// the appended quad-mask constant's index ([`super::super::append_mask_param`]).
    pub fn new(host: RootSignature, mask_param: u32, words_param: u32, table_cbvs: super::super::TableCbvParams) -> Self {
        Self {
            object: crate::object::Object::new(&ROOT_SIGNATURE_TABLE),
            #[cfg(feature = "telemetry")]
            placeholders: super::super::measure::reads::placeholders(&host.root),
            host: host.root,
            mask_param,
            words_param,
            table_cbvs,
            mesh_limit_param: super::super::NO_MESH_LIMIT_PARAM,
        }
    }

    /// The same object with the limited mesh draw's record address at `param`
    /// ([`super::super::append_mesh_limit_param`]).
    pub fn with_mesh_limit_param(mut self, param: u32) -> Self {
        self.mesh_limit_param = param;
        self
    }

    /// The record address's index, or [`super::super::NO_MESH_LIMIT_PARAM`].
    #[inline]
    pub fn mesh_limit_param(&self) -> u32 {
        self.mesh_limit_param
    }

    /// The view-words root SRV's index, or [`super::super::NO_WORDS_PARAM`].
    pub fn words_param(&self) -> u32 {
        self.words_param
    }

    /// The host parameter bound beside title table parameter `title`.
    #[inline]
    pub fn table_cbv_param(&self, title: u32) -> Option<u32> {
        self.table_cbvs.of(title)
    }

    /// The quad-mask constant's parameter index, or [`super::super::NO_MASK_PARAM`].
    pub fn mask_param(&self) -> u32 {
        self.mask_param
    }

    /// The engine-visible root-signature object a console pointer names, or
    /// `None` when that pointer is not one this device published.
    ///
    /// The proof is the object base's own table pointer: the box this crate
    /// hands out carries `ROOT_SIGNATURE_TABLE`, so a pointer whose first word
    /// is another table is not a root signature object and is refused rather
    /// than read through. A null pointer is `None`.
    pub fn from_console_pointer(pointer: u64) -> Option<&'static Self> {
        // A null or misaligned pointer is not an object header: the check
        // happens before the first read, because a misaligned read aborts.
        if pointer == 0 || pointer % std::mem::align_of::<crate::object::Object>() as u64 != 0 {
            return None;
        }
        let this = pointer as usize as *const crate::object::Object;
        // SAFETY: the pointer comes from the title's own descriptor, which
        // holds the pointer this crate returned; its first word is the object
        // base's table pointer, read to prove the object is ours before any
        // other field is touched.
        let table = unsafe { *(this.cast::<*const ()>()) };
        if std::ptr::eq(table, ROOT_SIGNATURE_TABLE.0.as_ptr() as *const ()) {
            // SAFETY: the table proves this is the box `hand_out` published,
            // which lives until its final release.
            unsafe { this.cast::<Self>().as_ref() }
        } else {
            None
        }
    }

    /// The host root signature, for a slot that binds it.
    pub fn host(&self) -> &ID3D12RootSignature {
        &self.host
    }

    /// Publishes the object as `iid`, with one reference handed to the caller.
    ///
    /// The IID gate comes first: an IID this object does not serve is
    /// `E_NOINTERFACE` with a null out, and a served IID with a null out is
    /// `E_POINTER`; neither publishes the object.
    pub fn publish(self, iid: *const crate::object::Iid, out: *mut crate::object::This) -> i32 {
        crate::object::hand_out(self, iid, &[ROOT_SIGNATURE_IID], out)
    }
}

/// The engine-visible pipeline state object.
///
/// The title's list reads this object, not only the device handle. The title
/// only copies those bytes, and the native list stores the copy and never
/// reads it: the field carries nothing to synthesize, and its bytes are fixed
/// at create, so the copy is stable. The host reference is owned by this
/// object.
#[repr(C)]
pub struct PipelineObject {
    /// `+0x00`: the object base (vtable, refcount).
    pub(crate) object: crate::object::Object,
    /// `+0x10..+0x2F`: the bytes the title copies into its list. Written once
    /// at create and never changed, so the copy is stable.
    pub(crate) shadow: [u8; 32],
    /// `+0x30`: the host pipeline state this object owns.
    pub(crate) host: ID3D12PipelineState,
    /// The pixel shader object's force flag the pixel stage was translated
    /// with (`SetPixelShaderDepthForceZOrderX` is checked against it).
    pub(crate) force_z_order: bool,
    /// The masked pixel variant (`OMSetSampleMaskX`), held directly.
    pub(crate) masked: super::super::MaskedVariant,
    /// The limited variants of a mesh pipeline (small ring records).
    pub(crate) limited: Option<super::super::LimitedVariant>,
    /// The depth bias the title made it with, when the list sets it
    /// ([`super::depth_bias`]): its host pipelines have none of their own.
    pub(crate) bias: Option<super::depth_bias::Bias>,
    /// Its key in the process's book ([`Pipeline::inputs`]).
    pub(crate) key: Option<u128>,
    /// Set at the first bind ([`Self::prepare`]).
    pub(crate) prepared: std::sync::atomic::AtomicBool,
    /// The variants a list has bound, by their bits
    /// ([`super::super::measure::first_used`]).
    pub(crate) variants_used: std::sync::atomic::AtomicU8,
    /// The host pipelines a bind has returned from, where the card needs them.
    pub(crate) first_binds: super::first_bind::FirstBinds,
    /// Set once the masked variant has its telemetry name.
    #[cfg(feature = "telemetry")]
    pub(crate) masked_named: std::sync::atomic::AtomicBool,
    /// The stages as the hang report names them ([`crate::measure::gpu_trail`]).
    pub(crate) programs: crate::measure::gpu_trail::Programs,
    /// The root parameters the stages read ([`super::super::measure::reads`]).
    #[cfg(any(feature = "telemetry", feature = "diagnostics"))]
    pub(crate) reads: super::super::Reads,
    /// The same program with a tuning the other way, for a run's trial of it.
    #[cfg(feature = "telemetry")]
    pub(crate) twin: Option<super::super::measure::tuned_twin::Twin>,
    /// Set at the object's first `SetPipelineState` (the telemetry build's
    /// count of pipelines ever drawn with).
    #[cfg(any(test, feature = "telemetry"))]
    pub(crate) bound_once: std::sync::atomic::AtomicBool,
    /// What the mesh group histogram compares (`mesh_change`).
    #[cfg(any(test, feature = "telemetry", feature = "diagnostics"))]
    pub(crate) change_key: crate::measure::mesh_change::Key,
}

// The header the object base publishes is this value's first field.
unsafe impl crate::object::HasObjectHeader for PipelineObject {}

enginehook_telemetry::counters! {
    // Pipeline objects the title was given, the `Release` calls it made on
    // them, and the objects whose last reference went.
    pub OBJECT_CREATED = "pipeline/object-created";
    pub OBJECT_RELEASED = "pipeline/object-released";
    pub OBJECT_FREED = "pipeline/object-freed";
}

#[cfg(feature = "telemetry")]
impl Drop for PipelineObject {
    fn drop(&mut self) {
        enginehook_telemetry::count!(OBJECT_FREED);
    }
}

/// The shadow's offset inside [`PipelineObject`], as the title reads it.
pub const PIPELINE_SHADOW_OFFSET: usize = 0x10;
/// The host pipeline state's offset inside [`PipelineObject`].
pub const PIPELINE_HOST_OFFSET: usize = 0x30;

const _: () = assert!(std::mem::offset_of!(PipelineObject, object) == 0);
const _: () = assert!(std::mem::offset_of!(PipelineObject, shadow) == PIPELINE_SHADOW_OFFSET);
const _: () = assert!(std::mem::offset_of!(PipelineObject, shadow) + 32 == PIPELINE_HOST_OFFSET);
const _: () = assert!(std::mem::offset_of!(PipelineObject, host) == PIPELINE_HOST_OFFSET);

impl PipelineObject {
    /// Wraps one host pipeline state the object now owns, with no pixel
    /// stage facts (compute, host-built pipelines).
    pub fn new(host: Pipeline) -> Self {
        Self::graphics(host, false, super::super::MaskedVariant::none())
    }

    /// Wraps one graphics pipeline with its pixel stage's force flag and its
    /// masked variant.
    pub fn graphics(host: Pipeline, force_z_order: bool, masked: super::super::MaskedVariant) -> Self {
        Self {
            object: crate::object::Object::new(&PIPELINE_TABLE),
            shadow: [0; 32],
            key: host.inputs,
            host: host.pso,
            force_z_order,
            masked,
            limited: None,
            bias: None,
            prepared: std::sync::atomic::AtomicBool::new(false),
            variants_used: std::sync::atomic::AtomicU8::new(0),
            first_binds: Default::default(),
            #[cfg(feature = "telemetry")]
            masked_named: std::sync::atomic::AtomicBool::new(false),
            programs: crate::measure::gpu_trail::Programs::default(),
            #[cfg(any(feature = "telemetry", feature = "diagnostics"))]
            reads: super::super::Reads::default(),
            #[cfg(feature = "telemetry")]
            twin: None,
            #[cfg(any(test, feature = "telemetry"))]
            bound_once: std::sync::atomic::AtomicBool::new(false),
            #[cfg(any(test, feature = "telemetry", feature = "diagnostics"))]
            change_key: crate::measure::mesh_change::Key::default(),
        }
    }

    /// The same object with its limited variants, if it has them.
    pub fn with_limited(mut self, limited: Option<super::super::LimitedVariant>) -> Self {
        self.limited = limited;
        self
    }

    /// The same object with the depth bias the list sets at its binds.
    pub fn with_bias(mut self, bias: Option<super::depth_bias::Bias>) -> Self {
        self.bias = bias;
        self
    }

    /// The depth bias the list is told after a bind of any of its host
    /// pipelines; `None` for one whose pipelines carry their own.
    #[inline]
    pub fn bias(&self) -> Option<super::depth_bias::Bias> {
        self.bias
    }

    /// The limited variants of a mesh pipeline.
    #[inline]
    pub fn limited(&self) -> Option<&super::super::LimitedVariant> {
        self.limited.as_ref()
    }

    /// The same object naming its stages for the hang report.
    pub fn with_programs(mut self, programs: crate::measure::gpu_trail::Programs) -> Self {
        self.programs = programs;
        self
    }

    /// The same object knowing which root parameters its stages read.
    #[cfg(any(feature = "telemetry", feature = "diagnostics"))]
    pub(crate) fn with_reads(mut self, reads: super::super::Reads) -> Self {
        self.reads = reads;
        self
    }

    /// The same object with the second form of its program, if it has one.
    #[cfg(feature = "telemetry")]
    pub(crate) fn with_twin(mut self, twin: Option<super::super::measure::tuned_twin::Twin>) -> Self {
        self.twin = twin;
        self
    }

    /// The same object with the parts of `plan` the histogram compares.
    #[cfg(any(test, feature = "telemetry", feature = "diagnostics"))]
    pub fn with_change_key(mut self, plan: &super::super::GraphicsPipelinePlan<'_>) -> Self {
        self.change_key = crate::measure::mesh_change::Key::of(plan);
        self
    }

    /// At every bind, one relaxed load; the first one asks for the masked
    /// variant ([`super::super::MaskedVariant::prepare`]) and is written down for the
    /// next sessions ([`super::super::prepare::sessions`]). The limited ones are not
    /// asked for: a draw without them records its `ExecuteIndirect`. Whether
    /// this was the first.
    #[inline]
    pub fn prepare(&self) -> bool {
        use std::sync::atomic::Ordering::Relaxed;
        if !self.prepared.load(Relaxed) && !self.prepared.swap(true, Relaxed) {
            self.masked.prepare();
            if let Some(key) = self.key {
                super::super::prepare::sessions::drawn(key);
            }
            return true;
        }
        false
    }

    /// At every bind of the variant `form` ([`super::super::measure::first_used`]), one
    /// relaxed load. Whether this is its first.
    #[inline]
    pub(crate) fn first_variant_bind(&self, form: u8) -> bool {
        use std::sync::atomic::Ordering::Relaxed;
        let bit = 1 << form;
        self.variants_used.load(Relaxed) & bit == 0 && self.variants_used.fetch_or(bit, Relaxed) & bit == 0
    }

    /// What a bind of `host`, a form of this object, takes: where a run's trial turns a
    /// tuning of its programs, the frame's side of the plain one. In the product, `host`.
    #[inline]
    pub(crate) fn turned<'a>(&'a self, host: &'a ID3D12PipelineState) -> &'a ID3D12PipelineState {
        #[cfg(feature = "telemetry")]
        if let Some(twin) = &self.twin
            && host == &self.host
        {
            return twin.now().unwrap_or(host);
        }
        host
    }

    /// Binds `host`, this object's pipeline or a variant of it, on an open host
    /// list, as the build's card needs it (`first_bind.rs`).
    #[inline]
    pub(crate) fn bind_host(&self, list: &windows::Win32::Graphics::Direct3D12::ID3D12GraphicsCommandList, host: &ID3D12PipelineState) {
        // SAFETY: a live, open host list and a live host pipeline this object
        // owns; the list holds its own reference.
        let bind = || unsafe { list.SetPipelineState(host) };
        self.first_binds.run(windows::core::Interface::as_raw(host) as usize, bind);
    }

    /// Names the masked variant `masked` after its base, once.
    #[cfg(feature = "telemetry")]
    pub fn name_masked(&self, masked: &ID3D12PipelineState) {
        use std::sync::atomic::Ordering::Relaxed;
        use windows::core::Interface;
        if !self.masked_named.load(Relaxed) && !self.masked_named.swap(true, Relaxed) {
            let base = crate::measure::gpu_time::pass_on::pipeline_name(self.host.as_raw() as usize);
            crate::measure::gpu_time::pass_on::note_pipeline(masked.as_raw() as usize, format!("{base} Mask:quad"));
            super::super::measure::first_use::bound(self, masked.as_raw() as usize, super::super::measure::first_use::Form::Masked);
        }
    }

    /// Whether this is the object's first bind: true exactly once per
    /// object, whichever thread binds it first.
    #[cfg(any(test, feature = "telemetry"))]
    #[inline]
    pub fn first_bind(&self) -> bool {
        use std::sync::atomic::Ordering;
        !self.bound_once.load(Ordering::Relaxed) && !self.bound_once.swap(true, Ordering::Relaxed)
    }

    /// The force flag the pixel stage was translated with.
    pub fn force_z_order(&self) -> bool {
        self.force_z_order
    }

    /// The masked variant, built with the base pipeline.
    pub fn masked(&self) -> &super::super::MaskedVariant {
        &self.masked
    }

    /// The host pipeline state, for the list's `SetPipelineState`.
    pub fn host(&self) -> &ID3D12PipelineState {
        &self.host
    }

    /// The 32 bytes the title copies into its list.
    pub fn shadow(&self) -> &[u8; 32] {
        &self.shadow
    }

    /// Publishes the object as `iid`, with one reference handed to the caller.
    pub fn publish(self, iid: *const crate::object::Iid, out: *mut crate::object::This) -> i32 {
        enginehook_telemetry::count!(OBJECT_CREATED);
        crate::object::hand_out(self, iid, &[PIPELINE_OBJECT_IID], out)
    }
}

pub const ROOT_SIGNATURE_IID: crate::object::Iid = crate::object::guid(
    0xc54a6b66,
    0x72df,
    0x4ee8,
    [0x8b, 0xe5, 0xa9, 0x46, 0xa1, 0x42, 0x92, 0x14],
);

pub const PIPELINE_OBJECT_IID: crate::object::Iid = crate::object::guid(
    0x765a30f3,
    0xf624,
    0x4c6f,
    [0xa8, 0x28, 0xac, 0xe9, 0x48, 0x62, 0x24, 0x45],
);

/// The root signature object's table: `QueryInterface` serving
/// `ID3D12RootSignature`, `AddRef`, the boxed `Release`, and the object base's
/// remaining slots answering `E_NOTIMPL`.
static ROOT_SIGNATURE_TABLE: crate::object::Table<160> = crate::object::Table(
    root_signature_table(),
);

/// The pipeline object's table, the same shape serving
/// `ID3D12PipelineState`.
static PIPELINE_TABLE: crate::object::Table<160> = crate::object::Table(pipeline_table());

pub(in crate::pipeline) const fn root_signature_table() -> [*const (); 160] {
    let mut table = crate::object::boxed_table::<RootSignatureObject, 160>();
    table[0] = root_signature_query_interface as *const ();
    table
}

pub(in crate::pipeline) const fn pipeline_table() -> [*const (); 160] {
    let mut table = crate::object::boxed_table::<PipelineObject, 160>();
    table[0] = pipeline_query_interface as *const ();
    table
}

/// `QueryInterface` for the root signature object: it serves
/// `ID3D12RootSignature`, and the object base serves `IUnknown` above it.
pub(crate) extern "system" fn root_signature_query_interface(
    this: crate::object::This,
    iid: *const crate::object::Iid,
    out: *mut crate::object::This,
) -> i32 {
    crate::object::answer(
        iid,
        crate::object::is(iid, &[ROOT_SIGNATURE_IID]).then_some(this),
        out,
    )
}

/// `QueryInterface` for the pipeline object: it serves `ID3D12PipelineState`.
pub(crate) extern "system" fn pipeline_query_interface(
    this: crate::object::This,
    iid: *const crate::object::Iid,
    out: *mut crate::object::This,
) -> i32 {
    crate::object::answer(
        iid,
        crate::object::is(iid, &[PIPELINE_OBJECT_IID]).then_some(this),
        out,
    )
}
