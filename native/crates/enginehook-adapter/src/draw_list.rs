//! Which of its draw lists the title records on this thread: a field of the
//! title's thread-local block, set when it begins one and cleared when it ends
//! it.

use enginehook_seam::title_tls;

/// Title TLS: the draw list, an index in the title's own table.
const TLS_DRAW_LIST: usize = 0x950;

/// The draw list's index; 0 outside of one and on a thread without a title
/// TLS block.
pub fn index() -> u32 {
    match title_tls::block() {
        0 => 0,
        // SAFETY: a title thread's TLS block; the word lies inside it.
        tls => unsafe { ((tls + TLS_DRAW_LIST) as *const u32).read_volatile() },
    }
}
