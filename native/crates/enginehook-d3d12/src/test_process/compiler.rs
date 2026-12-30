//! Tests and examples only: small programs written in a test's own text, compiled by the
//! host's `D3DCompile` (`d3dcompiler_47.dll`, part of Windows) into `DXBC`.
//!
//! The program itself compiles no HLSL while it runs: its shaders are files of
//! `shaders/`, compiled by the build (`build.rs`, `own_shaders`). Wine's
//! `d3dcompiler_47` is not Microsoft's and refuses or drops parts of them.
//!
//! The examples take this file by its path: it names nothing of the crate.

use std::sync::OnceLock;

type Result<T> = std::result::Result<T, &'static str>;

/// Compiles one HLSL entry with the host's `D3DCompile`.
///
/// `source`/`name` are the HLSL and its debug name, `entry`/`target` the
/// function and profile. `compiler_shape` names a host without the DLL or the
/// export, `compile_shape` a source the compiler refuses (or answers without
/// code).
pub fn compile_hlsl(
    source: &str,
    name: &str,
    entry: &str,
    target: &str,
    compiler_shape: &'static str,
    compile_shape: &'static str,
) -> Result<Vec<u8>> {
    let compile = compiler(compiler_shape)?;
    let source = source.as_bytes();
    let entry = std::ffi::CString::new(entry).map_err(|_| compile_shape)?;
    let target = std::ffi::CString::new(target).map_err(|_| compile_shape)?;
    let name = std::ffi::CString::new(name).map_err(|_| compile_shape)?;
    let mut code: *mut core::ffi::c_void = std::ptr::null_mut();
    let mut errors: *mut core::ffi::c_void = std::ptr::null_mut();
    // SAFETY: the source, the two strings and the name live for the call; the
    // host writes two owned blobs into the out slots, which are released below.
    let hr = unsafe {
        compile(
            source.as_ptr().cast(),
            source.len(),
            name.as_ptr().cast(),
            std::ptr::null(),
            std::ptr::null(),
            entry.as_ptr().cast(),
            target.as_ptr().cast(),
            0,
            0,
            &mut code,
            &mut errors,
        )
    };
    // SAFETY: `errors` is either null or the blob the host wrote for this call.
    let messages = unsafe { take_blob(errors) };
    // SAFETY: `code` is either null or the blob the host wrote for this call.
    let bytes = unsafe { take_blob(code) };
    if hr < 0 {
        let text = messages
            .as_deref()
            .map(|bytes| String::from_utf8_lossy(bytes).trim().to_owned())
            .unwrap_or_default();
        tracing::warn!(
            hresult = format_args!("{hr:#x}"),
            messages = %text,
            source = %name.to_string_lossy(),
            "the shader source was refused"
        );
        return Err(compile_shape);
    }
    let bytes = bytes.ok_or_else(|| compile_shape)?;
    if bytes.is_empty() {
        return Err(compile_shape);
    }
    Ok(bytes)
}

/// The host's `D3DCompile`, resolved once from `d3dcompiler_47.dll`.
type Compile = unsafe extern "system" fn(
    *const core::ffi::c_void,
    usize,
    *const core::ffi::c_char,
    *const core::ffi::c_void,
    *const core::ffi::c_void,
    *const core::ffi::c_char,
    *const core::ffi::c_char,
    u32,
    u32,
    *mut *mut core::ffi::c_void,
    *mut *mut core::ffi::c_void,
) -> i32;

static COMPILER: OnceLock<Option<Compile>> = OnceLock::new();

fn compiler(shape: &'static str) -> Result<Compile> {
    // The cache holds the resolution, not a refusal's name: a missing DLL is
    // named by each caller's own `shape`, so a second seam does not inherit the
    // first seam's refusal name.
    let compile = COMPILER
        .get_or_init(|| {
            let name: Vec<u16> = "d3dcompiler_47.dll\0".encode_utf16().collect();
            // SAFETY: both calls take plain values; the module handle is the
            // host's own and its export table is read at the documented slot.
            let module = unsafe { load_library(name.as_ptr()) };
            if module.is_null() {
                return None;
            }
            // SAFETY: `module` is a live module handle and the name is a
            // NUL-terminated ASCII export name.
            let export = unsafe { get_proc_address(module, c"D3DCompile".as_ptr().cast()) };
            if export.is_null() {
                return None;
            }
            // SAFETY: the export is the host's `D3DCompile`, whose signature is
            // the one `Compile` states.
            Some(unsafe { std::mem::transmute::<*const core::ffi::c_void, Compile>(export) })
        });
    match compile {
        Some(compile) => Ok(*compile),
        None => Err(shape),
    }
}

// `LoadLibraryW`/`GetProcAddress` from the process's own kernel32, declared
// here so the crate adds no link input for a DLL the present may never need.
#[link(name = "kernel32")]
unsafe extern "system" {
    #[link_name = "LoadLibraryW"]
    fn load_library(name: *const u16) -> *mut core::ffi::c_void;
    #[link_name = "GetProcAddress"]
    fn get_proc_address(
        module: *mut core::ffi::c_void,
        name: *const core::ffi::c_char,
    ) -> *const core::ffi::c_void;
}

/// Reads an `ID3DBlob` the host wrote and releases it.
///
/// The blob's bytes are copied before the release, so the answer owns its own
/// copy and the host object is gone when this returns.
///
/// # Safety
///
/// `blob` is null or a live `ID3DBlob` the host handed out for this call.
unsafe fn take_blob(blob: *mut core::ffi::c_void) -> Option<Vec<u8>> {
    if blob.is_null() {
        return None;
    }
    // SAFETY: `blob` is a COM object whose table's slot 3 is
    // `GetBufferPointer` and slot 4 `GetBufferSize`; slot 2 is `Release`.
    let table = unsafe { *(blob as *mut *const *const ()) };
    let pointer: unsafe extern "system" fn(*mut core::ffi::c_void) -> *const u8 =
        unsafe { std::mem::transmute(*table.add(3)) };
    let size: unsafe extern "system" fn(*mut core::ffi::c_void) -> usize =
        unsafe { std::mem::transmute(*table.add(4)) };
    let release: unsafe extern "system" fn(*mut core::ffi::c_void) -> u32 =
        unsafe { std::mem::transmute(*table.add(2)) };
    let (at, len) = (unsafe { pointer(blob) }, unsafe { size(blob) });
    let bytes = if at.is_null() || len == 0 {
        Vec::new()
    } else {
        // SAFETY: the blob owns `len` bytes at `at`; the copy happens before
        // the release below.
        unsafe { std::slice::from_raw_parts(at, len).to_vec() }
    };
    unsafe { release(blob) };
    Some(bytes)
}

#[test]
fn a_refused_source_is_named_by_the_callers_shape() {
    const SOURCE: &str = "float4 ps_main() : SV_Target { return 1; }";
    let refused = compile_hlsl("float4 ps_main() : SV_Target { return nothing; }", "bad", "ps_main", "ps_5_0", "t-compiler", "t-compile");
    assert_eq!(refused, Err("t-compile"));
    // An entry the source lacks is the compiler's refusal too.
    let missing = compile_hlsl(SOURCE, "good", "ps_absent", "ps_5_0", "t-compiler", "t-compile");
    assert_eq!(missing, Err("t-compile"));
    // A name with an interior NUL never reaches the host.
    let nul = compile_hlsl(SOURCE, "good", "ps\0main", "ps_5_0", "t-compiler", "t-compile");
    assert_eq!(nul, Err("t-compile"));
}
