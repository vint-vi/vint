//! The batch-cull ring's records at creation: the title's own reset value.
//!
//! `CS_BatchCullInitArgs` (container `#9146291b38ea9ce1`) stores
//! `(0, 1, 1, 0)` at `32 * thread` (`buffer_store_dwordx4` at `+0x50`). The
//! title runs it on ring 0 once and on ring `(f + 1) % 3` every frame; frame 0
//! executes ring 2 before any reset (the console reads unwritten memory
//! there). Approved exception: each ring is created with that same value,
//! once, so every record the mesh execute reads has `(y, z) = (1, 1)` from the
//! start.

use enginehook_contract::plan::Dst;
use enginehook_contract::refusal::Refusal;

/// The ring's record stride (the reset program's constant).
pub const RECORD_STRIDE: usize = 32;
/// The reset value of one record's first 16 bytes.
const RESET: [u32; 4] = [0, 1, 1, 0];

const SIZE: Refusal = Refusal::new("indirect-mesh-ring-init-size");
const UNBOOKED: Refusal = Refusal::new("indirect-mesh-ring-init-unbooked");
const NO_DEVICE: Refusal = Refusal::new("indirect-mesh-ring-init-device");

/// The bytes of a ring of `width` bytes: `(0, 1, 1, 0)` then 16 zero bytes,
/// per record. A width that is not whole records is refused.
pub fn ring_records(width: usize) -> Result<Vec<u8>, Refusal> {
    if width == 0 || !width.is_multiple_of(RECORD_STRIDE) {
        return Err(SIZE);
    }
    let mut bytes = vec![0u8; width];
    for record in bytes.chunks_exact_mut(RECORD_STRIDE) {
        for (word, value) in record.chunks_exact_mut(4).zip(RESET) {
            word.copy_from_slice(&value.to_le_bytes());
        }
    }
    Ok(bytes)
}

/// The engine buffer record's `+0x20`: the native resource the create
/// published.
const RECORD_RESOURCE: usize = 0x20;

/// Registers the ring `record` names with the backend's small-record draws,
/// then uploads the reset records into it through the
/// book's uploader (its fence is booked: the first use waits for it).
/// On refusal, also the resource read from the record.
#[cfg(windows)]
pub(super) fn init(record: usize) -> Result<(), (Refusal, usize)> {
    use enginehook_d3d12::resource::HostResource;
    if record == 0 {
        return Err((UNBOOKED, 0));
    }
    // SAFETY: the engine buffer record the create just returned; `+0x20`
    // is its published native resource pointer.
    let resource = unsafe { ((record + RECORD_RESOURCE) as *const usize).read_volatile() };
    let owner = crate::device::owner().ok_or((NO_DEVICE, resource))?;
    let key = owner.keys().get(resource).ok_or((UNBOOKED, resource))?;
    let book = owner.book();
    let (width, address) = book
        .with(key, |host, _| match host {
            // SAFETY: a live booked buffer; both calls read its description.
            HostResource::Buffer(buffer) => Some(unsafe { (buffer.resource().GetDesc().Width, buffer.resource().GetGPUVirtualAddress()) }),
            _ => None,
        })
        .map_err(|r| (r, resource))?
        .ok_or((UNBOOKED, resource))?;
    // Before the title's first barrier on it: the backend names the mesh
    // stage's read beside the argument read from the first one on.
    enginehook_d3d12::console::list::mesh_limit::register_ring(resource, address).map_err(|name| (Refusal::new(name), resource))?;
    let bytes = ring_records(usize::try_from(width).map_err(|_| (SIZE, resource))?).map_err(|r| (r, resource))?;
    book.upload(key, &bytes, Dst::Buffer { offset: 0 }).map(|_| ()).map_err(|r| (r, resource))
}
