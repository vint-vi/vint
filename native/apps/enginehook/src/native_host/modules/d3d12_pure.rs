//! The pure (device-free) `d3d12_xs.dll` exports, answered by the PC
//! `d3d12.dll` function of the same name.
//!
//! `D3D12SerializeVersionedRootSignature` turns a
//! `D3D12_VERSIONED_ROOT_SIGNATURE_DESC` (same layout on the console) into a blob;
//! it touches no device and no memory model. `XboxBvhBuilder.dll` used to call it
//! at boot; that DLL is now host-served (`xbvh`) and never loaded. Every other
//! `d3d12_xs.dll` export stays unbound: the enginehook seams replace those calls
//! at the engine decision.
//!
//! # The flags
//!
//! The export reads `Version` and `Flags` of the caller's own desc. The title's
//! two callers pass `0x80` and a 16-bit word. Any bit outside the PC flags, or an
//! unknown version, is a named refusal and `STRICT STOP`. No state is kept.

use std::ffi::c_void;
use std::sync::OnceLock;

use enginehook_contract::refusal::{Refusal, stop};
use windows_sys::Win32::System::LibraryLoader::{GetProcAddress, LoadLibraryA};

const DLL: &str = "d3d12_xs.dll";
const SEAM: &str = "d3d12-serialize-root-signature";
const NAME: &str = "D3D12SerializeVersionedRootSignature";

/// The exports answered here, by name.
const PURE: &[&str] = &[NAME];

/// Every `D3D12_ROOT_SIGNATURE_FLAGS` bit PC `d3d12.dll` defines
/// (`ALLOW_INPUT_ASSEMBLER_INPUT_LAYOUT 0x1` .. `SAMPLER_HEAP_DIRECTLY_INDEXED
/// 0x800`).
pub const PC_FLAGS: u32 = 0x0000_0FFF;

/// `D3D_ROOT_SIGNATURE_VERSION_1_0`, `_1_1`, `_1_2`.
const VERSIONS: [u32; 3] = [1, 2, 3];

/// `D3D12_VERSIONED_ROOT_SIGNATURE_DESC`: the three desc versions share the
/// prefix `{NumParameters, pParameters, NumStaticSamplers, pStaticSamplers,
/// Flags}`; only the pointed-to element types differ, which this export never
/// reads.
#[repr(C)]
#[derive(Clone, Copy)]
struct VersionedDesc {
    version: u32,
    /// The union is 8-aligned: the desc starts at `+0x08`.
    union_at: u32,
    parameters: u32,
    parameter_array: *const c_void,
    samplers: u32,
    sampler_array: *const c_void,
    flags: u32,
}

const _: () = assert!(std::mem::size_of::<VersionedDesc>() == 48);
const _: () = assert!(std::mem::offset_of!(VersionedDesc, flags) == 40);

type Serialize = unsafe extern "system" fn(*const VersionedDesc, *mut *mut c_void, *mut *mut c_void) -> i32;

/// Checks the `version` and `flags` of a desc before PC serializes it; the
/// error is the refusal name.
pub fn check_flags(version: u32, flags: u32) -> Result<(), &'static str> {
    if !VERSIONS.contains(&version) {
        return Err("root-signature-version-unknown");
    }
    if flags & !PC_FLAGS != 0 {
        return Err("root-signature-flags-unknown");
    }
    Ok(())
}

/// The PC `d3d12.dll` export, resolved once.
fn pc_serialize() -> Option<Serialize> {
    static FUNCTION: OnceLock<usize> = OnceLock::new();
    let address = *FUNCTION.get_or_init(|| {
        // SAFETY: NUL-terminated names; d3d12.dll is a system library that
        // stays loaded for the process (the device uses it).
        unsafe {
            let module = LoadLibraryA(c"d3d12.dll".as_ptr().cast());
            if module.is_null() {
                return 0;
            }
            GetProcAddress(module, c"D3D12SerializeVersionedRootSignature".as_ptr().cast())
                .map_or(0, |f| f as usize)
        }
    });
    // SAFETY: a non-zero address is the documented export of this signature.
    (address != 0).then(|| unsafe { std::mem::transmute::<usize, Serialize>(address) })
}

/// `HRESULT D3D12SerializeVersionedRootSignature(const D3D12_VERSIONED_ROOT_SIGNATURE_DESC*, ID3DBlob**, ID3DBlob**)`.
unsafe extern "system" fn serialize_versioned(
    desc: *const VersionedDesc,
    blob: *mut *mut c_void,
    error: *mut *mut c_void,
) -> i32 {
    if desc.is_null() {
        stop(SEAM, Refusal::new("root-signature-desc-null"));
    }
    // SAFETY: the caller passes its versioned desc; only the shared prefix is
    // read (the smallest union arm ends at `Flags`).
    let copy = unsafe { desc.read_unaligned() };
    check_flags(copy.version, copy.flags).unwrap_or_else(|name| stop(SEAM, Refusal::new(name)));
    let Some(serialize) = pc_serialize() else {
        stop(SEAM, Refusal::new("root-signature-host-export-missing"));
    };
    // SAFETY: `copy` is the caller's desc; its
    // parameter and sampler arrays are the caller's and outlive the call.
    unsafe { serialize(&copy, blob, error) }
}

/// The address this host answers for the pure export `name` that `dll`
/// imports.
pub fn export(dll: &str, name: &str) -> Option<usize> {
    if !dll.eq_ignore_ascii_case(DLL) || !PURE.contains(&name) {
        return None;
    }
    Some(serialize_versioned as *const () as usize)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_pc_flags_are_accepted() {
        assert_eq!(check_flags(2, 0x80), Ok(()));
        assert_eq!(check_flags(2, 0x401), Ok(()));
        assert_eq!(check_flags(1, PC_FLAGS), Ok(()));
        assert_eq!(check_flags(3, 0), Ok(()));
    }

    #[test]
    fn other_bits_and_versions_are_refused_by_name() {
        assert_eq!(check_flags(2, 0x0100_0000), Err("root-signature-flags-unknown"));
        assert_eq!(check_flags(2, 0x1000), Err("root-signature-flags-unknown"));
        assert_eq!(check_flags(0, 0), Err("root-signature-version-unknown"));
        assert_eq!(check_flags(4, 0), Err("root-signature-version-unknown"));
    }

    #[test]
    fn the_export_is_served_by_name_only() {
        assert!(export("D3D12_XS.dll", NAME).is_some());
        assert!(export("d3d12.dll", NAME).is_none());
        assert!(export(DLL, "D3D12CreateRootSignatureDeserializer").is_none());
    }

    /// A signature of a root SRV t0, a root UAV u0 and 16 constants b0
    /// serializes through the export.
    #[cfg(windows)]
    #[test]
    fn a_signature_serializes() {
        // D3D12_ROOT_PARAMETER1: type, the 8-aligned union (descriptor
        // {reg, space, flags} / constants {reg, space, count}), visibility;
        // 32 bytes.
        #[repr(C)]
        struct Param1 {
            kind: u32,
            union_at: u32,
            register: u32,
            space: u32,
            third: u32,
            union_end: u32,
            visibility: u32,
            end: u32,
        }
        const _: () = assert!(std::mem::size_of::<Param1>() == 32);
        let param = |kind, third| Param1 { kind, union_at: 0, register: 0, space: 0, third, union_end: 0, visibility: 0, end: 0 };
        // Root SRV (3), root UAV (4), 16 32-bit constants (1).
        let params = [param(3, 0), param(4, 0), param(1, 16)];
        let desc = VersionedDesc {
            version: 2,
            union_at: 0,
            parameters: 3,
            parameter_array: params.as_ptr().cast(),
            samplers: 0,
            sampler_array: std::ptr::null(),
            flags: 0,
        };
        // As the product's start does: this binary exports the D3D12 runtime
        // version it ships in `D3D12\` beside `enginehook.exe`. The test binary
        // is in another folder, so without this d3d12.dll answers
        // `D3D12_ERROR_INVALID_REDIST` for every call.
        crate::match_d3d12_core();
        let (mut blob, mut error) = (std::ptr::null_mut(), std::ptr::null_mut());
        let hr = unsafe { serialize_versioned(&desc, &mut blob, &mut error) };
        assert_eq!(hr, 0, "PC serialize of the desc");
        assert!(!blob.is_null());
        // SAFETY: an `ID3DBlob` the call returned; Release is vtable slot 2.
        unsafe {
            let vtable = *(blob as *const *const unsafe extern "system" fn(*mut c_void) -> u32);
            (*vtable.add(2))(blob);
        }
    }
}
