//! Named refusals of the cache store.

use enginehook_contract::refusal::Refusal;

/// The writer queue is full; the caller keeps its data and may retry later.
pub const CACHE_WRITER_BACKLOG: Refusal = Refusal::new("cache-writer-backlog");
/// A stored entry failed its checksum or length check. It is never served and
/// is removed from the index so the fill path rewrites it.
pub const CACHE_ENTRY_CORRUPT: Refusal = Refusal::new("cache-entry-corrupt");
/// `index.bin` is damaged or from another layout; the cache folder is rebuilt.
pub const CACHE_INDEX_CORRUPT: Refusal = Refusal::new("cache-index-corrupt");
/// A host I/O operation on the cache folder failed.
pub const CACHE_IO: Refusal = Refusal::new("cache-io");
/// The volume of the cache has no room for what comes next. The store holds
/// everything written before, and the next open goes on from there.
pub const CACHE_DISK_FULL: Refusal = Refusal::new("cache-disk-full");
/// The root manifest names a layout this build does not know.
pub const CACHE_LAYOUT_UNKNOWN: Refusal = Refusal::new("cache-layout-unknown");
/// A manifest file could not be parsed or written.
pub const CACHE_MANIFEST_INVALID: Refusal = Refusal::new("cache-manifest-invalid");
/// A key field does not fit its packed width.
pub const CACHE_KEY_RANGE: Refusal = Refusal::new("cache-key-range");
/// The entry names a codec the caller did not supply.
pub const CACHE_CODEC_MISMATCH: Refusal = Refusal::new("cache-codec-mismatch");
/// The writer thread has stopped; nothing more can be stored.
pub const CACHE_WRITER_STOPPED: Refusal = Refusal::new("cache-writer-stopped");
/// A bounded flush was asked from the writer thread itself; it is skipped,
/// since the writer cannot wait for its own answer.
pub const CACHE_FLUSH_ON_WRITER: Refusal = Refusal::new("cache-flush-on-writer");
/// The writer did not finish a bounded flush by its deadline.
pub const CACHE_FLUSH_TIMEOUT: Refusal = Refusal::new("cache-flush-timeout");
/// A pack would exceed the pack slot table or an entry cannot fit a pack.
pub const CACHE_PACK_FULL: Refusal = Refusal::new("cache-pack-full");
/// Another process (or another open in this one) holds the cache kind's
/// lock file; two writers never share one index and pack set.
pub const CACHE_IN_USE: Refusal = Refusal::new("cache-in-use");
/// The entry names a pack that is not open.
pub const CACHE_PACK_MISSING: Refusal = Refusal::new("cache-pack-missing");
/// `dstorage.dll` or `DStorageCreateCompressionCodec` is not available; there
/// is no fallback codec.
pub const GDEFLATE_UNAVAILABLE: Refusal = Refusal::new("gdeflate-unavailable");
/// DirectStorage refused to compress the buffer.
pub const GDEFLATE_COMPRESS_FAILED: Refusal = Refusal::new("gdeflate-compress-failed");
/// The asset store folder holds the earlier index-and-packs layout: play
/// refuses it; `enginehook prewarm` removes it and rebuilds the store.
pub const CACHE_OLD_LAYOUT: Refusal = Refusal::new("cache-old-layout");
/// The asset store's manifest is damaged or from another format version.
pub const CACHE_STORE_CORRUPT: Refusal = Refusal::new("cache-store-corrupt");
/// A damaged asset store manifest was replaced from its copy (a log name:
/// nothing is lost).
pub const CACHE_MANIFEST_RESTORED: Refusal = Refusal::new("cache-manifest-restored");
/// The asset data file is not the length its manifest names: it is not valid.
pub const CACHE_STORE_LENGTH: Refusal = Refusal::new("cache-store-length");
/// The store carries the mark of a writing session that did not end: its
/// payloads are not compared with their checksums yet, and play does not
/// read it. The next conversion does the check.
pub const CACHE_STORE_UNCHECKED: Refusal = Refusal::new("cache-store-unchecked");
/// A payload lies past the 2^40 bytes the play form of a manifest can name.
pub const CACHE_STORE_SIZE: Refusal = Refusal::new("cache-store-size");
/// A store opened for play holds where its payloads lie, not its whole
/// manifest: it can be neither listed nor written.
pub const CACHE_PLAY_ONLY: Refusal = Refusal::new("cache-store-play-only");
/// The caller cancelled a compaction of the asset store; the store is the
/// one it was before, untouched.
pub const CACHE_COMPACT_CANCELLED: Refusal = Refusal::new("cache-compact-cancelled");
/// No folder of the kind names the asked identity: which ones are old is not
/// known, and none is removed.
pub const CACHE_NO_CURRENT: Refusal = Refusal::new("cache-no-current-generation");
