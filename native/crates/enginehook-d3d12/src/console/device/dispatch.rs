use super::*;
#[path = "arena_slot.rs"] mod arena_slot; use arena_slot::{create_placed_resource_x, create_placed_srv_x, create_placed_uav_x};
#[path = "declined_slot.rs"] mod declined_slot;
#[path = "sampler_slot.rs"] mod sampler_slot; use sampler_slot::create_sampler_x;
pub(super) use declined_slot::{create_cached_compute, create_cached_graphics, driver_hint};

/// Creates the one console device around `device`, the app's one native direct
/// queue, the one frame host's order and the engine queues' `clocks` (the
/// adapter's queue order makes them), with one reference.
///
/// The console queue box is made here and owned by this device; the device's
/// final release drops both. The caller (`create/device`) hands the returned
/// pointer to the title, which adds its own reference.
pub fn create(
    device: &ID3D12Device,
    direct: Arc<DirectQueue>,
    order: Arc<dyn FrameOrder>,
    clocks: Arc<EngineClocks>,
    memory: Arc<crate::resource::alloc::Allocator>,
) -> *mut ConsoleDevice {
    let queue: *mut ConsoleQueue = console_queue::create(direct, order, Arc::clone(&clocks));
    let console = ConsoleDevice {
        object: Object::new(&TABLE),
        device: device.clone(),
        flag: 1,
        _flag_pad: [0; 7],
        queue: queue as usize,
        compute: Mutex::new(Vec::with_capacity(COMPUTE_QUEUES)),
        allocators: Arc::default(),
        natives: console_allocator::Natives::new(device, &clocks),
        clocks,
        memory,
    };
    let handle: This = object::boxed(console);
    object::add_ref(handle);
    handle.cast_mut().cast::<ConsoleDevice>()
}

/// The console table, built at compile time.
pub(super) const fn console_table() -> [*const (); DEVICE_SLOTS] {
    let mut table = object::missing_table::<{ object::console_slots::DEVICE }, DEVICE_SLOTS>();
    table[0] = query_interface as *const ();
    table[at(slot::QUEUE_CREATE)] = create_command_queue as *const ();
    table[at(slot::ALLOCATOR_CREATE)] = create_command_allocator as *const ();
    table[at(slot::LIST_CREATE_X)] = create_command_list_x as *const ();
    table[at(slot::RELEASE)] = release_device as *const ();
    table[at(slot::PIPELINE_GRAPHICS)] = create_graphics_pipeline as *const ();
    table[at(slot::PIPELINE_COMPUTE)] = create_compute_pipeline as *const ();
    table[at(slot::DESCRIPTOR_HEAP)] = create_descriptor_heap as *const ();
    table[at(slot::INCREMENT_SIZE)] = increment_size as *const ();
    table[at(slot::ROOT_SIGNATURE_CREATE)] = create_root_signature as *const ();
    table[at(slot::CONSTANT_BUFFER_VIEW)] = create_constant_buffer_view as *const ();
    table[at(slot::SHADER_RESOURCE_VIEW)] = create_shader_resource_view as *const ();
    table[at(slot::UNORDERED_ACCESS_VIEW)] = create_unordered_access_view as *const ();
    table[at(slot::RENDER_TARGET_VIEW)] = create_render_target_view as *const ();
    table[at(slot::DEPTH_STENCIL_VIEW)] = create_depth_stencil_view as *const ();
    table[at(slot::SAMPLER)] = create_sampler as *const ();
    table[at(slot::COPY_DESCRIPTORS)] = copy_descriptors as *const ();
    table[at(slot::COPY_DESCRIPTORS_SIMPLE)] = copy_descriptors_simple as *const ();
    table[at(slot::RESOURCE_ALLOCATION_INFO)] = resource_allocation_info as *const ();
    table[at(slot::HEAP_PROPERTIES)] = heap_properties as *const ();
    table[at(slot::COMMITTED_RESOURCE)] = create_committed_resource as *const ();
    table[at(slot::HEAP)] = create_heap as *const ();
    table[at(slot::PLACED_RESOURCE)] = create_placed_resource as *const ();
    table[at(slot::FENCE_CREATE)] = create_fence as *const ();
    table[at(slot::QUERY_HEAP)] = create_query_heap as *const ();
    table[at(slot::SIGNATURE_CREATE)] = create_command_signature as *const ();
    table[at(slot::QUEUE_CREATE_X)] = create_command_queue_x as *const ();
    table[at(slot::DRIVER_HINT_X)] = driver_hint as *const ();
    table[at(slot::DERIVED_GRAPHICS)] = create_derived_graphics as *const ();
    table[at(slot::CACHED_GRAPHICS)] = create_cached_graphics as *const ();
    table[at(slot::COMPUTE_PIPELINE_X)] = create_compute_pipeline_x as *const ();
    table[at(slot::CACHED_COMPUTE)] = create_cached_compute as *const ();
    table[at(slot::PLACED_SRV_X)] = create_placed_srv_x as *const ();
    table[at(slot::PLACED_UAV_X)] = create_placed_uav_x as *const ();
    table[at(slot::FRAME_INTERVAL)] = frame_interval as *const ();
    table[at(slot::FRAME_EVENT_SCHEDULE)] = schedule_frame_event as *const ();
    table[at(slot::FRAME_EVENT_WAIT)] = wait_frame_event as *const ();
    table[at(slot::FRAME_STATISTICS)] = frame_statistics as *const ();
    table[at(slot::PIPELINE_STREAM)] = create_pipeline_stream as *const ();
    table[at(slot::COMMITTED_RESOURCE_X)] = create_committed_resource_x as *const ();
    table[at(slot::PLACED_RESOURCE_X)] = create_placed_resource_x as *const ();
    table[at(slot::DEVICE_LOST_REGISTER)] = device_lost_register as *const ();
    table[at(slot::SAMPLER_X)] = create_sampler_x as *const ();
    table[at(slot::REGISTRATION_X)] = registration_x as *const ();
    table[at(slot::STATE_OBJECT)] = create_state_object as *const ();
    table[at(slot::RESOURCE_LAYOUT_X)] = resource_layout_x as *const ();
    table[at(slot::CRASH_DUMP_WRITE)] = crash_dump_write as *const ();
    table[at(slot::DEVICE_SUSPEND)] = device_suspend as *const ();
    table
}

/// One slot call's register arguments, as the safe dispatch sees them. The
/// extern wrapper fills the fields it has; a stop slot ignores them.
#[derive(Clone, Copy, Default)]
pub struct SlotArgs {
    pub this: This,
    pub a: usize,
    pub b: usize,
    pub c: usize,
    pub d: usize,
}

/// The safe dispatch behind every generated stop wrapper. It is safe Rust so a
/// test can call it directly and catch the named stop, with no unwind across an
/// `extern "system"` boundary; the wrapper is the only FFI face. An anchored
/// offset stops by its own name, and an offset the note does not anchor is the
/// object base's `E_NOTIMPL`.
pub fn slot_body(offset: usize, _args: SlotArgs) -> HRESULT {
    if refusal_name(offset).is_some() {
        stop_slot(offset)
    } else {
        object::E_NOTIMPL
    }
}

/// The named stop for one device slot, generated per anchored offset.
macro_rules! stopped_slots {
    ($( $name:ident => $offset:expr ),+ $(,)?) => {
        $(
            extern "system" fn $name(
                _this: This,
                _a: usize,
                _b: usize,
                _c: usize,
                _d: usize,
            ) -> HRESULT {
                slot_body($offset, SlotArgs::default())
            }
        )+
    };
}

stopped_slots! {
    create_graphics_pipeline => slot::PIPELINE_GRAPHICS,
    create_compute_pipeline => slot::PIPELINE_COMPUTE,
    create_sampler => slot::SAMPLER,
    copy_descriptors => slot::COPY_DESCRIPTORS,
    create_heap => slot::HEAP,
    create_placed_resource => slot::PLACED_RESOURCE,
    create_committed_resource_x => slot::COMMITTED_RESOURCE_X,
    device_lost_register => slot::DEVICE_LOST_REGISTER,
    registration_x => slot::REGISTRATION_X,
    create_state_object => slot::STATE_OBJECT,
    resource_layout_x => slot::RESOURCE_LAYOUT_X,
    crash_dump_write => slot::CRASH_DUMP_WRITE,
    device_suspend => slot::DEVICE_SUSPEND,
}

pub(super) fn refusal_name(offset: usize) -> Option<&'static str> {
    Some(match offset {
        // No call site: `IID_ID3D12PipelineState` is loaded only at the
        // 0x1B8/0x1C8/0x1F0/0x218/0x2B0 calls.
        slot::PIPELINE_GRAPHICS | slot::PIPELINE_COMPUTE => "pipeline-unported",
        slot::ROOT_SIGNATURE_CREATE => "root-signature-unported",
        slot::DERIVED_GRAPHICS => "derived-base-unported",
        slot::COMPUTE_PIPELINE_X => "compute-pipeline-unported",
        slot::PIPELINE_STREAM => "pipeline-stream-adapter-unported",
        // A view by GPU address outside the R3..R5 arena: a native texture
        // has none. Every slot-0x230 site is rerouted to 0x90 or is an
        // arena node: a tripwire.
        slot::PLACED_SRV_X => "texture-view-by-address",
        // No call site in the image: the title's
        // samplers are slot `0x1E8` and its copies `0xC0`.
        slot::SAMPLER | slot::COPY_DESCRIPTORS => "descriptor-write-unported",
        // A buffer UAV by address: only a node inside the R3..R5 arena has a
        // native buffer (`descriptor/node_uav.rs`).
        slot::PLACED_UAV_X => "buffer-uav-by-address",
        // 0xE0/0xE8: no call site (the image holds no `IID_ID3D12Heap`). 0x3F8: the
        // one call is inside the texture create the `create/texture` seam replaces at
        // its entry, so it is a tripwire.
        slot::HEAP
        | slot::PLACED_RESOURCE
        | slot::COMMITTED_RESOURCE_X
        | slot::PLACED_RESOURCE_X => "resource-unported",
        slot::DEVICE_LOST_REGISTER | slot::CRASH_DUMP_WRITE | slot::DEVICE_SUSPEND => "device-lost",
        slot::REGISTRATION_X => "page-pool-registration",
        slot::STATE_OBJECT => "state-object-unported",
        slot::RESOURCE_LAYOUT_X => "resource-layout-unported",
        slot::FRAME_INTERVAL => "frame-interval-unported",
        _ => return None,
    })
}

// --- the slots -------------------------------------------------------------

/// `IUnknown::QueryInterface`: serves the console device and `IUnknown`.
///
/// The slot is installed and counted like every other installed slot: a served
/// IID is one applied request, a foreign one a refused request. The answer
/// itself is the object base's: `IDXGIDevice` is the documented expected
/// decline (`object::EXPECTED_DECLINES`, the title's display-mode probe); any
/// other foreign IID stops by name (`object-interface-unported`).
extern "system" fn query_interface(this: This, iid: *const Iid, out: *mut This) -> HRESULT {
    let served = object::is(iid, &DEVICE_IIDS);
    if served {
        count_applied();
    } else {
        count_refused();
    }
    object::query(this, iid, served.then_some(this), out)
}

/// `IUnknown::Release`: the boxed release, counted before the final `1 -> 0`
/// so the slot has one outcome even when it frees the box.
pub(super) extern "system" fn release_device(this: This) -> u32 {
    count_applied();
    object::release_boxed::<ConsoleDevice>(this)
}

/// `CreateCommandQueue(desc, iid, out)`: answers the one console queue over the
/// app's one native direct queue.
///
/// The kind and every documented descriptor field are read and checked; an
/// undocumented value stops by name. The four console queues at slot `0x180`
/// are separate async compute queues with their own handler
/// ([`create_command_queue_x`]); this slot never creates a second direct queue.
pub(super) extern "system" fn create_command_queue(
    this: This,
    desc: *const D3D12_COMMAND_QUEUE_DESC,
    iid: *const Iid,
    out: *mut This,
) -> HRESULT {
    let Some(desc) = (unsafe { desc.as_ref() }) else {
        count_refused();
        stop("queue-desc");
    };
    if let Err(error) = queue_shape(desc) {
        count_refused();
        stop_error(&error, &[("this", ptr(this)), ("iid", ptr(iid))]);
    }
    if !object::is(iid, &console_queue::QUEUE_IIDS) {
        count_refused();
        stop("queue-iid");
    }
    let Some(device) = this_ref(this) else {
        count_refused();
        stop("console-device");
    };
    let answer = object::answer(iid, Some(device.queue_object()), out);
    if answer != object::S_OK {
        count_refused();
        stop("queue-answer");
    }
    count_applied();
    answer
}

/// `CreateCommandQueueX(desc, iid, out)`: answers one real native async compute
/// queue per measured descriptor.
///
/// `Type=2` is `D3D12_COMMAND_LIST_TYPE_COMPUTE` — and IID `ID3D12CommandQueue`
/// (the same interface the direct queue serves). Each call creates one native
/// COMPUTE queue; the pipe/queue selector is the engine's console fact and maps
/// one-to-one to a host queue, never to a second direct queue. The console
/// device owns one reference to each box and drops it with its own box.
///
/// Each box carries a [`ComputeOrder`](console_queue::ComputeOrder): one native
/// fence owned by that compute queue, raised after each execute. The direct
/// queue's frame order is never used to prove work executed on a compute queue;
/// the queue's own fence is its completion proof. A fence the device refuses is
/// the named `queue-x-fence` stop before any list is submitted.
pub(super) extern "system" fn create_command_queue_x(
    this: This,
    desc: *const CommandQueueDescX,
    iid: *const Iid,
    out: *mut This,
) -> HRESULT {
    let Some(desc) = (unsafe { desc.as_ref() }) else {
        count_refused();
        stop("queue-x-desc");
    };
    if let Err(error) = queue_x_shape(desc) {
        count_refused();
        stop_error(&error, &[("this", ptr(this)), ("iid", ptr(iid))]);
    }
    if !object::is(iid, &console_queue::QUEUE_IIDS) {
        count_refused();
        stop("queue-x-iid");
    }
    let Some(device) = this_ref(this) else {
        count_refused();
        stop("console-device");
    };
    let live = device
        .compute
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .len();
    if live >= COMPUTE_QUEUES {
        count_refused();
        stop("queue-x-count");
    }
    let native = match ComputeQueue::create(device.device()) {
        Ok(queue) => {
            queue.time_gpu(device.device(), crate::measure::gpu_time::Lane::Compute);
            queue
        }
        Err(error) => {
            count_refused();
            stop_cause("queue-x-create", &error, &[("this", ptr(this)), ("live", live.into())]);
        }
    };
    // The compute queue's own fence order: the proof for the lists it
    // executes. A fence the device refuses is the named `queue-x-fence` stop
    // before any list can be submitted.
    let native = Arc::new(native);
    let order = match console_queue::ComputeOrder::create(&native, device.device(), Arc::clone(&device.clocks)) {
        Ok(order) => order,
        Err(error) => {
            count_refused();
            stop_cause("queue-x-fence", &error, &[("this", ptr(this)), ("live", live.into())]);
        }
    };
    let boxed = console_queue::create_compute(native, Arc::new(order));
    device
        .compute
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .push(boxed as usize);
    let answer = object::answer(iid, Some(boxed as This), out);
    if answer != object::S_OK {
        let mut compute = device
            .compute
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        if let Some(index) = compute.iter().position(|entry| *entry == boxed as usize) {
            compute.remove(index);
        }
        drop(compute);
        drop_owned_queue(boxed as This);
        count_refused();
        stop("queue-x-answer");
    }
    count_applied();
    answer
}

/// `CreateCommandAllocator(type, iid, out)`: creates one console allocator
/// ([`console_allocator`]) of the asked type and publishes the box.
///
/// The call sites are this slot. The engine calls the allocator's own `+0x40`
/// `Reset` and `+0x48` `SetAllocatorCallbackX` on the pool ones, so the title
/// gets the console table, never a native allocator. The create's reference
/// becomes the title's and is the only one: the 13 the title releases at its
/// start are freed there.
pub(super) extern "system" fn create_command_allocator(
    this: This,
    list_type: u32,
    iid: *const Iid,
    out: *mut This,
) -> HRESULT {
    if let Err(error) = allocator_shape(list_type, iid, out) {
        count_refused();
        stop_error(&error, &[("this", ptr(this)), ("list_type", list_type.into()), ("iid", ptr(iid))]);
    }
    let Some(device) = this_ref(this) else {
        count_refused();
        stop("console-device");
    };
    // One console box with the create's reference, which becomes the title's.
    let created = match console_allocator::create(&device.natives, &device.memory, &device.allocators, list_type) {
        Ok(created) => created,
        Err(error) => {
            count_refused();
            stop_cause("allocator-create", &error, &[("this", ptr(this)), ("list_type", list_type.into())])
        }
    };
    let published: This = created.cast_const().cast();
    // SAFETY: `allocator_shape` checked `out` non-null before the host create;
    // the title stores the pointer and releases it at teardown.
    unsafe { out.write(published) };
    count_applied();
    object::S_OK
}

/// `CreateCommandListX(desc, allocator, initial, iid, out)`: answers one native
/// [`ConsoleList`] of the descriptor's kind, recording into the allocator the
/// title created at slot `0x48`.
///
/// The kind is the **allocator's**: the argument is the title's pointer, and
/// the published slot-`0x48` type (`0` direct, `2` compute) decides which host
/// list is built. The descriptor's `Type` must name the same type; a mismatch
/// is `console-list-allocator-kind` and an unknown descriptor type `list-kind`,
/// both before the host create. A null, foreign or never-published allocator is
/// the single `console-list-allocator` stop, and an allocator type outside
/// `0|2` is `allocator-type`. The IID the title asks for is the only list
/// interface served. The list borrows the allocator and never makes a private
/// one; one list per allocator is kept by the claim below.
pub(super) extern "system" fn create_command_list_x(
    this: This,
    desc: *const CommandListDesc,
    allocator: This,
    initial_state: This,
    iid: *const Iid,
    out: *mut This,
) -> HRESULT {
    // A panic must not cross the `extern "system"` face; the body is safe Rust
    // so a test can prove the allocator's one-list rule and its named stop.
    create_list_body(this, desc, allocator, initial_state, iid, out)
}

/// A pool list (desc flags 6): `CreateCommandList1`, closed, no allocator.
///
/// The title creates up to 512 direct and 64 compute lists on one allocator and
/// releases it right after, so the list claims nothing from it (the allocator
/// argument is not read). The allocator is bound at the list's `Reset`. The
/// list is not registered with the queue: the title resets it itself.
fn create_pool_list(device: &ConsoleDevice, kind: ListKind, iid: *const Iid, out: *mut This) -> HRESULT {
    match list::try_create_pool(device.device(), kind) {
        Ok(handle) => {
            let list: This = handle as *const Object;
            let answer = object::answer(iid, Some(list), out);
            // The installer's reference; the answer's is the caller's.
            drop_created_list(list);
            if answer != object::S_OK {
                count_refused();
                stop("list-answer");
            }
            count_applied();
            answer
        }
        Err(error) => {
            count_refused();
            stop_cause("pool-list-create", &error, &[("device", ptr(device)), ("kind", Value::Name("pool"))]);
        }
    }
}

/// [`create_command_list_x`]'s body in safe Rust.
pub(super) fn create_list_body(
    this: This,
    desc: *const CommandListDesc,
    allocator: This,
    _initial_state: This,
    iid: *const Iid,
    out: *mut This,
) -> HRESULT {
    let Some(desc) = (unsafe { desc.as_ref() }) else {
        count_refused();
        stop("list-desc");
    };
    let plan = match list_plan(desc) {
        Ok(plan) => plan,
        Err(error) => {
            count_refused();
            stop_error(&error, &[("this", ptr(this)), ("list_type", desc.list_type.into()), ("flags", Value::Hex(desc.flags.into()))]);
        }
    };
    if !object::is(iid, &list::LIST_IIDS) {
        count_refused();
        // SAFETY: the title's IID pointer for this call, 16 bytes when non-null.
        let asked = unsafe { iid.as_ref() }.copied();
        let shown = format!("{asked:02x?}");
        stop_with(
            "list-iid",
            &[("this", ptr(this)), ("iid_ptr", ptr(iid)), ("iid", Value::Show(&shown))],
        );
    }
    let Some(device) = this_ref(this) else {
        count_refused();
        stop("console-device");
    };
    if let ListPlan::Pool(kind) = plan {
        return create_pool_list(device, kind, iid, out);
    }
    // The kind is the allocator's, by the pointer the title passes: the
    // published slot-0x48 type decides, and the descriptor must name the same
    // type. A null, foreign or never-published allocator is one name.
    let Some(allocator_type) = device.allocators.list_type(allocator as usize) else {
        count_refused();
        stop("console-list-allocator");
    };
    let ListPlan::Frame(_) = plan else {
        count_refused();
        stop("list-flags");
    };
    let kind = match list_kind_matches(desc.list_type, allocator_type) {
        Ok(kind) => kind,
        Err(error) => {
            count_refused();
            stop_error(&error, &[("this", ptr(this)), ("allocator", ptr(allocator)), ("list_type", desc.list_type.into()), ("allocator_type", allocator_type.into())]);
        }
    };
    // One list per allocator: the list resets that allocator at each frame
    // begin, so a second list on it is the named stop.
    if !device.allocators.claim(allocator as usize) {
        count_refused();
        stop(ALLOCATOR_TAKEN);
    }
    // The live console allocator slot `0x48` published.
    let Some(console) = console_allocator::console_allocator(allocator) else {
        count_refused();
        stop("console-list-allocator");
    };
    let lease = match console.lease() {
        Ok(lease) => lease,
        Err(shape) => {
            count_refused();
            stop_with(shape, &[("this", ptr(this)), ("allocator", ptr(allocator))]);
        }
    };
    match list::try_create(device.device(), kind, Some(lease.native())) {
        Ok(handle) => {
            // SAFETY: the box just made, not published yet.
            unsafe { (*handle).hold_allocator(lease) };
            let list: This = handle as *const Object;
            // The queue keeps the live frame list, which it re-executes every
            // frame: one reference from the registry, added here and dropped
            // with the console queue. A full registry is a named stop, never an
            // untracked list.
            if let Err(error) = device.queue_ref().register_list(handle) {
                drop_created_list(list);
                device.allocators.unclaim(allocator as usize);
                count_refused();
                stop_error(&error, &[("this", ptr(this)), ("allocator", ptr(allocator)), ("what", Value::Name("register-list"))]);
            }
            let answer = object::answer(iid, Some(list), out);
            // The installer's reference; the answer's reference is the
            // caller's. A refused answer leaves the caller none, so the box is
            // freed here through the last release, never the counting one, and
            // the registry's reference is dropped first.
            if answer != object::S_OK {
                device.queue_ref().unregister_list(handle);
            }
            drop_created_list(list);
            if answer != object::S_OK {
                device.allocators.unclaim(allocator as usize);
                count_refused();
                stop("list-answer");
            }
            count_applied();
            answer
        }
        Err(error) => {
            device.allocators.unclaim(allocator as usize);
            count_refused();
            stop_error(&error, &[("this", ptr(this)), ("allocator", ptr(allocator)), ("list_type", desc.list_type.into())]);
        }
    }
}
