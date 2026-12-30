use super::*;

/// Compute recording on the async compute list.
///
/// A compute list records the dispatch pipeline and its compute root bindings;
/// every call is the same host call the direct list records, so the arguments
/// are passed through unchanged. The graphics-only binds live on
/// [`List<Direct>`] and are not reachable here: the type carries the kind, not a
/// runtime check.
impl List<Compute> {
    /// Binds `pipeline` as the pipeline state for the following dispatches.
    pub fn set_pipeline(&self, pipeline: &Pipeline) {
        // SAFETY: `self.list` is a live command list and `pipeline` is a live
        // pipeline state; the list holds it for the duration of the call.
        unsafe { self.list.SetPipelineState(pipeline.raw()) };
    }

    /// Sets the bound descriptor heaps, in the order given.
    ///
    /// The same host limits and named refusals as the direct list: no heap is
    /// `command-descriptor-heaps-empty`, a third is
    /// `command-descriptor-heaps-excess` and a heap with no host handle is
    /// `command-descriptor-heap-null`, each before the host call.
    pub fn set_descriptor_heaps(&self, heaps: &[&DescriptorHeap]) -> Result<()> {
        check_descriptor_heaps(heaps.len())?;
        check_descriptor_heap_handles(heaps)?;
        let host: Vec<Option<ID3D12DescriptorHeap>> =
            heaps.iter().map(|heap| Some(heap.heap().clone())).collect();
        // SAFETY: `self.list` is a live command list and `host` is a local
        // slice of live heaps; both outlive the call, and the list copies the
        // handles it keeps.
        unsafe { self.list.SetDescriptorHeaps(&host) };
        Ok(())
    }

    /// Binds `root` as the compute root signature.
    pub fn set_compute_root(&self, root: &RootSignature) {
        // SAFETY: `self.list` is a live command list and `root` is a live root
        // signature; the list holds it for the duration of the call.
        unsafe { self.list.SetComputeRootSignature(root.raw()) };
    }

    /// Binds the descriptor table at `base` to compute root parameter
    /// `root_parameter`.
    pub fn set_compute_root_descriptor_table(
        &self,
        root_parameter: u32,
        base: D3D12_GPU_DESCRIPTOR_HANDLE,
    ) {
        // SAFETY: `self.list` is a live command list; the handle is a plain
        // value the list records.
        unsafe { self.list.SetComputeRootDescriptorTable(root_parameter, base) };
    }

    /// Binds the constant buffer at `address` to compute root parameter
    /// `root_parameter`.
    ///
    /// A zero address is refused as `command-root-cbv-null` before the host
    /// call.
    pub fn set_compute_root_constant_buffer_view(
        &self,
        root_parameter: u32,
        address: D3D12_GPU_VIRTUAL_ADDRESS,
    ) -> Result<()> {
        check_root_cbv(address)?;
        // SAFETY: `self.list` is a live command list; the address is a plain
        // value the list records.
        unsafe { self.list.SetComputeRootConstantBufferView(root_parameter, address) };
        Ok(())
    }

    /// Writes `values` to compute root parameter `root_parameter`, starting at
    /// 32-bit offset `offset`.
    ///
    /// An empty `values` is refused as `command-root-constants-empty` before
    /// the host call.
    pub fn set_compute_root_32bit_constants(
        &self,
        root_parameter: u32,
        values: &[u32],
        offset: u32,
    ) -> Result<()> {
        check_root_constants(values.len())?;
        // SAFETY: `self.list` is a live command list and `values` is a slice
        // that lives for this call; the list copies `values.len()` words from
        // it before returning.
        unsafe {
            self.list.SetComputeRoot32BitConstants(
                root_parameter,
                values.len() as u32,
                values.as_ptr().cast(),
                offset,
            )
        };
        Ok(())
    }

    /// Binds the shader resource view at `address` to compute root parameter
    /// `root_parameter`.
    ///
    /// A zero address is refused as `command-root-view-null` before the host
    /// call.
    pub fn set_compute_root_shader_resource_view(
        &self,
        root_parameter: u32,
        address: D3D12_GPU_VIRTUAL_ADDRESS,
    ) -> Result<()> {
        check_root_view(address)?;
        // SAFETY: `self.list` is a live command list; the address is a plain
        // value the list records.
        unsafe { self.list.SetComputeRootShaderResourceView(root_parameter, address) };
        Ok(())
    }

    /// Binds the unordered access view at `address` to compute root parameter
    /// `root_parameter`.
    ///
    /// A zero address is refused as `command-root-view-null` before the host
    /// call.
    pub fn set_compute_root_unordered_access_view(
        &self,
        root_parameter: u32,
        address: D3D12_GPU_VIRTUAL_ADDRESS,
    ) -> Result<()> {
        check_root_view(address)?;
        // SAFETY: `self.list` is a live command list; the address is a plain
        // value the list records.
        unsafe { self.list.SetComputeRootUnorderedAccessView(root_parameter, address) };
        Ok(())
    }

    /// Records one compute dispatch with `x`×`y`×`z` thread groups.
    pub fn dispatch(&self, x: u32, y: u32, z: u32) {
        // SAFETY: `self.list` is a live command list; the group counts are
        // plain values the list records.
        unsafe { self.list.Dispatch(x, y, z) };
    }
}
