use super::*;
use std::sync::atomic::AtomicU32;

mod calls;
mod monitors;
mod pool;
mod ports;
mod terminate;

use calls::*;
pub(super) use calls::resume_cleanup_if_waiting;
use ports::*;


fn slot<F: Copy>(offset: usize) -> F {
    crate::modules::xgameruntime::method(&OBJECT, offset)
}
