//! The console device's list tests: compute lane, creation sync hints and
//! the one-list-per-allocator rule, plus the pool-list (flags 6) tests.

use super::*;
use super::tests::*;
use crate::console::list::{ConsoleList, LIST_IID};

#[test]
fn a_compute_list_records_closes_and_executes_on_a_native_compute_queue() {
    // The title creates one direct and four compute lists; this is the compute
    // lane end to end: a type-2 allocator at slot 0x48, a compute list on it,
    // a recorded dispatch, the title's Close, and ExecuteCommandLists2X on the
    // real native compute queue, proved by that queue's own fence.
    let (device, console_this) = console_on_host();
    let mut allocator: This = std::ptr::null();
    assert_eq!(
        create_command_allocator(console_this, 2, &ALLOCATOR_IID, &mut allocator),
        object::S_OK
    );
    assert!(!allocator.is_null());
    let mut queue: This = std::ptr::null();
    let desc = CommandQueueDescX {
        list_type: 2,
        flags: 0,
        engine_or_pipe: X_QUEUES[0].0,
        queue: X_QUEUES[0].1,
    };
    assert_eq!(
        create_command_queue_x(
            console_this,
            &desc,
            &crate::console::queue::QUEUE_IID,
            &mut queue
        ),
        object::S_OK
    );
    assert!(!queue.is_null(), "one native compute queue");
    let mut list: This = std::ptr::null();
    assert_eq!(
        create_list_body(
            console_this,
            &compute_desc(),
            allocator,
            std::ptr::null(),
            &LIST_IID,
            &mut list,
        ),
        object::S_OK
    );
    let console_list = list as *mut crate::console::list::ConsoleList;
    assert_eq!(
        unsafe { &*console_list }.kind(),
        Some(crate::console::list::ListKind::Compute)
    );
    // A dispatch records on the compute list. The title's `Close` would seal a
    // frame list (it never records into one after creation); this test drives the
    // queue's own submission close instead.
    assert_eq!(
        dispatch(list),
        object::S_OK,
        "the compute list records its dispatch"
    );
    assert!(!unsafe { &*console_list }.faulted());
    // Execute on the console compute queue: the native ExecuteCommandLists runs
    // the closed compute list, and the queue's own fence is raised after it.
    let execute: ExecuteX = unsafe {
        std::mem::transmute_copy(&queue_entry(
            queue,
            crate::console::queue::slot::EXECUTE_X,
        ))
    };
    let handles = [list];
    assert_eq!(
        execute(queue, 1, handles.as_ptr(), 0x1234, 0),
        object::S_OK,
        "the compute queue executes the closed list"
    );
    let value = unsafe { &*console_list }.submitted_value();
    assert_ne!(value, 0, "the compute submission records its own fence value");
    assert!(
        unsafe { &*(queue as *const crate::console::queue::ConsoleQueue) }
            .compute_reached_for_test(value),
        "the compute queue's fence proves the submission"
    );
    // The host device did not fault: a dispatch without a bound compute PSO is
    // a no-work command here, not a device removal.
    assert!(
        unsafe { device.GetDeviceRemovedReason() }.is_ok(),
        "the compute execute did not remove the host device"
    );
    // Cleanup: the compute fence reached the value, so record the retirement
    // proof, release the caller's references, then the console device's own.
    unsafe { &mut *console_list }.retire_after_fence();
    assert_eq!(
        object::release_boxed::<crate::console::list::ConsoleList>(list),
        1,
        "the queue registry keeps its reference"
    );
    object::release_boxed::<crate::console::allocator::ConsoleAllocator>(allocator);
    assert_eq!(
        object::release_boxed::<crate::console::queue::ConsoleQueue>(queue),
        1,
        "the caller's queue reference; the device keeps its own"
    );
    assert_eq!(object::release_boxed::<ConsoleDevice>(console_this), 0);
}

/// One console-list table slot of a list the device created, addressed by the
/// byte offset.
fn list_entry(list: This, offset: usize) -> *const () {
    // SAFETY: a live COM object's first word is its table pointer. `list` is
    // the object `create_list_body` answered, whose table is the live one.
    let table = unsafe { *(list as *const *const ()) };
    unsafe { *table.cast::<*const ()>().add(offset / 8) }
}

/// The direct `CommandListDesc` for the compute kind: `{2,2,1,0}`.
fn compute_desc() -> CommandListDesc {
    CommandListDesc {
        list_type: 2,
        flags: 2,
        node_mask: 1,
        barrier_batch_size: 0,
    }
}

/// One console-queue table slot, addressed by the byte offset.
fn queue_entry(queue: This, offset: usize) -> *const () {
    // SAFETY: a live COM object's first word is its table pointer; `queue` is
    // the box the compute-queue slot answered.
    let table = unsafe { *(queue as *const *const ()) };
    unsafe { *table.cast::<*const ()>().add(offset / 8) }
}

/// `ExecuteCommandLists2X(count, lists, token, flags)`.
type ExecuteX = extern "system" fn(This, u32, *const This, u64, u32) -> HRESULT;

/// A list slot with four machine words, as the title calls it.
type ListSlot = extern "system" fn(This, usize, usize, usize, usize) -> HRESULT;
/// The title's `Close`, which takes no argument.
type ListClose = extern "system" fn(This) -> HRESULT;

fn call_list_slot(list: This, offset: usize, a: usize, b: usize) -> HRESULT {
    let slot: ListSlot = unsafe { std::mem::transmute_copy(&list_entry(list, offset)) };
    slot(list, a, b, 0, 0)
}

/// The console `Dispatch(x, y, z)` slot.
type DispatchSlot = extern "system" fn(This, u32, u32, u32) -> HRESULT;

fn dispatch(list: This) -> HRESULT {
    let slot: DispatchSlot = unsafe {
        std::mem::transmute_copy(&list_entry(
            list,
            crate::console::list::console_slot::DISPATCH,
        ))
    };
    slot(list, 1, 1, 1)
}

#[test]
fn the_creation_sync_hints_leave_a_created_list_recordable_and_executable() {
    // The image calls `SyncBottomOfPipeX` (`+0x420`) and `SyncTopOfPipeX`
    // (`+0x418`) on every new list and tests only the following `Close`.
    // Desktop ordering is the queue's frame fence and the renderer's explicit
    // barriers, so the two calls are counted no-ops: the list the device
    // published must stay recordable and executable.
    let (_device, console_this) = console_on_host();
    let allocator = direct_allocator(console_this);
    let mut list: This = std::ptr::null();
    assert_eq!(
        create_list_body(
            console_this,
            &direct_desc(),
            allocator,
            std::ptr::null(),
            &LIST_IID,
            &mut list,
        ),
        object::S_OK
    );
    let console_list = list as *mut crate::console::list::ConsoleList;
    let before = crate::console::list::sync_noops();
    for offset in [
        crate::console::list::console_slot::SYNC_BOTTOM_OF_PIPE_X,
        crate::console::list::console_slot::SYNC_TOP_OF_PIPE_X,
    ] {
        assert_eq!(
            call_list_slot(list, offset, 0x700000, 0),
            object::S_OK,
            "the Xbox sync hint at {offset:#x} is the decided no-op"
        );
    }
    assert_eq!(
        crate::console::list::sync_noops(),
        before + 2,
        "each hint is counted, not refused"
    );
    assert!(
        !unsafe { &*console_list }.faulted(),
        "a sync hint must not fault the list"
    );
    // The draw flush's index-buffer unbind (null view) is the native
    // `IASetIndexBuffer(NULL)`: counted, the list stays recordable.
    let unbinds = crate::console::list::index_unbinds();
    assert_eq!(
        call_list_slot(list, crate::console::list::console_slot::IA_SET_INDEX_BUFFER, 0, 0),
        object::S_OK,
        "a null index-buffer view is the engine's unbind"
    );
    assert!(crate::console::list::index_unbinds() > unbinds, "the unbind is counted");
    assert!(!unsafe { &*console_list }.faulted(), "an unbind must not fault the list");
    // The title's own `Close` after the hints seals the frame list.
    let close: ListClose = unsafe {
        std::mem::transmute_copy(&list_entry(
            list,
            crate::console::list::console_slot::CLOSE,
        ))
    };
    assert_eq!(close(list), object::S_OK, "the title's Close is recorded");
    let state = unsafe { &*console_list };
    assert!(state.sealed(), "the frame list is sealed");
    assert!(state.native_closed() && !state.recording_open());
    assert!(!state.faulted());
    assert!(state.ready_for_execute().is_ok(), "the sealed list is closed");
    // A second title Close is the flag again, never a second host close.
    assert_eq!(close(list), object::S_OK);
    // No submission was made: record the frame proof, release the caller's
    // reference and let the console device drop release the registry's.
    unsafe { &mut *console_list }.retire_after_fence();
    assert_eq!(
        object::release_boxed::<crate::console::list::ConsoleList>(list),
        1,
        "the queue keeps the registry reference"
    );
    object::release_boxed::<crate::console::allocator::ConsoleAllocator>(allocator);
    assert_eq!(object::release_boxed::<ConsoleDevice>(console_this), 0);
}

#[test]
fn a_second_list_on_one_allocator_is_refused_by_name() {
    // The title's ten allocator/list pairs (loop `r13=1..10`) are one list per
    // allocator. A list resets **its own** allocator at each frame begin, so a
    // second list on the same allocator would reset it after the first had
    // already recorded this frame. The device refuses the second list by name
    // instead of sharing the reset.
    let (_device, console_this) = console_on_host();
    let allocator = direct_allocator(console_this);
    let mut first: This = std::ptr::null();
    assert_eq!(
        create_list_body(
            console_this,
            &direct_desc(),
            allocator,
            std::ptr::null(),
            &LIST_IID,
            &mut first,
        ),
        object::S_OK
    );
    assert!(!first.is_null(), "the first list on the allocator is created");
    let stop_name = stopped(move || {
        let mut out: This = std::ptr::null();
        let _ = create_list_body(
            console_this,
            &direct_desc(),
            allocator,
            std::ptr::null(),
            &LIST_IID,
            &mut out,
        );
    });
    assert!(
        stop_name.contains(ALLOCATOR_TAKEN),
        "the second list stops by name, got {stop_name}"
    );
    assert_eq!(ALLOCATOR_TAKEN, "console-list-allocator-taken");
    // The list never submitted, so its frame-fence proof is recorded here; the
    // console device's drop then releases the queue's registry reference.
    unsafe { (&mut *(first as *mut crate::console::list::ConsoleList)).retire_after_fence() };
    assert_eq!(
        object::release_boxed::<crate::console::list::ConsoleList>(first),
        1,
        "the queue still holds the registry's reference"
    );
    object::release_boxed::<crate::console::allocator::ConsoleAllocator>(allocator);
    assert_eq!(object::release_boxed::<ConsoleDevice>(console_this), 0);
}


// --- pool lists (desc flags 6) ----------------------------------------------

/// The pool descriptor the title passes: `{type, flags 6, node 1, 0}`.
fn pool_desc(list_type: u32) -> CommandListDesc {
    CommandListDesc {
        list_type,
        flags: LIST_FLAGS_POOL,
        node_mask: 1,
        barrier_batch_size: 0,
    }
}

fn typed_allocator(console: This, list_type: u32) -> This {
    let mut out: This = std::ptr::null();
    assert_eq!(
        create_command_allocator(console, list_type, &ALLOCATOR_IID, &mut out),
        object::S_OK
    );
    out
}

fn pool_list(console: This, list_type: u32, allocator: This) -> This {
    let mut out: This = std::ptr::null();
    assert_eq!(
        create_list_body(
            console,
            &pool_desc(list_type),
            allocator,
            std::ptr::null(),
            &LIST_IID,
            &mut out,
        ),
        object::S_OK
    );
    assert!(!out.is_null());
    out
}

#[test]
fn the_list_plan_decodes_the_two_flag_values_and_names_the_rest() {
    let frame = CommandListDesc { flags: LIST_FLAGS_FRAME, ..pool_desc(0) };
    assert_eq!(list_plan(&frame).unwrap(), ListPlan::Frame(ListKind::Direct));
    assert_eq!(list_plan(&pool_desc(0)).unwrap(), ListPlan::Pool(ListKind::Direct));
    assert_eq!(list_plan(&pool_desc(2)).unwrap(), ListPlan::Pool(ListKind::Compute));
    for flags in [0, 1, 3, 4, 7, 0x100] {
        let error = list_plan(&CommandListDesc { flags, ..pool_desc(0) }).unwrap_err();
        assert_eq!(shape_of(&error), "list-flags", "flags {flags}");
    }
    let error = list_plan(&pool_desc(1)).unwrap_err();
    assert_eq!(shape_of(&error), "list-kind");
}

#[test]
fn unknown_list_flags_stop_by_name_through_the_slot() {
    let (_device, console) = console_on_host();
    let allocator = direct_allocator(console);
    let text = stopped(move || {
        let mut out: This = std::ptr::null();
        let desc = CommandListDesc { flags: 3, ..direct_desc() };
        let _ = create_list_body(console, &desc, allocator, std::ptr::null(), &LIST_IID, &mut out);
    });
    assert!(text.contains("list-flags"), "{text}");
    object::release_boxed::<crate::console::allocator::ConsoleAllocator>(allocator);
    assert_eq!(object::release_boxed::<ConsoleDevice>(console), 0);
}

#[test]
fn five_hundred_twelve_pool_lists_share_one_allocator_the_title_then_releases() {
    let (_device, console) = console_on_host();
    let allocator = typed_allocator(console, 0);
    let lists: Vec<This> = (0..512).map(|_| pool_list(console, 0, allocator)).collect();
    // The engine releases the allocator right after the pool is made: no list
    // claimed it, and nothing else keeps it.
    assert_eq!(object::release_boxed::<crate::console::allocator::ConsoleAllocator>(allocator), 0);
    for list in &lists {
        let list = unsafe { &*list.cast::<ConsoleList>() };
        assert!(list.is_pool());
        assert!(!list.recording_open(), "created closed");
        assert!(list.native().is_some());
    }
    // None is registered with the frame queue (its bound is the five frame
    // lists), and the frame-list allocator rule is untouched.
    let frame_allocator = direct_allocator(console);
    let frame = {
        let mut out: This = std::ptr::null();
        assert_eq!(
            create_list_body(console, &direct_desc(), frame_allocator, std::ptr::null(), &LIST_IID, &mut out),
            object::S_OK
        );
        out
    };
    object::release_boxed::<crate::console::allocator::ConsoleAllocator>(frame_allocator);
    unsafe { (&mut *(frame as *mut ConsoleList)).retire_after_fence() };
    object::release_boxed::<ConsoleList>(frame);
    for list in lists {
        assert_eq!(object::release_boxed::<ConsoleList>(list), 0);
    }
    assert_eq!(object::release_boxed::<ConsoleDevice>(console), 0);
}

#[test]
fn sixty_four_compute_pool_lists_share_one_compute_allocator() {
    let (_device, console) = console_on_host();
    let allocator = typed_allocator(console, 2);
    let lists: Vec<This> = (0..64).map(|_| pool_list(console, 2, allocator)).collect();
    object::release_boxed::<crate::console::allocator::ConsoleAllocator>(allocator);
    for list in lists {
        let list = unsafe { &*list.cast::<ConsoleList>() };
        assert_eq!(list.kind(), Some(ListKind::Compute));
    }
    assert_eq!(object::release_boxed::<ConsoleDevice>(console), 0);
}

#[test]
fn a_pool_list_reset_with_an_allocator_opens_and_records() {
    let (_device, console) = console_on_host();
    let pool_allocator = typed_allocator(console, 0);
    let list = pool_list(console, 0, pool_allocator);
    object::release_boxed::<crate::console::allocator::ConsoleAllocator>(pool_allocator);
    // The allocator the title records with is a different, live one.
    let recording_allocator = direct_allocator(console);
    assert!(call_reset(list, recording_allocator, std::ptr::null()) == object::S_OK);
    let state = unsafe { &*list.cast::<ConsoleList>() };
    assert!(state.recording_open());
    assert_eq!(state.generation(), 1);
    // A second reset while the native list is still open is a named refusal.
    {
        let state = unsafe { &mut *list.cast_mut().cast::<ConsoleList>() };
        let borrowed = crate::console::allocator::console_allocator(recording_allocator)
            .expect("a console allocator")
            .lease()
            .expect("a native allocator")
            .native();
        let error = state.reset_pool(&borrowed).unwrap_err();
        assert_eq!(shape_of(&error), "console-list-already-open");
    }
    // The title's hand-off `Close` is the native close of the generation.
    assert_eq!(call_list_slot(list, crate::console::list::console_slot::CLOSE, 0, 0), object::S_OK);
    let state = unsafe { &mut *list.cast_mut().cast::<ConsoleList>() };
    assert!(state.native_closed() && !state.recording_open());
    state.retire_after_fence();
    object::release_boxed::<ConsoleList>(list);
    object::release_boxed::<crate::console::allocator::ConsoleAllocator>(recording_allocator);
    assert_eq!(object::release_boxed::<ConsoleDevice>(console), 0);
}

/// The recording context's hand-off: list A is closed by the title's `Close`,
/// then the context takes list B and `ResetX`es it on the **same** allocator
/// (`ctx+0x12788` kept). The host must find A closed.
#[test]
fn a_hand_off_close_lets_the_next_list_reset_on_the_same_allocator() {
    let (_device, console) = console_on_host();
    let pool_allocator = typed_allocator(console, 0);
    let a = pool_list(console, 0, pool_allocator);
    let b = pool_list(console, 0, pool_allocator);
    object::release_boxed::<crate::console::allocator::ConsoleAllocator>(pool_allocator);
    let recording_allocator = direct_allocator(console);
    assert!(call_reset_x(a, recording_allocator) == object::S_OK);
    assert_eq!(call_list_slot(a, crate::console::list::console_slot::CLOSE, 0, 0), object::S_OK);
    assert!(call_reset_x(b, recording_allocator) == object::S_OK, "B resets on A's allocator");
    let state_b = unsafe { &*b.cast::<ConsoleList>() };
    assert!(state_b.recording_open() && !state_b.faulted());
    // Submission of the already-closed A: no second close, ready to execute.
    let state_a = unsafe { &mut *a.cast_mut().cast::<ConsoleList>() };
    assert!(state_a.native_closed());
    assert!(crate::console::queue::Submitted::close_for_submission(state_a).is_ok());
    assert!(state_a.ready_for_execute().is_ok());
    for list in [a, b] {
        let state = unsafe { &mut *list.cast_mut().cast::<ConsoleList>() };
        if state.recording_open() {
            state.close_native().expect("cleanup close");
        }
        state.retire_after_fence();
        object::release_boxed::<ConsoleList>(list);
    }
    object::release_boxed::<crate::console::allocator::ConsoleAllocator>(recording_allocator);
    assert_eq!(object::release_boxed::<ConsoleDevice>(console), 0);
}

/// A second `Close` in one generation is the named `console-list-already-closed`
/// (never a second host close), and a pool list still open at submission is
/// the named `pool-list-not-closed` (the submission never closes a pool list).
#[test]
fn a_pool_list_double_close_and_an_open_submission_stop_by_name() {
    let (_device, console) = console_on_host();
    let pool_allocator = typed_allocator(console, 0);
    let list = pool_list(console, 0, pool_allocator);
    object::release_boxed::<crate::console::allocator::ConsoleAllocator>(pool_allocator);
    let recording_allocator = direct_allocator(console);
    // Creation `Close` (generation 0) is the title's flag.
    {
        let state = unsafe { &mut *list.cast_mut().cast::<ConsoleList>() };
        assert!(state.title_close().is_ok());
        assert!(!state.native_closed());
    }
    assert!(call_reset_x(list, recording_allocator) == object::S_OK);
    let state = unsafe { &mut *list.cast_mut().cast::<ConsoleList>() };
    let error = crate::console::queue::Submitted::close_for_submission(state).unwrap_err();
    assert_eq!(shape_of(&error), "pool-list-not-closed");
    assert!(state.recording_open(), "the submission did not close it");
    state.title_close().expect("hand-off close");
    let error = state.title_close().unwrap_err();
    assert_eq!(shape_of(&error), "console-list-already-closed");
    assert!(state.ready_for_execute().is_ok());
    state.retire_after_fence();
    object::release_boxed::<ConsoleList>(list);
    object::release_boxed::<crate::console::allocator::ConsoleAllocator>(recording_allocator);
    assert_eq!(object::release_boxed::<ConsoleDevice>(console), 0);
}

/// Calls the list's `ResetX(allocator, 0, 0)` slot (`0x458`) as the title
/// does.
fn call_reset_x(list: This, allocator: This) -> HRESULT {
    let slot: extern "system" fn(This, This, This, usize) -> HRESULT =
        unsafe { std::mem::transmute(list_entry(list, 0x458)) };
    slot(list, allocator, std::ptr::null(), 0)
}

/// Calls the list's `Reset(allocator, pipeline)` slot through its table.
fn call_reset(list: This, allocator: This, pipeline: This) -> HRESULT {
    let slot: extern "system" fn(This, This, This) -> HRESULT =
        unsafe { std::mem::transmute(list_entry(list, 0x50)) };
    slot(list, allocator, pipeline)
}
