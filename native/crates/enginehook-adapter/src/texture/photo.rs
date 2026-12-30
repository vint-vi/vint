//! The photo capture: a render target the CPU reads through a readback item.
//!
//! - **Item** ([`photo_item`]): the engine's own create under the photo
//!   statement, so the item's source call
//!   (`super::cpu_source::cpu_texel_source`) books the texture's readback
//!   child ([`source`]) instead of refusing a GPU-written texture. No other
//!   item takes the statement.
//! - **Copy** ([`photo_copy`], the same function's jump): the engine's own
//!   state request (280, `COPY_SOURCE`) and flush on the context that drew the
//!   photo, then one copy on that context's list. The engine's recorder itself
//!   only runs for the console pool (item `+0x50`).
//! - **Read** ([`photo_read`]): the copy's fence is waited where the engine
//!   starts the encode job, the only reader, two frames after the draw.

use std::cell::Cell;
use std::sync::OnceLock;

use enginehook_contract::refusal::{Refusal, Value};
use enginehook_seam::sitetable::SiteEntry;
use enginehook_seam::{DetourError, replace};
use enginehook_telemetry::count;

use super::readback::{attach, ready};
use super::slot_clear::{CONTEXT_KIND, UNTRACKED, graphics_kind, tracked};
use super::slot_readback::NO_LIST;
use super::{DEVICE_MISSING, NOT_INSTALLED};
use crate::device::{self, DeviceOwner};
use enginehook_d3d12::resource::HostResource;
use enginehook_d3d12::texture::readback as host;

enginehook_telemetry::counters! {
    // Photo targets copied after their draw / copies the encode job waited for.
    pub PHOTO_COPIES = "create/texture/photo-copies";
    pub PHOTO_WAITS = "create/texture/photo-waits";
}

/// The item, its record, state slot or resource is null, the item reads a
/// later mip, or its create asked no source under the statement.
pub const ITEM: Refusal = Refusal::new("texture-photo-item");
/// The item has a destination (`+0x50`): the console pool arm.
pub const ITEM_DEST: Refusal = Refusal::new("texture-photo-item-dest");

/// Item, copy and read, of the photo and of the picture store.
pub const SITES: usize = 6;

/// The item's record and destination, the record's state slot and resource.
const ITEM_RECORD: usize = 0x30;
const ITEM_DESTINATION: usize = 0x50;
const RECORD_STATE_SLOT: usize = 0x12;
const RECORD_RESOURCE: usize = 0x20;

/// One row (image RVAs and context offsets, `sites/texture.toml`).
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(super) enum PhotoRow {
    Item {
        create: usize,
    },
    Copy {
        /// The engine's state request, the state it is asked and the flush of the
        /// context part at `batch`.
        request: usize,
        state: u16,
        flush: usize,
        batch: usize,
        kind: usize,
        list: usize,
        tracking: usize,
    },
    Read {
        submit: usize,
        item: ItemAt,
    },
}

/// Where a job start finds its item.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(super) enum ItemAt {
    /// The global at this RVA.
    Global(usize),
    /// This many bytes past the job.
    Job(usize),
}

/// Decodes a `photo-*` row; `callee` is the row's checked rel32 target.
pub(super) fn decode(form: &str, entry: &SiteEntry, callee: usize) -> Option<PhotoRow> {
    let int = |key: &str| entry.fields.get(key).and_then(|f| f.as_int()).and_then(|v| usize::try_from(v).ok());
    let opcode = *entry.bytes.first()?;
    match (form, opcode) {
        ("photo-item", 0xE8) => Some(PhotoRow::Item { create: callee }),
        ("photo-copy", 0xE8 | 0xE9) => Some(PhotoRow::Copy {
            request: int("request")?,
            state: u16::try_from(int("state")?).ok()?,
            flush: int("flush")?,
            batch: int("batch")?,
            kind: int("context_kind")?,
            list: int("context_list")?,
            tracking: int("context_tracking")?,
        }),
        ("photo-read", 0xE9) => {
            let item = match (int("item"), int("job_item")) {
                (Some(global), None) => ItemAt::Global(global),
                (None, Some(offset)) => ItemAt::Job(offset),
                _ => return None,
            };
            Some(PhotoRow::Read { submit: callee, item })
        }
        _ => None,
    }
}

static CREATE: OnceLock<usize> = OnceLock::new();
static COPY: OnceLock<PhotoRow> = OnceLock::new();
static READ: OnceLock<(usize, usize)> = OnceLock::new();
static PICTURE: OnceLock<(usize, usize)> = OnceLock::new();

/// Publishes one row's facts (absolute) and answers its hook.
pub(super) fn publish(image_base: usize, row: PhotoRow) -> usize {
    match row {
        PhotoRow::Item { create } => {
            let _ = CREATE.set(image_base + create);
            photo_item as *const () as usize
        }
        PhotoRow::Copy { request, state, flush, batch, kind, list, tracking } => {
            let (request, flush) = (image_base + request, image_base + flush);
            let _ = COPY.set(PhotoRow::Copy { request, state, flush, batch, kind, list, tracking });
            photo_copy as *const () as usize
        }
        PhotoRow::Read { submit, item: ItemAt::Global(item) } => {
            let _ = READ.set((image_base + submit, image_base + item));
            photo_read as *const () as usize
        }
        PhotoRow::Read { submit, item: ItemAt::Job(offset) } => {
            let _ = PICTURE.set((image_base + submit, offset));
            picture_read as *const () as usize
        }
    }
}

/// Points a tail jump row at `hook`: the hook returns to the caller of the
/// function the jump ends, as the jump's own target did.
///
/// # Safety
/// `at` holds `bytes` (a whole `jmp rel32`) and no thread executes them.
pub(super) unsafe fn tail(at: usize, bytes: &[u8], hook: usize) -> Result<(), DetourError> {
    // SAFETY: by this function's contract; the hook has the target's signature.
    unsafe { replace(at, bytes, hook) }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Statement {
    None,
    Armed,
    Taken,
}

thread_local! {
    static STATEMENT: Cell<Statement> = const { Cell::new(Statement::None) };
}

/// Whether the source asked now on this thread is a photo item's (taken once).
pub(super) fn take_statement() -> bool {
    let armed = STATEMENT.get() == Statement::Armed;
    if armed {
        STATEMENT.set(Statement::Taken);
    }
    armed
}

/// Runs `create` under the statement; `None` when no source was asked. Pure
/// but for the thread's statement.
pub(super) fn stated<R>(create: impl FnOnce() -> R) -> Option<R> {
    STATEMENT.set(Statement::Armed);
    let answer = create();
    (STATEMENT.replace(Statement::None) == Statement::Taken).then_some(answer)
}

/// Whether the GPU writes `resource`: a capture's target, copied by the
/// rows here. The picture store's static default texture is not; its item
/// holds the ordinary CPU copy.
pub(super) fn gpu_written(owner: &DeviceOwner, resource: usize) -> Result<bool, Refusal> {
    let key = owner.keys().get(resource).ok_or(super::UNKNOWN_KEY)?;
    owner.book().with(key, |host, _| match host {
        HostResource::Texture(texture) => Ok(texture.gpu_written()),
        _ => Err(super::HOST_NOT_TEXTURE),
    })?
}

/// The source of a capture's item: the mapping of the texture's readback
/// child, whose rows are the ones the item's computer describes (`pitch`). A
/// kept target has its child from the picture before.
pub(super) fn source(owner: &DeviceOwner, resource: usize, mip: u32, pitch: u32) -> Result<usize, Refusal> {
    if mip != 0 {
        return Err(ITEM);
    }
    let mapped = match host::at_write_end(resource as *mut _) {
        Some(_) => {
            let parent = owner.keys().get(resource).ok_or(super::UNKNOWN_KEY)?;
            owner.book().readback().of(parent).ok_or(ITEM)?.mapped
        }
        None => attach(owner, resource, host::Rows::Footprint, true)?,
    };
    match host::at_write_end(resource as *mut _) {
        Some((_, child)) if child.row_pitch == pitch => Ok(mapped),
        _ => Err(super::cpu_source::CHILD_PITCH),
    }
}

#[cold]
#[inline(never)]
fn stop(refusal: Refusal, item: u64, value: u64) -> ! {
    super::call_sites::stop_located(refusal, &[("item", Value::Hex(item)), ("value", Value::Hex(value))])
}

/// The record and native resource of readback item `item`.
///
/// # Safety
/// `item` is null or a live readback item of the engine.
pub(super) unsafe fn item_texture(item: usize) -> Result<(usize, usize), Refusal> {
    // SAFETY: by this function's contract; each pointer is checked first.
    unsafe {
        if item == 0 {
            return Err(ITEM);
        }
        if ((item + ITEM_DESTINATION) as *const usize).read() != 0 {
            return Err(ITEM_DEST);
        }
        let record = ((item + ITEM_RECORD) as *const usize).read();
        if record == 0 || ((record + RECORD_STATE_SLOT) as *const u16).read() == 0 {
            return Err(ITEM);
        }
        match ((record + RECORD_RESOURCE) as *const usize).read() {
            0 => Err(ITEM),
            resource => Ok((record, resource)),
        }
    }
}

type Create = extern "system" fn(u64) -> u64;

pub extern "system" fn photo_item(record: u64) -> u64 {
    let Some(create) = CREATE.get() else { stop(NOT_INSTALLED, 0, record) };
    // SAFETY: the engine's create, verified against the row's rel32.
    let engine: Create = unsafe { std::mem::transmute::<usize, Create>(*create) };
    match stated(|| engine(record)) {
        Some(item) if item != 0 => item,
        item => stop(ITEM, item.unwrap_or(0), record),
    }
}

/// Every subresource, as the engine's callers pass it (a dword and a word).
const ALL: [u16; 4] = [0xFFFF, 0xFFFF, 0xFFFF, 0];

type Request = extern "system" fn(u64, u64, u64, *const u16, u64);
type Flush = extern "system" fn(u64);

pub extern "system" fn photo_copy(context: u64, item: u64) {
    let Some(&PhotoRow::Copy { request, state, flush, batch, kind, list, tracking }) = COPY.get() else {
        stop(NOT_INSTALLED, item, context)
    };
    // SAFETY: the item the engine just created.
    let (record, resource) = unsafe { item_texture(item as usize) }.unwrap_or_else(|refusal| stop(refusal, item, context));
    let Some(owner) = device::owner() else { stop(DEVICE_MISSING, item, context) };
    if !gpu_written(owner, resource).unwrap_or_else(|refusal| stop(refusal, item, resource as u64)) {
        return;
    }
    let at = context as usize;
    // SAFETY: the engine's live device context (`rcx` of the jump).
    let (kind, tracking) = unsafe { (((at + kind) as *const u8).read(), ((at + tracking) as *const u8).read()) };
    if !graphics_kind(kind) {
        stop(CONTEXT_KIND, item, u64::from(kind));
    }
    if !tracked(tracking) {
        stop(UNTRACKED, item, u64::from(tracking));
    }
    // SAFETY: the engine's own request and flush, at the row's addresses, with
    // the arguments its copy callers pass.
    unsafe {
        std::mem::transmute::<usize, Request>(request)(context, 0, record as u64, ALL.as_ptr(), u64::from(state));
        std::mem::transmute::<usize, Flush>(flush)(context + batch as u64);
    }
    // SAFETY: as above; read after the flush, which may start the list.
    let list = unsafe { ((at + list) as *const usize).read() };
    if list == 0 {
        stop(NO_LIST, item, context);
    }
    // SAFETY: the context's current list (its table is checked inside) and
    // the live texture, in `COPY_SOURCE` by the request just flushed.
    if let Err(refusal) = unsafe { enginehook_d3d12::console::list::record_requested_copy(list as *mut _, resource as *mut _) } {
        stop(refusal, item, resource as u64);
    }
    count!(PHOTO_COPIES);
}

type Submit = extern "system" fn(u64) -> u64;

/// Replaces the engine's jump: the encode job starts once the photo's copy is
/// complete.
pub extern "system" fn photo_read(job: u64) -> u64 {
    let Some(&(submit, item)) = READ.get() else { stop(NOT_INSTALLED, 0, job) };
    // SAFETY: the engine's global at the row's address.
    start(submit, unsafe { (item as *const usize).read() }, job)
}

/// Replaces the engine's jump: the same for the picture store, whose job sits
/// in the object that holds the item.
pub extern "system" fn picture_read(job: u64) -> u64 {
    let Some(&(submit, offset)) = PICTURE.get() else { stop(NOT_INSTALLED, 0, job) };
    // SAFETY: the engine checked this item two instructions before the jump.
    start(submit, unsafe { ((job as usize + offset) as *const usize).read() }, job)
}

fn start(submit: usize, item: usize, job: u64) -> u64 {
    // SAFETY: the item the engine holds until the job ended.
    let (_, resource) = unsafe { item_texture(item) }.unwrap_or_else(|refusal| stop(refusal, item as u64, job));
    let Some(owner) = device::owner() else { stop(DEVICE_MISSING, item as u64, job) };
    if gpu_written(owner, resource).unwrap_or_else(|refusal| stop(refusal, item as u64, job)) {
        if let Err(not_ready) = ready(owner, resource) {
            not_ready.stop(&[("item", Value::Hex(item as u64))]);
        }
        count!(PHOTO_WAITS);
    }
    // SAFETY: the engine's job start, verified against the row's rel32.
    let engine: Submit = unsafe { std::mem::transmute::<usize, Submit>(submit) };
    engine(job)
}
