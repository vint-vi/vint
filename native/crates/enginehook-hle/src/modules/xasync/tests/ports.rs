use super::*;

#[test]
pub(super) fn the_task_queue_table_has_room_after_its_last_method() {
    crate::modules::xgameruntime::assert_room(&super::VTABLE, 31);
}


#[test]
pub(super) fn time_sensitivity_is_per_thread() {
    type Set = extern "system" fn(This, bool) -> HRESULT;
    type Is = extern "system" fn(This) -> bool;
    let (set, is) = (slot::<Set>(0xd8), slot::<Is>(0xf0));
    assert!(!is(&OBJECT), "off until set");
    assert_eq!(set(&OBJECT, true), S_OK);
    assert!(is(&OBJECT));
    assert!(!std::thread::spawn(move || is(&OBJECT)).join().unwrap(), "another thread");
    set(&OBJECT, false);
    assert!(!is(&OBJECT));
}

pub(super) static RAN: AtomicU32 = AtomicU32::new(0);
pub(super) extern "system" fn count(context: *mut c_void, canceled: bool) {
    RAN.fetch_add(
        if canceled { 100 } else { context as u32 },
        Ordering::SeqCst,
    );
}

#[test]
pub(super) fn manual_ports_run_callbacks_when_dispatched() {
    type Create = extern "system" fn(This, u32, u32, *mut *const Queue) -> HRESULT;
    type Submit = extern "system" fn(This, *const Queue, u32, *mut c_void, Callback) -> HRESULT;
    type Dispatch = extern "system" fn(This, *const Queue, u32, u32) -> bool;
    type Close = extern "system" fn(This, *const Queue);
    let this: This = &OBJECT;
    let mut q = std::ptr::null();
    assert_eq!(slot::<Create>(0x60)(this, 0, 0, &mut q), S_OK);
    assert_eq!(
        slot::<Submit>(0x90)(this, q, COMPLETION, 5 as *mut c_void, count),
        S_OK
    );
    assert_eq!(RAN.load(Ordering::SeqCst), 0, "manual: nothing runs yet");
    assert!(
        !slot::<Dispatch>(0x80)(this, q, WORK, 0),
        "work port is empty"
    );
    assert!(slot::<Dispatch>(0x80)(this, q, COMPLETION, 0));
    assert_eq!(RAN.load(Ordering::SeqCst), 5);
    assert!(!slot::<Dispatch>(0x80)(this, q, COMPLETION, 0));
    slot::<Close>(0x88)(this, q);
}

pub(super) extern "system" fn provider(op: u32, data: *const ProviderData) -> HRESULT {
    let data = unsafe { &*data };
    match op {
        OP_BEGIN => XAsyncSchedule(data.block, 0),
        OP_DO_WORK => {
            XAsyncComplete(data.block, S_OK, 8);
            S_OK
        }
        OP_GET_RESULT => {
            unsafe { data.buffer.cast::<u64>().write(data.context as u64) };
            S_OK
        }
        _ => S_OK,
    }
}
