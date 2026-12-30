use super::*;

/// Graphics and compute recording on the direct list.
///
/// A copy list does not expose these binds: the host would reject a draw or a
/// root bind on a copy queue, so the type carries the kind instead of a
/// runtime check.
impl List<Direct> {
    /// Binds `pipeline` as the pipeline state for the following draws.
    pub fn set_pipeline(&self, pipeline: &Pipeline) {
        // SAFETY: `self.list` is a live command list and `pipeline` is a live
        // pipeline state; the list holds it for the duration of the call.
        unsafe { self.list.SetPipelineState(pipeline.raw()) };
    }

    /// Binds `root` as the graphics root signature.
    pub fn set_graphics_root(&self, root: &RootSignature) {
        // SAFETY: `self.list` is a live command list and `root` is a live root
        // signature; the list holds it for the duration of the call.
        unsafe { self.list.SetGraphicsRootSignature(root.raw()) };
    }

    /// Binds `root` as the compute root signature.
    pub fn set_compute_root(&self, root: &RootSignature) {
        // SAFETY: `self.list` is a live command list and `root` is a live root
        // signature; the list holds it for the duration of the call.
        unsafe { self.list.SetComputeRootSignature(root.raw()) };
    }

    /// Sets the bound descriptor heaps, in the order given.
    ///
    /// D3D12 binds at most two heaps at once, one CBV/SRV/UAV heap and one
    /// sampler heap. An empty slice is refused as
    /// `command-descriptor-heaps-empty`, a third heap as
    /// `command-descriptor-heaps-excess`, and a heap with no host handle as
    /// `command-descriptor-heap-null`, each before the host call: no set D3D12
    /// would reject reaches the host.
    pub fn set_descriptor_heaps(&self, heaps: &[&DescriptorHeap]) -> Result<()> {
        check_descriptor_heaps(heaps.len())?;
        check_descriptor_heap_handles(heaps)?;
        // At most two heaps (checked above): a stack array, no allocation.
        let mut host: [Option<ID3D12DescriptorHeap>; MAX_DESCRIPTOR_HEAPS] =
            [const { None }; MAX_DESCRIPTOR_HEAPS];
        for (slot, heap) in host.iter_mut().zip(heaps) {
            *slot = Some(heap.heap().clone());
        }
        // SAFETY: `self.list` is a live command list and `host` is a local
        // slice of live heaps; both outlive the call, and the list copies the
        // handles it keeps.
        unsafe { self.list.SetDescriptorHeaps(&host[..heaps.len()]) };
        Ok(())
    }

    /// Binds the descriptor table at `base` to graphics root parameter
    /// `root_parameter`.
    pub fn set_graphics_root_descriptor_table(
        &self,
        root_parameter: u32,
        base: D3D12_GPU_DESCRIPTOR_HANDLE,
    ) {
        // SAFETY: `self.list` is a live command list; the handle is a plain
        // value the list records.
        unsafe { self.list.SetGraphicsRootDescriptorTable(root_parameter, base) };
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

    /// Binds the constant buffer at `address` to graphics root parameter
    /// `root_parameter`.
    ///
    /// A zero address is refused as `command-root-cbv-null` before the host
    /// call.
    pub fn set_graphics_root_constant_buffer_view(
        &self,
        root_parameter: u32,
        address: D3D12_GPU_VIRTUAL_ADDRESS,
    ) -> Result<()> {
        check_root_cbv(address)?;
        // SAFETY: `self.list` is a live command list; the address is a plain
        // value the list records.
        unsafe { self.list.SetGraphicsRootConstantBufferView(root_parameter, address) };
        Ok(())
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

    /// Writes `values` to graphics root parameter `root_parameter`, starting
    /// at 32-bit offset `offset`.
    ///
    /// An empty `values` is refused as `command-root-constants-empty` before
    /// the host call.
    pub fn set_graphics_root_32bit_constants(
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
            self.list.SetGraphicsRoot32BitConstants(
                root_parameter,
                values.len() as u32,
                values.as_ptr().cast(),
                offset,
            )
        };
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

    /// Binds the shader resource view at `address` to graphics root parameter
    /// `root_parameter`.
    ///
    /// A zero address is refused as `command-root-view-null` before the host
    /// call.
    pub fn set_graphics_root_shader_resource_view(
        &self,
        root_parameter: u32,
        address: D3D12_GPU_VIRTUAL_ADDRESS,
    ) -> Result<()> {
        check_root_view(address)?;
        // SAFETY: `self.list` is a live command list; the address is a plain
        // value the list records.
        unsafe { self.list.SetGraphicsRootShaderResourceView(root_parameter, address) };
        Ok(())
    }

    /// Binds the unordered access view at `address` to graphics root
    /// parameter `root_parameter`.
    ///
    /// A zero address is refused as `command-root-view-null` before the host
    /// call.
    pub fn set_graphics_root_unordered_access_view(
        &self,
        root_parameter: u32,
        address: D3D12_GPU_VIRTUAL_ADDRESS,
    ) -> Result<()> {
        check_root_view(address)?;
        // SAFETY: `self.list` is a live command list; the address is a plain
        // value the list records.
        unsafe { self.list.SetGraphicsRootUnorderedAccessView(root_parameter, address) };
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

    /// Binds `views` as the vertex buffers from slot `start`, in the order given.
    ///
    /// D3D12 binds slots `start..start + views.len()`, which must stay within
    /// the 32 slots, `D3D12_IA_VERTEX_INPUT_RESOURCE_SLOT_COUNT`; past that is
    /// `command-vertex-buffers-excess`. An empty slice is refused as
    /// `command-vertex-buffers-empty`: `IASetVertexBuffers` with
    /// `NumViews = 0` is a no-op, not a clear. A view with a null address
    /// unbinds its slot and a zero stride is valid; a bound view with no size
    /// is `command-vertex-buffer-size-zero` and a stride over 2048 is
    /// `command-vertex-buffer-stride-excess`.
    pub fn ia_set_vertex_buffers(
        &self,
        start: u32,
        views: &[D3D12_VERTEX_BUFFER_VIEW],
    ) -> Result<()> {
        check_vertex_buffers(start, views)?;
        // SAFETY: `self.list` is a live command list and `views` is a slice
        // that lives for this call; the list copies the views before
        // returning.
        unsafe { self.list.IASetVertexBuffers(start, Some(views)) };
        Ok(())
    }

    /// Binds `view` as the index buffer.
    ///
    /// A view with no GPU address is refused as
    /// `command-index-buffer-location-null`, an empty one as
    /// `command-index-buffer-size-zero`, a format other than `R16_UINT` or
    /// `R32_UINT` as `command-index-format-unknown`, and a size or address not
    /// a whole number of indices as `command-index-buffer-size-misaligned` or
    /// `command-index-buffer-location-misaligned`.
    pub fn ia_set_index_buffer(&self, view: &D3D12_INDEX_BUFFER_VIEW) -> Result<()> {
        check_index_buffer(view)?;
        // SAFETY: `self.list` is a live command list and `view` is a struct
        // that lives for this call; the list copies it before returning.
        unsafe { self.list.IASetIndexBuffer(Some(std::ptr::from_ref(view))) };
        Ok(())
    }

    /// Unbinds the index buffer (`IASetIndexBuffer(NULL)`, legal in D3D12):
    /// the engine's explicit "no index buffer" state.
    pub fn ia_clear_index_buffer(&self) {
        // SAFETY: `self.list` is a live command list; a null view unbinds.
        unsafe { self.list.IASetIndexBuffer(None) };
    }

    /// Records one indexed instanced draw over `start_index` and
    /// `base_vertex`.
    #[allow(clippy::too_many_arguments)]
    pub fn draw_indexed_instanced(
        &self,
        index_count: u32,
        instance_count: u32,
        start_index: u32,
        base_vertex: i32,
        start_instance: u32,
    ) {
        // SAFETY: `self.list` is a live command list; the counts are plain
        // values the list records.
        unsafe {
            self.list.DrawIndexedInstanced(
                index_count,
                instance_count,
                start_index,
                base_vertex,
                start_instance,
            )
        };
    }

    /// Records one non-indexed instanced draw over `start_vertex`.
    #[allow(clippy::too_many_arguments)]
    pub fn draw_instanced(
        &self,
        vertex_count: u32,
        instance_count: u32,
        start_vertex: u32,
        start_instance: u32,
    ) {
        // SAFETY: `self.list` is a live command list; the counts are plain
        // values the list records.
        unsafe {
            self.list.DrawInstanced(vertex_count, instance_count, start_vertex, start_instance)
        };
    }

    /// Records one compute dispatch with `x`×`y`×`z` thread groups.
    pub fn dispatch(&self, x: u32, y: u32, z: u32) {
        // SAFETY: `self.list` is a live command list; the group counts are
        // plain values the list records.
        unsafe { self.list.Dispatch(x, y, z) };
    }

    /// Sets the render targets to `rtvs`, and the depth-stencil view to
    /// `depth` when there is one.
    ///
    /// An empty `rtvs` without a depth view is refused as
    /// `command-render-targets-empty` before the host call: D3D12 treats it as
    /// no target at all, which is an error at execute, and nothing was asked
    /// to be cleared here. With a depth view the call binds no colour target
    /// and that depth view, which D3D12 records as such. More than the eight
    /// targets a blend state covers is refused as
    /// `command-render-targets-excess`, a colour handle with no descriptor as
    /// `command-render-target-null` and a depth handle with no descriptor as
    /// `command-depth-stencil-null`. `rt_single` declares that one handle
    /// addresses the whole target range of consecutive descriptors; it is the
    /// caller's fact and is passed through.
    pub fn om_set_render_targets(
        &self,
        rtvs: &[D3D12_CPU_DESCRIPTOR_HANDLE],
        depth: Option<D3D12_CPU_DESCRIPTOR_HANDLE>,
        rt_single: bool,
    ) -> Result<()> {
        check_render_targets(rtvs, depth)?;
        let count = rtvs.len() as u32;
        let views = if rtvs.is_empty() {
            None
        } else {
            Some(rtvs.as_ptr())
        };
        let depth_ptr = depth.as_ref().map(std::ptr::from_ref);
        // SAFETY: `self.list` is a live command list; `views` points into the
        // caller's slice of `count` handles and `depth_ptr` into the caller's
        // optional handle, both of which live for this call, and the list
        // copies what it keeps before returning.
        unsafe { self.list.OMSetRenderTargets(count, views, rt_single, depth_ptr) };
        Ok(())
    }

    /// Records `barriers` in order.
    ///
    /// An empty slice is a documented no-op: nothing is recorded, the host
    /// call is skipped and the answer is `Ok(())`, because a set of no barriers
    /// asks for nothing rather than for a clear or a flush.
    ///
    /// A barrier D3D12 would reject at execute is refused by name before the
    /// host call, never guessed from title data: a type that is none of
    /// transition, aliasing or UAV (`command-barrier-type-unknown`), flags
    /// naming both halves of a split barrier (`command-barrier-flags-conflict`),
    /// a transition with no resource (`command-barrier-resource-null`), a
    /// transition whose before and after states are the same
    /// (`command-barrier-same-state`) and an aliasing barrier with no
    /// destination (`command-barrier-alias-destination-null`). The rest of the
    /// states are the caller's fact and are passed through.
    pub fn resource_barrier(&self, barriers: &[D3D12_RESOURCE_BARRIER]) -> Result<()> {
        if barriers.is_empty() {
            return Ok(());
        }
        check_barriers(barriers)?;
        // SAFETY: `self.list` is a live command list and `barriers` is a slice
        // that lives for this call; each barrier names a resource the caller
        // holds, and the list copies the slice before returning.
        unsafe { self.list.ResourceBarrier(barriers) };
        Ok(())
    }

    /// Sets the input-assembler primitive topology.
    pub fn ia_set_primitive_topology(&self, topology: D3D12_PRIMITIVE_TOPOLOGY) {
        // SAFETY: `self.list` is a live command list; the topology is a plain
        // value the list records.
        unsafe { self.list.IASetPrimitiveTopology(topology) };
    }

    /// Sets the viewports from slot 0, in order.
    ///
    /// An empty slice is refused as `command-viewports-empty` before the host
    /// call: the host treats an empty viewport slice as none, and a viewport
    /// set with none is a plan fault, not a clear.
    pub fn rs_set_viewports(&self, viewports: &[D3D12_VIEWPORT]) -> Result<()> {
        check_viewports(viewports.len())?;
        // SAFETY: `self.list` is a live command list and `viewports` is a
        // slice that lives for this call; the list copies the viewports
        // before returning.
        unsafe { self.list.RSSetViewports(viewports) };
        Ok(())
    }

    /// Sets the scissor rects from slot 0, in order.
    ///
    /// An empty slice is refused as `command-scissors-empty` before the host
    /// call: the host treats an empty scissor slice as none, and a scissor set
    /// with none is a plan fault, not a clear.
    pub fn rs_set_scissor_rects(&self, rects: &[D3D12_RECT]) -> Result<()> {
        check_scissors(rects.len())?;
        // SAFETY: `self.list` is a live command list and `rects` is a slice
        // that lives for this call; the list copies the rects before
        // returning.
        unsafe { self.list.RSSetScissorRects(rects) };
        Ok(())
    }

    /// Sets the blend factor the blend state multiplies with.
    ///
    /// The factor is always the four host floats; the host takes it as a
    /// value, never as an optional one.
    pub fn om_set_blend_factor(&self, factor: &[f32; 4]) {
        // SAFETY: `self.list` is a live command list and `factor` is a
        // stack-or-caller array that lives for this call; the list copies the
        // four floats before returning.
        unsafe { self.list.OMSetBlendFactor(Some(factor)) };
    }

    /// Sets the stencil reference value.
    pub fn om_set_stencil_ref(&self, stencil_ref: u32) {
        // SAFETY: `self.list` is a live command list; the reference is a
        // plain value the list records.
        unsafe { self.list.OMSetStencilRef(stencil_ref) };
    }

    /// Clears `rtv` to `color`, limited to `rects` when it names any.
    ///
    /// An empty `rects` clears the whole view, which is what the host call
    /// means by no rects.
    pub fn clear_render_target_view(
        &self,
        rtv: D3D12_CPU_DESCRIPTOR_HANDLE,
        color: &[f32; 4],
        rects: &[D3D12_RECT],
    ) {
        let rects = if rects.is_empty() { None } else { Some(rects) };
        // SAFETY: `self.list` is a live command list; `color` is a caller
        // array and `rects` a caller slice, both of which live for this call,
        // and the list copies what it keeps before returning.
        unsafe { self.list.ClearRenderTargetView(rtv, color, rects) };
    }

    /// Clears the views `flags` names in `dsv` to `depth` and `stencil`,
    /// limited to `rects` when it names any.
    ///
    /// `flags` is the caller's fact: whether the clear covers depth, stencil
    /// or both comes from the object the clear was decided on, so it is
    /// passed through and never assumed here. An empty `rects` clears the
    /// whole view, which is what the host call means by no rects.
    pub fn clear_depth_stencil_view(
        &self,
        dsv: D3D12_CPU_DESCRIPTOR_HANDLE,
        flags: D3D12_CLEAR_FLAGS,
        depth: f32,
        stencil: u8,
        rects: &[D3D12_RECT],
    ) {
        let rects = if rects.is_empty() { None } else { Some(rects) };
        // SAFETY: `self.list` is a live command list; `rects` is a caller
        // slice that lives for this call, and the list copies what it keeps
        // before returning.
        unsafe { self.list.ClearDepthStencilView(dsv, flags, depth, stencil, rects) };
    }

    /// Ends the query at `index` in `heap`, so the GPU writes its result.
    pub fn end_query(
        &self,
        heap: &ID3D12QueryHeap,
        query_type: D3D12_QUERY_TYPE,
        index: u32,
    ) {
        // SAFETY: `self.list` is a live command list and `heap` is a live
        // query heap; the list holds a reference to it for the duration of
        // the call.
        unsafe { self.list.EndQuery(heap, query_type, index) };
    }

    /// Copies `count` query results from `heap` into `destination` at
    /// `destination_offset`.
    pub fn resolve_query_data(
        &self,
        heap: &ID3D12QueryHeap,
        query_type: D3D12_QUERY_TYPE,
        start_index: u32,
        count: u32,
        destination: &ID3D12Resource,
        destination_offset: u64,
    ) {
        // SAFETY: `self.list` is a live command list, `heap` is a live query
        // heap and `destination` is a live resource; the list holds
        // references to both for the duration of the call.
        unsafe {
            self.list.ResolveQueryData(
                heap,
                query_type,
                start_index,
                count,
                destination,
                destination_offset,
            )
        };
    }

    /// Records one indirect operation from `signature` over `arguments`.
    ///
    /// `count` is `Some((buffer, offset))` when the command count comes from a
    /// buffer, and `None` when `max_commands` is the count taken literally;
    /// the host call takes a null count buffer for the latter, and that null
    /// is the host's own "no count buffer", not a stand-in for one.
    pub fn execute_indirect(
        &self,
        signature: &ID3D12CommandSignature,
        max_commands: u32,
        arguments: &ID3D12Resource,
        arguments_offset: u64,
        count: Option<(&ID3D12Resource, u64)>,
    ) {
        let (count_buffer, count_offset) = match count {
            Some((buffer, offset)) => (Some(buffer), offset),
            None => (None, 0),
        };
        // SAFETY: `self.list` is a live command list; `signature`,
        // `arguments` and any `count_buffer` are live host objects that live
        // at least for this call, and the list holds references to what it
        // keeps before returning.
        unsafe {
            self.list.ExecuteIndirect(
                signature,
                max_commands,
                arguments,
                arguments_offset,
                count_buffer,
                count_offset,
            )
        };
    }
}
