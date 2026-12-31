//! VINT, 2026-12-31. Direct texture loads pass only an eight-byte recipe
//! number through DirectStorage. It is never a pointer. The registration
//! owns the recipe until submission. A lane retains it through proof and retry.

use std::collections::HashMap;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, Weak};

use super::{Dst, GpuStorage, LOAD_SIZE, Load, Refusal, StoredCodec, direct, ffi};

pub(super) const INVALID: Refusal = Refusal::new("storage-texture-recipe");
const ID_BYTES: u32 = size_of::<u64>() as u32;
static NEXT: AtomicU64 = AtomicU64::new(1);

#[derive(Default)]
pub(super) struct Book(Mutex<HashMap<u64, Weak<Source>>>);

type Convert = dyn Fn(&mut [u8]) -> Result<(), Refusal> + Send + Sync;

pub(super) struct Source {
    load: Load,
    book: Weak<Book>,
    pub(super) coarse: bool,
    convert: Box<Convert>,
}

impl Drop for Source {
    fn drop(&mut self) {
        if let Some(book) = self.book.upgrade() {
            book.0.lock().unwrap_or_else(|p| p.into_inner()).remove(&self.load.offset);
        }
    }
}

/// Keep this guard until the resource book accepts the load. Dropping an
/// unsubmitted guard unregisters its recipe without any storage operation.
pub struct TextureLoad(Arc<Source>);

impl TextureLoad {
    pub fn load(&self) -> &Load {
        &self.0.load
    }
}

impl GpuStorage {
    /// Register one host-layout image. The callback runs on a Direct worker
    /// with an exclusive write-only span. It must write the full range,
    /// including padding, and tolerate a second call after a failed batch.
    pub fn direct_texture(
        &self, raw_len: u32, dst: Dst, bc: bool, coarse: bool,
        convert: impl Fn(&mut [u8]) -> Result<(), Refusal> + Send + Sync + 'static,
    ) -> Result<TextureLoad, Refusal> {
        let book = &self.common.direct.as_ref().ok_or(direct::FORMAT)?.book;
        let Dst::Texture { first, count, top: 0 } = dst else { return Err(INVALID) };
        if count == 0 || first.checked_add(count).is_none() || !(1..=self.common.staging).contains(&raw_len) || u64::from(raw_len) > crate::workers::TEXTURE_BYTES {
            return Err(LOAD_SIZE);
        }
        let offset = NEXT.try_update(Ordering::Relaxed, Ordering::Relaxed, |v| v.checked_add(1)).map_err(|_| INVALID)?;
        let codec = if bc { StoredCodec::TextureBc } else { StoredCodec::Texture };
        let load = Load { file: u32::MAX, offset, stored_len: ID_BYTES, raw_len, codec, dst };
        let source = Arc::new(Source { load, book: Arc::downgrade(book), coarse, convert: Box::new(convert) });
        book.0.lock().unwrap_or_else(|p| p.into_inner()).insert(offset, Arc::downgrade(&source));
        Ok(TextureLoad(source))
    }
}

impl Book {
    fn get(&self, id: u64) -> Result<Arc<Source>, Refusal> {
        self.0.lock().unwrap_or_else(|p| p.into_inner()).get(&id).and_then(Weak::upgrade).ok_or(INVALID)
    }

    pub(super) fn resolve(&self, load: &Load) -> Result<Arc<Source>, Refusal> {
        let source = self.get(load.offset)?;
        if source.load == *load { Ok(source) } else { Err(INVALID) }
    }

    /// SAFETY: the caller owns a live custom request obtained from the
    /// runtime. Never follow a pointer contained in the request's payload.
    pub(super) unsafe fn lookup(&self, request: &ffi::CustomRequest) -> Result<Arc<Source>, Refusal> {
        if request.source.is_null() || request.dest.is_null() || request.source_size != u64::from(ID_BYTES) {
            return Err(INVALID);
        }
        // SAFETY: eight bytes lent by the runtime, possibly a staging copy.
        let id = unsafe { request.source.cast::<u64>().read_unaligned() };
        let source = self.get(id)?;
        let format = if source.load.codec == StoredCodec::TextureBc { ffi::FORMAT_BC } else { ffi::FORMAT_TEXTURE };
        if u64::from(request.format) != format || request.dest_size != u64::from(source.load.raw_len) {
            return Err(INVALID);
        }
        Ok(source)
    }
}

impl Source {
    /// The Arc holds this address stable through the signal and a retry.
    pub(super) fn span(&self) -> [u64; 3] {
        [std::ptr::from_ref(&self.load.offset) as u64, u64::from(ID_BYTES), 0]
    }

    /// SAFETY: this job has exclusive access to the validated request's
    /// destination until it reports completion to the pump.
    pub(super) unsafe fn run(&self, request: &ffi::CustomRequest) -> Result<(), Refusal> {
        // SAFETY: lookup matched the registered size and class.
        let out = unsafe { std::slice::from_raw_parts_mut(request.dest, self.load.raw_len as usize) };
        (self.convert)(out).inspect_err(|why| {
            tracing::error!(job = self.load.offset, lane = self.load.lane().name(), why = why.name(), "Direct texture decode failed");
        })
    }
}
