//! The driver key of a pipeline: a 128-bit XXH3 of its complete host
//! description. Two pipelines with one driver key are one driver object
//! ([`super::book`]).
//!
//! Every field the host create reads is hashed **field by field**, never as
//! raw struct memory: the D3D12 state structs have padding (a `u8` write mask,
//! two `u8` stencil masks) whose bytes are not part of the state. Shader
//! bytecode is hashed by content (XXH3 runs at memory bandwidth; a stage of
//! tens of KB costs a few microseconds): the 64-bit checksum the stage store's
//! index keeps is too short to share an object by. The root signature is named
//! by the key [`super::super::RootSignature::create`] attached to the object as private
//! data (the XXH3-128 of its serialized blob, static samplers included); one
//! without a key is never shared.

use std::ffi::CStr;

use windows::Win32::Graphics::Direct3D12::{
    D3D12_BLEND_DESC, D3D12_COMPUTE_PIPELINE_STATE_DESC, D3D12_DEPTH_STENCILOP_DESC,
    D3D12_GRAPHICS_PIPELINE_STATE_DESC, D3D12_RASTERIZER_DESC, D3D12_SHADER_BYTECODE,
    ID3D12RootSignature,
};
use windows::core::GUID;
use xxhash_rust::xxh3::Xxh3;

/// The private-data GUID under which a root signature carries its blob key.
pub(in crate::pipeline) const ROOT_KEY_GUID: GUID = GUID::from_u128(0x5a1e_c0de_9b7e_4c2a_8f41_3d2e_b0a7_e11d);

/// The hash of a finished host description: what two equal pipelines share.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub(in crate::pipeline) struct DriverKey(pub(in crate::pipeline) u128);

impl std::fmt::Display for DriverKey {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{:032x}", self.0)
    }
}

/// The streaming hasher with the typed writers the keys use.
pub(in crate::pipeline) struct KeyHasher(Xxh3);

impl KeyHasher {
    pub(in crate::pipeline) fn new(kind: &[u8]) -> Self {
        let mut h = Xxh3::new();
        h.update(kind);
        Self(h)
    }
    pub(in crate::pipeline) fn u32(&mut self, v: u32) {
        self.0.update(&v.to_le_bytes());
    }
    pub(in crate::pipeline) fn i32(&mut self, v: i32) {
        self.0.update(&v.to_le_bytes());
    }
    pub(in crate::pipeline) fn f32(&mut self, v: f32) {
        self.0.update(&v.to_bits().to_le_bytes());
    }
    pub(in crate::pipeline) fn bytes(&mut self, b: &[u8]) {
        self.0.update(&(b.len() as u64).to_le_bytes());
        self.0.update(b);
    }
    pub(in crate::pipeline) fn finish(self) -> DriverKey {
        DriverKey(self.0.digest128())
    }

    /// Bytecode by content; an empty slot hashes as length zero.
    pub(in crate::pipeline) fn bytecode(&mut self, code: &D3D12_SHADER_BYTECODE) {
        if code.pShaderBytecode.is_null() || code.BytecodeLength == 0 {
            self.bytes(&[]);
            return;
        }
        // SAFETY: a description handed to the host create points at bytecode
        // that lives for the create; the key is taken inside that call.
        let b = unsafe {
            std::slice::from_raw_parts(code.pShaderBytecode.cast::<u8>(), code.BytecodeLength)
        };
        self.bytes(b);
    }

    pub(in crate::pipeline) fn root(&mut self, root: Option<&ID3D12RootSignature>) {
        self.root_key(root.map_or(0, root_key));
    }

    /// A root signature by the blob key it carries (zero for none).
    pub(in crate::pipeline) fn root_key(&mut self, key: u128) {
        self.0.update(&key.to_le_bytes());
    }

    pub(in crate::pipeline) fn blend(&mut self, b: &D3D12_BLEND_DESC) {
        self.i32(b.AlphaToCoverageEnable.0);
        self.i32(b.IndependentBlendEnable.0);
        for rt in &b.RenderTarget {
            self.i32(rt.BlendEnable.0);
            self.i32(rt.LogicOpEnable.0);
            self.i32(rt.SrcBlend.0);
            self.i32(rt.DestBlend.0);
            self.i32(rt.BlendOp.0);
            self.i32(rt.SrcBlendAlpha.0);
            self.i32(rt.DestBlendAlpha.0);
            self.i32(rt.BlendOpAlpha.0);
            self.i32(rt.LogicOp.0);
            self.u32(u32::from(rt.RenderTargetWriteMask));
        }
    }

    pub(in crate::pipeline) fn rasterizer(&mut self, r: &D3D12_RASTERIZER_DESC) {
        self.i32(r.FillMode.0);
        self.i32(r.CullMode.0);
        self.i32(r.FrontCounterClockwise.0);
        self.i32(r.DepthBias);
        self.f32(r.DepthBiasClamp);
        self.f32(r.SlopeScaledDepthBias);
        self.i32(r.DepthClipEnable.0);
        self.i32(r.MultisampleEnable.0);
        self.i32(r.AntialiasedLineEnable.0);
        self.u32(r.ForcedSampleCount);
        self.i32(r.ConservativeRaster.0);
    }

    /// The depth-stencil fields shared by the desc and desc1 forms, plus the
    /// depth-bounds flag (false for the desc form).
    #[allow(clippy::too_many_arguments)]
    pub(in crate::pipeline) fn depth(
        &mut self,
        enable: i32,
        write_mask: i32,
        func: i32,
        stencil: i32,
        read: u8,
        write: u8,
        front: &D3D12_DEPTH_STENCILOP_DESC,
        back: &D3D12_DEPTH_STENCILOP_DESC,
        bounds: i32,
    ) {
        self.i32(enable);
        self.i32(write_mask);
        self.i32(func);
        self.i32(stencil);
        self.u32(u32::from(read));
        self.u32(u32::from(write));
        for face in [front, back] {
            self.i32(face.StencilFailOp.0);
            self.i32(face.StencilDepthFailOp.0);
            self.i32(face.StencilPassOp.0);
            self.i32(face.StencilFunc.0);
        }
        self.i32(bounds);
    }
}

/// The blob key a root signature carries, or zero.
pub(crate) fn root_key(root: &ID3D12RootSignature) -> u128 {
    let mut key = 0u128;
    let mut size = size_of::<u128>() as u32;
    // SAFETY: `root` is a live COM object; the out buffer is a local of the
    // size passed. A missing entry fails and leaves the key zero.
    let got = unsafe {
        root.GetPrivateData(&ROOT_KEY_GUID, &mut size, Some(std::ptr::from_mut(&mut key).cast()))
    };
    if got.is_ok() && size as usize == size_of::<u128>() { key } else { 0 }
}

/// Attaches the blob key to a new root signature.
pub(in crate::pipeline) fn attach_root_key(root: &ID3D12RootSignature, blob: &[u8]) -> windows::core::Result<()> {
    let key = xxhash_rust::xxh3::xxh3_128(blob);
    // SAFETY: `root` is a live COM object; the runtime copies the 16 bytes.
    unsafe {
        root.SetPrivateData(
            &ROOT_KEY_GUID,
            size_of::<u128>() as u32,
            Some(std::ptr::from_ref(&key).cast()),
        )
    }
}

/// The key of a graphics description (the plain and the derived create).
pub(in crate::pipeline) fn graphics(desc: &D3D12_GRAPHICS_PIPELINE_STATE_DESC) -> DriverKey {
    graphics_bounded(desc, 0)
}

/// [`graphics`] for a description whose depth-stencil state also carries
/// the depth-bounds test (`bounds` = `DepthBoundsTestEnable`; 0 is the
/// plain description).
pub(in crate::pipeline) fn graphics_bounded(desc: &D3D12_GRAPHICS_PIPELINE_STATE_DESC, bounds: i32) -> DriverKey {
    let mut h = KeyHasher::new(b"graphics");
    h.root((*desc.pRootSignature).as_ref());
    for code in [&desc.VS, &desc.PS, &desc.DS, &desc.HS, &desc.GS] {
        h.bytecode(code);
    }
    let so = &desc.StreamOutput;
    h.u32(so.NumEntries);
    if !so.pSODeclaration.is_null() {
        // SAFETY: the description's arrays live for the host create.
        let entries = unsafe { std::slice::from_raw_parts(so.pSODeclaration, so.NumEntries as usize) };
        for e in entries {
            h.u32(e.Stream);
            h.bytes(cstr(e.SemanticName.0));
            h.u32(e.SemanticIndex);
            h.u32(u32::from(e.StartComponent));
            h.u32(u32::from(e.ComponentCount));
            h.u32(u32::from(e.OutputSlot));
        }
    }
    h.u32(so.NumStrides);
    if !so.pBufferStrides.is_null() {
        // SAFETY: as above.
        let strides = unsafe { std::slice::from_raw_parts(so.pBufferStrides, so.NumStrides as usize) };
        for s in strides {
            h.u32(*s);
        }
    }
    h.u32(so.RasterizedStream);
    h.blend(&desc.BlendState);
    h.u32(desc.SampleMask);
    h.rasterizer(&desc.RasterizerState);
    let d = &desc.DepthStencilState;
    h.depth(
        d.DepthEnable.0,
        d.DepthWriteMask.0,
        d.DepthFunc.0,
        d.StencilEnable.0,
        d.StencilReadMask,
        d.StencilWriteMask,
        &d.FrontFace,
        &d.BackFace,
        bounds,
    );
    let il = &desc.InputLayout;
    h.u32(il.NumElements);
    if !il.pInputElementDescs.is_null() {
        // SAFETY: as above.
        let elements = unsafe { std::slice::from_raw_parts(il.pInputElementDescs, il.NumElements as usize) };
        for e in elements {
            h.bytes(cstr(e.SemanticName.0));
            h.u32(e.SemanticIndex);
            h.i32(e.Format.0);
            h.u32(e.InputSlot);
            h.u32(e.AlignedByteOffset);
            h.i32(e.InputSlotClass.0);
            h.u32(e.InstanceDataStepRate);
        }
    }
    h.i32(desc.IBStripCutValue.0);
    h.i32(desc.PrimitiveTopologyType.0);
    h.u32(desc.NumRenderTargets);
    for f in desc.RTVFormats {
        h.i32(f.0);
    }
    h.i32(desc.DSVFormat.0);
    h.u32(desc.SampleDesc.Count);
    h.u32(desc.SampleDesc.Quality);
    h.u32(desc.NodeMask);
    h.i32(desc.Flags.0);
    h.finish()
}

/// The key of a compute description.
pub(in crate::pipeline) fn compute(desc: &D3D12_COMPUTE_PIPELINE_STATE_DESC) -> DriverKey {
    let mut h = KeyHasher::new(b"compute");
    h.root((*desc.pRootSignature).as_ref());
    h.bytecode(&desc.CS);
    h.u32(desc.NodeMask);
    h.i32(desc.Flags.0);
    h.finish()
}

fn cstr<'a>(p: *const u8) -> &'a [u8] {
    if p.is_null() {
        return &[];
    }
    // SAFETY: a semantic name in a host description is a NUL-terminated string
    // that lives for the create.
    unsafe { CStr::from_ptr(p.cast()) }.to_bytes()
}
