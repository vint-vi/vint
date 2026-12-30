//! The holder entries: the five per-frame CPU-written buffer factories whose
//! create is the native create with the purpose given by the entry point
//! itself, and the one
//! factory call whose request `+0x10` block is the buffer's initial content ("Caller
//! content").
//!
//! The engine's three factory bodies are run step by step here: the same engine functions in the same order with the same
//! arguments, except that the funnel call becomes [`Engine::create`], the native create with the entry the site states
//! (`Entry::Holder` or `Entry::CallerContent`). Every engine function is reached through the [`Engine`] trait: the product
//! implements it with the addresses of the site table's `callee` rows, the tests with a recorder. There is no thread-local,
//! no flag and no caller check: which factory ran is which entry was called.
//!
//! Argument widths follow the engine's own stores: stack slots 6..8 of the
//! descriptor write are single bytes in the engine and are passed here as the
//! zero-extended value; registers keep the 32 bits the factories forward.

use super::decode::Entry;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Alloc {
    A,
    /// `flags & 4` only.
    B,
    C,
}

/// Which view builder the compact create chose.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum View {
    /// `bind & 2` (takes a third argument, 0).
    A,
    B,
    C,
}

/// The engine functions and the native create the holder entries call.
///
/// # Safety (implementors)
/// Every pointer argument is engine memory the entry received or the engine
/// function wrote; an implementation calls the engine function with exactly
/// those arguments.
pub trait Engine {
    /// The factory's optional pre-step.
    unsafe fn pre(&self, opt: *const u8);
    /// Allocates the record, stores it at `*out`.
    unsafe fn request_alloc(&self, out: *mut *mut u8, flags: u32);
    /// Fills the record's descriptor. `slots` are stack slots 5..8 (flags dword,
    /// then three bytes).
    unsafe fn descriptor_write(&self, rec: *mut u8, a1: u32, a2: u32, a3: u32, slots: [u32; 4]);
    /// The native create with `entry`. Returns whether it applied; a refusal
    /// never returns (strict stop).
    unsafe fn create(&self, rec: *mut u8, req: *const u8, entry: Entry) -> bool;
    /// The native create of a streamed-content buffer whose content is the
    /// buffer of `source_record` (the asset's own buffer record,
    /// `super::streamed`): a view of that buffer, no copy. Returns whether
    /// it applied; a refusal never returns (strict stop).
    unsafe fn create_over(&self, rec: *mut u8, req: *const u8, source_record: *const u8) -> bool;
    /// The factory's failure free.
    unsafe fn free_failed(&self, rec: *mut u8);
    /// The post-create view update.
    unsafe fn update_b(&self, view: *mut u8, rec: *mut u8, locals: *mut u32);
    /// The compact allocator select.
    unsafe fn alloc(&self, which: Alloc, out: *mut *mut u8, flags: u32);
    /// Whether the bind needs a state slot.
    unsafe fn is_bind_block(&self, bind: u32) -> bool;
    /// Assigns the state slot.
    unsafe fn slot_assign(&self, rec: *mut u8, bind: u32);
    /// The compact view builders; returns the view record.
    unsafe fn view(&self, which: View, rec: *mut u8, locals: *mut u32) -> *mut u8;
    /// The compact object's virtual destructor: `vtable[0](obj, 1)`.
    unsafe fn destroy(&self, obj: *mut u8);
    unsafe fn slot_capacity(&self) -> u16;
}

/// The arguments of the two buffer factories: four register arguments and five
/// stack arguments.
#[derive(Clone, Copy, Debug)]
pub struct BufferArgs {
    pub a1: u32,
    pub a2: u32,
    pub a3: u32,
    pub req: *const u8,
    pub flags: u32,
    pub s6: u32,
    pub s7: u32,
    pub s8: u32,
    pub opt: *const u8,
}

/// The arguments of the compact factory.
#[derive(Clone, Copy, Debug)]
pub struct CompactArgs {
    pub a1: u32,
    pub a2: u32,
    pub a3: u32,
    pub req: *const u8,
    pub flags: u32,
    pub s6: u32,
}

/// `rec+0x08`, `+0x0c`, `+0x12`, `+0x28`: record fields the factories read.
const REC_ELEM: usize = 0x08;
const REC_COUNT: usize = 0x0C;
const REC_SLOT: usize = 0x12;
const REC_VIEW: usize = 0x28;
/// The view record fields the post-create block writes.
const VIEW_RECORD: usize = 0x08;
const VIEW_KIND: usize = 0x10;
const VIEW_A: usize = 0x12;
const VIEW_B: usize = 0x16;
/// The kind byte the factory stores into the view record.
const VIEW_KIND_VALUE: u8 = 0x14;

/// # Safety
/// `rec` is a created record whose `+0x28` is a writable view record.
unsafe fn buffer_view<E: Engine>(engine: &E, rec: *mut u8) {
    // SAFETY: by this function's contract.
    unsafe {
        let view = rec.add(REC_VIEW).cast::<*mut u8>().read_unaligned();
        view.add(VIEW_RECORD).cast::<*mut u8>().write_unaligned(rec);
        view.add(VIEW_KIND).write(VIEW_KIND_VALUE);
        view.add(VIEW_A).cast::<u32>().write_unaligned(u32::MAX);
        view.add(VIEW_B).cast::<u16>().write_unaligned(u16::MAX);
        let count = u32::from(rec.add(REC_COUNT).cast::<u16>().read_unaligned() & 0xFFF);
        let mut size = rec
            .add(REC_ELEM)
            .cast::<u32>()
            .read_unaligned()
            .wrapping_mul(count);
        // locals at rsp+0x44: {0, 0xffffffff, 0}; r8 starts at 0.
        let mut locals = [0u32, u32::MAX, 0];
        let mut r8 = 0u32;
        if size == 0 {
            r8 = u32::MAX;
            locals[0] = u32::MAX;
        }
        if r8.wrapping_sub(1).wrapping_mul(count) > size {
            // The engine's `div ecx`: reached only with a non-zero count (a
            // zero count makes the product 0, which is never above `size`).
            size /= count;
            locals[1] = size.wrapping_sub(r8);
        }
        let view = rec.add(REC_VIEW).cast::<*mut u8>().read_unaligned();
        engine.update_b(view, rec, locals.as_mut_ptr());
    }
}

/// One of the two buffer factories, with the native create as the funnel.
/// `entry` is the site's statement passed to the native create. Returns the
/// record or null.
///
/// # Safety
/// The arguments are the engine's factory call.
pub unsafe fn buffer_factory<E: Engine>(
    engine: &E,
    args: &BufferArgs,
    or_flags: u32,
    entry: Entry,
) -> *mut u8 {
    // SAFETY: by this function's contract; the create gets the factory's
    // own record and request.
    unsafe { factory_steps(engine, args, or_flags, |rec, req| engine.create(rec, req, entry)) }
}

/// [`buffer_factory`] whose create is [`Engine::create_over`] with
/// `source_record` (the streamed-content factory call, `super::streamed`).
///
/// # Safety
/// The arguments are the engine's factory call; `source_record` is the
/// asset's live buffer record.
pub unsafe fn buffer_factory_over<E: Engine>(
    engine: &E,
    args: &BufferArgs,
    or_flags: u32,
    source_record: *const u8,
) -> *mut u8 {
    // SAFETY: as above.
    unsafe {
        factory_steps(engine, args, or_flags, |rec, req| engine.create_over(rec, req, source_record))
    }
}

/// The factory body with `create` as its funnel call.
///
/// # Safety
/// As [`buffer_factory`]; `create` is called once with the record
/// `request_alloc` stored and the request of `args`.
unsafe fn factory_steps<E: Engine>(
    engine: &E,
    args: &BufferArgs,
    or_flags: u32,
    create: impl FnOnce(*mut u8, *const u8) -> bool,
) -> *mut u8 {
    let flags = args.flags | or_flags;
    // SAFETY: the engine memory in `args` is the factory call's; the record
    // is the one `request_alloc` just stored.
    unsafe {
        if !args.opt.is_null() {
            engine.pre(args.opt);
        }
        let mut rec: *mut u8 = std::ptr::null_mut();
        engine.request_alloc(&mut rec, flags);
        engine.descriptor_write(
            rec,
            args.a1,
            args.a2,
            args.a3,
            [flags, args.s6 & 0xFF, args.s7 & 0xFF, args.s8 & 0xFF],
        );
        if !create(rec, args.req) {
            engine.free_failed(rec);
            return std::ptr::null_mut();
        }
        if flags & 8 != 0 {
            buffer_view(engine, rec);
        }
        rec
    }
}

/// The compact create with the native create as the funnel, at `entry` (the
/// statement of the site that called it). Returns whether the record is
/// complete.
///
/// # Safety
/// `obj` is the record the allocator select produced.
pub unsafe fn compact_create<E: Engine>(
    engine: &E,
    obj: *mut u8,
    args: &CompactArgs,
    entry: Entry,
) -> bool {
    let bind = args.flags;
    // SAFETY: by this function's contract.
    unsafe {
        if obj.add(REC_ELEM).cast::<u32>().read_unaligned() != 0 {
            return true;
        }
        if engine.is_bind_block(bind) {
            let slot = obj.add(REC_SLOT).cast::<u16>().read_unaligned();
            if slot.wrapping_sub(1) >= engine.slot_capacity() {
                engine.slot_assign(obj, bind);
            }
        }
        let tag_byte = if bind & 0xB != 8 { 0x2C } else { 0x27 };
        engine.descriptor_write(
            obj,
            args.a1,
            args.a2,
            args.a3,
            [bind, args.s6 & 0xFF, tag_byte, 0],
        );
        if !engine.create(obj, args.req, entry) {
            return false;
        }
        if bind & 8 != 0 {
            let mut locals = [0u32, u32::MAX, 0];
            let which = if bind & 2 != 0 {
                View::A
            } else if bind & 1 != 0 {
                View::B
            } else {
                View::C
            };
            let view = engine.view(which, obj, locals.as_mut_ptr());
            obj.add(REC_VIEW).cast::<*mut u8>().write_unaligned(view);
        }
        true
    }
}

/// The compact factory with the native create as the funnel. Returns the
/// record or null.
///
/// # Safety
/// The arguments are the engine's factory call.
pub unsafe fn compact_factory<E: Engine>(engine: &E, args: &CompactArgs) -> *mut u8 {
    let which = if args.flags & 3 != 0 {
        Alloc::A
    } else if args.flags & 4 != 0 {
        Alloc::B
    } else {
        Alloc::C
    };
    let mut obj: *mut u8 = std::ptr::null_mut();
    // SAFETY: the engine memory in `args` is the factory call's; `obj` is what
    // the allocator select stored.
    unsafe {
        engine.alloc(which, &mut obj, args.flags);
        if compact_create(engine, obj, args, Entry::Holder) {
            return obj;
        }
        engine.destroy(obj);
    }
    std::ptr::null_mut()
}
