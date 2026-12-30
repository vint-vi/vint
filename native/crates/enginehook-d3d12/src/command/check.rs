use super::*;

/// The most descriptor heaps D3D12 binds at once: one CBV/SRV/UAV heap and
/// one sampler heap.
pub(super) const MAX_DESCRIPTOR_HEAPS: usize = 2;

/// The most render targets `OMSetRenderTargets` covers:
/// `D3D12_SIMULTANEOUS_RENDER_TARGET_COUNT`.
pub(super) const MAX_RENDER_TARGETS: usize = 8;

/// The vertex-buffer slots: `D3D12_IA_VERTEX_INPUT_RESOURCE_SLOT_COUNT`.
pub(super) const MAX_VERTEX_BUFFER_SLOTS: usize = 32;

/// Refuses a descriptor heap set with no heap or more heaps than D3D12 binds.
pub(super) fn check_descriptor_heaps(len: usize) -> Result<()> {
    if len == 0 {
        return Err(refusal("command-descriptor-heaps-empty"));
    }
    if len > MAX_DESCRIPTOR_HEAPS {
        return Err(refusal("command-descriptor-heaps-excess"));
    }
    Ok(())
}

/// Refuses a descriptor heap wrapper with no host heap behind it.
pub(super) fn check_descriptor_heap_handles(heaps: &[&DescriptorHeap]) -> Result<()> {
    if heaps.iter().any(|heap| heap.heap().as_raw().is_null()) {
        return Err(refusal("command-descriptor-heap-null"));
    }
    Ok(())
}

/// Refuses a constant buffer view bound directly at address zero.
pub(super) fn check_root_cbv(address: D3D12_GPU_VIRTUAL_ADDRESS) -> Result<()> {
    if address == 0 {
        return Err(refusal("command-root-cbv-null"));
    }
    Ok(())
}

/// Refuses a shader resource or unordered access view bound directly at
/// address zero.
pub(super) fn check_root_view(address: D3D12_GPU_VIRTUAL_ADDRESS) -> Result<()> {
    if address == 0 {
        return Err(refusal("command-root-view-null"));
    }
    Ok(())
}

/// Refuses a root 32-bit constant write of no words.
pub(super) fn check_root_constants(len: usize) -> Result<()> {
    if len == 0 {
        return Err(refusal("command-root-constants-empty"));
    }
    Ok(())
}

/// Refuses a render-target set that names no target at all, more targets than
/// a blend state covers, or a handle with no descriptor behind it.
pub(super) fn check_render_targets(
    rtvs: &[D3D12_CPU_DESCRIPTOR_HANDLE],
    depth: Option<D3D12_CPU_DESCRIPTOR_HANDLE>,
) -> Result<()> {
    if rtvs.is_empty() && depth.is_none() {
        return Err(refusal("command-render-targets-empty"));
    }
    if rtvs.len() > MAX_RENDER_TARGETS {
        return Err(refusal("command-render-targets-excess"));
    }
    if rtvs.iter().any(|rtv| rtv.ptr == 0) {
        return Err(refusal("command-render-target-null"));
    }
    if depth.is_some_and(|depth| depth.ptr == 0) {
        return Err(refusal("command-depth-stencil-null"));
    }
    Ok(())
}

/// The largest vertex stride D3D12 accepts:
/// `D3D12_REQ_MULTI_ELEMENT_STRUCTURE_SIZE_IN_BYTES`.
pub(super) const MAX_VERTEX_STRIDE: u32 = 2048;

/// Refuses a vertex-buffer set D3D12 would reject: no view (which is a no-op,
/// not a clear), a range past the slot count (`start + views`), or a bound
/// view with no size or a stride over the D3D12 limit.
///
/// D3D12 rules, per `ID3D12GraphicsCommandList::IASetVertexBuffers` and
/// `D3D12_VERTEX_BUFFER_VIEW`: a null `BufferLocation` is the documented way to
/// unbind a slot (size and stride are then ignored), and `StrideInBytes == 0`
/// is valid (the input layout may not read per-vertex data). `StartSlot +
/// NumViews` must not exceed the 32 input slots, and a bound view's stride is
/// at most 2048 bytes.
pub(super) fn check_vertex_buffers(start: u32, views: &[D3D12_VERTEX_BUFFER_VIEW]) -> Result<()> {
    if views.is_empty() {
        return Err(refusal("command-vertex-buffers-empty"));
    }
    if u64::from(start) + views.len() as u64 > MAX_VERTEX_BUFFER_SLOTS as u64 {
        return Err(refusal("command-vertex-buffers-excess"));
    }
    for view in views {
        if view.BufferLocation == 0 {
            // Unbinds the slot: nothing else is read.
            continue;
        }
        if view.SizeInBytes == 0 {
            return Err(refusal("command-vertex-buffer-size-zero"));
        }
        if view.StrideInBytes > MAX_VERTEX_STRIDE {
            return Err(refusal("command-vertex-buffer-stride-excess"));
        }
    }
    Ok(())
}

/// Refuses an index buffer D3D12 would reject: no address, an empty buffer, a
/// format that is not a 16- or 32-bit index, or a size or address that is not a
/// whole number of indices.
pub(super) fn check_index_buffer(view: &D3D12_INDEX_BUFFER_VIEW) -> Result<()> {
    if view.BufferLocation == 0 {
        return Err(refusal("command-index-buffer-location-null"));
    }
    let index_size: u64 = if view.Format == DXGI_FORMAT_R16_UINT {
        2
    } else if view.Format == DXGI_FORMAT_R32_UINT {
        4
    } else {
        return Err(refusal("command-index-format-unknown"));
    };
    if view.SizeInBytes == 0 {
        return Err(refusal("command-index-buffer-size-zero"));
    }
    if u64::from(view.SizeInBytes) % index_size != 0 {
        return Err(refusal("command-index-buffer-size-misaligned"));
    }
    if view.BufferLocation % index_size != 0 {
        return Err(refusal("command-index-buffer-location-misaligned"));
    }
    Ok(())
}

/// Refuses a barrier list with an entry D3D12 would reject at execute.
pub(super) fn check_barriers(barriers: &[D3D12_RESOURCE_BARRIER]) -> Result<()> {
    for barrier in barriers {
        check_barrier(barrier)?;
    }
    Ok(())
}

/// Refuses one barrier D3D12 would reject: an unknown type, both halves of a
/// split barrier in one entry, a transition with no resource or with the same
/// state before and after, or an aliasing barrier with no destination.
pub(super) fn check_barrier(barrier: &D3D12_RESOURCE_BARRIER) -> Result<()> {
    let known = barrier.Type == D3D12_RESOURCE_BARRIER_TYPE_TRANSITION
        || barrier.Type == D3D12_RESOURCE_BARRIER_TYPE_ALIASING
        || barrier.Type == D3D12_RESOURCE_BARRIER_TYPE_UAV;
    if !known {
        return Err(refusal("command-barrier-type-unknown"));
    }
    check_barrier_flags(barrier.Flags)?;
    if barrier.Type == D3D12_RESOURCE_BARRIER_TYPE_TRANSITION {
        // SAFETY: `Type` names the transition member, which the caller filled;
        // the value is read, never dereferenced, so no host object is touched.
        let transition = unsafe { &*barrier.Anonymous.Transition };
        if transition.StateBefore == transition.StateAfter {
            return Err(refusal("command-barrier-same-state"));
        }
        if transition.pResource.is_none() {
            return Err(refusal("command-barrier-resource-null"));
        }
    } else if barrier.Type == D3D12_RESOURCE_BARRIER_TYPE_ALIASING {
        // SAFETY: `Type` names the aliasing member, which the caller filled;
        // `pResourceBefore` may be null by D3D12's own contract, so only the
        // destination is read as a value.
        let aliasing = unsafe { &*barrier.Anonymous.Aliasing };
        if aliasing.pResourceAfter.is_none() {
            return Err(refusal("command-barrier-alias-destination-null"));
        }
    }
    Ok(())
}

/// Refuses flags that name both halves of a split barrier, and flags D3D12
/// does not define.
fn check_barrier_flags(flags: D3D12_RESOURCE_BARRIER_FLAGS) -> Result<()> {
    let begin = flags.0 & D3D12_RESOURCE_BARRIER_FLAG_BEGIN_ONLY.0 != 0;
    let end = flags.0 & D3D12_RESOURCE_BARRIER_FLAG_END_ONLY.0 != 0;
    if begin && end {
        return Err(refusal("command-barrier-flags-conflict"));
    }
    let known = D3D12_RESOURCE_BARRIER_FLAG_BEGIN_ONLY.0 | D3D12_RESOURCE_BARRIER_FLAG_END_ONLY.0;
    if flags.0 & !known != 0 {
        return Err(refusal("command-barrier-flags-unknown"));
    }
    Ok(())
}

/// Refuses a viewport set with no viewport.
pub(super) fn check_viewports(len: usize) -> Result<()> {
    if len == 0 {
        return Err(refusal("command-viewports-empty"));
    }
    Ok(())
}

/// Refuses a scissor set with no rect.
pub(super) fn check_scissors(len: usize) -> Result<()> {
    if len == 0 {
        return Err(refusal("command-scissors-empty"));
    }
    Ok(())
}
