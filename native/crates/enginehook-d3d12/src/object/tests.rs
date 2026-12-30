use super::*;
use std::sync::atomic::{AtomicUsize, Ordering};

const TAG: Iid = [1; 16];
const OTHER_TAG: Iid = [2; 16];
const NOBODYS: Iid = guid(0x189819f1, 0x1db6, 0x4b57, [0xbe; 8]);

/// A wrapper around the object prefix, exactly as a device or list wrapper
/// embeds it.
#[repr(C)]
struct TestObject {
    object: Object,
}

// SAFETY: `#[repr(C)]` with the `Object` first, which the offset asserts.
unsafe impl HasObjectHeader for TestObject {
    const OFFSET: usize = std::mem::offset_of!(TestObject, object);
}
const _: () = object_header_at_zero::<TestObject>();

type Query = extern "system" fn(This, *const Iid, *mut This) -> HRESULT;
type Ref = extern "system" fn(This) -> u32;

fn test_object() -> This {
    static TABLE: Table<4> = Table({
        let mut functions = missing_table::<0, 4>();
        functions[0] = query as *const ();
        functions
    });
    Box::into_raw(Box::new(TestObject {
        object: Object::new(&TABLE),
    }))
    .cast()
}

extern "system" fn query(this: This, iid: *const Iid, out: *mut This) -> HRESULT {
    answer(iid, is(iid, &[TAG]).then_some(this), out)
}

fn slot<F: Copy>(object: This, offset: usize) -> F {
    let f = unsafe { *(*object).functions.add(offset) };
    unsafe { std::mem::transmute_copy(&f) }
}

fn query_of(object: This, iid: &Iid) -> (HRESULT, This) {
    let mut found: This = std::ptr::null();
    let hr = slot::<Query>(object, 0)(object, iid, &mut found);
    (hr, found)
}

#[test]
fn add_ref_and_release_balance_through_the_table() {
    let object = test_object();
    let add = slot::<Ref>(object, 1);
    let release = slot::<Ref>(object, 2);
    assert_eq!(add(object), 1);
    assert_eq!(add(object), 2);
    assert_eq!(add(object), 3);
    assert_eq!(release(object), 2);
    assert_eq!(release(object), 1);
    assert_eq!(release(object), 0);
    assert_eq!(release(object), 0, "release never underflows");
    assert!(!is_alive(object));
    drop(unsafe { Box::from_raw(object.cast_mut().cast::<TestObject>()) });
}

#[test]
fn query_interface_accepts_its_own_iid() {
    let object = test_object();
    assert_eq!(unsafe { &*object }.refs(), 0);
    assert_eq!(query_of(object, &TAG), (S_OK, object));
    assert_eq!(unsafe { &*object }.refs(), 1, "the answer bumps the ref");
    assert_eq!(slot::<Ref>(object, 2)(object), 0);
    drop(unsafe { Box::from_raw(object.cast_mut().cast::<TestObject>()) });
}

#[test]
fn query_interface_accepts_iunknown() {
    let object = test_object();
    assert_eq!(query_of(object, &IUNKNOWN), (S_OK, object));
    assert_eq!(slot::<Ref>(object, 2)(object), 0);
    drop(unsafe { Box::from_raw(object.cast_mut().cast::<TestObject>()) });
}

#[test]
fn query_interface_stops_on_an_unknown_iid_by_name() {
    let object = test_object();
    for iid in [OTHER_TAG, NOBODYS, [0; 16]] {
        // The slot is `extern "system"`: a stop cannot unwind out of it, so
        // the test drives the `answer` the slot calls.
        let mut out: This = std::ptr::null();
        let text = stop_text(|| answer(&iid, is(&iid, &[TAG]).then_some(object), &mut out));
        assert!(text.contains("refusal=object-interface-unported"), "{text}");
        assert!(text.contains(&guid_text(&iid)), "the stop names the IID: {text}");
        assert_eq!(unsafe { &*object }.refs(), 0, "a refusal adds no reference");
    }
    drop(unsafe { Box::from_raw(object.cast_mut().cast::<TestObject>()) });
}

#[test]
fn the_display_mode_probe_is_the_one_expected_decline_of_the_device() {
    assert_eq!(guid_text(&IDXGI_DEVICE), "54ec77fa-1377-44e6-8c32-88fd5f44c84c");
    // A stand-in whose first word is the device table: `table_name` reads
    // nothing else.
    let device = [crate::console::device::TABLE.0.as_ptr() as usize, 0usize];
    let this: This = device.as_ptr().cast();
    let mut out: This = this;
    assert_eq!(decline(this, &IDXGI_DEVICE, &mut out), E_NOINTERFACE);
    assert!(out.is_null(), "the decline nulls the out");
    assert_eq!(decline(this, &IDXGI_DEVICE, std::ptr::null_mut()), E_NOINTERFACE);
    // The same IID asked of any other object is not documented: it stops.
    let text = stop_text(|| decline(std::ptr::null(), &IDXGI_DEVICE, &mut out));
    assert!(text.contains("object-interface-unported") && text.contains("object=object"), "{text}");
    // Another IID asked of the device stops and names the device.
    let text = stop_text(|| decline(this, &NOBODYS, &mut out));
    assert!(text.contains("object=device"), "{text}");
    let text = stop_text(|| decline(this, std::ptr::null(), &mut out));
    assert!(text.contains("iid=") && text.contains("null"), "{text}");
}

#[test]
fn answer_writes_the_object_and_bumps_the_ref() {
    let object = test_object();
    let mut out: This = std::ptr::null();
    assert_eq!(answer(&TAG, Some(object), &mut out), S_OK);
    assert_eq!(out, object);
    assert_eq!(unsafe { &*object }.refs(), 1);
    assert_eq!(answer(&TAG, Some(object), &mut out), S_OK);
    assert_eq!(unsafe { &*object }.refs(), 2);
    assert_eq!(slot::<Ref>(object, 2)(object), 1);
    assert_eq!(slot::<Ref>(object, 2)(object), 0);
    drop(unsafe { Box::from_raw(object.cast_mut().cast::<TestObject>()) });
}

#[test]
fn answer_refuses_a_null_out() {
    let object = test_object();
    assert_eq!(answer(&TAG, Some(object), std::ptr::null_mut()), E_POINTER);
    assert_eq!(
        unsafe { &*object }.refs(),
        0,
        "a refused out hands out no reference"
    );
    drop(unsafe { Box::from_raw(object.cast_mut().cast::<TestObject>()) });
}

#[test]
fn answer_decides_the_iid_before_the_out_pointer() {
    // One order everywhere: the IID gate first, so an unserved IID stops by
    // name even when the caller gave nowhere to put the answer, and a served
    // IID with a null out is `E_POINTER`.
    let text = stop_text(|| answer(&TAG, None, std::ptr::null_mut()));
    assert!(text.contains("object-interface-unported"), "{text}");

    let object = test_object();
    let mut out: This = object;
    let text = stop_text(|| answer(&TAG, None, &mut out));
    assert!(text.contains("object-interface-unported"), "{text}");
    assert_eq!(unsafe { &*object }.refs(), 0);
    drop(unsafe { Box::from_raw(object.cast_mut().cast::<TestObject>()) });
}

#[test]
fn hand_out_publishes_a_boxed_object_and_its_ref() {
    static TABLE: Table<4> = Table(boxed_table::<TestObject, 4>());
    let mut out: This = std::ptr::null();
    let object = TestObject {
        object: Object::new(&TABLE),
    };
    assert_eq!(hand_out(object, &TAG, &[TAG], &mut out), S_OK);
    assert!(!out.is_null());
    assert_eq!(unsafe { &*out }.refs(), 1);
    // The box `hand_out` made is the only allocation, and the table's
    // release frees it: `out` is never read after that call.
    assert_eq!(slot::<Ref>(out, 2)(out), 0);
}

#[test]
fn boxed_table_installs_the_freeing_release() {
    static TABLE: Table<4> = Table(boxed_table::<TestObject, 4>());
    assert_eq!(TABLE.0[0], no_interface as *const ());
    assert_eq!(TABLE.0[1], add_ref as *const ());
    assert_eq!(
        TABLE.0[RELEASE], release_boxed::<TestObject> as *const (),
        "the published table frees the type it was built for"
    );
    assert_ne!(TABLE.0[RELEASE], release as *const ());
}

/// A wrapper whose drop is counted, so the boxed final release can be
/// proved to free it once and only once.
#[repr(C)]
struct Counted {
    object: Object,
    drops: &'static AtomicUsize,
}

// SAFETY: `#[repr(C)]` with the `Object` first, which the offset asserts.
unsafe impl HasObjectHeader for Counted {
    const OFFSET: usize = std::mem::offset_of!(Counted, object);
}
const _: () = object_header_at_zero::<Counted>();

impl Drop for Counted {
    fn drop(&mut self) {
        self.drops.fetch_add(1, Ordering::SeqCst);
    }
}

/// The published table of a counted wrapper: the only way to get a freeing
/// `Release` is `boxed_table`, so the entry names the same type the box is.
static COUNTED_TABLE: Table<4> = Table(boxed_table::<Counted, 4>());

/// A wrapper whose table is the base one: its `Release` is the counting
/// half, so a publish would leak the box. `hand_out` must refuse it.
#[repr(C)]
struct Forgetful {
    object: Object,
    drops: &'static AtomicUsize,
}

// SAFETY: `#[repr(C)]` with the `Object` first, which the offset asserts.
unsafe impl HasObjectHeader for Forgetful {
    const OFFSET: usize = std::mem::offset_of!(Forgetful, object);
}
const _: () = object_header_at_zero::<Forgetful>();

impl Drop for Forgetful {
    fn drop(&mut self) {
        self.drops.fetch_add(1, Ordering::SeqCst);
    }
}

/// The table a forgetful wrapper carries: `missing_table`'s `Release`,
/// untouched, which frees nothing.
static FORGETFUL_TABLE: Table<4> = Table(missing_table::<0, 4>());

#[test]
fn hand_out_refuses_a_table_whose_release_does_not_free() {
    static DROPS: AtomicUsize = AtomicUsize::new(0);
    let mut out: This = std::ptr::null();
    let panic = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        hand_out(
            Forgetful {
                object: Object::new(&FORGETFUL_TABLE),
                drops: &DROPS,
            },
            &TAG,
            &[TAG],
            &mut out,
        )
    }))
    .expect_err("a table whose Release frees nothing is never published");
    let message = panic
        .downcast_ref::<String>()
        .map(String::as_str)
        .or_else(|| panic.downcast_ref::<&str>().copied())
        .unwrap_or_default();
    assert!(
        message.starts_with("STRICT STOP seam=console/object refusal=object-release-not-boxed wrapper="),
        "the refusal is a named stop: {message}"
    );
    assert!(out.is_null(), "the refusal publishes nothing");
    assert_eq!(
        DROPS.load(Ordering::SeqCst),
        1,
        "the object is dropped once and no box is leaked"
    );
}

#[test]
fn release_boxed_drops_the_box_once_on_the_final_release() {
    static DROPS: AtomicUsize = AtomicUsize::new(0);
    let mut out: This = std::ptr::null();
    let object = Counted {
        object: Object::new(&COUNTED_TABLE),
        drops: &DROPS,
    };
    assert_eq!(hand_out(object, &TAG, &[TAG], &mut out), S_OK);
    let add = slot::<Ref>(out, 1);
    let release = slot::<Ref>(out, 2);
    assert_eq!(add(out), 2);
    assert_eq!(DROPS.load(Ordering::SeqCst), 0);
    assert_eq!(release(out), 1, "a counted release frees nothing");
    assert_eq!(DROPS.load(Ordering::SeqCst), 0);
    assert_eq!(release(out), 0, "the final release frees the box");
    // The box is freed by that call: `out` is never read again, and the
    // drop count is read from this test's own static, not from the wrapper.
    // The only free is the one this test's release performed.
    assert_eq!(DROPS.load(Ordering::SeqCst), 1, "freed exactly once");
    // A second release at zero is proved on a live box by
    // `release_boxed_at_zero_is_a_named_stop`: calling it here would pass a
    // freed pointer and read memory the free already gave back.
}

#[test]
fn release_boxed_at_zero_is_a_named_stop() {
    // A live box whose count is already zero: `release_boxed` takes the
    // `Err(_)` arm and stops by name (`object-over-release`) without forming
    // a `Box`, so the test still owns and frees the box itself.
    static DROPS: AtomicUsize = AtomicUsize::new(0);
    let object = Box::new(Counted {
        object: Object::new(&COUNTED_TABLE),
        drops: &DROPS,
    });
    let this = &object.object as *const Object as usize;
    object.object.refs.store(0, Ordering::SeqCst);
    let stopped = std::panic::catch_unwind(|| release_boxed::<Counted>(this as This)).unwrap_err();
    let text = stopped.downcast_ref::<String>().cloned().unwrap_or_default();
    assert!(text.contains("object-over-release"), "{text}");
    assert_eq!(DROPS.load(Ordering::SeqCst), 0, "no free at zero");
    drop(object);
    assert_eq!(DROPS.load(Ordering::SeqCst), 1, "the test's own free ran once");
}

#[test]
fn hand_out_refuses_an_unknown_iid() {
    static TABLE: Table<4> = Table(missing_table::<0, 4>());
    let mut out: This = std::ptr::null();
    let object = TestObject {
        object: Object::new(&TABLE),
    };
    let text = stop_text(|| hand_out(object, &OTHER_TAG, &[TAG], &mut out));
    assert!(text.contains("object-interface-unported"), "{text}");
    assert!(out.is_null());
}

#[test]
fn hand_out_decides_the_iid_before_the_out_pointer() {
    static TABLE: Table<4> = Table(missing_table::<0, 4>());
    // The IID gate comes first: an unserved IID stops by name even when the
    // caller gave nowhere to put the object.
    let object = TestObject {
        object: Object::new(&TABLE),
    };
    let text = stop_text(|| hand_out(object, &OTHER_TAG, &[TAG], std::ptr::null_mut()));
    assert!(text.contains("object-interface-unported"), "{text}");
}

#[test]
fn hand_out_without_an_out_answers_e_pointer() {
    static TABLE: Table<4> = Table(missing_table::<0, 4>());
    static DROPS: AtomicUsize = AtomicUsize::new(0);
    let object = Counted {
        object: Object::new(&TABLE),
        drops: &DROPS,
    };
    // A served IID with nowhere to put the object is `E_POINTER`, never
    // `S_FALSE`: `SUCCEEDED(S_FALSE)` is true, so a caller would proceed
    // with an unwritten out pointer. The refusal boxes nothing, so the
    // object it was given is dropped once and published nowhere.
    assert_eq!(
        hand_out(object, &TAG, &[TAG], std::ptr::null_mut()),
        E_POINTER
    );
    assert_eq!(DROPS.load(Ordering::SeqCst), 1, "no box, one drop");
}

#[test]
fn a_missing_slot_is_its_own_named_unported_stop() {
    // Each slot past the object methods is the per-slot stop, so the name
    // carries the exact offset; the stop itself aborts at the FFI edge and is
    // not called here.
    let table = missing_table::<0, { console_slots::TABLE }>();
    assert_eq!(table[3], unported_entry::<3>());
    assert_eq!(table[0x88 / 8], unported_entry::<{ 0x88 / 8 }>());
    assert_eq!(table[159], unported_entry::<159>());
    assert_ne!(table[3], table[4], "every slot names its own offset");
    assert_eq!(unported_name("queue", 0x88 / 8), "console-slot-unported:queue:0x88");
    assert_eq!(unported_name("list", 0x3f8 / 8), "console-slot-unported:list:0x3f8");
}

#[test]
fn the_unported_stop_names_the_console_table_by_its_pointer() {
    let object = test_object();
    assert_eq!(table_name(object), "object");
    drop(unsafe { Box::from_raw(object.cast_mut().cast::<TestObject>()) });
    assert_eq!(table_name(std::ptr::null()), "object");
    let list: *const *const () = crate::console::list::TABLE.0.as_ptr();
    let this: This = std::ptr::from_ref(&list).cast();
    assert_eq!(table_name(this), "list");
    let queue: *const *const () = crate::console::queue::TABLE.0.as_ptr();
    let this: This = std::ptr::from_ref(&queue).cast();
    assert_eq!(table_name(this), "queue");
}

#[test]
fn a_published_table_keeps_the_unported_stops_past_the_object_methods() {
    static TABLE: Table<{ console_slots::DEVICE }> =
        Table(boxed_table::<TestObject, { console_slots::DEVICE }>());
    let base = missing_table::<0, { console_slots::DEVICE }>();
    for index in 3..console_slots::DEVICE {
        assert!(!TABLE.0[index].is_null(), "entry {index}");
        assert_eq!(TABLE.0[index], base[index], "entry {index}");
    }
}

#[test]
fn missing_table_keeps_add_ref_and_release_at_their_slots() {
    let table = missing_table::<0, { console_slots::TABLE }>();
    assert_eq!(table.len(), console_slots::TABLE);
    assert_eq!(table[0], no_interface as *const ());
    assert_eq!(table[1], add_ref as *const ());
    assert_eq!(table[2], release as *const ());
    assert!(table.iter().all(|entry| !entry.is_null()));
}

#[test]
fn missing_table_query_interface_stops_by_name() {
    // Slot 0 is QueryInterface for an object that serves no interface: no IID
    // is served and none is a documented decline of an unnamed object, so
    // every query is the named stop, never the `E_NOTIMPL` of an
    // unimplemented method.
    let table = missing_table::<0, { console_slots::TABLE }>();
    assert_eq!(table[0], no_interface as *const ());
    // Slot 0 is `extern "system"`: a stop cannot unwind out of it, so the
    // test drives the `answer(iid, None, out)` it is.
    let this: This = std::ptr::null();
    for iid in [OTHER_TAG, IUNKNOWN] {
        let mut out: This = this;
        let text = stop_text(|| answer(&iid, None, &mut out));
        assert!(text.contains("object-interface-unported"), "{text}");
    }
    let text = stop_text(|| answer(&OTHER_TAG, None, std::ptr::null_mut()));
    assert!(text.contains("object-interface-unported"), "the IID is decided before the out: {text}");
}

#[test]
fn the_slot_count_asserts_hold() {
    assert_eq!(console_slots::IUNKNOWN, 3);
    assert!(console_slots::IUNKNOWN <= console_slots::ALLOCATOR);
    assert!(console_slots::ALLOCATOR <= console_slots::QUEUE);
    assert!(console_slots::QUEUE <= console_slots::DEVICE);
    assert!(console_slots::DEVICE <= console_slots::LIST);
    assert!(console_slots::LIST <= console_slots::TABLE);
    assert_eq!(
        slots(&Table::<{ console_slots::TABLE }>([std::ptr::null(); 160])),
        160
    );
    // A table longer than the console's 160 slots is refused at compile
    // time: `missing_table`'s `assert!` runs in a `const` context.
    assert_eq!(missing_table::<0, 3>()[1], add_ref as *const ());
}

#[test]
fn the_object_prefix_is_the_com_layout() {
    use std::mem::{offset_of, size_of};
    assert_eq!(offset_of!(TestObject, object), 0);
    assert_eq!(offset_of!(Object, functions), 0);
    assert_eq!(offset_of!(Object, bits), size_of::<usize>());
    assert_eq!(
        offset_of!(Object, refs),
        size_of::<usize>() + size_of::<u32>()
    );
    // The boxed wrappers state the same offset the layout shows, which is
    // what `release_boxed` relies on to form the box from the header.
    assert_eq!(<TestObject as HasObjectHeader>::OFFSET, 0);
    assert_eq!(<Counted as HasObjectHeader>::OFFSET, 0);
    assert_eq!(offset_of!(Counted, object), 0);
}

#[test]
fn guids_round_trip_through_text() {
    let g = guid(
        0x189819f1,
        0x1db6,
        0x4b57,
        [0xbe, 0x54, 0x18, 0x21, 0x33, 0x9b, 0x85, 0xf7],
    );
    assert_eq!(g[..4], [0xf1, 0x19, 0x98, 0x18]);
    assert_eq!(guid_text(&g), "189819f1-1db6-4b57-be54-1821339b85f7");
    assert_eq!(guid_text(&IUNKNOWN), "00000000-0000-0000-c000-000000000046");
}
