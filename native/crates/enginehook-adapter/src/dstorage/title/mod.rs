//! The title's side of DirectStorage: its COM objects (factory, files, queues,
//! status arrays) answered with native Win32 file I/O, and the hooks that put
//! them in place. A request for bytes the CPU reads is read on the queue's
//! worker, decoded on a pool and applied to the CPU destination the call site
//! named. A request whose destination is a GPU chunk's token is not read
//! here: it becomes a load of the stored piece into video memory
//! ([`crate::dstorage::piece_store`]), or nothing when the conversion kept
//! what its readers need.

mod bcpack;
pub mod com;
pub(super) mod decode_pool;
pub(super) mod hooks;
mod inflight;
pub(super) mod install;
pub mod request;
pub mod reread;
pub mod source_pool;
mod status_word;
pub mod trace;
mod wave;
mod worker;

#[cfg(test)]
#[path = "tests_hooks.rs"]
mod tests;

pub use install::{audit, install, install_table};

enginehook_telemetry::counters! {
    pub REQUESTS = "dstorage/requests";
    pub APPLIED = "dstorage/applied";
    pub SERVED_UNREAD = "dstorage/served-unread";
    pub DROPPED_UNSUBMITTED = "dstorage/dropped-unsubmitted";
    pub CPU_SITE_CALLS = "dstorage/cpu-site-calls";
    // Batches handed to a queue worker; `Submit` never waits for them.
    pub BATCHES = "dstorage/batches";
    // Time the worker runs one batch (reads, decode, texture upload).
    pub BATCH_RUN = "dstorage/batch-run";
    // Queue worker (I/O thread): time inside `ReadFile` (a warm buffered read
    // copies from the OS cache here), and time waiting with only reads in
    // flight (disk) or with a decode outstanding (pool).
    pub READ_ISSUE = "dstorage/read-issue";
    pub READ_WAIT = "dstorage/read-wait";
    pub DECODE_WAIT = "dstorage/decode-wait";
    // Decodes: reads handed to the worker pool, and decode time per pool
    // worker (`decode-w<n>`) or on a queue worker that helped.
    pub DECODE_POSTED = "dstorage/decode-posted";
    pub DECODE_HELPED = "dstorage/decode-helped";
    pub DECODE_W0 = "dstorage/decode-w0";
    pub DECODE_W1 = "dstorage/decode-w1";
    pub DECODE_W2 = "dstorage/decode-w2";
    pub DECODE_W3 = "dstorage/decode-w3";
    pub DECODE_W4 = "dstorage/decode-w4";
    pub DECODE_W5 = "dstorage/decode-w5";
    pub DECODE_W6 = "dstorage/decode-w6";
    pub DECODE_W7 = "dstorage/decode-w7";
    pub BCPACK_UNPACKED = "dstorage/bcpack-requests";
    pub BCPACK_BYTES = "dstorage/bytes-unpacked";
    pub QUEUE_FULL_WAITS = "dstorage/queue-full-waits";
    pub QUEUE_FULL_SLOW = "dstorage/queue-full-slow";
    pub QUEUES = "dstorage/queues";
    pub FILES = "dstorage/files";
    pub BYTES_READ = "dstorage/bytes-read";
    pub BYTES_INFLATED = "dstorage/bytes-inflated";
}
