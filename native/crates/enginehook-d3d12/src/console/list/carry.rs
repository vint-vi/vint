//! The bind state a console list re-applies when a late label wait ends its
//! native command list ([`super::cut`]).
//!
//! A D3D12 command list starts with nothing bound. A PC title that ends a list at
//! a cross-queue wait binds again on the next one what its next draw or dispatch
//! needs. The engine does not (contract: its own state cache keeps clean state
//! across the wait and never emits it again), so this layer keeps the host values
//! its bind slots already passed and re-applies them once at the cut: root
//! signatures and their arguments, the pipeline, IA, RS and OM state.
//!
//! Cost on the bind path: a few plain stores per bind into this list's own
//! block (no lock, no atomic read-modify-write, no allocation); the block is
//! allocated once with the list. Reading it back happens only at a cut. A
//! bind the block cannot keep (an index past the D3D12 limits, which the host
//! would refuse anyway) marks the block, and a cut on a marked block is a
//! named refusal, never a guessed state. An open query (`BeginQuery` without
//! its `EndQuery`) cannot span two native lists: a cut inside one is
//! `label-cut-query-open`.
//!
//! The same block answers the bind slots whether the native list already holds
//! what the title binds (a pipeline, a root signature, a table, the view words):
//! D3D12 changes nothing then, so the slot leaves the call out. The block is what
//! the native list holds at every moment but one: after a library recorded its
//! own binds on it ([`Bound::forget_native`]), nothing is left out until the
//! list is reset or cut.

use std::cell::UnsafeCell;

use windows::core::Interface;

use windows::Win32::Foundation::RECT;
use windows::Win32::Graphics::Direct3D::D3D_PRIMITIVE_TOPOLOGY;
use windows::Win32::Graphics::Direct3D12::{
    ID3D12GraphicsCommandList, ID3D12GraphicsCommandList6, ID3D12GraphicsCommandList9, ID3D12PipelineState,
    D3D12_CPU_DESCRIPTOR_HANDLE, D3D12_GPU_DESCRIPTOR_HANDLE, D3D12_INDEX_BUFFER_VIEW, D3D12_VERTEX_BUFFER_VIEW, D3D12_VIEWPORT,
};

use crate::pipeline::RootSignatureObject;

/// Root parameters a D3D12 root signature can hold (64 DWORDs, one each at
/// least).
pub(super) const ROOT_PARAMS: usize = 64;
/// 32-bit values one root-constants parameter can hold.
pub(super) const ROOT_WORDS: usize = 64;
/// `D3D12_IA_VERTEX_INPUT_RESOURCE_SLOT_COUNT`.
pub(super) const VERTEX_SLOTS: usize = 32;
/// `D3D12_VIEWPORT_AND_SCISSORRECT_OBJECT_COUNT_PER_PIPELINE`.
pub(super) const VIEWPORTS: usize = 16;
/// Colour targets one `OMSetRenderTargets` binds.
const TARGETS: usize = 8;

/// A root argument index or range past the D3D12 limits.
pub const CUT_ROOT_UNTRACKED: &str = "label-cut-root-argument-untracked";
/// A vertex-buffer slot past the D3D12 limit.
pub const CUT_VERTEX_UNTRACKED: &str = "label-cut-vertex-buffer-untracked";
/// More viewports or scissors than D3D12 binds.
pub const CUT_VIEWPORT_UNTRACKED: &str = "label-cut-viewport-untracked";
/// A query begun and not yet ended at the cut.
pub const CUT_QUERY_OPEN: &str = "label-cut-query-open";
/// The depth bounds were set but the next list has no interface for them.
pub const CUT_DEPTH_BOUNDS: &str = "label-cut-depth-bounds-interface";
/// The list was told a depth bias but the next list has no interface for it.
pub const CUT_DEPTH_BIAS: &str = "label-cut-depth-bias-interface";

/// The root arguments of one bind point (graphics or compute).
pub(super) struct RootArgs {
    /// The bound [`RootSignatureObject`] address, 0 for none.
    signature: usize,
    /// Parameters holding an argument.
    params: u64,
    /// Of those, the root views (the rest are 32-bit constants).
    views: u64,
    /// Of the views, the UAVs.
    uavs: u64,
    /// Of the views, the descriptor tables (the table constant views,
    /// `pipeline/make/table_cbv_param.rs`): the address is the GPU handle.
    tables: u64,
    /// A root view's GPU address (a table's GPU handle), by parameter.
    addresses: [u64; ROOT_PARAMS],
    /// The words written, by parameter (bit `i`: word `i`).
    words: [u64; ROOT_PARAMS],
    /// The 32-bit values, by parameter and word.
    values: [[u32; ROOT_WORDS]; ROOT_PARAMS],
}

impl RootArgs {
    const EMPTY: Self = Self {
        signature: 0,
        params: 0,
        views: 0,
        uavs: 0,
        tables: 0,
        addresses: [0; ROOT_PARAMS],
        words: [0; ROOT_PARAMS],
        values: [[0; ROOT_WORDS]; ROOT_PARAMS],
    };

    /// Drops every argument: only the masks are cleared, values past them
    /// are never read.
    fn clear_args(&mut self) {
        let mut rest = self.params;
        while rest != 0 {
            let index = rest.trailing_zeros() as usize;
            rest &= rest - 1;
            self.words[index] = 0;
        }
        self.params = 0;
        self.views = 0;
        self.uavs = 0;
        self.tables = 0;
    }

    /// A root-signature bind. A different signature starts with no
    /// arguments (D3D12 drops them); the same one keeps them.
    fn signature(&mut self, object: usize) {
        if object != self.signature {
            self.signature = object;
            self.clear_args();
        }
    }

    /// `values` at word `offset` of parameter `param`; `false` when the
    /// range is past the D3D12 limits.
    fn constants(&mut self, param: u32, offset: u32, values: &[u32]) -> bool {
        let (param, offset) = (param as usize, offset as usize);
        let Some(end) = offset.checked_add(values.len()) else {
            return false;
        };
        if param >= ROOT_PARAMS || end > ROOT_WORDS || values.is_empty() {
            return values.is_empty() && param < ROOT_PARAMS;
        }
        let bit = 1u64 << param;
        if self.views & bit != 0 {
            self.views &= !bit;
            self.uavs &= !bit;
            self.tables &= !bit;
            self.words[param] = 0;
        }
        self.values[param][offset..end].copy_from_slice(values);
        let run = if values.len() == ROOT_WORDS { u64::MAX } else { ((1u64 << values.len()) - 1) << offset };
        self.words[param] |= run;
        self.params |= bit;
        true
    }

    /// One word at word 0 of parameter `param` (a table's base word): what
    /// [`Self::constants`] does for a one-word slice, without the slice
    /// copy; `false` past the limit.
    #[inline]
    fn word(&mut self, param: u32, word: u32) -> bool {
        let param = param as usize;
        if param >= ROOT_PARAMS {
            return false;
        }
        let bit = 1u64 << param;
        if self.views & bit != 0 {
            self.views &= !bit;
            self.uavs &= !bit;
            self.tables &= !bit;
            self.words[param] = 0;
        }
        self.values[param][0] = word;
        self.words[param] |= 1;
        self.params |= bit;
        true
    }

    /// Whether word 0 of parameter `param` is a constant and is `word`.
    #[inline]
    fn holds_word(&self, param: u32, word: u32) -> bool {
        let param = param as usize;
        param < ROOT_PARAMS && self.words[param] & 1 != 0 && self.views & (1u64 << param) == 0 && self.values[param][0] == word
    }

    /// Word 0 of parameter `param`, a table's base word.
    // VINT, 2026-12-30. Also used by the optional reflection pass.
    pub(super) fn first_word(&self, param: u32) -> Option<u32> {
        let at = param as usize;
        (at < ROOT_PARAMS && self.words[at] & 1 != 0 && self.views & (1u64 << at) == 0).then(|| self.values[at][0])
    }

    /// The address of the root SRV at parameter `param`.
    #[cfg(any(feature = "telemetry", feature = "diagnostics"))]
    pub(super) fn srv(&self, param: u32) -> Option<u64> {
        let at = param as usize;
        (at < ROOT_PARAMS && self.views & !self.uavs & !self.tables & (1u64 << at) != 0).then(|| self.addresses[at])
    }

    /// Whether parameter `param` holds the root SRV at `address`.
    #[inline]
    fn holds_srv(&self, param: u32, address: u64) -> bool {
        let param = param as usize;
        param < ROOT_PARAMS
            && self.views & !self.uavs & !self.tables & (1u64 << param) != 0
            && self.addresses[param] == address
    }

    /// Whether parameter `param` holds the descriptor table at `handle`.
    #[inline]
    fn holds_table(&self, param: u32, handle: u64) -> bool {
        let param = param as usize;
        param < ROOT_PARAMS && self.tables & (1u64 << param) != 0 && self.addresses[param] == handle
    }

    /// A root SRV (`uav == false`) or UAV at `address`; `false` past the
    /// limit.
    fn view(&mut self, param: u32, address: u64, uav: bool) -> bool {
        let param = param as usize;
        if param >= ROOT_PARAMS {
            return false;
        }
        let bit = 1u64 << param;
        self.words[param] = 0;
        self.addresses[param] = address;
        self.params |= bit;
        self.views |= bit;
        self.tables &= !bit;
        if uav {
            self.uavs |= bit;
        } else {
            self.uavs &= !bit;
        }
        true
    }

    /// A descriptor table at GPU handle `handle`; `false` past the limit.
    fn table(&mut self, param: u32, handle: u64) -> bool {
        if !self.view(param, handle, false) {
            return false;
        }
        self.tables |= 1u64 << param;
        true
    }

    /// Every argument as the calls that set it again, in parameter order.
    fn each(&self, mut call: impl FnMut(RootCall<'_>)) {
        let mut rest = self.params;
        while rest != 0 {
            let index = rest.trailing_zeros() as usize;
            rest &= rest - 1;
            let bit = 1u64 << index;
            let param = index as u32;
            if self.views & bit != 0 {
                let address = self.addresses[index];
                if self.tables & bit != 0 {
                    call(RootCall::Table(param, address));
                    continue;
                }
                call(if self.uavs & bit != 0 { RootCall::Uav(param, address) } else { RootCall::Srv(param, address) });
                continue;
            }
            let mut words = self.words[index];
            while words != 0 {
                let start = words.trailing_zeros() as usize;
                let len = (words >> start).trailing_ones() as usize;
                call(RootCall::Constants(param, start as u32, &self.values[index][start..start + len]));
                words = if start + len >= 64 { 0 } else { words & !(((1u64 << len) - 1) << start) };
            }
        }
    }
}

/// One root argument call the cut issues.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum RootCall<'a> {
    Constants(u32, u32, &'a [u32]),
    Srv(u32, u64),
    Uav(u32, u64),
    Table(u32, u64),
}

/// The bound index buffer.
#[derive(Clone, Copy)]
enum Index {
    Unset,
    Null,
    View(D3D12_INDEX_BUFFER_VIEW),
}

/// The bound render targets, as the host took them.
#[derive(Clone, Copy)]
struct Targets {
    count: u32,
    colors: [D3D12_CPU_DESCRIPTOR_HANDLE; TARGETS],
    single: bool,
    depth: Option<D3D12_CPU_DESCRIPTOR_HANDLE>,
}

/// The host bind state of one console list, as its slots passed it.
pub(super) struct Bound {
    pub(super) graphics: RootArgs,
    pub(super) compute: RootArgs,
    /// The host pipeline last set (the masked variant included), 0 for none.
    pipeline: usize,
    topology: Option<D3D_PRIMITIVE_TOPOLOGY>,
    viewports: [D3D12_VIEWPORT; VIEWPORTS],
    viewport_count: Option<u32>,
    scissors: [RECT; VIEWPORTS],
    scissor_count: Option<u32>,
    blend: Option<[f32; 4]>,
    stencil: Option<u32>,
    depth_bounds: Option<(f32, f32)>,
    /// The depth bias the list was told since its last pipeline bind
    /// ([`super::depth_bias`]); `None` when it holds the pipeline's own.
    bias: Option<crate::pipeline::make::depth_bias::Bias>,
    targets: Option<Targets>,
    index: Index,
    vertex: [D3D12_VERTEX_BUFFER_VIEW; VERTEX_SLOTS],
    vertex_set: u32,
    open_queries: u32,
    /// The first bind the block could not keep.
    untracked: Option<&'static str>,
    /// Something else recorded binds on the native list, so it may hold
    /// others than the block's.
    native_unknown: bool,
    /// [`Self::apply_compute`] ran and the title has not bound a compute
    /// root signature since (the measuring build counts who needed it).
    #[cfg(feature = "telemetry")]
    restored: bool,
}

impl Bound {
    pub(super) const EMPTY: Self = Self {
        graphics: RootArgs::EMPTY,
        compute: RootArgs::EMPTY,
        pipeline: 0,
        topology: None,
        viewports: [D3D12_VIEWPORT { TopLeftX: 0.0, TopLeftY: 0.0, Width: 0.0, Height: 0.0, MinDepth: 0.0, MaxDepth: 0.0 }; VIEWPORTS],
        viewport_count: None,
        scissors: [RECT { left: 0, top: 0, right: 0, bottom: 0 }; VIEWPORTS],
        scissor_count: None,
        blend: None,
        stencil: None,
        depth_bounds: None,
        bias: None,
        targets: None,
        index: Index::Unset,
        vertex: [D3D12_VERTEX_BUFFER_VIEW { BufferLocation: 0, SizeInBytes: 0, StrideInBytes: 0 }; VERTEX_SLOTS],
        vertex_set: 0,
        open_queries: 0,
        untracked: None,
        native_unknown: false,
        #[cfg(feature = "telemetry")]
        restored: false,
    };

    /// Back to "nothing bound" (a list reset or `ClearState`): masks and
    /// flags only.
    pub(super) fn clear(&mut self) {
        self.graphics.clear_args();
        self.graphics.signature = 0;
        self.compute.clear_args();
        self.compute.signature = 0;
        self.pipeline = 0;
        self.topology = None;
        self.viewport_count = None;
        self.scissor_count = None;
        self.blend = None;
        self.stencil = None;
        self.depth_bounds = None;
        self.bias = None;
        self.targets = None;
        self.index = Index::Unset;
        self.vertex_set = 0;
        self.open_queries = 0;
        self.untracked = None;
        self.native_unknown = false;
        #[cfg(feature = "telemetry")]
        {
            self.restored = false;
        }
    }

    /// A library records on the native list with binds of its own: no bind
    /// of the title is left out until a reset or a cut. What a cut sets again
    /// is unchanged.
    pub(super) fn forget_native(&mut self) {
        self.native_unknown = true;
    }

    fn mark(&mut self, shape: &'static str) {
        if self.untracked.is_none() {
            self.untracked = Some(shape);
        }
    }

    pub(super) fn root_signature(&mut self, compute: bool, object: &RootSignatureObject) {
        self.root_signature_at(compute, object as *const RootSignatureObject as usize);
    }

    /// The bind of the signature object at `address`.
    pub(super) fn root_signature_at(&mut self, compute: bool, address: usize) {
        #[cfg(feature = "telemetry")]
        if compute {
            self.restored = false;
        }
        let args = if compute { &mut self.compute } else { &mut self.graphics };
        args.signature(address);
    }

    pub(super) fn root_constants(&mut self, compute: bool, param: u32, offset: u32, values: &[u32]) {
        let args = if compute { &mut self.compute } else { &mut self.graphics };
        if !args.constants(param, offset, values) {
            self.mark(CUT_ROOT_UNTRACKED);
        }
    }

    /// A table's base word at word 0 of `param` ([`Self::root_constants`]
    /// with one word).
    #[inline]
    pub(super) fn root_word(&mut self, compute: bool, param: u32, word: u32) {
        let args = if compute { &mut self.compute } else { &mut self.graphics };
        if !args.word(param, word) {
            self.mark(CUT_ROOT_UNTRACKED);
        }
    }

    /// Whether the native list holds, on `param` of the compute or graphics
    /// arguments, the table at `handle`.
    #[inline]
    pub(super) fn holds_table(&self, compute: bool, param: u32, handle: u64) -> bool {
        !self.native_unknown && if compute { &self.compute } else { &self.graphics }.holds_table(param, handle)
    }

    /// [`Self::holds_table`] for the word at word 0 of `param`.
    #[inline]
    pub(super) fn holds_word(&self, compute: bool, param: u32, word: u32) -> bool {
        !self.native_unknown && if compute { &self.compute } else { &self.graphics }.holds_word(param, word)
    }

    /// [`Self::holds_table`] for the root SRV at `address`.
    #[inline]
    pub(super) fn holds_srv(&self, compute: bool, param: u32, address: u64) -> bool {
        !self.native_unknown && if compute { &self.compute } else { &self.graphics }.holds_srv(param, address)
    }

    pub(super) fn root_view(&mut self, compute: bool, param: u32, address: u64, uav: bool) {
        let args = if compute { &mut self.compute } else { &mut self.graphics };
        if !args.view(param, address, uav) {
            self.mark(CUT_ROOT_UNTRACKED);
        }
    }

    /// The root signature bound on the compute or graphics bind point.
    #[inline]
    pub(super) fn signature(&self, compute: bool) -> Option<&'static RootSignatureObject> {
        signature_of(if compute { self.compute.signature } else { self.graphics.signature })
    }

    pub(super) fn root_table(&mut self, compute: bool, param: u32, handle: u64) {
        let args = if compute { &mut self.compute } else { &mut self.graphics };
        if !args.table(param, handle) {
            self.mark(CUT_ROOT_UNTRACKED);
        }
    }

    /// A host pipeline was set: the list's depth bias is that pipeline's own
    /// again (D3D12 sets it from the description at every bind).
    pub(super) fn pipeline(&mut self, host: &ID3D12PipelineState) {
        self.pipeline = host.as_raw() as usize;
        self.bias = None;
    }

    /// Whether the native list was told `bias` since its last pipeline bind.
    #[inline]
    pub(super) fn holds_bias(&self, bias: crate::pipeline::make::depth_bias::Bias) -> bool {
        !self.native_unknown && self.bias == Some(bias)
    }

    /// `RSSetDepthBias(bias)` was recorded.
    pub(super) fn bias(&mut self, bias: crate::pipeline::make::depth_bias::Bias) {
        self.bias = Some(bias);
    }

    // VINT, 2026-12-30. Restrict pass injection to known native state.
    pub(super) fn reflection_ready(&self) -> bool {
        !self.native_unknown && self.check().is_ok()
    }

    /// The host pipeline last set, zero for none.
    pub(super) fn pipeline_raw(&self) -> usize {
        self.pipeline
    }

    /// Whether `host` is the pipeline the native list holds.
    #[inline]
    pub(super) fn holds_pipeline(&self, host: &ID3D12PipelineState) -> bool {
        !self.native_unknown && self.pipeline == host.as_raw() as usize
    }

    /// Whether the compute or graphics bind point of the native list holds
    /// the signature object at `object`; D3D12 keeps its arguments then.
    #[inline]
    pub(super) fn holds_signature(&self, compute: bool, object: &RootSignatureObject) -> bool {
        let held = if compute { self.compute.signature } else { self.graphics.signature };
        !self.native_unknown && held == object as *const RootSignatureObject as usize
    }

    /// `ClearState(pipeline)`: everything unbound, then the optional pipeline.
    pub(super) fn clear_state(&mut self, host: Option<&ID3D12PipelineState>) {
        let queries = self.open_queries;
        self.clear();
        self.open_queries = queries;
        if let Some(host) = host {
            self.pipeline(host);
        }
    }

    pub(super) fn topology(&mut self, topology: D3D_PRIMITIVE_TOPOLOGY) {
        self.topology = Some(topology);
    }

    pub(super) fn viewports(&mut self, views: &[D3D12_VIEWPORT]) {
        if views.len() > VIEWPORTS {
            return self.mark(CUT_VIEWPORT_UNTRACKED);
        }
        self.viewports[..views.len()].copy_from_slice(views);
        self.viewport_count = Some(views.len() as u32);
    }

    pub(super) fn scissors(&mut self, rects: &[RECT]) {
        if rects.len() > VIEWPORTS {
            return self.mark(CUT_VIEWPORT_UNTRACKED);
        }
        self.scissors[..rects.len()].copy_from_slice(rects);
        self.scissor_count = Some(rects.len() as u32);
    }

    pub(super) fn blend(&mut self, factor: &[f32; 4]) {
        self.blend = Some(*factor);
    }

    pub(super) fn stencil(&mut self, reference: u32) {
        self.stencil = Some(reference);
    }

    pub(super) fn depth_bounds(&mut self, min: f32, max: f32) {
        self.depth_bounds = Some((min, max));
    }

    pub(super) fn targets(
        &mut self,
        count: u32,
        colors: &[D3D12_CPU_DESCRIPTOR_HANDLE; TARGETS],
        single: bool,
        depth: Option<D3D12_CPU_DESCRIPTOR_HANDLE>,
    ) {
        self.targets = Some(Targets { count, colors: *colors, single, depth });
    }

    pub(super) fn index(&mut self, view: Option<&D3D12_INDEX_BUFFER_VIEW>) {
        self.index = match view {
            Some(view) => Index::View(*view),
            None => Index::Null,
        };
    }

    pub(super) fn vertex(&mut self, start: u32, views: &[D3D12_VERTEX_BUFFER_VIEW]) {
        let start = start as usize;
        let Some(end) = start.checked_add(views.len()).filter(|end| *end <= VERTEX_SLOTS) else {
            return self.mark(CUT_VERTEX_UNTRACKED);
        };
        self.vertex[start..end].copy_from_slice(views);
        // `start + len <= 32`: a shift below 32 for every partial run.
        let run = match views.len() {
            0 => 0,
            VERTEX_SLOTS => u32::MAX,
            len => ((1u32 << len) - 1) << start,
        };
        self.vertex_set |= run;
    }

    pub(super) fn begin_query(&mut self) {
        self.open_queries = self.open_queries.saturating_add(1);
    }

    pub(super) fn end_query(&mut self) {
        self.open_queries = self.open_queries.saturating_sub(1);
    }

    /// Whether a query was begun and not ended.
    pub(super) fn query_open(&self) -> bool {
        self.open_queries != 0
    }

    /// Whether the state can cross a cut: no open query, nothing untracked.
    pub(super) fn check(&self) -> std::result::Result<(), &'static str> {
        if let Some(shape) = self.untracked {
            return Err(shape);
        }
        if self.open_queries != 0 {
            return Err(CUT_QUERY_OPEN);
        }
        Ok(())
    }

    /// Sets the compute root signature, its arguments and the pipeline again
    /// on the list they were bound on, after a pass of ours bound its own
    /// there ([`super::own_compute_recorded`]). An argument the block could
    /// not keep is a named refusal, as at a cut. `deeper` as in
    /// [`Self::apply`].
    pub(super) fn apply_compute(
        &mut self,
        native: &ID3D12GraphicsCommandList,
        deeper: Option<&ID3D12GraphicsCommandList9>,
    ) -> std::result::Result<(), &'static str> {
        if let Some(shape) = self.untracked {
            return Err(shape);
        }
        if self.bias.is_some() && deeper.is_none() {
            return Err(CUT_DEPTH_BIAS);
        }
        // SAFETY: as in [`Self::apply`].
        unsafe {
            self.compute_arguments(native);
            self.set_pipeline(native, deeper);
        }
        #[cfg(feature = "telemetry")]
        {
            self.restored = self.compute.signature != 0;
        }
        Ok(())
    }

    /// Whether a dispatch now runs on the root signature
    /// [`Self::apply_compute`] bound again; answers once per restore.
    #[cfg(feature = "telemetry")]
    pub(super) fn take_restored(&mut self) -> bool {
        std::mem::take(&mut self.restored)
    }

    /// The root parameters holding an argument, one bit each.
    #[cfg(feature = "telemetry")]
    pub(super) fn params(&self, compute: bool) -> u64 {
        if compute { self.compute.params } else { self.graphics.params }
    }

    /// The compute root signature and its arguments, nothing when none is
    /// bound.
    ///
    /// # Safety
    /// `native` is a live, open list; as in [`Self::apply`].
    unsafe fn compute_arguments(&self, native: &ID3D12GraphicsCommandList) {
        let Some(signature) = signature_of(self.compute.signature) else { return };
        // SAFETY: by this function's contract.
        unsafe {
            native.SetComputeRootSignature(signature.host());
            self.compute.each(|call| match call {
                RootCall::Constants(param, offset, values) => {
                    native.SetComputeRoot32BitConstants(param, values.len() as u32, values.as_ptr().cast(), offset)
                }
                RootCall::Srv(param, address) => native.SetComputeRootShaderResourceView(param, address),
                RootCall::Uav(param, address) => native.SetComputeRootUnorderedAccessView(param, address),
                RootCall::Table(param, handle) => {
                    native.SetComputeRootDescriptorTable(param, D3D12_GPU_DESCRIPTOR_HANDLE { ptr: handle })
                }
            });
        }
    }

    /// The pipeline last set, nothing when none is, then the depth bias the
    /// list was told after it: the bind put the pipeline's own in the list.
    ///
    /// # Safety
    /// As [`Self::compute_arguments`].
    unsafe fn set_pipeline(&self, native: &ID3D12GraphicsCommandList, deeper: Option<&ID3D12GraphicsCommandList9>) {
        let raw = self.pipeline as *mut std::ffi::c_void;
        // SAFETY: a host pipeline a bind slot passed to this list before.
        if let Some(pipeline) = unsafe { ID3D12PipelineState::from_raw_borrowed(&raw) } {
            // SAFETY: by this function's contract.
            unsafe { native.SetPipelineState(pipeline) };
        }
        if let (Some(bias), Some(deeper)) = (self.bias, deeper) {
            // SAFETY: by this function's contract; `deeper` is the same list.
            unsafe { deeper.RSSetDepthBias(bias.bias, bias.clamp, bias.slope) };
        }
    }

    /// Sets the whole state again on the fresh list `native` (`direct`: a
    /// direct list, which takes the graphics state too; `newer`: its
    /// `ID3D12GraphicsCommandList1`+ interface for the depth bounds; `deeper`:
    /// the one that takes a depth bias, where the list sets it). The
    /// descriptor heaps are bound by the caller first. Root signatures come
    /// before their arguments, as D3D12 requires.
    pub(super) fn apply(
        &mut self,
        native: &ID3D12GraphicsCommandList,
        direct: bool,
        newer: Option<&ID3D12GraphicsCommandList6>,
        deeper: Option<&ID3D12GraphicsCommandList9>,
    ) -> std::result::Result<(), &'static str> {
        self.check()?;
        if self.depth_bounds.is_some() && newer.is_none() {
            return Err(CUT_DEPTH_BOUNDS);
        }
        if self.bias.is_some() && deeper.is_none() {
            return Err(CUT_DEPTH_BIAS);
        }
        // A fresh list: it holds nothing but what is set here.
        self.native_unknown = false;
        // SAFETY (every call below): a live, open host list; each object
        // pointer is one a bind slot of this list passed to the host before,
        // which the engine keeps alive while it is bound (as for the list's
        // own pipeline binding, `quad_mask::PixelDraw`); each array lives for
        // its call.
        unsafe {
            self.compute_arguments(native);
            if direct && let Some(signature) = signature_of(self.graphics.signature) {
                native.SetGraphicsRootSignature(signature.host());
                self.graphics.each(|call| match call {
                    RootCall::Constants(param, offset, values) => {
                        native.SetGraphicsRoot32BitConstants(param, values.len() as u32, values.as_ptr().cast(), offset)
                    }
                    RootCall::Srv(param, address) => native.SetGraphicsRootShaderResourceView(param, address),
                    RootCall::Uav(param, address) => native.SetGraphicsRootUnorderedAccessView(param, address),
                    RootCall::Table(param, handle) => {
                        native.SetGraphicsRootDescriptorTable(param, D3D12_GPU_DESCRIPTOR_HANDLE { ptr: handle })
                    }
                });
            }
            self.set_pipeline(native, deeper);
            if !direct {
                return Ok(());
            }
            if let Some(topology) = self.topology {
                native.IASetPrimitiveTopology(topology);
            }
            if let Some(count) = self.viewport_count {
                native.RSSetViewports(&self.viewports[..count as usize]);
            }
            if let Some(count) = self.scissor_count {
                native.RSSetScissorRects(&self.scissors[..count as usize]);
            }
            if let Some(factor) = self.blend.as_ref() {
                native.OMSetBlendFactor(Some(factor));
            }
            if let Some(reference) = self.stencil {
                native.OMSetStencilRef(reference);
            }
            if let (Some((min, max)), Some(newer)) = (self.depth_bounds, newer) {
                newer.OMSetDepthBounds(min, max);
            }
            if let Some(targets) = self.targets.as_ref() {
                native.OMSetRenderTargets(
                    targets.count,
                    (targets.count > 0).then_some(targets.colors.as_ptr()),
                    targets.single,
                    targets.depth.as_ref().map(std::ptr::from_ref),
                );
            }
            match &self.index {
                Index::Unset => {}
                Index::Null => native.IASetIndexBuffer(None),
                Index::View(view) => native.IASetIndexBuffer(Some(std::ptr::from_ref(view))),
            }
            let mut rest = self.vertex_set;
            while rest != 0 {
                let start = rest.trailing_zeros() as usize;
                let len = (rest >> start).trailing_ones() as usize;
                native.IASetVertexBuffers(start as u32, Some(&self.vertex[start..start + len]));
                rest = if start + len >= 32 { 0 } else { rest & !(((1u32 << len) - 1) << start) };
            }
        }
        Ok(())
    }
}

#[cfg(feature = "shader-capture")]
impl Bound {
    /// The state one call runs under, for the capture build.
    pub(super) fn state(&self, compute: bool) -> crate::measure::capture::bound::State {
        use crate::measure::capture::bound::{Raster, RootSet, State};
        let mut root = Vec::new();
        if compute { &self.compute } else { &self.graphics }.each(|call| {
            root.push(match call {
                RootCall::Constants(param, offset, values) => RootSet::Constants { param, offset, words: values.to_vec() },
                RootCall::Srv(param, va) => RootSet::View { param, uav: false, va },
                RootCall::Uav(param, va) => RootSet::View { param, uav: true, va },
                RootCall::Table(param, handle) => RootSet::Table { param, handle },
            });
        });
        let raster = (!compute).then(|| Raster {
            topology: self.topology.map_or(0, |t| t.0),
            viewports: self.viewports[..self.viewport_count.unwrap_or(0) as usize].to_vec(),
            scissors: self.scissors[..self.scissor_count.unwrap_or(0) as usize].to_vec(),
            blend: self.blend,
            stencil: self.stencil,
            depth_bounds: self.depth_bounds,
            colors: self.targets.as_ref().map_or_else(Vec::new, |t| t.colors[..t.count as usize].iter().map(|h| h.ptr).collect()),
            single: self.targets.as_ref().is_some_and(|t| t.single),
            depth: self.targets.as_ref().and_then(|t| t.depth).map(|h| h.ptr),
            index: match self.index {
                Index::View(view) => Some(view),
                _ => None,
            },
            vertex: (0..VERTEX_SLOTS).filter(|slot| self.vertex_set >> slot & 1 != 0).map(|slot| (slot as u32, self.vertex[slot])).collect(),
        });
        State { pipeline: self.pipeline, root, raster }
    }
}

#[cfg(test)]
impl Bound {
    /// The bound vertex slots' mask, for the tests.
    pub(super) fn vertex_set_for_test(&self) -> u32 {
        self.vertex_set
    }
}

/// [`RootArgs::each`] for the tests.
#[cfg(test)]
pub(super) fn each_for_test(args: &RootArgs, call: &mut dyn FnMut(RootCall<'_>)) {
    args.each(call);
}

/// The root signature object at `address`, or `None` for none bound.
fn signature_of(address: usize) -> Option<&'static RootSignatureObject> {
    // SAFETY: an address a root-signature bind on this list proved with
    // `RootSignatureObject::from_console_pointer`; the engine keeps a bound
    // signature alive while the list records.
    (address != 0).then(|| unsafe { &*(address as *const RootSignatureObject) })
}

/// The list's [`Bound`] block, behind the recording thread's own access.
///
/// A console list records on one thread (the recording context that took it,
/// `ConsoleList::draws`); every bind slot and the cut run on it, one call at
/// a time, so no two references to the block are live together.
pub struct Carry(Box<UnsafeCell<Bound>>);

// SAFETY: the block is touched only by the list's recording thread (above);
// the queue thread never reads it.
unsafe impl Sync for Carry {}
// SAFETY: as above; the host pointers it keeps are plain addresses.
unsafe impl Send for Carry {}

impl Carry {
    /// One block, allocated with its list.
    pub fn new() -> Self {
        Self(Box::new(UnsafeCell::new(Bound::EMPTY)))
    }

    /// The block, for one bind slot or the cut.
    #[inline]
    #[allow(clippy::mut_from_ref)]
    pub(super) fn get(&self) -> &mut Bound {
        // SAFETY: one recording thread, one call at a time (type doc).
        unsafe { &mut *self.0.get() }
    }
}

impl Default for Carry {
    fn default() -> Self {
        Self::new()
    }
}

impl std::fmt::Debug for Carry {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Carry")
    }
}
