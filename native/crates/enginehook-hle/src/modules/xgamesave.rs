#![allow(clippy::not_unsafe_ptr_arg_deref)]

use std::ffi::{CString, c_char, c_void};
use std::path::{Path, PathBuf};
use std::sync::Mutex;

use super::xasync::{self, AsyncBlock, E_INVALIDARG};
use super::xgameruntime::{
    Guid, HRESULT, Interface, Methods, Object, S_OK, add_ref, missing, put, text, with_spare,
};
use super::{storage, xuser};
use crate::runtime;
use enginehook_saves::photos;
use enginehook_saves::store::*;

#[cfg(test)]
mod abi;
mod callbacks;
mod files_folder;
mod handles;
#[cfg(feature = "diagnostics")]
mod probe;
mod report;
#[cfg(test)]
mod tests;
mod worker;

use callbacks::*;
use files_folder::*;
use handles::*;
#[cfg(feature = "diagnostics")]
pub use probe::write_probe;
use report::*;

pub const PROVIDER: Guid = Guid::new(
    0x704c_3f58,
    0xe629,
    0x4cc2,
    [0xb1, 0x97, 0x30, 0x51, 0x1b, 0x99, 0x6f, 0xe2],
);
pub const IID_2026: Guid = Guid::new(
    0x1bff_f3af,
    0xf14a,
    0x40a3,
    [0x8e, 0x35, 0x9a, 0xda, 0x90, 0x65, 0x93, 0xf9],
);

pub static OBJECT: Object = Object::new("game save", &VTABLE);
pub const INTERFACES: &[Interface] =
    &[(PROVIDER, PROVIDER, &OBJECT), (PROVIDER, IID_2026, &OBJECT)];

pub const INVALID_CONTAINER_NAME: HRESULT = 0x8083_0001_u32 as i32;
pub const NO_ACCESS: HRESULT = 0x8083_0002_u32 as i32;
pub const OUT_OF_LOCAL_STORAGE: HRESULT = 0x8083_0003_u32 as i32;
pub const UPDATE_TOO_BIG: HRESULT = 0x8083_0005_u32 as i32;
pub const QUOTA_EXCEEDED: HRESULT = 0x8083_0006_u32 as i32;
pub const BUFFER_TOO_SMALL: HRESULT = 0x8083_0007_u32 as i32;
pub const BLOB_NOT_FOUND: HRESULT = 0x8083_0008_u32 as i32;

/// What a process that ends waits for: a save the title submitted is written
/// on our worker, which ends with the process.
pub(crate) fn finish_pending() {
    if !worker::settle_all(std::time::Duration::from_secs(10)) {
        tracing::warn!("the process ends with a game save not yet written; the save before it stays");
    }
}

/// Makes a stop wait for a save the title submitted. Called before any cache
/// registers: the stores share one budget in the order they came, and a save
/// cannot be made again.
pub fn flush_at_stop() {
    enginehook_contract::sink::add_store_flush("saves", worker::flush);
}

/// After a save is on the disk: its container may be a photo. The work is
/// the photo thread's; without a title's folder (a test) there is none.
fn photos_changed(tree: &Path) {
    let storage = runtime::title().storage;
    if storage.parent().is_some_and(|p| !p.as_os_str().is_empty()) {
        photos::changed(tree, storage.with_file_name(photos::FOLDER));
    }
}

const QUOTA: u64 = 256 << 20;

static VTABLE: Methods<41> = with_spare([
    missing::<0> as *const (),
    add_ref as *const (),
    add_ref as *const (),
    initialize as *const (),
    initialize_async as *const (),
    initialize_result as *const (),
    close_provider as *const (),
    quota as *const (),
    quota_async as *const (),
    quota_result as *const (),
    delete_container as *const (),
    delete_async as *const (),
    delete_result as *const (),
    container_info as *const (),
    enumerate_containers as *const (),
    containers_by_name as *const (),
    create_container as *const (),
    close_container as *const (),
    all_blobs as *const (),
    enumerate_blobs as *const (),
    read_blobs as *const (),
    read_async as *const (),
    read_result as *const (),
    create_update as *const (),
    close_update as *const (),
    write_blob as *const (),
    delete_blob as *const (),
    submit as *const (),
    submit_async as *const (),
    submit_result as *const (),
    files_folder_async as *const (),
    files_folder_result as *const (),
    files_quota as *const (),
]);
