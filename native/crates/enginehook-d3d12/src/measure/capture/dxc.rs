//! The DXIL text round trip the access record needs: a container's program as
//! LLVM text, and edited text as a signed container. Both go through the
//! vendored `dxcompiler.dll` (`docs/building.md`), loaded from the directory
//! this build found it in. A capture build only: the product has no compiler.

use std::path::Path;

use windows::Win32::Foundation::HMODULE;
use windows::Win32::Graphics::Direct3D::Dxc::{
    CLSID_DxcAssembler, CLSID_DxcCompiler, CLSID_DxcUtils, DXC_CP_UTF8, DxcCreateInstanceProc, IDxcAssembler, IDxcBlob,
    IDxcBlobEncoding, IDxcCompiler, IDxcUtils,
};
use windows::Win32::System::LibraryLoader::{GetProcAddress, LOAD_WITH_ALTERED_SEARCH_PATH, LoadLibraryExW};
use windows::core::{GUID, HSTRING, Interface, s};

/// The compiler DLL is not where this build found it, or has no entry point.
pub const DXC_MISSING: &str = "capture-dxcompiler-missing";
/// The compiler refused to print the program.
pub const DXC_DISASSEMBLE: &str = "capture-dxil-disassemble";
/// The compiler refused the edited text (its message follows).
pub const DXC_ASSEMBLE: &str = "capture-dxil-assemble";

/// The compiler DLL's entry point. One instance per thread that asks.
pub struct Dxc {
    create: unsafe extern "system" fn(*const GUID, *const GUID, *mut *mut core::ffi::c_void) -> windows::core::HRESULT,
}

impl Dxc {
    /// The vendored compiler (`DXC_DIR`, a build-time path).
    pub fn load() -> Result<Self, String> {
        Self::load_from(&Path::new(env!("DXC_DIR")).join("dxcompiler.dll"))
    }

    fn load_from(dll: &Path) -> Result<Self, String> {
        let missing = |what: &dyn std::fmt::Display| format!("{DXC_MISSING}: {what}");
        // SAFETY: a path of this machine's own vendor directory; the module
        // stays loaded for the process.
        let module: HMODULE = unsafe { LoadLibraryExW(&HSTRING::from(dll), None, LOAD_WITH_ALTERED_SEARCH_PATH) }.map_err(|e| missing(&e))?;
        // SAFETY: a live module and a C string.
        let entry = unsafe { GetProcAddress(module, s!("DxcCreateInstance")) }.ok_or_else(|| missing(&"entry point"))?;
        // SAFETY: `DxcCreateInstance` has this signature (`dxcapi.h`).
        let create: DxcCreateInstanceProc = unsafe { std::mem::transmute(entry) };
        Ok(Self { create: create.ok_or_else(|| missing(&"entry point"))? })
    }

    fn make<T: Interface>(&self, class: &GUID) -> Result<T, String> {
        let mut out = std::ptr::null_mut();
        // SAFETY: the loaded entry point, a class and the interface asked.
        unsafe { (self.create)(class, &T::IID, &mut out) }.ok().map_err(|e| format!("{DXC_MISSING}: {e}"))?;
        // SAFETY: a successful create answers one reference of `T`.
        Ok(unsafe { T::from_raw(out) })
    }

    fn blob(&self, bytes: &[u8]) -> Result<IDxcBlobEncoding, String> {
        let utils: IDxcUtils = self.make(&CLSID_DxcUtils)?;
        let len = u32::try_from(bytes.len()).map_err(|_| DXC_ASSEMBLE.to_owned())?;
        // SAFETY: `len` bytes, copied by the call.
        unsafe { utils.CreateBlob(bytes.as_ptr().cast(), len, DXC_CP_UTF8) }.map_err(|e| format!("{DXC_ASSEMBLE}: {e}"))
    }

    /// The program of a DXIL container as LLVM text.
    pub fn disassemble(&self, dxil: &[u8]) -> Result<String, String> {
        let compiler: IDxcCompiler = self.make(&CLSID_DxcCompiler)?;
        let source = self.blob(dxil)?;
        // SAFETY: live interfaces.
        let text = unsafe { compiler.Disassemble(&source) }.map_err(|e| format!("{DXC_DISASSEMBLE}: {e}"))?;
        let bytes = blob_bytes(&text);
        let text = std::str::from_utf8(&bytes).map_err(|_| DXC_DISASSEMBLE.to_owned())?;
        Ok(text.trim_end_matches('\0').to_owned())
    }

    /// `hlsl`'s `main` for `target`, for this module's tests.
    #[cfg(test)]
    pub fn compile(&self, hlsl: &str, target: &str) -> Result<Vec<u8>, String> {
        let compiler: IDxcCompiler = self.make(&CLSID_DxcCompiler)?;
        let source = self.blob(hlsl.as_bytes())?;
        let (name, entry, target) = (HSTRING::from("test.hlsl"), HSTRING::from("main"), HSTRING::from(target));
        // SAFETY: live interfaces and strings for every call.
        unsafe {
            let result = compiler.Compile(&source, &name, &entry, &target, None, &[], None).map_err(|e| e.to_string())?;
            if result.GetStatus().map_err(|e| e.to_string())?.is_err() {
                return Err(result.GetErrorBuffer().map(|b| String::from_utf8_lossy(&blob_bytes(&b)).into_owned()).unwrap_or_default());
            }
            let mut container = blob_bytes(&result.GetResult().map_err(|e| e.to_string())?);
            crate::dxbc::resign(&mut container);
            Ok(container)
        }
    }

    /// LLVM text as a DXIL container, signed as the translator signs its own.
    pub fn assemble(&self, text: &str) -> Result<Vec<u8>, String> {
        let assembler: IDxcAssembler = self.make(&CLSID_DxcAssembler)?;
        let source = self.blob(text.as_bytes())?;
        // SAFETY: live interfaces for every call below.
        let result = unsafe { assembler.AssembleToContainer(&source) }.map_err(|e| format!("{DXC_ASSEMBLE}: {e}"))?;
        // SAFETY: as above.
        let status = unsafe { result.GetStatus() }.map_err(|e| format!("{DXC_ASSEMBLE}: {e}"))?;
        if status.is_err() {
            // SAFETY: as above.
            let why = unsafe { result.GetErrorBuffer() }.map(|b| String::from_utf8_lossy(&blob_bytes(&b)).into_owned()).unwrap_or_default();
            return Err(format!("{DXC_ASSEMBLE}: {}", why.trim_end_matches('\0').trim()));
        }
        // SAFETY: as above.
        let blob = unsafe { result.GetResult() }.map_err(|e| format!("{DXC_ASSEMBLE}: {e}"))?;
        let mut container = blob_bytes(&blob);
        crate::dxbc::resign(&mut container);
        Ok(container)
    }
}

fn blob_bytes(blob: &IDxcBlob) -> Vec<u8> {
    // SAFETY: a live blob answers its own pointer and size.
    unsafe {
        let (at, len) = (blob.GetBufferPointer().cast::<u8>(), blob.GetBufferSize());
        if at.is_null() || len == 0 { Vec::new() } else { std::slice::from_raw_parts(at, len).to_vec() }
    }
}
