//! The AMD FidelityFX SDK (2.4.0, MIT) host: loads the signed PC DLLs by full
//! path, creates an upscale context on the native device and forwards the
//! SDK calls.
//!
//! The backend speaks only the SDK's own vocabulary (`ffx_api.h`,
//! `ffx_upscale.h`, `ffx_api_dx12.h`): a [`CreatePlan`] the adapter decoded
//! from the title's create chain, and SDK descriptors the adapter already
//! translated (native command list). It never reads an engine record.
//!
//! DLL choice: the folder is a boot fact (the settings file's
//! `fsr4_dll_dir`, empty = beside the binary). The effect DLL
//! (`amd_fidelityfx_upscaler_dx12.dll`) is loaded **first**, by full path,
//! then the loader: the loader reuses an effect module already loaded in the
//! process before it searches the executable's folder (SDK `ffx-api.md`
//! "Effect DLL lookup", rule 1), so the chosen folder's DLL is the one that
//! runs, never a second copy beside the binary. A proxy DLL of the same name
//! in that folder is loaded the same way. A missing file is a named refusal.

use std::ffi::{CStr, OsString, c_char, c_void};
use std::os::windows::ffi::OsStringExt;
use std::path::{Path, PathBuf};

use enginehook_contract::refusal::Refusal;
use windows::Win32::Foundation::HMODULE;
use windows::Win32::Graphics::Direct3D12::ID3D12Device;
use windows::Win32::System::LibraryLoader::{GetModuleFileNameW, GetProcAddress, LoadLibraryW};
use windows::core::{Interface, PCSTR, PCWSTR};

use super::origin::{self, Loaded, Origin};
use crate::machine::memory::shared_ledger::{Item, around, freed, made};

/// The loader DLL the application loads (SDK `ffx-api.md`).
pub const LOADER_DLL: &str = "amd_fidelityfx_loader_dx12.dll";
/// The effect DLL with the FSR 4 / 3.1 / 2 upscaler providers.
pub const UPSCALER_DLL: &str = "amd_fidelityfx_upscaler_dx12.dll";

/// The signed DLLs selected by the build for D3D12 and adapter tests.
#[cfg(any(test, feature = "test-vendor-ags"))]
pub fn test_dll_dir() -> PathBuf {
    PathBuf::from(env!("FIDELITYFX_TEST_DIR"))
}

/// The loader DLL is not in the chosen folder or does not load.
pub const LOADER_MISSING: Refusal = Refusal::new("fsr4-loader-missing");
/// The upscaler DLL is not in the chosen folder or does not load.
pub const UPSCALER_MISSING: Refusal = Refusal::new("fsr4-upscaler-dll-missing");
/// The loader lacks one of the four API entries.
pub const LOADER_EXPORTS: Refusal = Refusal::new("fsr4-loader-exports");
/// `ffxCreateContext` answered an error: no provider for this GPU/driver
/// (FSR 4 needs an RDNA 3 or newer AMD GPU) or a bad description.
pub const NO_PROVIDER: Refusal = Refusal::new("fsr4-no-provider");
/// The provider the shipped SDK picked is not FSR 4.x.
pub const PROVIDER_NOT_4: Refusal = Refusal::new("fsr4-provider-not-4");
/// The user's own upscaler ([`Origin`]) answered an error to `ffxCreateContext`.
pub const OWN_UPSCALER: Refusal = Refusal::new("fsr4-own-upscaler-create");

/// `FFX_API_RETURN_OK`.
pub const RETURN_OK: u32 = 0;
/// AMD's own check of what each dispatch is given, in the diagnostics build.
#[cfg_attr(not(feature = "diagnostics"), path = "ffx/checked_off.rs")]
mod checked;

/// `FFX_API_CREATE_CONTEXT_DESC_TYPE_UPSCALE`.
pub const CREATE_UPSCALE: u64 = 0x0001_0000;
/// `FFX_API_DISPATCH_DESC_TYPE_UPSCALE`.
pub const DISPATCH_UPSCALE: u64 = 0x0001_0001;
/// `FFX_API_QUERY_DESC_TYPE_UPSCALE_GETJITTERPHASECOUNT`.
pub const QUERY_PHASE_COUNT: u64 = 0x0001_0004;
/// `FFX_API_QUERY_DESC_TYPE_UPSCALE_GETJITTEROFFSET`.
pub const QUERY_JITTER_OFFSET: u64 = 0x0001_0005;
/// `FFX_API_QUERY_DESC_TYPE_UPSCALE_GPU_MEMORY_USAGE`.
pub const QUERY_GPU_MEMORY: u64 = 0x0001_0008;
/// `FFX_API_CREATE_CONTEXT_DESC_TYPE_UPSCALE_VERSION`.
pub const CREATE_UPSCALE_VERSION: u64 = 0x0001_000B;
/// `FFX_API_CREATE_CONTEXT_DESC_TYPE_BACKEND_DX12`.
pub const BACKEND_DX12: u64 = 0x0000_0002;
/// `FFX_API_QUERY_DESC_TYPE_GET_PROVIDER_VERSION`.
pub const QUERY_PROVIDER_VERSION: u64 = 6;
/// Where a [`QUERY_GPU_MEMORY`] description holds the pointer to its answer.
const MEMORY_ANSWER_AT: usize = 0x10;
/// `sizeof(ffxDispatchDescUpscale)`: the last field, `flags`, at `+0x1AC`.
pub const DISPATCH_UPSCALE_SIZE: usize = 0x1B0;
/// `ffxDispatchDescUpscale::commandList`.
pub const DISPATCH_LIST_AT: usize = 0x10;
/// `ffxDispatchDescUpscale::color` .. `output`: seven `FfxApiResource`.
pub const DISPATCH_RESOURCES_AT: usize = 0x18;
/// `ffxDispatchDescUpscale::reset`.
pub const DISPATCH_RESET_AT: usize = 0x198;
/// `sizeof(FfxApiResource)`.
pub const RESOURCE_SIZE: usize = 0x30;

/// `ffxApiHeader`.
#[repr(C)]
#[derive(Clone, Copy, Debug)]
pub struct Header {
    pub kind: u64,
    pub next: *mut Header,
}

/// `ffxCreateContextDescUpscale`.
#[repr(C)]
struct CreateUpscale {
    header: Header,
    flags: u32,
    max_render: [u32; 2],
    max_upscale: [u32; 2],
    message: usize,
}

/// `ffxCreateBackendDX12Desc`.
#[repr(C)]
struct BackendDx12 {
    header: Header,
    device: *mut c_void,
}

/// `ffxCreateContextDescUpscaleVersion`.
#[repr(C)]
struct UpscaleVersion {
    header: Header,
    version: u32,
}

/// `ffxQueryGetProviderVersion`.
#[repr(C)]
struct ProviderVersion {
    header: Header,
    id: u64,
    name: *const c_char,
}

/// `ffxQueryDescGetVersions`.
#[repr(C)]
struct GetVersions {
    header: Header,
    create_type: u64,
    device: *mut c_void,
    count: *mut u64,
    ids: *mut u64,
    names: *mut *const c_char,
}

/// `FFX_API_QUERY_DESC_TYPE_GET_VERSIONS`.
pub const QUERY_GET_VERSIONS: u64 = 4;

const _: () = assert!(std::mem::size_of::<CreateUpscale>() == 0x30);
const _: () = assert!(std::mem::offset_of!(CreateUpscale, message) == 0x28);
const _: () = assert!(std::mem::size_of::<UpscaleVersion>() == 0x18);

/// What the title's create chain asks for, decoded once by the adapter.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct CreatePlan {
    /// `FfxApiCreateContextUpscaleFlags`.
    pub flags: u32,
    pub max_render: (u32, u32),
    pub max_upscale: (u32, u32),
    /// The upscaler API version the title was built against.
    pub version: u32,
}

/// The provider a context runs.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Provider {
    pub id: u64,
    pub name: String,
}

type CreateFn = unsafe extern "C" fn(*mut usize, *mut Header, *const c_void) -> u32;
type DestroyFn = unsafe extern "C" fn(*mut usize, *const c_void) -> u32;
type CallFn = unsafe extern "C" fn(*mut usize, *mut Header) -> u32;

/// The loaded SDK: the two modules (never unloaded) and the four entries.
pub struct Sdk {
    create: CreateFn,
    destroy: DestroyFn,
    dispatch: CallFn,
    query: CallFn,
    /// The loader's full path.
    pub loader: PathBuf,
    /// The effect DLL's full path.
    pub upscaler: PathBuf,
    /// The effect DLL's file version (`a.b.c.d`), when it carries one.
    pub upscaler_version: Option<String>,
    /// The effect DLL's module base (its `HMODULE`).
    pub upscaler_base: usize,
    /// The effect DLL file's BLAKE3 (hex): which build runs.
    pub upscaler_blake3: String,
    /// Whose code answers the calls.
    pub origin: Origin,
}

/// Whether a provider version name names FSR 4.x (`FSR 4.1.2`, a driver
/// provider `FSR 4.1.2 *`, or a bare `4.1.2`).
pub fn provider_is_4(name: &str) -> bool {
    let name = name.trim();
    let rest = name.strip_prefix("FSR").map(str::trim_start).unwrap_or(name);
    let major: String = rest.chars().take_while(char::is_ascii_digit).collect();
    major == "4" && rest[major.len()..].starts_with('.')
}

/// The provider a context may run: with the shipped DLLs only FSR 4.x; the
/// user's own upscaler under whatever name it gives, or none.
fn accepted(origin: Origin, provider: Option<Provider>) -> Option<Provider> {
    if origin.is_own() {
        return Some(provider.unwrap_or_else(|| Provider { id: 0, name: "no name given".to_owned() }));
    }
    provider.filter(|provider| provider_is_4(&provider.name))
}

/// The two DLL paths in `dir`, each refused by name when the file is absent.
pub fn dll_paths(dir: &Path) -> Result<(PathBuf, PathBuf), Refusal> {
    let loader = dir.join(LOADER_DLL);
    let upscaler = dir.join(UPSCALER_DLL);
    if !upscaler.is_file() {
        return Err(UPSCALER_MISSING);
    }
    if !loader.is_file() {
        return Err(LOADER_MISSING);
    }
    Ok((loader, upscaler))
}

fn wide(path: &Path) -> Vec<u16> {
    use std::os::windows::ffi::OsStrExt;
    path.as_os_str().encode_wide().chain(std::iter::once(0)).collect()
}

fn load(path: &Path, missing: Refusal) -> Result<HMODULE, Refusal> {
    let name = wide(path);
    // SAFETY: a NUL-terminated wide path; the module stays loaded for the
    // process (never freed: the SDK's contexts live in it).
    unsafe { LoadLibraryW(PCWSTR(name.as_ptr())) }.map_err(|_| missing)
}

type Entry = unsafe extern "system" fn() -> isize;

/// The create, destroy, dispatch and query entries of `module`.
fn entries(module: HMODULE) -> Result<[Entry; 4], Refusal> {
    Ok([entry(module, c"ffxCreateContext")?, entry(module, c"ffxDestroyContext")?, entry(module, c"ffxDispatch")?, entry(module, c"ffxQuery")?])
}

fn entry(module: HMODULE, name: &CStr) -> Result<Entry, Refusal> {
    // SAFETY: a loaded module and a NUL-terminated export name.
    unsafe { GetProcAddress(module, PCSTR(name.as_ptr().cast())) }.ok_or(LOADER_EXPORTS)
}

/// The file the loader mapped for `module`: Windows answers an already-loaded
/// module of the same name, which can be another folder's copy (a proxy or
/// another tool's DLL). The hash and the version must describe this file.
fn loaded_path(module: HMODULE) -> Option<PathBuf> {
    let mut name = vec![0u16; 1024];
    // SAFETY: a loaded module and a buffer of the length given.
    let mut length = unsafe { GetModuleFileNameW(Some(module), &mut name) } as usize;
    if length == 0 {
        return None;
    }
    if length >= name.len() {
        name.resize(32 * 1024, 0);
        // SAFETY: the buffer now holds the longer path.
        length = unsafe { GetModuleFileNameW(Some(module), &mut name) } as usize;
        if length == 0 || length >= name.len() {
            return None;
        }
    }
    Some(PathBuf::from(OsString::from_wide(&name[..length])))
}

/// The `VS_FIXEDFILEINFO` version of `path`, as `a.b.c.d`.
pub(crate) fn file_version(path: &Path) -> Option<String> {
    use windows::Win32::Storage::FileSystem::{
        GetFileVersionInfoSizeW, GetFileVersionInfoW, VS_FIXEDFILEINFO, VerQueryValueW,
    };
    let name = wide(path);
    // SAFETY: a NUL-terminated path; the buffer is the size the call answers.
    unsafe {
        let size = GetFileVersionInfoSizeW(PCWSTR(name.as_ptr()), None);
        if size == 0 {
            return None;
        }
        let mut data = vec![0u8; size as usize];
        GetFileVersionInfoW(PCWSTR(name.as_ptr()), None, size, data.as_mut_ptr().cast()).ok()?;
        let mut info: *mut c_void = std::ptr::null_mut();
        let mut len = 0u32;
        let root: Vec<u16> = "\\\0".encode_utf16().collect();
        if !VerQueryValueW(data.as_ptr().cast(), PCWSTR(root.as_ptr()), &mut info, &mut len).as_bool()
            || info.is_null()
            || (len as usize) < std::mem::size_of::<VS_FIXEDFILEINFO>()
        {
            return None;
        }
        let info = &*info.cast::<VS_FIXEDFILEINFO>();
        Some(format!(
            "{}.{}.{}.{}",
            info.dwFileVersionMS >> 16,
            info.dwFileVersionMS & 0xFFFF,
            info.dwFileVersionLS >> 16,
            info.dwFileVersionLS & 0xFFFF
        ))
    }
}

impl Sdk {
    /// Loads the effect DLL, then the loader, from `dir` by full path.
    pub fn load(dir: &Path) -> Result<Sdk, Refusal> {
        let (loader_path, upscaler_path) = dll_paths(dir)?;
        let upscaler = load(&upscaler_path, UPSCALER_MISSING)?;
        let loader = load(&loader_path, LOADER_MISSING)?;
        let loader_path = loaded_path(loader).unwrap_or(loader_path);
        let upscaler_path = loaded_path(upscaler).unwrap_or(upscaler_path);
        let [create, destroy, dispatch, query] = entries(loader)?;
        let origin;
        let upscaler_blake3;
        {
            let loader_file = std::fs::read(&loader_path).map_err(|_| LOADER_MISSING)?;
            let upscaler_file = std::fs::read(&upscaler_path).map_err(|_| UPSCALER_MISSING)?;
            upscaler_blake3 = super::model::blake3_hex(&upscaler_file);
            let at = |entries: [Entry; 4]| entries.map(|entry| entry as usize);
            // SAFETY: the two modules, loaded from the files just read. A DLL
            // without the four entries is not the shipped one: its file says so.
            origin = unsafe {
                origin::of(
                    &Loaded {
                        base: loader.0 as usize,
                        file: &loader_file,
                        blake3: &super::model::blake3_hex(&loader_file),
                        entries: at([create, destroy, dispatch, query]),
                    },
                    &Loaded {
                        base: upscaler.0 as usize,
                        file: &upscaler_file,
                        blake3: &upscaler_blake3,
                        entries: entries(upscaler).map(at).unwrap_or_default(),
                    },
                )
            };
        }
        // SAFETY: the SDK's documented C signatures (`ffx_api.h`).
        unsafe {
            Ok(Sdk {
                create: std::mem::transmute::<Entry, CreateFn>(create),
                destroy: std::mem::transmute::<Entry, DestroyFn>(destroy),
                dispatch: std::mem::transmute::<Entry, CallFn>(dispatch),
                query: std::mem::transmute::<Entry, CallFn>(query),
                upscaler_version: file_version(&upscaler_path),
                upscaler_base: upscaler.0 as usize,
                upscaler_blake3,
                origin,
                loader: loader_path,
                upscaler: upscaler_path,
            })
        }
    }

    /// Creates an upscale context on `device` with the title's flags, sizes
    /// and version link, then reads the provider it runs. The context handle
    /// is the SDK's own (opaque).
    pub fn create(&self, device: &ID3D12Device, plan: &CreatePlan) -> Result<(usize, Provider), (Refusal, u32)> {
        let mut version = UpscaleVersion {
            header: Header { kind: CREATE_UPSCALE_VERSION, next: std::ptr::null_mut() },
            version: plan.version,
        };
        let mut backend = BackendDx12 {
            header: Header { kind: BACKEND_DX12, next: (&raw mut version).cast() },
            device: device.as_raw(),
        };
        let mut desc = CreateUpscale {
            header: Header { kind: CREATE_UPSCALE, next: (&raw mut backend).cast() },
            flags: plan.flags | checked::FLAG,
            max_render: [plan.max_render.0, plan.max_render.1],
            max_upscale: [plan.max_upscale.0, plan.max_upscale.1],
            message: checked::receiver(),
        };
        let mut context = 0usize;
        // SAFETY: a complete chain on this stack frame, a live device.
        let code = around(Item::Upscaler, || enginehook_telemetry::doing::during(enginehook_telemetry::doing::Doing::Upscaler, || unsafe { (self.create)(&mut context, (&raw mut desc).cast(), std::ptr::null()) }));
        if code != RETURN_OK || context == 0 {
            return Err((if self.origin.is_own() { OWN_UPSCALER } else { NO_PROVIDER }, code));
        }
        made(Item::Upscaler, 0);
        let provider = match accepted(self.origin, self.provider(context)) {
            Some(provider) => provider,
            None => {
                // SAFETY: the context just created, never used on a list.
                unsafe { self.destroy(context) };
                return Err((PROVIDER_NOT_4, code));
            }
        };
        Ok((context, provider))
    }

    /// `ffxQueryGetProviderVersion` on `context`.
    pub fn provider(&self, mut context: usize) -> Option<Provider> {
        let mut query = ProviderVersion {
            header: Header { kind: QUERY_PROVIDER_VERSION, next: std::ptr::null_mut() },
            id: 0,
            name: std::ptr::null(),
        };
        // SAFETY: a live context and a query of the documented layout.
        let code = unsafe { (self.query)(&mut context, (&raw mut query).cast()) };
        if code != RETURN_OK || query.name.is_null() {
            return None;
        }
        // SAFETY: the SDK answers a NUL-terminated static name.
        let name = unsafe { CStr::from_ptr(query.name) }.to_string_lossy().into_owned();
        Some(Provider { id: query.id, name })
    }

    /// The upscale provider versions the SDK offers on `device`
    /// (`ffxQueryDescGetVersions`, no context), newest first.
    pub fn versions(&self, device: &ID3D12Device) -> Vec<Provider> {
        let mut count = 0u64;
        let mut desc = GetVersions {
            header: Header { kind: QUERY_GET_VERSIONS, next: std::ptr::null_mut() },
            create_type: CREATE_UPSCALE,
            device: device.as_raw(),
            count: &mut count,
            ids: std::ptr::null_mut(),
            names: std::ptr::null_mut(),
        };
        // SAFETY: a count-only query of the documented layout.
        if unsafe { (self.query)(std::ptr::null_mut(), (&raw mut desc).cast()) } != RETURN_OK || count == 0 {
            return Vec::new();
        }
        let mut ids = vec![0u64; count as usize];
        let mut names = vec![std::ptr::null::<c_char>(); count as usize];
        desc.ids = ids.as_mut_ptr();
        desc.names = names.as_mut_ptr();
        // SAFETY: arrays of the capacity in `count`.
        if unsafe { (self.query)(std::ptr::null_mut(), (&raw mut desc).cast()) } != RETURN_OK {
            return Vec::new();
        }
        ids.iter()
            .zip(&names)
            .take(count as usize)
            .map(|(&id, &name)| Provider {
                id,
                // SAFETY: the SDK answers NUL-terminated static names.
                name: if name.is_null() { String::new() } else { unsafe { CStr::from_ptr(name) }.to_string_lossy().into_owned() },
            })
            .collect()
    }

    /// `ffxQuery(context, desc)`.
    ///
    /// # Safety
    /// `context` is a live context of this SDK; `desc` a complete SDK query.
    pub unsafe fn query(&self, mut context: usize, desc: *mut Header) -> u32 {
        // SAFETY: by this function's contract.
        unsafe { (self.query)(&mut context, desc) }
    }

    /// Zeroes the answer of a [`QUERY_GPU_MEMORY`] before it is asked of the
    /// user's own upscaler: OptiScaler answers OK and writes nothing, and the
    /// title adds the answer, from its uninitialised stack, to a running total.
    /// 0 = not told.
    ///
    /// # Safety
    /// `desc` is a complete SDK query whose answer pointer is null or writable.
    pub unsafe fn clear_unwritten(&self, desc: *mut Header) {
        // SAFETY: by this function's contract; the answer is
        // `FfxApiEffectMemoryUsage`, two `u64`.
        unsafe {
            if self.origin.is_own() && (*desc).kind == QUERY_GPU_MEMORY {
                let answer = desc.cast::<u8>().add(MEMORY_ANSWER_AT).cast::<*mut [u64; 2]>().read_unaligned();
                if !answer.is_null() {
                    answer.write_unaligned([0; 2]);
                }
            }
        }
    }

    /// `ffxDispatch(context, desc)`: records into the native list the
    /// descriptor names.
    ///
    /// # Safety
    /// `context` is live; `desc` a complete `ffxDispatchDescUpscale` whose
    /// list is an open native list and whose resources are live.
    pub unsafe fn dispatch(&self, mut context: usize, desc: *mut Header) -> u32 {
        // SAFETY: by this function's contract.
        enginehook_telemetry::doing::during(enginehook_telemetry::doing::Doing::Upscaler, || unsafe { (self.dispatch)(&mut context, desc) })
    }

    /// `ffxDestroyContext(context)`.
    ///
    /// # Safety
    /// `context` is live and no submitted list that used it is still running.
    pub unsafe fn destroy(&self, mut context: usize) -> u32 {
        // SAFETY: by this function's contract.
        let code = unsafe { (self.destroy)(&mut context, std::ptr::null()) };
        freed(Item::Upscaler, 0);
        code
    }
}

#[cfg(test)]
#[path = "ffx_tests.rs"]
mod tests;
