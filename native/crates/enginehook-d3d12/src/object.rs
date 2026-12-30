//! The object base a native device or list wrapper answers with: the COM
//! shape the host ABI reads, and nothing about the object that owns it.
//!
//! A wrapper that stands in place of a host object is read by callers that
//! know only the COM invariant: a pointer to a vtable, `AddRef` at slot 1,
//! `Release` at slot 2, `QueryInterface` at slot 0. [`Object`] is that prefix
//! — the function table, the kind bits and one refcount `AtomicU32` — laid out
//! `#[repr(C)]`, so a `#[repr(C)]` wrapper that puts it first hands the host
//! exactly that shape.
//!
//! [`answer`] is the one-place implementation of the invariant: it writes the
//! object into the caller's out pointer and bumps the ref for the interface it
//! just handed out. An IID the object does not serve is [`decline`]d: a
//! documented [`EXPECTED_DECLINES`] entry answers `E_NOINTERFACE` and nulls the
//! out (logged once); any other IID is the named STRICT STOP
//! `object-interface-unported`. The IID is decided first and the out pointer
//! second, in that order and in both [`answer`] and [`hand_out`].
//! [`hand_out`] adds the IID gate and a fresh box on top of it.
//!
//! [`missing_table`] fills a table for an object that serves no interface of
//! its own: slot 0 (QueryInterface) declines every IID (an unlisted one stops
//! by name), and every slot past the object methods is the named
//! stop `console-slot-unported:<table>:<offset>`. A method the wrapper does not
//! implement never answers an `HRESULT` the title could ignore. A wrapper
//! that serves interfaces replaces slot 0 with its own
//! QueryInterface, which is the only place an IID is accepted.
//! [`console_slots::TABLE`] is the console's 160-entry slot count; a table
//! longer than that describes an object the source ABI never had.
//!
//! [`missing_table`] carries the counting [`release`], which frees nothing: a
//! boxed wrapper published by [`hand_out`] must carry
//! [`release_boxed`]`::<T>` instead, or every release leaks the box and the
//! host handles it owns. [`boxed_table`] builds that table for a wrapper, and
//! [`hand_out`] refuses a table that carries the counting half before it boxes
//! anything.
//!
//! The layout is constant across the hardware: the object records no title
//! address, module base or snapshot address. The module's own device, queue
//! and list facts live at their own seams; this file knows only the COM shape.

use std::sync::atomic::{AtomicU32, Ordering};

/// The host's status type.
pub type HRESULT = i32;

/// The call succeeded.
pub const S_OK: HRESULT = 0;
/// The call succeeded and the answer is not the default one.
pub const S_FALSE: HRESULT = 1;
/// The method is not implemented by this object.
pub const E_NOTIMPL: HRESULT = 0x8000_4001_u32 as i32;
/// The object does not serve the requested interface.
pub const E_NOINTERFACE: HRESULT = 0x8000_4002_u32 as i32;
/// The caller passed a null pointer where an output was required.
pub const E_POINTER: HRESULT = 0x8000_4003_u32 as i32;
/// The caller passed an argument the method cannot accept.
pub const E_INVALIDARG: HRESULT = 0x8007_0057_u32 as i32;

/// `IUnknown`: every object answers it, and the IID is all zeroes but for the
/// last byte.
pub const IUNKNOWN: Iid = guid(0, 0, 0, [0xc0, 0, 0, 0, 0, 0, 0, 0x46]);

/// An interface identifier, in the byte order the host compares it in: the
/// first three fields little-endian, the last eight bytes as written.
pub type Iid = [u8; 16];

/// Builds an [`Iid`] from its four fields.
pub const fn guid(a: u32, b: u16, c: u16, d: [u8; 8]) -> Iid {
    let (a, b, c) = (a.to_le_bytes(), b.to_le_bytes(), c.to_le_bytes());
    [
        a[0], a[1], a[2], a[3], b[0], b[1], c[0], c[1], d[0], d[1], d[2], d[3], d[4], d[5], d[6],
        d[7],
    ]
}

/// The IID as the text a report prints.
pub fn guid_text(g: &Iid) -> String {
    let a = u32::from_le_bytes([g[0], g[1], g[2], g[3]]);
    let b = u16::from_le_bytes([g[4], g[5]]);
    let c = u16::from_le_bytes([g[6], g[7]]);
    let d: String = g[8..].iter().map(|x| format!("{x:02x}")).collect();
    format!("{a:08x}-{b:04x}-{c:04x}-{}-{}", &d[..4], &d[4..])
}

/// Whether `iid` names `IUnknown` or one of `known`. A null pointer serves
/// nothing.
pub fn is(iid: *const Iid, known: &[Iid]) -> bool {
    unsafe { iid.as_ref() }.is_some_and(|i| *i == IUNKNOWN || known.contains(i))
}

/// The COM prefix: the object's function table, its kind bits and its
/// refcount.
///
/// The table pointer must reference a `'static` table of entries with host
/// calling convention. A wrapper embeds this first in a `#[repr(C)]` struct
/// and never moves it: `hand_out` boxes it and the address is the object's
/// identity.
#[repr(C)]
pub struct Object {
    functions: *const *const (),
    bits: u32,
    refs: AtomicU32,
}
// SAFETY: the table is `'static`, the bits are written once and the refcount is
// the only mutable field, an atomic.
unsafe impl Sync for Object {}

impl Object {
    /// An object answering `table`, unreferenced and without kind bits.
    pub const fn new<const N: usize>(table: &'static Table<N>) -> Self {
        Object {
            functions: table.0.as_ptr(),
            bits: 0,
            refs: AtomicU32::new(0),
        }
    }

    /// The object's kind bits, as its constructor set them.
    pub fn bits(&self) -> u32 {
        self.bits
    }

    /// The object's current reference count.
    pub fn refs(&self) -> u32 {
        self.refs.load(Ordering::Acquire)
    }
}

/// The `this` pointer of a wrapper's vtable slot: the object prefix.
pub type This = *const Object;

/// A function table with `N` slots, entry 0 `QueryInterface`, 1 `AddRef` and
/// 2 `Release`.
#[repr(transparent)]
pub struct Table<const N: usize>(pub [*const (); N]);
// SAFETY: the entries are immutable host-call function pointers.
unsafe impl<const N: usize> Sync for Table<N> {}

/// The table's slot count.
pub const fn slots<const N: usize>(_: &Table<N>) -> usize {
    N
}

/// The console's slot counts: the console ABI's fixed vtable lengths per
/// object kind.
pub mod console_slots {
    /// The table every object starts with.
    pub const TABLE: usize = 160;
    /// `IUnknown`: QueryInterface, AddRef, Release.
    pub const IUNKNOWN: usize = 3;
    /// The device's full table, before any interface above the base one.
    pub const DEVICE: usize = 139;
    /// The command queue's table.
    pub const QUEUE: usize = 38;
    /// The command allocator's table.
    pub const ALLOCATOR: usize = 10;
    /// The command list's table.
    pub const LIST: usize = 150;
}

/// `AddRef`: increments the count and answers the new value.
pub fn add_ref(this: This) -> u32 {
    unsafe { &*this }.refs.fetch_add(1, Ordering::Relaxed) + 1
}

/// `Release`: decrements the count, never below zero, and answers the value
/// left.
///
/// This is the counting half of `Release`, for an object that is never freed
/// (a static one). A boxed object's `Release` is [`release_boxed`], which
/// performs the final `1 -> 0` and frees the box exactly once. A table that
/// carries this entry is never published by [`hand_out`]: it would leak.
pub fn release(this: This) -> u32 {
    let refs = &unsafe { &*this }.refs;
    // The value this call left, from its own update: a second load could
    // answer another thread's count.
    match refs.try_update(Ordering::Relaxed, Ordering::Relaxed, |n| n.checked_sub(1)) {
        Ok(before) => before - 1,
        Err(_) => 0,
    }
}

/// A wrapper whose [`Object`] header is its first field.
///
/// `release_boxed` forms the box from the header's address, so the header must
/// start the wrapper: `#[repr(C)]` with an `Object` at offset zero. A wrapper
/// states that fact by implementing this trait with the offset it asserts, and
/// `object_header_at_zero` proves the value is zero at compile time.
///
/// # Safety
/// `Self` is `#[repr(C)]` and its first field is an [`Object`], so the header
/// address and the box address are the same.
pub unsafe trait HasObjectHeader: 'static {
    /// The byte offset of the [`Object`] header inside `Self`; zero for every
    /// boxed wrapper.
    const OFFSET: usize = 0;
}

/// A compile-time check that `T`'s header is at offset zero.
///
/// A wrapper places `const _: () = object_header_at_zero::<Self>();` beside its
/// `HasObjectHeader` implementation, so a header that is not first fails the
/// build instead of failing a release.
pub const fn object_header_at_zero<T: HasObjectHeader>() {
    assert!(T::OFFSET == 0, "the Object header must be the box's first field");
}

/// Boxes `object`, whose header is its first field, for [`release_boxed`] to
/// free. Every box this layer publishes is made here, so a measuring build
/// reads the live boxes of each type (`mem-detail.tsv`, `cache live.*`).
pub fn boxed<T>(object: T) -> This {
    crate::machine::memory::live_objects::made(std::any::type_name::<T>());
    Box::into_raw(Box::new(object)).cast()
}

/// `Release` for an object [`hand_out`] boxed: decrements the count, and on
/// the final `1 -> 0` frees the box exactly once and answers zero.
///
/// `T` is the wrapper the object prefix lives in, passed first in its
/// `#[repr(C)]` layout, so `this` is the box's address. The box is dropped on
/// the one successful `1 -> 0`, never a second time. The decrement and the
/// decision share one `fetch_update`, so two racing final releases cannot both
/// observe `1`.
///
/// A release that finds the count already zero is the caller's over-release:
/// the named STRICT STOP `object-over-release`, before any `Box` is formed or
/// anything written. It is never answered as a harmless zero: after the final
/// release the box is freed, so the count such a call reads is freed memory.
/// The stop ends the process at the first read that proves the caller's count
/// wrong; no counter can make that read itself safe without a live-box
/// registry on every release.
///
/// The box's drop contract: `T::drop` is the only cleanup. There is no
/// private-data hook and no per-object teardown this layer could run, so every
/// host handle a wrapper owns must be released by its own `Drop`, exactly once,
/// when the box is dropped here.
///
/// A static object keeps [`release`]; this is the freeing half, for the boxes
/// `hand_out` publishes. `hand_out` and this function assume the same layout;
/// a wrapper registers it with [`HasObjectHeader`] and
/// [`object_header_at_zero`].
pub fn release_boxed<T: 'static>(this: This) -> u32 {
    #[cfg(feature = "telemetry")]
    if std::any::TypeId::of::<T>() == std::any::TypeId::of::<crate::pipeline::PipelineObject>() {
        enginehook_telemetry::count!(crate::pipeline::OBJECT_RELEASED);
    }
    let refs = &unsafe { &*this }.refs;
    match refs.try_update(Ordering::AcqRel, Ordering::Acquire, |n| n.checked_sub(1)) {
        Ok(1) => {
            drop(unsafe { Box::from_raw(this.cast_mut().cast::<T>()) });
            crate::machine::memory::live_objects::freed(std::any::type_name::<T>());
            0
        }
        Ok(n) => n - 1,
        Err(_) => over_release(),
    }
}

/// A boxed object released after its count reached zero.
pub const OVER_RELEASE: enginehook_contract::refusal::Refusal =
    enginehook_contract::refusal::Refusal::new("object-over-release");

/// The stop behind an over-release, out of line: the release stays one
/// `fetch_update`. No `Box` is formed and nothing is written.
#[cold]
#[inline(never)]
fn over_release() -> ! {
    enginehook_contract::refusal::stop("console/object", OVER_RELEASE)
}

/// Whether the object holds at least one reference.
pub fn is_alive(this: This) -> bool {
    unsafe { &*this }.refs.load(Ordering::Acquire) > 0
}

/// Answers a `QueryInterface`: `found` is the object to hand out, or `None`
/// when the IID is not served.
///
/// The IID is decided first: a `None` is [`decline`]d whether or not `out` is
/// null, because the object has nothing to hand out for that IID. Only a served IID is checked against the out pointer, where a null
/// `out` is `E_POINTER` and writes nothing and adds no reference. A found
/// object is written into `out` and its refcount bumped by the reference this
/// call hands over.
///
/// A `None` that is not one of [`EXPECTED_DECLINES`] is the named STRICT STOP
/// `object-interface-unported` ([`decline`]); this entry knows no object, so
/// the stop names the table `object`. A query slot that has its `this` calls
/// [`query`] so the stop and the expected decline name the object.
pub fn answer(iid: *const Iid, found: Option<This>, out: *mut This) -> HRESULT {
    let Some(object) = found else {
        return decline(std::ptr::null(), iid, out);
    };
    if out.is_null() {
        return E_POINTER;
    }
    add_ref(object);
    unsafe { out.write(object) };
    S_OK
}

/// `IDXGIDevice` (`54ec77fa-1377-44e6-8c32-88fd5f44c84c`), the IID bytes.
pub const IDXGI_DEVICE: Iid =
    guid(0x54ec77fa, 0x1377, 0x44e6, [0x8c, 0x32, 0x88, 0xfd, 0x5f, 0x44, 0xc8, 0x4c]);

/// An interface the title asks of one console object by design and whose
/// refusal it handles on a documented branch: answered `E_NOINTERFACE`, logged
/// once with the object and the reason, counted by the slot as refused.
pub struct ExpectedDecline {
    /// The [`table_name`] of the only object the title asks it of.
    pub table: &'static str,
    /// The interface asked.
    pub iid: Iid,
    /// The interface's name, for the log.
    pub name: &'static str,
    /// The title's asker and its failure branch.
    pub why: &'static str,
}

/// The whitelist of documented declines. Anything else asked of a console
/// object stops by name (`object-interface-unported`).
pub static EXPECTED_DECLINES: [ExpectedDecline; 1] = [ExpectedDecline {
    table: "device",
    iid: IDXGI_DEVICE,
    name: "IDXGIDevice",
    // QI(IDXGIDevice) -> GetAdapter -> EnumOutputs(0) -> output +0xA8 mode list,
    // looking for a 120 Hz console mode. A failed QI returns before both stores:
    // the 120 Hz flag stays 0 (the 60 Hz row 16667/33333/.. us of the interval
    // table feeds `SetFrameIntervalX` 0x270, a counted no-op here) and the
    // refresh pair stays 0, which its readers guard (the others are telemetry).
    why: "display-mode probe: the console TV mode list; on failure the title keeps the 60 Hz \
          row and no refresh pair, and the swap chain owns pacing",
}];

/// One flag per [`EXPECTED_DECLINES`] entry: logged once.
static DECLINE_LOGGED: [std::sync::atomic::AtomicBool; 1] = [std::sync::atomic::AtomicBool::new(false)];

/// An interface asked of a console object that is neither served nor a
/// documented [`ExpectedDecline`].
pub const INTERFACE_UNPORTED: enginehook_contract::refusal::Refusal =
    enginehook_contract::refusal::Refusal::new("object-interface-unported");

/// `QueryInterface` for a slot that has its `this`: [`answer`] for a served
/// IID, [`decline`] (named by the object's table) for any other.
pub fn query(this: This, iid: *const Iid, found: Option<This>, out: *mut This) -> HRESULT {
    match found {
        Some(object) => answer(iid, Some(object), out),
        None => decline(this, iid, out),
    }
}

/// An IID the object does not serve: an [`EXPECTED_DECLINES`] entry for this
/// object's table answers `E_NOINTERFACE` and nulls `out` (logged once); any
/// other IID, a null IID included, is the named STRICT STOP
/// `object-interface-unported` with the object and the IID.
pub fn decline(this: This, iid: *const Iid, out: *mut This) -> HRESULT {
    let table = table_name(this);
    let Some(asked) = (unsafe { iid.as_ref() }) else {
        stop_interface(this, table, "null");
    };
    let Some(at) = EXPECTED_DECLINES
        .iter()
        .position(|d| d.table == table && d.iid == *asked)
    else {
        stop_interface(this, table, &guid_text(asked));
    };
    if !DECLINE_LOGGED[at].swap(true, Ordering::Relaxed) {
        let entry = &EXPECTED_DECLINES[at];
        tracing::info!(
            seam = "console/object",
            object = table,
            interface = entry.name,
            why = entry.why,
            "expected interface decline (logged once; the slot counter carries the rate)"
        );
    }
    if !out.is_null() {
        unsafe { out.write(std::ptr::null()) };
    }
    E_NOINTERFACE
}

/// The stop behind [`decline`], out of line.
#[cold]
#[inline(never)]
fn stop_interface(this: This, table: &'static str, iid: &str) -> ! {
    enginehook_contract::refusal::stop_with(
        "console/object",
        INTERFACE_UNPORTED,
        &[
            ("object", enginehook_contract::refusal::Value::Name(table)),
            ("this", enginehook_contract::refusal::hex(this as u64)),
            ("iid", enginehook_contract::refusal::Value::Show(&iid)),
        ],
    )
}

/// The STRICT STOP line `f` ends in, for a test of a named stop.
#[cfg(test)]
pub(crate) fn stop_text<R>(f: impl FnOnce() -> R) -> String {
    let stopped = std::panic::catch_unwind(std::panic::AssertUnwindSafe(f))
        .err()
        .expect("a named STRICT STOP");
    stopped.downcast_ref::<String>().cloned().unwrap_or_default()
}

/// Hands a fresh object out as `iid`: `S_OK` when `known` serves it, with the
/// object boxed and one reference added; an IID it does not serve is
/// [`decline`]d (no fresh object is ever an expected decline, so it stops).
///
/// The IID gate comes first, as in [`answer`]: an IID `known` does not serve is
/// declined even with a null `out`, because nothing is handed out for it.
/// A null `out` for a served IID is the same `E_POINTER` [`answer`] gives: COM
/// has no place to write, and `S_FALSE` would let a caller proceed with an
/// unwritten out pointer because `SUCCEEDED(S_FALSE)` is true. On refusal the
/// object is neither boxed nor published: every interface the object serves is
/// a handled request, and an unknown one leaves nothing behind.
///
/// The box this publishes is freed by [`release_boxed`] on the final release;
/// its vtable's `Release` slot must call that for `T`, not [`release`]. The
/// slot is checked against `release_boxed::<T>` before the box exists: a table
/// that carries the counting half is a named refusal and a stop
/// (`object-release-not-boxed`), because publishing it would leak the box and
/// every host handle the wrapper owns. [`boxed_table`] installs the freeing
/// entry, so a wrapper never writes it by hand.
pub fn hand_out<T: HasObjectHeader>(
    object: T,
    iid: *const Iid,
    known: &[Iid],
    out: *mut This,
) -> HRESULT {
    if !is(iid, known) {
        return answer(iid, None, out);
    }
    if out.is_null() {
        // The same answer `answer` gives a null out, decided before the box
        // exists so the refusal allocates nothing: no reference, no write.
        return E_POINTER;
    }
    // The header is the box's first field (`HasObjectHeader`), so the table
    // the host will read the published `Release` from is this object's own. A
    // wrapper that forgot to override the base table answers every release and
    // frees nothing; the box would leak with the handles it owns.
    let header: *const Object = std::ptr::from_ref(&object).cast();
    let releases = unsafe { *(*header).functions.add(RELEASE) };
    if releases != release_boxed::<T> as *const () {
        release_not_boxed(std::any::type_name::<T>());
    }
    answer(iid, Some(boxed(object)), out)
}

/// A table handed to [`hand_out`] whose `Release` is not the freeing one.
pub const RELEASE_NOT_BOXED: enginehook_contract::refusal::Refusal =
    enginehook_contract::refusal::Refusal::new("object-release-not-boxed");

/// The stop behind [`RELEASE_NOT_BOXED`], out of line. [`hand_out`] runs
/// inside the title's `extern "system"` calls: the stop's line is written and
/// flushed before anything unwinds, as every other named stop.
#[cold]
#[inline(never)]
fn release_not_boxed(wrapper: &'static str) -> ! {
    enginehook_contract::refusal::stop_with(
        "console/object",
        RELEASE_NOT_BOXED,
        &[("wrapper", enginehook_contract::refusal::Value::Name(wrapper))],
    )
}

/// The fourth argument of an unimplemented method slot: one register wide.
pub type Fourth = usize;

/// The answer of every slot a table leaves unported: the named
/// `STRICT STOP` `console-slot-unported:<table>:<offset>` through
/// [`enginehook_contract::refusal::stop`]. Never an `HRESULT` the title could
/// ignore: a console method no known call site reaches and no wrapper
/// implements stops at the call. `SLOT` is the table index; the
/// table is named from the object's own table pointer.
extern "system" fn unported<const SLOT: usize>(this: This, _: usize, _: usize, _: Fourth) -> HRESULT {
    stop_unported(this, SLOT)
}

/// The stop behind [`unported`], kept out of line so each slot body is a call.
#[cold]
#[inline(never)]
fn stop_unported(this: This, slot: usize) -> ! {
    let name = unported_name(table_name(this), slot);
    // The process stops here; the one formatted name is leaked to give the
    // refusal its `'static` name.
    let name: &'static str = Box::leak(name.into_boxed_str());
    enginehook_contract::refusal::stop_with(
        "console/object",
        enginehook_contract::refusal::Refusal::new(name),
        &[("this", enginehook_contract::refusal::hex(this as u64))],
    )
}

/// The refusal name of an unported slot: `console-slot-unported:<table>:<offset>`
/// with the byte offset.
pub fn unported_name(table: &str, slot: usize) -> String {
    format!("console-slot-unported:{table}:{:#x}", slot * 8)
}

/// The console table `this` answers with, by its table pointer: `list`,
/// `queue`, `device`, `fence`, or `object` for any other table.
pub fn table_name(this: This) -> &'static str {
    // SAFETY: a slot is only reached through a live object's table, whose
    // first word is that table pointer.
    let Some(table) = (unsafe { this.cast::<*const *const ()>().as_ref() }).copied() else {
        return "object";
    };
    if table == crate::console::list::TABLE.0.as_ptr() {
        "list"
    } else if table == crate::console::queue::TABLE.0.as_ptr() {
        "queue"
    } else if table == crate::console::device::TABLE.0.as_ptr() {
        "device"
    } else if table == crate::console::fence::TABLE.0.as_ptr() {
        "fence"
    } else {
        "object"
    }
}

/// The table entry of an unported slot at table index `slot`, for a test that
/// checks a wrapper left it to the base.
pub const fn unported_entry<const SLOT: usize>() -> *const () {
    unported::<SLOT> as *const ()
}

/// `QueryInterface` for an object that serves no interface of its own: every
/// IID is unserved, so the answer is `E_NOINTERFACE` and the out pointer, when
/// the caller gave one, is nulled. This is slot 0 of [`missing_table`].
extern "system" fn no_interface(_: This, iid: *const Iid, out: *mut This) -> HRESULT {
    answer(iid, None, out)
}

/// The console's 160 slots, every entry the named unported stop until a
/// wrapper fills it.
macro_rules! unported_slots {
    () => {
        [
        unported::<0> as *const (),
        unported::<1> as *const (),
        unported::<2> as *const (),
        unported::<3> as *const (),
        unported::<4> as *const (),
        unported::<5> as *const (),
        unported::<6> as *const (),
        unported::<7> as *const (),
        unported::<8> as *const (),
        unported::<9> as *const (),
        unported::<10> as *const (),
        unported::<11> as *const (),
        unported::<12> as *const (),
        unported::<13> as *const (),
        unported::<14> as *const (),
        unported::<15> as *const (),
        unported::<16> as *const (),
        unported::<17> as *const (),
        unported::<18> as *const (),
        unported::<19> as *const (),
        unported::<20> as *const (),
        unported::<21> as *const (),
        unported::<22> as *const (),
        unported::<23> as *const (),
        unported::<24> as *const (),
        unported::<25> as *const (),
        unported::<26> as *const (),
        unported::<27> as *const (),
        unported::<28> as *const (),
        unported::<29> as *const (),
        unported::<30> as *const (),
        unported::<31> as *const (),
        unported::<32> as *const (),
        unported::<33> as *const (),
        unported::<34> as *const (),
        unported::<35> as *const (),
        unported::<36> as *const (),
        unported::<37> as *const (),
        unported::<38> as *const (),
        unported::<39> as *const (),
        unported::<40> as *const (),
        unported::<41> as *const (),
        unported::<42> as *const (),
        unported::<43> as *const (),
        unported::<44> as *const (),
        unported::<45> as *const (),
        unported::<46> as *const (),
        unported::<47> as *const (),
        unported::<48> as *const (),
        unported::<49> as *const (),
        unported::<50> as *const (),
        unported::<51> as *const (),
        unported::<52> as *const (),
        unported::<53> as *const (),
        unported::<54> as *const (),
        unported::<55> as *const (),
        unported::<56> as *const (),
        unported::<57> as *const (),
        unported::<58> as *const (),
        unported::<59> as *const (),
        unported::<60> as *const (),
        unported::<61> as *const (),
        unported::<62> as *const (),
        unported::<63> as *const (),
        unported::<64> as *const (),
        unported::<65> as *const (),
        unported::<66> as *const (),
        unported::<67> as *const (),
        unported::<68> as *const (),
        unported::<69> as *const (),
        unported::<70> as *const (),
        unported::<71> as *const (),
        unported::<72> as *const (),
        unported::<73> as *const (),
        unported::<74> as *const (),
        unported::<75> as *const (),
        unported::<76> as *const (),
        unported::<77> as *const (),
        unported::<78> as *const (),
        unported::<79> as *const (),
        unported::<80> as *const (),
        unported::<81> as *const (),
        unported::<82> as *const (),
        unported::<83> as *const (),
        unported::<84> as *const (),
        unported::<85> as *const (),
        unported::<86> as *const (),
        unported::<87> as *const (),
        unported::<88> as *const (),
        unported::<89> as *const (),
        unported::<90> as *const (),
        unported::<91> as *const (),
        unported::<92> as *const (),
        unported::<93> as *const (),
        unported::<94> as *const (),
        unported::<95> as *const (),
        unported::<96> as *const (),
        unported::<97> as *const (),
        unported::<98> as *const (),
        unported::<99> as *const (),
        unported::<100> as *const (),
        unported::<101> as *const (),
        unported::<102> as *const (),
        unported::<103> as *const (),
        unported::<104> as *const (),
        unported::<105> as *const (),
        unported::<106> as *const (),
        unported::<107> as *const (),
        unported::<108> as *const (),
        unported::<109> as *const (),
        unported::<110> as *const (),
        unported::<111> as *const (),
        unported::<112> as *const (),
        unported::<113> as *const (),
        unported::<114> as *const (),
        unported::<115> as *const (),
        unported::<116> as *const (),
        unported::<117> as *const (),
        unported::<118> as *const (),
        unported::<119> as *const (),
        unported::<120> as *const (),
        unported::<121> as *const (),
        unported::<122> as *const (),
        unported::<123> as *const (),
        unported::<124> as *const (),
        unported::<125> as *const (),
        unported::<126> as *const (),
        unported::<127> as *const (),
        unported::<128> as *const (),
        unported::<129> as *const (),
        unported::<130> as *const (),
        unported::<131> as *const (),
        unported::<132> as *const (),
        unported::<133> as *const (),
        unported::<134> as *const (),
        unported::<135> as *const (),
        unported::<136> as *const (),
        unported::<137> as *const (),
        unported::<138> as *const (),
        unported::<139> as *const (),
        unported::<140> as *const (),
        unported::<141> as *const (),
        unported::<142> as *const (),
        unported::<143> as *const (),
        unported::<144> as *const (),
        unported::<145> as *const (),
        unported::<146> as *const (),
        unported::<147> as *const (),
        unported::<148> as *const (),
        unported::<149> as *const (),
        unported::<150> as *const (),
        unported::<151> as *const (),
        unported::<152> as *const (),
        unported::<153> as *const (),
        unported::<154> as *const (),
        unported::<155> as *const (),
        unported::<156> as *const (),
        unported::<157> as *const (),
        unported::<158> as *const (),
        unported::<159> as *const (),
        ]
    };
}

/// The index of `Release` in every table: the entry that frees a published
/// box or counts a static object, never both.
pub const RELEASE: usize = 2;

/// A table of `N` entries; entry 0 `QueryInterface`, 1 `AddRef`, 2 `Release`,
/// and every other entry the slot's named unported stop.
///
/// Slot 0 is [`no_interface`]: the object this table describes serves no
/// interface of its own, so every IID is `E_NOINTERFACE` with `out` nulled, not
/// the unported stop. A wrapper that does serve interfaces replaces slot 0
/// with its
/// own QueryInterface, which answers `S_OK` and the object for a served IID.
///
/// `KIND` names the object in reports and never reaches the ABI.
///
/// This table's `Release` is the counting [`release`], which frees nothing, so
/// it is the table of a static or stack object only. A wrapper [`hand_out`]
/// boxes uses [`boxed_table`] instead: `hand_out` stops on a table that
/// carries this entry.
pub const fn missing_table<const KIND: usize, const N: usize>() -> [*const (); N] {
    let all: [*const (); console_slots::TABLE] = unported_slots!();
    assert!(N <= all.len());
    let mut table = [std::ptr::null(); N];
    let mut i = 0;
    while i < N {
        table[i] = all[i];
        i += 1;
    }
    table[0] = no_interface as *const ();
    table[1] = add_ref as *const ();
    table[RELEASE] = release as *const ();
    table
}

/// The table of a boxed wrapper [`hand_out`] publishes: [`missing_table`] with
/// slot [`RELEASE`] set to `release_boxed::<T>`, the only entry that frees the
/// box `hand_out` makes.
///
/// `T` is the wrapper the object prefix lives in, stated with
/// [`HasObjectHeader`], so `Release` frees the same type `hand_out` boxed; the
/// entry and the box cannot disagree. A wrapper that serves interfaces
/// replaces slot 0 with its own QueryInterface, exactly as with
/// [`missing_table`].
pub const fn boxed_table<T: HasObjectHeader, const N: usize>() -> [*const (); N] {
    let mut table = missing_table::<0, N>();
    table[RELEASE] = release_boxed::<T> as *const ();
    table
}

#[cfg(test)]
mod tests;
