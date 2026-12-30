use super::*;
use enginehook_loader::{ImportResolver, Provenance, Resolution};
use enginehook_pe::ImportSymbol;

/// Answers every import with `provenance`, as a boot-shell resolver that
/// would serve (or wrongly serve) anything.
struct Always(Provenance);

impl ImportResolver for Always {
    fn resolve(&self, _: &str, _: &ImportSymbol) -> Resolution {
        Resolution::Found {
            address: 0x1000,
            provenance: self.0,
        }
    }
}

fn name(n: &str) -> ImportSymbol {
    ImportSymbol::Name {
        hint: 0,
        name: n.into(),
    }
}

#[test]
fn graphics_scope_never_reaches_hle() {
    let hle = Always(Provenance::Hle);
    let exports = HostExports { inner: &hle };
    for (dll, symbol) in [
        ("xmem.dll", "XMemVirtualAlloc"),
        ("xmem.dll", "XMemAllocatePhysicalPages"),
        ("xmem.dll", "XMemAllocDefault"),
        ("d3d12_xs.dll", "D3D12XboxCreateDevice"),
        ("d3d12_xs.dll", "D3D12ConfigureVirtualMemoryX"),
        ("XCRDAPI.dll", "DStorageGetFactory"),
        ("amd_fidelityfx_loader_xbox.dll", "ffxDispatch"),
        ("api-ms-win-core-memory-l1-1-0.dll", "VirtualAlloc"),
        ("kernel32.dll", "VirtualFree"),
        ("kernelbase.dll", "MapViewOfFile"),
        ("dxgi.dll", "CreateDXGIFactory"),
    ] {
        let s = name(symbol);
        assert_eq!(exports.resolve(dll, &s), Resolution::Missing, "{dll}!{symbol}");
        assert!(exports.stops_by_name(dll, &s), "{dll}!{symbol} must stop by name");
    }
}

#[test]
fn native_host_and_pc_memory_dlls_still_resolve() {
    let host = Always(Provenance::Host);
    let exports = HostExports { inner: &host };
    // The real PC kernel serves the memory API; the native modules serve
    // the console libraries the title imports.
    for (dll, symbol) in [
        ("api-ms-win-core-memory-l1-1-0.dll", "VirtualAlloc"),
        ("xg_xs.dll", "XGCreateTextureComputer"),
        ("xmem.dll", "XMemAlloc"),
        ("xmem.dll", "XMemFree"),
        ("d3d12_xs.dll", "D3D12SerializeVersionedRootSignature"),
    ] {
        assert!(
            matches!(exports.resolve(dll, &name(symbol)), Resolution::Found { .. }),
            "{dll}!{symbol}"
        );
    }
}

#[test]
fn parked_scopes_keep_their_hle() {
    let hle = Always(Provenance::Hle);
    let exports = HostExports { inner: &hle };
    for (dll, symbol) in [
        ("XGameRuntime.dll", "XGameRuntimeInitialize"),
        ("acphal.dll", "AcpHalCreate"),
        ("kernel32.dll", "GetProcAddress"),
        ("api-ms-win-core-file-l1-1-0.dll", "CreateFileW"),
    ] {
        let s = name(symbol);
        assert!(
            matches!(exports.resolve(dll, &s), Resolution::Found { .. }),
            "{dll}!{symbol}"
        );
        assert!(!exports.stops_by_name(dll, &s));
    }
}
