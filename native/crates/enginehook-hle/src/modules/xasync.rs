//! XAsync / XTaskQueue: the title's asynchronous call model. A call is an
//! `AsyncBlock` in title memory plus a provider callback; we keep the call
//! state (`Call`) host-side, keyed by the block's address, and use the block's
//! `internal` words only for status and result size, which the title may read
//! directly. Work and completion callbacks run on task queues whose ports are
//! either a thread pool, drained by the title (`Manual`), or run inline.
#![allow(non_snake_case)]
#![allow(clippy::not_unsafe_ptr_arg_deref)]

use std::cell::RefCell;
use std::collections::{BTreeMap, HashMap, VecDeque};
use std::ffi::c_void;
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Condvar, LazyLock, Mutex, MutexGuard, Weak};
use std::time::{Duration, Instant};

use super::xgameruntime::{
    Guid, HRESULT, Interface, Methods, Object, S_OK, add_ref, missing, with_spare,
};

pub const PROVIDER: Guid = Guid {
    data1: 0x073b_7dcb,
    data2: 0x1fcf,
    data3: 0x4030,
    data4: [0x94, 0xbe, 0xe3, 0xc9, 0xeb, 0x62, 0x34, 0x28],
};

pub const E_PENDING: HRESULT = 0x8000_000A_u32 as i32;
pub const E_ABORT: HRESULT = 0x8000_4004_u32 as i32;
pub const E_NOTIMPL: HRESULT = 0x8000_4001_u32 as i32;
pub const E_INVALIDARG: HRESULT = 0x8007_0057_u32 as i32;
pub const E_NOT_SUFFICIENT_BUFFER: HRESULT = 0x8007_007A_u32 as i32;
pub const E_ILLEGAL_METHOD_CALL: HRESULT = 0x8000_000E_u32 as i32;

const WORK: u32 = 0;
const COMPLETION: u32 = 1;
const INFINITE: u32 = u32::MAX;

#[cfg(test)]
mod abi;
mod call;
mod completion;
mod log;
mod monitor;
mod pool;
mod port;
mod queue;
mod queue_api;
#[cfg(test)]
mod tests;
mod timer;
mod vtable;
mod waiters;

pub use call::*;
pub use completion::*;
pub use queue::*;
pub use queue_api::*;
pub use vtable::*;
use monitor::*;
use pool::*;
use port::*;
use timer::*;
use waiters::*;

type Callback = extern "system" fn(*mut c_void, bool);
type MonitorCallback = extern "system" fn(*mut c_void, *const Queue, u32);
type TerminatedCallback = extern "system" fn(*mut c_void);
type CompletionRoutine = extern "system" fn(*mut AsyncBlock);
type Provider = extern "system" fn(u32, *const ProviderData) -> HRESULT;
