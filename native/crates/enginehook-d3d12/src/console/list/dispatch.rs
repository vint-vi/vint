use super::*;

/// The untrusted-kind decision, plain so the tests can assert the stop in
/// process: inside the `extern "system"` slot the product gate's stop aborts at
/// the boundary.
pub(super) fn kind_refusal(this: This) -> i32 {
    fault(this);
    KIND_FAULTS.refuse(|| {
        format!(
            "slot={:#x} kind={:?} shape=kind-untrusted",
            console_slot::GET_TYPE,
            this_ref(this).map(|list| list.kind)
        )
    });
    -1
}

/// `Close`: the title's own close ([`ConsoleList::title_close`]).
///
/// On a frame list (desc flags 2) it is the real end of recording: the title
/// calls it once after the creation-time sync hints and never records into,
/// resets or re-closes that list afterwards (the recording contexts take pool
/// lists), so the native list is closed and sealed here. On a pool list at
/// creation it is the title's flag (the native list is born closed); after
/// `ResetX` it is the recording context's hand-off, the one native close of
/// that generation. A host close failure, or a second close in the same
/// generation, stops by name.
pub(super) extern "system" fn close(this: This) -> HRESULT {
    if this_ref(this).is_none() {
        return refuse_not_recording(this);
    }
    // SAFETY: a live console list box; the title closes a list on the thread
    // that created it, before handing the list to any other thread.
    let list = unsafe { &mut *this.cast::<ConsoleList>().cast_mut() };
    match list.title_close() {
        Ok(()) => S_OK,
        Err(error) => {
            let shape = match &error {
                Error::Unsupported { shape, .. } | Error::NullResource { shape, .. } => *shape,
                other => other.name(),
            };
            let detail = format!(
                "slot=0x48 shape=list-close:{shape} error=\"{error}\" pool={} generation={} since_reset: draws={} copy_regions={} copy_resources={}",
                list.pool,
                list.generation(),
                list.draws.load(std::sync::atomic::Ordering::Relaxed),
                list.copies[0].load(std::sync::atomic::Ordering::Relaxed),
                list.copies[1].load(std::sync::atomic::Ordering::Relaxed),
            );
            fault(this);
            RECORD_REFUSALS.refuse(|| detail);
            object::E_NOTIMPL
        }
    }
}

/// `Reset(allocator, pipeline)`: no known call site.
/// A pool list takes the documented desktop shape
/// (the same native reset as [`reset_x`]); a frame list is never reset by the
/// title, so a reset on it stops as `reset-frame-list`.
pub(super) extern "system" fn reset(this: This, allocator: This, pipeline: This) -> HRESULT {
    reset_body(this, allocator, pipeline)
}

/// [`reset`]'s body in safe-call form. A **pool list** (device slot `0x248`,
/// desc flags 6) is created closed with no allocator, and this call binds the
/// allocator the title passes (its own slot-`0x48` object) and opens the native
/// list. A frame list stops by name.
pub(super) fn reset_body(this: This, allocator: This, pipeline: This) -> HRESULT {
    let Some(list) = this_ref(this) else {
        return refuse_not_recording(this);
    };
    if !list.pool {
        return refuse(this, console_slot::RESET);
    }
    if allocator.is_null() {
        return pool_reset_refused(this, "pool-list-reset-allocator");
    }
    if !pipeline.is_null() {
        return pool_reset_refused(this, "pool-list-reset-pipeline");
    }
    // The title passes the console allocator its slot-`0x48` create published
    // and owns; the lease of a native allocator adds and releases no
    // reference. Any other object is named.
    let Some(console_allocator) = crate::console::allocator::console_allocator(allocator) else {
        return pool_reset_refused(this, "pool-list-reset-allocator");
    };
    let lease = match console_allocator.lease() {
        Ok(lease) => lease,
        Err(shape) => return pool_reset_refused(this, shape),
    };
    // SAFETY: `this_ref` proved a live console list box; the title records on
    // one thread per list (the recording context that took it from the pool),
    // so no other reference mutates it during the call.
    let list = unsafe { &mut *this.cast::<ConsoleList>().cast_mut() };
    let engine = lease.engine();
    if let Err(shape) = list.leave_held(|clock, value| engine.handed(clock, value)) {
        return pool_reset_refused(this, shape);
    }
    match list.reset_pool(&lease.native()) {
        Ok(()) => {
            list.hold_allocator(lease);
            list.bind_data_allocator(console_allocator);
            S_OK
        }
        Err(error) => {
            let shape = match &error {
                Error::Unsupported { shape, .. } | Error::NullResource { shape, .. } => *shape,
                other => other.name(),
            };
            // The list's state as the reset found it, before the fault.
            let detail = format!(
                "shape={shape} error=\"{error}\" allocator={allocator:p} pipeline={pipeline:p} \
                 kind={} faulted={} open={} native_closed={} sealed={} generation={}",
                list.kind,
                list.faulted(),
                list.recording_open(),
                list.native_closed(),
                list.sealed(),
                list.generation.load(Ordering::Relaxed),
            );
            fault(this);
            POOL_RESET_REFUSALS.refuse(|| detail);
            object::E_NOTIMPL
        }
    }
}

/// A pool-list reset the native path cannot honour: faults the list and stops
/// by name; the title would otherwise record into a closed host list.
fn pool_reset_refused(this: This, shape: &'static str) -> HRESULT {
    fault(this);
    POOL_RESET_REFUSALS.refuse(|| format!("shape={shape}"));
    object::E_NOTIMPL
}

/// `ResetX(allocator, initial_state, reserved)` (slot `0x458`): the engine's
/// per-use reopen of a pool list.
///
/// The allocator is the context's own, taken from the engine's allocator pool (48-byte
/// records) and reset by the engine itself through allocator slot `0x40` once its epoch
/// passed. The list goes back to the pool right after the submit thread's
/// `ExecuteCommandLists2X`. So the native answer is 1:1: `Reset(allocator, NULL)` on the
/// native list, or on another one while the timeline still holds the previous execution
/// ([`super::handed`]). D3D12 allows a list reset while its previous execution is in
/// flight; only the allocator must be idle, and that is the engine's own allocator
/// rotation, never a host wait. A frame list is never reset (`reset-frame-list`); a
/// nonzero `initial_state` or `reserved` stops by name.
pub(super) extern "system" fn reset_x(
    this: This,
    allocator: This,
    initial_state: This,
    reserved: usize,
) -> HRESULT {
    if reserved != 0 {
        return pool_reset_refused(this, "reset-x-reserved");
    }
    let Some(list) = this_ref(this) else {
        return refuse_not_recording(this);
    };
    if !list.pool {
        return refuse(this, console_slot::RESET_X);
    }
    reset_body(this, allocator, initial_state)
}

/// `CopyTextureRegion(...)`: refused `copy-texture-unported` until the texture
/// seam supplies the footprint and box it decodes once.
pub(super) extern "system" fn copy_texture_region(
    this: This,
    _dst: This,
    _dst_subresource: u32,
    _dst_x: u32,
    _dst_y: u32,
    _dst_z: u32,
    _src: This,
    _src_box: This,
) -> HRESULT {
    refuse(this, console_slot::COPY_TEXTURE_REGION)
}

/// `SetDescriptorHeaps(count, heaps)` (slot `0x100`).
pub(super) extern "system" fn set_descriptor_heaps(
    this: This,
    count: u32,
    heaps: *const *mut std::ffi::c_void,
) -> HRESULT {
    let Ok(native) = recording_state_any(this) else {
        return E_INVALIDARG;
    };
    let (Some(identity), Some((sampler_range, _))) = (
        crate::descriptor::identity::get(),
        crate::descriptor::heaps::visible_sampler(),
    ) else {
        return refuse_shape(this, console_slot::SET_DESCRIPTOR_HEAPS, "descriptor-heaps-missing");
    };
    // The title names the console heaps it was handed (`console_heap`), not
    // native heaps: each is recognised by its table and matched by the GPU
    // start it answers (the identity heap's, the visible sampler heap's).
    let ours = [identity.gpu_start(), sampler_range.gpu_start.unwrap_or(0)];
    // SAFETY: the host call names `count` heap pointers at `heaps` (bounded:
    // D3D12 binds at most one heap per shader-visible type).
    let named: &[*mut std::ffi::c_void] =
        if heaps.is_null() || count > 2 { &[] } else { unsafe { std::slice::from_raw_parts(heaps, count as usize) } };
    let start = |i: usize| {
        named.get(i).and_then(|&heap| crate::descriptor::console_heap::from_title(heap.cast()).map(|h| h.gpu()))
    };
    let starts = [start(0), start(1)];
    let matches = count == 2
        && starts.iter().all(|s| s.is_some_and(|g| g != 0 && ours.contains(&g)))
        && starts[0] != starts[1];
    if !matches {
        let shape = format!(
            "descriptor-heaps-foreign count={count} named={named:?} gpu_starts={starts:x?} ours={ours:x?}"
        );
        return refuse_shape(this, console_slot::SET_DESCRIPTOR_HEAPS, &shape);
    }
    // The list's reset bound these two heaps on this recording already
    // (`ConsoleList::reset_pool`), and nothing unbound them since
    // (`heaps_bound`): the host would record the same call twice.
    let list = this_ref(this);
    if list.is_some_and(|list| list.heaps_bound.load(Ordering::Relaxed)) {
        return S_OK;
    }
    if !crate::descriptor::heaps::bind_to(native.raw()) {
        return refuse_shape(this, console_slot::SET_DESCRIPTOR_HEAPS, "descriptor-heaps-missing");
    }
    if let Some(list) = list {
        list.heaps_bound.store(true, Ordering::Relaxed);
    }
    S_OK
}

/// List slot 0x4A0: refused `allocate-unported`.
pub(super) extern "system" fn allocate_unported(this: This, _size: u32, _flags: u32) -> HRESULT {
    refuse(this, console_slot::SLOT_4A0)
}

/// The `count` items at `items`, or an empty slice for a null pointer or a zero
/// count.
///
/// # Safety
/// `items` must name `count` readable items, as the host call's own contract
/// requires.
pub(super) unsafe fn items<'a, T>(items: *const T, count: u32) -> &'a [T] {
    if items.is_null() || count == 0 {
        return &[];
    }
    // SAFETY: the caller states `items` names `count` items.
    unsafe { std::slice::from_raw_parts(items, count as usize) }
}

/// `DrawInstanced(vertexCount, instanceCount, startVertex, startInstance)`.
pub(super) extern "system" fn draw_instanced(
    this: This,
    vertex_count: u32,
    instance_count: u32,
    start_vertex: u32,
    start_instance: u32,
) {
    #[cfg(feature = "shader-capture")]
    if super::captured::begin(this) {
        draw_instanced(this, vertex_count, instance_count, start_vertex, start_instance);
        let call = crate::measure::capture::bound::Call::Draw([vertex_count, instance_count, start_vertex, start_instance]);
        super::captured::end(this, false, Some(call));
        return;
    }
    if let Ok(list) = recording(this) {
        enginehook_telemetry::count_hot!(super::DRAWS);
        if !count_draw(this) {
            return;
        }
        #[cfg(feature = "diagnostics")]
        crate::present::probe::log_draw(vertex_count, instance_count);
        #[cfg(feature = "telemetry")]
        super::unset_args::check(this, false);
        #[cfg(feature = "diagnostics")]
        super::traced_work::check(this, false, "draw");
        super::pass_time::work(this, list.raw(), crate::measure::gpu_time::Work::Draw);
        // VINT, 2026-12-30. Restore the title table immediately after this draw.
        let _reflection = super::reflections::bind(this, list.raw());
        list.draw_instanced(vertex_count, instance_count, start_vertex, start_instance);
    }
}

/// `DrawIndexedInstanced(indexCount, instanceCount, startIndex, baseVertex,
/// startInstance)`.
pub(super) extern "system" fn draw_indexed_instanced(
    this: This,
    index_count: u32,
    instance_count: u32,
    start_index: u32,
    base_vertex: i32,
    start_instance: u32,
) {
    #[cfg(feature = "shader-capture")]
    if super::captured::begin(this) {
        draw_indexed_instanced(this, index_count, instance_count, start_index, base_vertex, start_instance);
        let words = [index_count, instance_count, start_index, base_vertex as u32, start_instance];
        super::captured::end(this, false, Some(crate::measure::capture::bound::Call::DrawIndexed(words)));
        return;
    }
    if let Ok(list) = recording(this) {
        enginehook_telemetry::count_hot!(super::DRAWS_INDEXED);
        if !count_draw(this) {
            return;
        }
        #[cfg(feature = "telemetry")]
        super::unset_args::check(this, false);
        #[cfg(feature = "diagnostics")]
        super::traced_work::check(this, false, "draw");
        super::pass_time::work(this, list.raw(), crate::measure::gpu_time::Work::Draw);
        // VINT, 2026-12-30. Restore the title table immediately after this draw.
        let _reflection = super::reflections::bind(this, list.raw());
        list.draw_indexed_instanced(
            index_count,
            instance_count,
            start_index,
            base_vertex,
            start_instance,
        );
    }
}

/// `IASetPrimitiveTopology(topology)`: the D3D values pass through, the
/// console's rectangle list is a triangle list
/// ([`crate::console::pipeline_stream::host_primitive_topology`]); another
/// console extension faults the list and stops by name.
pub(super) extern "system" fn ia_set_primitive_topology(this: This, topology: u32) {
    let Ok(list) = recording_state(this) else { return };
    match crate::console::pipeline_stream::host_primitive_topology(topology) {
        Ok(host) => {
            list.ia_set_primitive_topology(D3D_PRIMITIVE_TOPOLOGY(host));
            if let Some(bound) = bound(this) {
                bound.topology(D3D_PRIMITIVE_TOPOLOGY(host));
            }
        }
        Err(shape) => {
            refuse_shape(this, console_slot::IA_SET_PRIMITIVE_TOPOLOGY, &format!("{shape} topology={topology}"));
        }
    }
}

/// `RSSetViewports(count, viewports)`. The console passes the same
/// `D3D12_VIEWPORT` record the host takes.
pub(super) extern "system" fn rs_set_viewports(this: This, count: u32, viewports: *const D3D12_VIEWPORT) {
    let Ok(list) = recording_state(this) else {
        return;
    };
    // SAFETY: the host call names `count` viewports at `viewports`.
    let views = unsafe { items(viewports, count) };
    if let Some(bound) = bound(this) {
        bound.viewports(views);
    }
    report(this, list.rs_set_viewports(views));
}

/// `RSSetScissorRects(count, rects)`.
pub(super) extern "system" fn rs_set_scissor_rects(this: This, count: u32, rects: *const D3D12_RECT) {
    let Ok(list) = recording_state(this) else {
        return;
    };
    // SAFETY: the host call names `count` rects at `rects`.
    let views = unsafe { items(rects, count) };
    if let Some(bound) = bound(this) {
        bound.scissors(views);
    }
    report(this, list.rs_set_scissor_rects(views));
}

/// `OMSetBlendFactor(factor)`.
pub(super) extern "system" fn om_set_blend_factor(this: This, factor: *const [f32; 4]) -> HRESULT {
    let Ok(list) = recording_state(this) else {
        return E_INVALIDARG;
    };
    // SAFETY: the host call names one four-float factor.
    match unsafe { factor.as_ref() } {
        Some(factor) => {
            list.om_set_blend_factor(factor);
            if let Some(bound) = bound(this) {
                bound.blend(factor);
            }
            S_OK
        }
        None => refuse_shape(this, console_slot::OM_SET_BLEND_FACTOR, "console-blend-factor-null"),
    }
}

/// `OMSetStencilRef(stencilRef)`.
pub(super) extern "system" fn om_set_stencil_ref(this: This, stencil_ref: u32) -> HRESULT {
    let Ok(list) = recording_state(this) else {
        return E_INVALIDARG;
    };
    list.om_set_stencil_ref(stencil_ref);
    if let Some(bound) = bound(this) {
        bound.stencil(stencil_ref);
    }
    S_OK
}

/// `SetComputeRootDescriptorTable(root, handle)`.
///
/// The handle is the engine's own: its table CPU base plus the placed heap's
/// bias, which with the identity heap is the native GPU handle.
/// The host root signature
/// declares a title table parameter as one 32-bit constant at the same index
/// (`pipeline/make/derived_root.rs`): the translated stage indexes the heap
/// directly from the table's byte offset in its heap, so the bind writes that
/// word. The title's call names the parameter kind, so there is no lookup:
/// one range test, one subtraction, one host call and, once per list
/// generation, `SetDescriptorHeaps`. A title view table also
/// binds its handle to the signature's table of fixed CBV registers
/// (`pipeline/make/table_cbv_param.rs`): one
/// array read and one more host call. A handle outside both shader-visible
/// heaps is `descriptor-table-outside-heap`.
pub(super) extern "system" fn set_compute_root_descriptor_table(
    this: This,
    root: u32,
    handle: D3D12_GPU_DESCRIPTOR_HANDLE,
) -> HRESULT {
    enginehook_telemetry::sampled!(super::BINDS);
    let Ok(list) = recording_state_any(this) else {
        return E_INVALIDARG;
    };
    root_table(this, true, root, handle, list.raw(), console_slot::SET_COMPUTE_ROOT_DESCRIPTOR_TABLE)
}

/// `SetGraphicsRootDescriptorTable(root, handle)`: the compute form on the
/// graphics root parameter.
pub(super) extern "system" fn set_graphics_root_descriptor_table(
    this: This,
    root: u32,
    handle: D3D12_GPU_DESCRIPTOR_HANDLE,
) -> HRESULT {
    enginehook_telemetry::sampled!(super::BINDS);
    let Ok(list) = recording_state(this) else {
        return E_INVALIDARG;
    };
    root_table(this, false, root, handle, list.raw(), console_slot::SET_GRAPHICS_ROOT_DESCRIPTOR_TABLE)
}

/// The one body of both table binds, on the list `recording` proved: the
/// table word ([`crate::descriptor::heaps::table_word`]) with the list's two
/// heaps bound (a list opened before the heaps existed binds them here,
/// once), the word's host call and, for a promoted view table, the constant
/// views' table. One read of the list box and its carried state.
#[inline(always)]
fn root_table(
    this: This,
    compute: bool,
    root: u32,
    handle: D3D12_GPU_DESCRIPTOR_HANDLE,
    native: &windows::Win32::Graphics::Direct3D12::ID3D12GraphicsCommandList,
    slot: usize,
) -> HRESULT {
    let word = match crate::descriptor::heaps::table_word(handle.ptr) {
        Ok(word) => word,
        Err(shape) => return refuse_table(this, slot, shape),
    };
    let Some(list) = this_ref(this) else {
        return refuse_table(this, slot, "console-list");
    };
    if !heaps_once(list, native) {
        return refuse_table(this, slot, crate::descriptor::heaps::TABLE_OUTSIDE);
    }
    #[cfg(feature = "telemetry")]
    crate::descriptor::shared_census::bound(word, windows::core::Interface::as_raw(native) as usize);
    let bound = list.carry.get();
    let views = table_cbv_param(bound, compute, root);
    // The table the native list holds already, its word and its constant
    // views: D3D12 would change nothing.
    if bound.holds_word(compute, root, word) && views.is_none_or(|param| bound.holds_table(compute, param, handle.ptr)) {
        enginehook_telemetry::count_hot!(super::TABLE_REBINDS);
        return S_OK;
    }
    // SAFETY: a live, open host list; the value is copied into the list.
    unsafe {
        if compute {
            native.SetComputeRoot32BitConstant(root, word, 0);
        } else {
            native.SetGraphicsRoot32BitConstant(root, word, 0);
        }
    }
    bound.root_word(compute, root, word);
    #[cfg(feature = "telemetry")]
    crate::descriptor::fill::note_bound(compute, root, word);
    if let Some(param) = views {
        // SAFETY: as above; the bound signature declares the table at
        // `param`, and `handle` lies in the bound view heap (`table_word`).
        unsafe {
            if compute {
                native.SetComputeRootDescriptorTable(param, handle);
            } else {
                native.SetGraphicsRootDescriptorTable(param, handle);
            }
        }
        bound.root_table(compute, param, handle.ptr);
    }
    S_OK
}

/// The host parameter of title table `root`'s constant views in the bound
/// signature (`pipeline/make/table_cbv_param.rs`): one array read.
#[inline]
fn table_cbv_param(bound: &super::carry::Bound, compute: bool, root: u32) -> Option<u32> {
    bound.signature(compute)?.table_cbv_param(root)
}

/// `SetComputeRoot32BitConstants(root, count, values, offset)`.
pub(super) extern "system" fn set_compute_root_32bit_constants(
    this: This,
    root: u32,
    count: u32,
    values: *const u32,
    offset: u32,
) -> HRESULT {
    enginehook_telemetry::sampled!(super::BINDS);
    let Ok(list) = recording_state_any(this) else {
        return E_INVALIDARG;
    };
    // SAFETY: the host call names `count` words at `values`.
    let values = unsafe { items(values, count) };
    if let Some(bound) = bound(this) {
        bound.root_constants(true, root, offset, values);
    }
    report(
        this,
        list.set_compute_root_32bit_constants(root, values, offset),
    )
}

/// `SetGraphicsRoot32BitConstants(root, count, values, offset)`.
pub(super) extern "system" fn set_graphics_root_32bit_constants(
    this: This,
    root: u32,
    count: u32,
    values: *const u32,
    offset: u32,
) -> HRESULT {
    enginehook_telemetry::sampled!(super::BINDS);
    let Ok(list) = recording_state(this) else {
        return E_INVALIDARG;
    };
    // SAFETY: the host call names `count` words at `values`.
    let values = unsafe { items(values, count) };
    if let Some(bound) = bound(this) {
        bound.root_constants(false, root, offset, values);
    }
    report(
        this,
        list.set_graphics_root_32bit_constants(root, values, offset),
    )
}

/// `SetComputeRootShaderResourceView(root, address)`.
pub(super) extern "system" fn set_compute_root_shader_resource_view(
    this: This,
    root: u32,
    address: D3D12_GPU_VIRTUAL_ADDRESS,
) -> HRESULT {
    enginehook_telemetry::sampled!(super::BINDS);
    let Ok(list) = recording_state_any(this) else {
        return E_INVALIDARG;
    };
    if let Some(stop) = arena_cpu(this, console_slot::SET_COMPUTE_ROOT_SHADER_RESOURCE_VIEW, address) {
        return stop;
    }
    if let Some(bound) = bound(this) {
        bound.root_view(true, root, address, false);
    }
    report(
        this,
        list.set_compute_root_shader_resource_view(root, address),
    )
}

/// `SetGraphicsRootShaderResourceView(root, address)`.
pub(super) extern "system" fn set_graphics_root_shader_resource_view(
    this: This,
    root: u32,
    address: D3D12_GPU_VIRTUAL_ADDRESS,
) -> HRESULT {
    enginehook_telemetry::sampled!(super::BINDS);
    let Ok(list) = recording_state(this) else {
        return E_INVALIDARG;
    };
    if let Some(stop) = arena_cpu(this, console_slot::SET_GRAPHICS_ROOT_SHADER_RESOURCE_VIEW, address) {
        return stop;
    }
    if let Some(bound) = bound(this) {
        bound.root_view(false, root, address, false);
    }
    report(
        this,
        list.set_graphics_root_shader_resource_view(root, address),
    )
}

/// `SetComputeRootUnorderedAccessView(root, address)` (`+0x168`): refused
/// `root-uav-count-unported`. The engine has no root UAV producer, so a layout
/// with a count above 0 has no address to bind.
pub(super) extern "system" fn set_compute_root_unordered_access_view(
    this: This,
    root: u32,
    address: D3D12_GPU_VIRTUAL_ADDRESS,
) -> HRESULT {
    refuse_with(
        this,
        console_slot::SET_COMPUTE_ROOT_UNORDERED_ACCESS_VIEW,
        &root_uav_fields(root, address),
    )
}

/// `SetGraphicsRootUnorderedAccessView(root, address)` (`+0x170`): refused
/// like [`set_compute_root_unordered_access_view`]; the graphics update passes
/// `[ctx+0xDA80+8k]`, never written either.
pub(super) extern "system" fn set_graphics_root_unordered_access_view(
    this: This,
    root: u32,
    address: D3D12_GPU_VIRTUAL_ADDRESS,
) -> HRESULT {
    refuse_with(
        this,
        console_slot::SET_GRAPHICS_ROOT_UNORDERED_ACCESS_VIEW,
        &root_uav_fields(root, address),
    )
}

/// The fields a root UAV stop names.
pub(super) fn root_uav_fields(root: u32, address: u64) -> String {
    format!("root={root} address={address:#x} producer=none")
}

/// `IASetIndexBuffer(view)`. A null view is the engine's explicit unbind: the
/// draw flush sends it when bit 24 of its dirty mask (`rdx`; the IA reset sets
/// it via byte `ctx+0x12523` bit 0) is set and the bound record `ctx+0x12638`
/// is 0, which the IA reset paths write (vertex buffers zeroed, dirty bit
/// set). Native `IASetIndexBuffer(NULL)`, counted (`index-buffer-unbind`). A
/// view the host check refuses stops with its fields.
pub(super) extern "system" fn ia_set_index_buffer(
    this: This,
    view: *const D3D12_INDEX_BUFFER_VIEW,
) -> HRESULT {
    enginehook_telemetry::sampled!(super::BINDS);
    let Ok(list) = recording_state(this) else {
        return E_INVALIDARG;
    };
    // SAFETY: the host call names one view or null.
    let Some(view) = (unsafe { view.as_ref() }) else {
        INDEX_UNBINDS.observe(|| "view=null".to_string());
        list.ia_clear_index_buffer();
        if let Some(bound) = bound(this) {
            bound.index(None);
        }
        return S_OK;
    };
    if let Some(stop) = arena_cpu(this, console_slot::IA_SET_INDEX_BUFFER, view.BufferLocation) {
        return stop;
    }
    match list.ia_set_index_buffer(view) {
        Ok(()) => {
            if let Some(bound) = bound(this) {
                bound.index(Some(view));
            }
            S_OK
        }
        Err(error) => {
            let shape = match &error {
                Error::Unsupported { shape, .. } | Error::NullResource { shape, .. } => *shape,
                other => other.name(),
            };
            refuse_shape(
                this,
                console_slot::IA_SET_INDEX_BUFFER,
                &format!(
                    "{shape} location={:#x} size={:#x} format={}",
                    view.BufferLocation, view.SizeInBytes, view.Format.0
                ),
            )
        }
    }
}

/// `IASetVertexBuffers(start, count, views)`.
pub(super) extern "system" fn ia_set_vertex_buffers(
    this: This,
    start: u32,
    count: u32,
    views: *const D3D12_VERTEX_BUFFER_VIEW,
) -> HRESULT {
    enginehook_telemetry::sampled!(super::BINDS);
    let Ok(list) = recording_state(this) else {
        return E_INVALIDARG;
    };
    // SAFETY: the host call names `count` views at `views`.
    let views = unsafe { items(views, count) };
    if let Some(stop) = arena_cpu_vertex(this, views) {
        return stop;
    }
    if let Some(bound) = bound(this) {
        bound.vertex(start, views);
    }
    report(this, list.ia_set_vertex_buffers(start, views))
}

/// `CopyMemoryToMemoryX(destination, source, bytes, flags)`: refused
/// `copy-memory-unported`, with every argument in the stop. The one caller is
/// the readback recorder, and every one of its six callers records a **texture
/// readback item**. Unreachable natively: the recorder copies only when
/// `+0x50` is set, and the one store of it sits in the page-pool arm. The stop
/// stays as a tripwire.
pub(super) extern "system" fn copy_memory_to_memory_x(
    this: This,
    destination: u64,
    source: u64,
    bytes: u64,
    flags: u32,
) -> HRESULT {
    refuse_with(
        this,
        console_slot::COPY_MEMORY_TO_MEMORY_X,
        &copy_memory_fields(destination, source, bytes, flags),
    )
}

/// The fields a `CopyMemoryToMemoryX` stop names.
pub(super) fn copy_memory_fields(destination: u64, source: u64, bytes: u64, flags: u32) -> String {
    format!("destination={destination:#x} source={source:#x} bytes={bytes:#x} flags={flags:#x} caller=texture-readback-item")
}

/// `RSSetShadingRateX(settings)` at `+0x400`: ignored, `S_OK`, with a warning
/// ([`SHADING_IGNORED`]). Desktop has no pixel-center-offset call; full-rate
/// shading is the image without it.
pub(super) extern "system" fn unnamed_400(this: This, settings: *const u64) -> HRESULT {
    shading_ignored(this, console_slot::UNNAMED_400, settings as usize)
}

/// `RSSetShadingRateImage(image)` at `+0x3f8`, reached only when the
/// renderer's VRS image is set: ignored like [`unnamed_400`].
pub(super) extern "system" fn rs_set_shading_rate_image(this: This, image: *const std::ffi::c_void) -> HRESULT {
    shading_ignored(this, console_slot::RS_SET_SHADING_RATE_IMAGE, image as usize)
}

/// The one answer of both ignored shading-rate forms.
pub(super) fn shading_ignored(this: This, offset: usize, argument: usize) -> HRESULT {
    if this_ref(this).is_none() {
        return E_INVALIDARG;
    }
    SHADING_IGNORED.ignore(|| format!("slot={offset:#x} argument={argument:#x}"));
    S_OK
}

/// `SyncTopOfPipeX(flags, control, address, size)`: see [`sync_hint`].
pub(super) extern "system" fn sync_top_of_pipe_x(
    this: This,
    flags: u32,
    control: u32,
    _address: u64,
    _size: u64,
) -> HRESULT {
    sync_hint(this, console_slot::SYNC_TOP_OF_PIPE_X, flags, control)
}

/// `SyncBottomOfPipeX(flags, control, address, size)`: see [`sync_hint`].
pub(super) extern "system" fn sync_bottom_of_pipe_x(
    this: This,
    flags: u32,
    control: u32,
    _address: u64,
    _size: u64,
) -> HRESULT {
    sync_hint(this, console_slot::SYNC_BOTTOM_OF_PIPE_X, flags, control)
}

/// The one decision behind both Xbox sync hints ([`sync::decide`]):
/// - **Frame list** (desc flags 2, `pool == false`). The list records nothing afterwards:
///   `S_OK`, counted as `sync-xbox-noop`.
/// - **Pool list** (a recording list): the one mid-frame site in an engine function (top
///   of pipe, flags `0xC280` = GL2 write-back + GL2, GL1 and scalar-cache invalidate,
///   control `0x20000` = GCR reverse order), once per context after the UI texture class
///   creates a texture. Cache maintenance with no execution bit: the driver owns the
///   caches on PC and the texture's content arrives through its own fenced path, so
///   `S_OK`, counted as `sync-cache-maintenance`. Any other bit, a control beyond the GCR
///   order, or bottom of pipe stops by name with the fields.
/// The title does not test the HRESULT.
pub(super) fn sync_hint(this: This, offset: usize, flags: u32, control: u32) -> HRESULT {
    let Some(list) = this_ref(this) else {
        return E_INVALIDARG;
    };
    match sync::decide(list.pool, offset, flags, control) {
        Ok(sync::SyncAnswer::SealedListNoop) => {
            SYNC_NOOPS.observe(|| format!("slot={offset:#x} flags={flags:#x} control={control:#x}"));
            S_OK
        }
        Ok(sync::SyncAnswer::CacheMaintenance) => {
            SYNC_CACHE_MAINTENANCE.observe(|| format!("slot={offset:#x} flags={flags:#x} control={control:#x}"));
            S_OK
        }
        Err(shape) => {
            let kind = list.kind;
            refuse_shape(
                this,
                offset,
                &format!("{shape} flags={flags:#x} control={control:#x} kind={kind:?} pool=true"),
            )
        }
    }
}

/// Reports a recording call: `S_OK` when the host recorded it, or the named
/// refusal, which **faults** the list - a recording call the host rejected must
/// not leave the list able to record the draws that rely on it.
#[inline]
pub(super) fn report(this: This, result: Result<()>) -> HRESULT {
    match result {
        Ok(()) => S_OK,
        Err(error) => report_refused(this, &error),
    }
}

/// [`report`]'s refusal, out of the bind slots' hot code.
#[cold]
#[inline(never)]
fn report_refused(this: This, error: &Error) -> HRESULT {
    tracing::error!(error = %error, "console list recording refused");
    let shape = match error {
        Error::Unsupported { shape, .. } | Error::NullResource { shape, .. } => *shape,
        other => other.name(),
    };
    RECORD_REFUSALS.refuse(|| format!("shape={shape}"));
    fault(this);
    E_INVALIDARG
}

#[cfg(test)]
#[path = "tests_bench_binds.rs"]
mod tests_bench_binds;
