//! The bind state of one captured call, and the call: plain data the list's
//! recording thread hands to the queue thread.

use windows::Win32::Foundation::RECT;
use windows::Win32::Graphics::Direct3D::D3D_PRIMITIVE_TOPOLOGY;
use windows::Win32::Graphics::Direct3D12::{
    D3D12_CPU_DESCRIPTOR_HANDLE, D3D12_GPU_DESCRIPTOR_HANDLE, D3D12_INDEX_BUFFER_VIEW, D3D12_VERTEX_BUFFER_VIEW, D3D12_VIEWPORT,
    ID3D12CommandSignature, ID3D12GraphicsCommandList7, ID3D12PipelineState, ID3D12Resource, ID3D12RootSignature,
};

use super::file::Work;

/// One root argument as the list holds it.
#[derive(Clone, Debug)]
pub enum RootSet {
    Constants { param: u32, offset: u32, words: Vec<u32> },
    View { param: u32, uav: bool, va: u64 },
    Table { param: u32, handle: u64 },
}

/// The graphics state of a draw.
#[derive(Clone, Debug)]
pub struct Raster {
    pub topology: i32,
    pub viewports: Vec<D3D12_VIEWPORT>,
    pub scissors: Vec<RECT>,
    pub blend: Option<[f32; 4]>,
    pub stencil: Option<u32>,
    pub depth_bounds: Option<(f32, f32)>,
    /// Native handles; with `single`, the first names a run of descriptors.
    pub colors: Vec<usize>,
    pub single: bool,
    pub depth: Option<usize>,
    pub index: Option<D3D12_INDEX_BUFFER_VIEW>,
    pub vertex: Vec<(u32, D3D12_VERTEX_BUFFER_VIEW)>,
}

/// Everything bound at the call.
#[derive(Clone, Debug)]
pub struct State {
    pub pipeline: usize,
    pub root: Vec<RootSet>,
    pub raster: Option<Raster>,
}

/// The call with the title's own objects.
#[derive(Clone)]
pub enum Call {
    Dispatch([u32; 3]),
    DispatchMesh([u32; 3]),
    Draw([u32; 4]),
    DrawIndexed([u32; 5]),
    Indirect {
        signature: ID3D12CommandSignature,
        work: Work,
        stride: u32,
        max: u32,
        arguments: (ID3D12Resource, u64),
        count: Option<(ID3D12Resource, u64)>,
        /// A mesh record of which only the first word is a count.
        first_word: bool,
    },
}

impl State {
    /// Binds the whole state on `list` under another pipeline whose root
    /// signature keeps the parameters `map` names.
    pub fn apply(&self, list: &ID3D12GraphicsCommandList7, root: &ID3D12RootSignature, pipeline: &ID3D12PipelineState, map: &[Option<u32>]) {
        let to = |param: u32| map.get(param as usize).copied().flatten();
        let compute = self.raster.is_none();
        // SAFETY (every call): an open list of a kind that takes the state;
        // arrays live for their call and hold what the title's list took.
        unsafe {
            if compute { list.SetComputeRootSignature(root) } else { list.SetGraphicsRootSignature(root) };
            list.SetPipelineState(pipeline);
            for set in &self.root {
                match set {
                    RootSet::Constants { param, offset, words } => {
                        let Some(param) = to(*param) else { continue };
                        let (count, at) = (words.len() as u32, words.as_ptr().cast());
                        if compute {
                            list.SetComputeRoot32BitConstants(param, count, at, *offset);
                        } else {
                            list.SetGraphicsRoot32BitConstants(param, count, at, *offset);
                        }
                    }
                    RootSet::View { param, uav, va } => {
                        let Some(param) = to(*param) else { continue };
                        match (compute, uav) {
                            (true, false) => list.SetComputeRootShaderResourceView(param, *va),
                            (true, true) => list.SetComputeRootUnorderedAccessView(param, *va),
                            (false, false) => list.SetGraphicsRootShaderResourceView(param, *va),
                            (false, true) => list.SetGraphicsRootUnorderedAccessView(param, *va),
                        }
                    }
                    RootSet::Table { param, handle } => {
                        let Some(param) = to(*param) else { continue };
                        let handle = D3D12_GPU_DESCRIPTOR_HANDLE { ptr: *handle };
                        if compute {
                            list.SetComputeRootDescriptorTable(param, handle);
                        } else {
                            list.SetGraphicsRootDescriptorTable(param, handle);
                        }
                    }
                }
            }
        }
        if let Some(raster) = &self.raster {
            raster.apply(list);
        }
    }
}

impl Raster {
    pub fn apply(&self, list: &ID3D12GraphicsCommandList7) {
        // SAFETY (every call): as in [`State::apply`].
        unsafe {
            list.IASetPrimitiveTopology(D3D_PRIMITIVE_TOPOLOGY(self.topology));
            if !self.viewports.is_empty() {
                list.RSSetViewports(&self.viewports);
            }
            if !self.scissors.is_empty() {
                list.RSSetScissorRects(&self.scissors);
            }
            if let Some(blend) = &self.blend {
                list.OMSetBlendFactor(Some(blend));
            }
            if let Some(stencil) = self.stencil {
                list.OMSetStencilRef(stencil);
            }
            if let Some((min, max)) = self.depth_bounds {
                list.OMSetDepthBounds(min, max);
            }
            let colors: Vec<_> = self.colors.iter().map(|ptr| D3D12_CPU_DESCRIPTOR_HANDLE { ptr: *ptr }).collect();
            let depth = self.depth.map(|ptr| D3D12_CPU_DESCRIPTOR_HANDLE { ptr });
            list.OMSetRenderTargets(
                colors.len() as u32,
                (!colors.is_empty()).then_some(colors.as_ptr()),
                self.single,
                depth.as_ref().map(std::ptr::from_ref),
            );
            list.IASetIndexBuffer(self.index.as_ref().map(std::ptr::from_ref));
            for (slot, view) in &self.vertex {
                list.IASetVertexBuffers(*slot, Some(std::slice::from_ref(view)));
            }
        }
    }
}
