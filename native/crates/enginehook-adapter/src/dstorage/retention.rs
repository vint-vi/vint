//! Content the title let go of that stays in the `ResourceBook` under its
//! name for the next ask of it: the thin
//! adapter side shared by the streamed textures ([`super::textures`]) and
//! the GPU chunks ([`crate::streamed_chunks`]). The book owns the entries
//! and decides what goes; here they are handed over, asked back, bounded,
//! and the memory gauge is told what is held.

use enginehook_contract::refusal::Refusal;
use enginehook_core::budget::GAUGE;
use enginehook_core::resources::{Content, Key};
use enginehook_d3d12::resource::HostResource;

use crate::device::DeviceOwner;

/// Tells the gauge what is held of what the title let go of.
pub(crate) fn publish_kept(owner: &DeviceOwner) {
    let book = owner.book();
    GAUGE.publish_kept(book.retained_bytes() + book.given_up_bytes());
}

/// Leaves `key`, `bytes` of `content` the engine let go of, in the book for
/// the next ask of it.
pub(crate) fn keep(owner: &DeviceOwner, key: Key, content: Content, bytes: u64) -> Result<(), Refusal> {
    owner.book().retain(key, content, bytes)?;
    publish_kept(owner);
    Ok(())
}

/// The retained buffer of `size` bytes of `content`.
pub(crate) fn kept_buffer(owner: &DeviceOwner, content: Content, size: u64) -> Result<Option<Key>, Refusal> {
    let key = owner.book().reuse(content, |host, _| matches!(host, HostResource::Buffer(b) if b.size() >= size))?;
    publish_kept(owner);
    Ok(key)
}

/// Lets go of retained content and given-up levels past what the card has room
/// for. The collector thread, after each collect.
pub(crate) fn bound_retained(owner: &DeviceOwner) {
    if let Err(why) = owner.book().bound_retained(GAUGE.keep_bound()) {
        tracing::error!(why = why.name(), "retained content was not released");
    }
    publish_kept(owner);
    super::textures::given_up::post(owner);
}
