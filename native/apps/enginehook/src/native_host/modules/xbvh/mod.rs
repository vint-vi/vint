//! Native `XboxBvhBuilder.dll`: the seven builder exports the title imports,
//! served by the host so the real DLL is never loaded and none of its 52
//! builder programs is ever created.
//!
//! All seven are x64 member functions (`rcx = this`). The title allocates the
//! object itself, constructs it with the device and `false`, keeps the pointer
//! in the builder global and passes it back as `this` to every other export;
//! it never reads a field of it. The dtor runs in an engine function before
//! the title frees the 24 bytes.
//!
//! R0 answers the ctor/dtor for real (the object holds one reference to the
//! device the title passed) and accepts `Set64BitMortonCodes` (a console
//! build-algorithm hint with no PC equivalent: the driver chooses its own
//! build). Prebuild, Build, Copy and Rehydrate (R2-R4) forward to the seam
//! `enginehook_adapter::xdxr`, which decodes the title's records once and
//! records native DXR on the title's own list. Rehydrate builds each entry
//! from its geometry inputs with scratch the host reserves (the title passes
//! none) into the native BLAS the adapter booked at the slot's destination
//! store (`xdxr::rehydrate_dest`) in place of the streamed asset's own bytes.

use std::ffi::c_void;

use enginehook_contract::refusal::{Refusal, stop};

/// The seam name every refusal of this module stops with.
const SEAM: &str = "rt-native-dxr";

/// The one DLL this module serves.
pub const DLL: &str = "XboxBvhBuilder.dll";

const CTOR: &str = "??0XboxBvhBuilder@@QEAA@PEAUID3D12Device11@@_N@Z";
const DTOR: &str = "??1XboxBvhBuilder@@QEAA@XZ";
const BUILD: &str = "?BuildRaytracingAccelerationStructureBatched2X@XboxBvhBuilder@@QEAAXPEAUID3D12GraphicsCommandList6@@IPEBUD3D12XBOX_BUILD_RAYTRACING_ACCELERATION_STRUCTURE_BATCHED_DESC2@@@Z";
const COPY: &str = "?CopyRaytracingAccelerationStructure@XboxBvhBuilder@@QEAAXPEAUID3D12GraphicsCommandList4@@_K1W4D3D12_RAYTRACING_ACCELERATION_STRUCTURE_COPY_MODE@@@Z";
const PREBUILD: &str = "?GetRaytracingAccelerationStructurePrebuildInfo@XboxBvhBuilder@@QEAAXPEBUD3D12_BUILD_RAYTRACING_ACCELERATION_STRUCTURE_INPUTS@@PEBUD3D12XBOX_XDXR_STREAM_DESC@@PEAUD3D12_RAYTRACING_ACCELERATION_STRUCTURE_PREBUILD_INFO@@@Z";
const REHYDRATE: &str = "?RehydrateRaytracingAccelerationStructureBatched2X@XboxBvhBuilder@@QEAAJPEAUID3D12GraphicsCommandList8@@IPEBUD3D12_BUILD_RAYTRACING_ACCELERATION_STRUCTURE_DESC@@PEB_K@Z";
const MORTON: &str = "?Set64BitMortonCodes@XboxBvhBuilder@@QEAAX_N@Z";

/// Whether `dll` names the library this module serves.
pub fn serves(dll: &str) -> bool {
    dll.eq_ignore_ascii_case(DLL)
}

/// The host address of export `name`, when `dll` is the served library. Any
/// other export of the DLL is not imported by the title and stays unbound.
pub fn export(dll: &str, name: &str) -> Option<usize> {
    if !serves(dll) {
        return None;
    }
    let address = match name {
        CTOR => ctor as *const () as usize,
        DTOR => dtor as *const () as usize,
        BUILD => build_batched2x as *const () as usize,
        COPY => copy as *const () as usize,
        PREBUILD => prebuild_info as *const () as usize,
        REHYDRATE => rehydrate_batched2x as *const () as usize,
        MORTON => set_64bit_morton_codes as *const () as usize,
        _ => return None,
    };
    Some(address)
}

/// The 24 bytes the title allocates for the builder. The title reads none of
/// them; the host keeps the device here.
#[repr(C)]
struct Builder {
    /// The device the title passed (its console `ID3D12Device11` object),
    /// with one reference this builder owns and drops in the dtor.
    device: *mut c_void,
    _reserved: [u64; 2],
}

const _: () = assert!(std::mem::size_of::<Builder>() == 0x18);

#[cold]
fn refuse(name: &'static str) -> ! {
    stop(SEAM, Refusal::new(name))
}

/// IUnknown slot `index` (1 AddRef, 2 Release) of COM object `object`.
///
/// # Safety
/// `object` is a live COM object.
unsafe fn unknown_call(object: *mut c_void, index: usize) -> u32 {
    // SAFETY: a COM object starts with its vtable pointer; slots 1/2 are
    // `ULONG (this)`.
    unsafe {
        let vtable = *(object as *const *const unsafe extern "system" fn(*mut c_void) -> u32);
        (*vtable.add(index))(object)
    }
}

/// Whether the ctor can serve this call, or the refusal name. The title passes
/// `false`; the meaning of `true` is not proved.
fn ctor_shape(null_argument: bool, flag: u8) -> Result<(), &'static str> {
    if null_argument {
        return Err("xdxr-ctor-null-argument");
    }
    if flag != 0 {
        return Err("xdxr-ctor-flag-unported");
    }
    Ok(())
}

/// `XboxBvhBuilder::XboxBvhBuilder(ID3D12Device11*, bool)`.
unsafe extern "system" fn ctor(this: *mut Builder, device: *mut c_void, flag: u8) -> *mut Builder {
    if let Err(name) = ctor_shape(this.is_null() || device.is_null(), flag) {
        refuse(name);
    }
    // SAFETY: the title's live device; the reference is released in the dtor.
    unsafe { unknown_call(device, 1) };
    // SAFETY: the title's own 24-byte allocation for this object.
    unsafe { this.write(Builder { device, _reserved: [0; 2] }) };
    this
}

/// `XboxBvhBuilder::~XboxBvhBuilder()`.
unsafe extern "system" fn dtor(this: *mut Builder) {
    if this.is_null() {
        refuse("xdxr-dtor-null-this");
    }
    // SAFETY: an object this host's ctor wrote; the title frees the bytes
    // after this returns.
    let device = unsafe { std::mem::replace(&mut (*this).device, std::ptr::null_mut()) };
    if !device.is_null() {
        // SAFETY: the one reference the ctor took.
        unsafe { unknown_call(device, 2) };
    }
}

/// `void BuildRaytracingAccelerationStructureBatched2X(ID3D12GraphicsCommandList6*, UINT, const BATCHED_DESC2*)`:
/// native builds on the title's list (`enginehook_adapter::xdxr::build_batched`).
unsafe extern "system" fn build_batched2x(this: *mut Builder, list: *mut c_void, count: u32, descs: *const c_void) {
    if this.is_null() {
        refuse("xdxr-build-null-this");
    }
    // SAFETY: the title's own arguments.
    unsafe { enginehook_adapter::xdxr::build_batched(list.cast_const().cast(), count, descs.cast()) }
}

/// `void CopyRaytracingAccelerationStructure(ID3D12GraphicsCommandList4*, u64 dst, u64 src, mode)`:
/// the native compaction copy on the title's list.
unsafe extern "system" fn copy(this: *mut Builder, list: *mut c_void, dst: u64, src: u64, mode: u32) {
    if this.is_null() {
        refuse("xdxr-copy-null-this");
    }
    // SAFETY: the title's own arguments.
    unsafe { enginehook_adapter::xdxr::copy(list.cast_const().cast(), dst, src, mode) }
}

/// `void GetRaytracingAccelerationStructurePrebuildInfo(const INPUTS*, const XDXR_STREAM_DESC*, PREBUILD_INFO*)`:
/// the device's own prebuild answer.
unsafe extern "system" fn prebuild_info(this: *mut Builder, inputs: *const c_void, stream: *const c_void, out: *mut c_void) {
    if this.is_null() {
        refuse("xdxr-prebuild-null-this");
    }
    // SAFETY: the title's own arguments.
    unsafe { enginehook_adapter::xdxr::prebuild(inputs.cast(), stream.cast(), out.cast()) }
}

/// `HRESULT RehydrateRaytracingAccelerationStructureBatched2X(ID3D12GraphicsCommandList8*, UINT, const BUILD_DESC*, const u64*)`:
/// a native BLAS build per entry from its geometry inputs
/// (`enginehook_adapter::xdxr::rehydrate_batched`); the packed console
/// structures and their headers are never read.
unsafe extern "system" fn rehydrate_batched2x(
    this: *mut Builder,
    list: *mut c_void,
    count: u32,
    descs: *const c_void,
    _headers: *const u64,
) -> i32 {
    if this.is_null() {
        refuse("xdxr-rehydrate-null-this");
    }
    // SAFETY: the title's own arguments.
    unsafe { enginehook_adapter::xdxr::rehydrate_batched(list.cast_const().cast(), count, descs.cast()) }
}

/// `void Set64BitMortonCodes(bool)`: the console builder's Morton-code width.
/// The PC driver picks its own build algorithm, so there is nothing to record.
unsafe extern "system" fn set_64bit_morton_codes(this: *mut Builder, _enable: u8) {
    if this.is_null() {
        refuse("xdxr-morton-null-this");
    }
}

#[cfg(test)]
mod tests;
