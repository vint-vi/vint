use super::*;

/// Counts one draw about to be recorded on the list (see
/// `ConsoleList::draws`): a plain load and store, no read-modify-write, on the
/// list's recording thread. `false`: its masked pipeline is not there yet, and
/// the slot returns without recording it ([`super::quad_mask::settle`]).
#[inline]
#[must_use]
pub(super) fn count_draw(this: This) -> bool {
    if let Some(list) = this_ref(this) {
        // A limited pipeline left bound, or a masked one not bound yet.
        if list.draw.unsettled() && !super::quad_mask::settle(this, list) {
            #[cfg(feature = "shader-capture")]
            super::captured::left_out();
            return false;
        }
        count_limited_draw(this);
    }
    true
}

/// [`count_draw`] for a draw that binds its own pipeline (a limited mesh
/// draw).
#[inline]
pub(super) fn count_limited_draw(this: This) {
    if let Some(list) = this_ref(this) {
        let n = list.draws.load(std::sync::atomic::Ordering::Relaxed);
        list.draws.store(n.wrapping_add(1), std::sync::atomic::Ordering::Relaxed);
        if n % super::trail::SPLIT_DRAWS == super::trail::SPLIT_DRAWS - 1 {
            super::trail::split(list);
        }
    }
}

/// Counts one recorded dispatch on the list (`ConsoleList::dispatches`),
/// like [`count_draw`].
#[inline]
pub(super) fn count_dispatch(this: This) {
    if let Some(list) = this_ref(this) {
        let n = list.dispatches.load(std::sync::atomic::Ordering::Relaxed);
        list.dispatches.store(n.wrapping_add(1), std::sync::atomic::Ordering::Relaxed);
    }
}

/// The copy slots [`count_copy`] counts (index into `ConsoleList::copies`).
#[derive(Clone, Copy)]
pub(super) enum CopyKind {
    Region = 0,
    Resource = 1,
}

/// Counts one recorded copy on the list, like [`count_draw`].
#[inline]
pub(super) fn count_copy(this: This, kind: CopyKind) {
    if let Some(list) = this_ref(this) {
        let slot = &list.copies[kind as usize];
        let n = slot.load(std::sync::atomic::Ordering::Relaxed);
        slot.store(n.wrapping_add(1), std::sync::atomic::Ordering::Relaxed);
    }
}

/// The list's carried bind state ([`super::carry`]) for one bind slot: a
/// pointer test and the block's address.
#[inline]
pub(super) fn bound(this: This) -> Option<&'static mut super::carry::Bound> {
    this_ref(this).map(|list| list.carry.get())
}

/// The typed `this` of a slot, or `None` for a null pointer.
pub(super) fn this_ref(this: This) -> Option<&'static ConsoleList> {
    // SAFETY: every slot answers with the box `create` published, which lives
    // until its final release.
    unsafe { this.cast::<ConsoleList>().as_ref() }
}

/// The native list handle a recording slot records into.
///
/// A faulted list, a list whose recording is not open (a sealed frame list, a
/// pool list before its `ResetX`, a list closed for submission) and a list
/// with no native handle stop at the slot as `console-list-not-recording`
/// ([`refuse_not_recording`]); the `Err` arm is only the stop's signature.
///
/// The list counts as holding commands from here on ([`ConsoleList::native`]);
/// a slot that records bind state only takes [`recording_state_any`].
pub(super) fn recording_any(this: This) -> std::result::Result<&'static ListHandle, HRESULT> {
    match recording_list(this)?.native() {
        Some(native) => Ok(native),
        None => Err(refuse_not_recording(this)),
    }
}

/// [`recording_any`] for a slot that records bind state only: a list that
/// holds nothing else is not executed ([`ConsoleList::native_for_state`]).
pub(super) fn recording_state_any(this: This) -> std::result::Result<&'static ListHandle, HRESULT> {
    match recording_list(this)?.native_for_state() {
        Some(native) => Ok(native),
        None => Err(refuse_not_recording(this)),
    }
}

/// The list box of a recording slot, open and not faulted.
#[inline]
fn recording_list(this: This) -> std::result::Result<&'static ConsoleList, HRESULT> {
    let Some(list) = this_ref(this) else {
        return Err(refuse_not_recording(this));
    };
    if list.faulted() || !list.recording_open() {
        return Err(refuse_not_recording(this));
    }
    Ok(list)
}

/// The direct list a graphics-only recording slot records into.
///
/// A compute list reached by a graphics-only call is the named
/// `wrong-kind-call` fault: the host would reject the call at close, and a
/// silently dropped bind would leave the list recording draws that rely on it.
pub(super) fn recording(this: This) -> std::result::Result<&'static DirectList, HRESULT> {
    direct_of(this, recording_any(this)?)
}

/// [`recording`] for a slot that records bind state only
/// ([`recording_state_any`]).
pub(super) fn recording_state(this: This) -> std::result::Result<&'static DirectList, HRESULT> {
    direct_of(this, recording_state_any(this)?)
}

#[inline]
fn direct_of(this: This, native: &'static ListHandle) -> std::result::Result<&'static DirectList, HRESULT> {
    match native {
        ListHandle::Direct(list) => Ok(list),
        ListHandle::Compute(_) => {
            wrong_kind(this);
            Err(E_INVALIDARG)
        }
    }
}

/// A recording call reached a list of the other kind: counted by name and
/// faulted, never recorded into the wrong host list.
fn wrong_kind(this: This) {
    fault(this);
    WRONG_KIND.refuse(|| "shape=wrong-kind-call".to_string());
}

/// Creates one console list of `kind` on `device`, recording into the title's
/// borrowed `allocator`.
///
/// The box is returned with one reference, answering [`TABLE`]. The native
/// D3D12 list is created here onto the allocator the title made at device slot
/// `0x48`, and the list is reopened for recording; the list does not own the
/// allocator. A failure logs the named refusal and answers null.
pub fn create(
    device: &ID3D12Device,
    kind: ListKind,
    allocator: Option<AllocatorRef>,
) -> *mut ConsoleList {
    match try_create(std::ptr::from_ref(device), kind, allocator) {
        Ok(list) => list,
        Err(error) => {
            tracing::error!(error = %error, kind = kind.name(), "no console command list");
            std::ptr::null_mut()
        }
    }
}

/// [`create`] over a raw device, answering the named failure instead of null.
///
/// Both kinds create the same console object around a host list of that kind:
/// the allocator's type already matched the descriptor at the device seam, so
/// the host list is created with the kind's command-list type and records into
/// the title's borrowed allocator. A missing or null allocator is the named
/// `console-list-allocator` refusal; the list never makes a private one. The
/// device pointer is read only after that decision.
pub fn try_create(
    device: *const ID3D12Device,
    kind: ListKind,
    allocator: Option<AllocatorRef>,
) -> Result<*mut ConsoleList> {
    let Some(allocator) = allocator.filter(|allocator| !allocator.is_null()) else {
        return Err(Error::Unsupported {
            step: Step::CommandListCreation,
            shape: "console-list-allocator",
        });
    };
    let Some(device) = (unsafe { device.as_ref() }) else {
        return Err(Error::NullResource {
            step: Step::CommandListCreation,
            shape: "device",
        });
    };
    let native = ListHandle::create_on(device, kind, &allocator)?;
    // The reset in `new` is the recording start: the list `create_on` closed is
    // reopened before the title ever sees the object.
    let list = ConsoleList::new(kind, native, allocator)?;
    let handle: This = object::boxed(list);
    object::add_ref(handle);
    Ok(handle.cast_mut().cast::<ConsoleList>())
}

/// A pool list: a closed native list of `kind` created with no allocator
/// (`CreateCommandList1`), the native answer for `CreateCommandListX` with
/// desc flags 6. No allocator is claimed; the title binds one at its `Reset`.
pub fn try_create_pool(device: &ID3D12Device, kind: ListKind) -> Result<*mut ConsoleList> {
    let native = ListHandle::create_closed(device, kind)?;
    let list = ConsoleList::new_pool(kind, native);
    let handle: This = object::boxed(list);
    object::add_ref(handle);
    Ok(handle.cast_mut().cast::<ConsoleList>())
}

/// The native `ID3D12GraphicsCommandList6` behind a console list the title named
/// for a ray-tracing call (the builder exports receive the title's list).
///
/// Acceleration-structure builds and copies are legal on both direct and
/// compute lists, so both kinds are accepted. The refusals of
/// [`recording_console_list`] apply, plus `list-no-dxr` when the host list does not
/// expose the newer interface (no `ID3D12GraphicsCommandList4` methods).
pub fn raytracing_list(
    this: This,
) -> std::result::Result<
    &'static windows::Win32::Graphics::Direct3D12::ID3D12GraphicsCommandList6,
    &'static str,
> {
    recording_console_list(this)?.newer.as_ref().ok_or("list-no-dxr")
}

/// [`raytracing_list`] plus the console allocator the title's last `ResetX`
/// bound, the owner of the upload data a build on this recording places, and
/// the recording's number there (`list-no-data-allocator` for a list with
/// none).
pub fn raytracing_recording(
    this: This,
) -> std::result::Result<
    (
        &'static windows::Win32::Graphics::Direct3D12::ID3D12GraphicsCommandList6,
        &'static crate::console::allocator::ConsoleAllocator,
        u64,
    ),
    &'static str,
> {
    let list = recording_console_list(this)?;
    let native = list.newer.as_ref().ok_or("list-no-dxr")?;
    let allocator = list.data_allocator().ok_or("list-no-data-allocator")?;
    let recording = list.data_recording().ok_or("list-no-data-allocator")?;
    Ok((native, allocator, recording))
}

/// After a compute pass of ours on `this`'s native list (the decode before an
/// acceleration build): the title's compute root signature, arguments and
/// pipeline are bound again. The title's build and rehydrate wrappers do not
/// reset its bind cache, and its next dispatch skips a root signature or
/// pipeline equal to the cached one, so it would run with the pass's.
pub fn own_compute_recorded(this: This) -> std::result::Result<(), &'static str> {
    let list = recording_console_list(this)?;
    let native = list.native().ok_or("native-list")?;
    list.carry.get().apply_compute(native.raw(), list.bias_list.as_ref())
}

fn recording_console_list(this: This) -> std::result::Result<&'static ConsoleList, &'static str> {
    if this.is_null() {
        return Err("null-list");
    }
    // SAFETY: a live COM object's first word is its table pointer.
    if unsafe { *this.cast::<*const *const ()>() } != TABLE.0.as_ptr() {
        return Err("foreign-list");
    }
    // SAFETY: the table proved this box is a `ConsoleList`.
    let Some(list) = (unsafe { this.cast::<ConsoleList>().as_ref() }) else {
        return Err("foreign-list");
    };
    if list.kind().is_none() {
        return Err("list-kind");
    }
    if list.faulted() {
        return Err("console-list-faulted");
    }
    if !list.recording_open() {
        return Err("list-not-recording");
    }
    // The caller records builds and copies on the list's newer interface.
    list.native().ok_or("native-list")?;
    Ok(list)
}

// --- the slots -------------------------------------------------------------

/// `IUnknown::QueryInterface`: serves the v6 console list and `IUnknown`.
pub(super) extern "system" fn query_interface(this: This, iid: *const Iid, out: *mut This) -> HRESULT {
    object::answer(iid, object::is(iid, &LIST_IIDS).then_some(this), out)
}

/// `ID3D12CommandList::GetType`: the list's command list type.
///
/// The kind word is title-writable memory, so an unknown value or a null list
/// is a named fault, never `Direct`: the census counts it and the product build
/// stops. The answer is `-1`, which no `D3D12_COMMAND_LIST_TYPE` names.
pub(super) extern "system" fn get_type(this: This) -> i32 {
    match this_ref(this).and_then(ConsoleList::kind) {
        Some(ListKind::Direct) => D3D12_COMMAND_LIST_TYPE_DIRECT.0,
        Some(ListKind::Compute) => D3D12_COMMAND_LIST_TYPE_COMPUTE.0,
        None => kind_refusal(this),
    }
}
