#[cfg(test)]
macro_rules! assert_layout {
    ($t:ty, $size:expr, { $($field:ident: $offset:expr),* $(,)? }) => {{
        assert_eq!(::core::mem::size_of::<$t>(), $size, "size of {}", stringify!($t));
        $(
            assert_eq!(
                ::core::mem::offset_of!($t, $field),
                $offset,
                "{}.{}",
                stringify!($t),
                stringify!($field)
            );
        )*
    }};
}

// Text to the console goes through the privacy filter.
#[allow(unused_imports)]
#[macro_use(print, println, eprint, eprintln)]
extern crate enginehook_contract;

mod host;
mod image_watch;

pub mod awake;
// VINT, 2026-12-30. Main-thread job wait diagnostics.
#[cfg(all(windows, target_arch = "x86_64"))]
pub mod joinwake;
pub mod modules;
#[cfg(windows)]
pub mod mousehook;
mod registry;
pub mod runtime;

pub use host::HostPolicy;
pub use registry::{HleExport, HleModule, registry};


use enginehook_loader::{ImportResolver, Provenance, Resolution};
use enginehook_pe::ImportSymbol;

#[derive(Debug, Default)]
pub struct HleResolver {
    pub host: HostPolicy,
}

impl HleResolver {
    pub fn new(host: HostPolicy) -> Self {
        HleResolver { host }
    }

    pub fn classify(&self, dll: &str, symbol: &ImportSymbol) -> Option<Provenance> {
        match self.resolve(dll, symbol) {
            Resolution::Found { provenance, .. } => Some(provenance),
            Resolution::Missing => None,
        }
    }
}

impl ImportResolver for HleResolver {
    fn resolve(&self, dll: &str, symbol: &ImportSymbol) -> Resolution {
        if let Some(address) = registry::lookup(dll, &symbol.to_string()) {
            return Resolution::Found {
                address,
                provenance: Provenance::Hle,
            };
        }
        match self.host.resolve(dll, symbol) {
            Some(address) => Resolution::Found {
                // The function itself; a measuring build keeps its waits.
                address: match symbol {
                    ImportSymbol::Name { name, .. } => enginehook_telemetry::hitch::import(name, address),
                    ImportSymbol::Ordinal(_) => address,
                },
                provenance: Provenance::Host,
            },
            None => Resolution::Missing,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn name(n: &str) -> ImportSymbol {
        ImportSymbol::Name {
            hint: 0,
            name: n.into(),
        }
    }

    #[test]
    fn console_api_resolves_to_hle() {
        let r = HleResolver::new(HostPolicy::none());
        assert_eq!(
            r.classify("XGameRuntime.dll", &name("XGameRuntimeInitialize")),
            Some(Provenance::Hle)
        );
    }

    #[test]
    fn strict_policy_reports_missing() {
        let r = HleResolver::new(HostPolicy::none());
        assert_eq!(
            r.classify("api-ms-win-core-synch-l1-1-0.dll", &name("Sleep")),
            None
        );
    }

    #[test]
    fn exit_process_resolves_to_our_export() {
        let r = HleResolver::default();
        for dll in [
            "kernel32.dll",
            "kernelbase.dll",
            "api-ms-win-core-processthreads-l1-1-0.dll",
        ] {
            assert_eq!(
                r.classify(dll, &name("ExitProcess")),
                Some(Provenance::Hle),
                "{dll}"
            );
        }
    }

    #[cfg(windows)]
    #[test]
    fn shared_api_sets_pass_through_to_host() {
        let r = HleResolver::default();
        assert_eq!(
            r.classify("api-ms-win-core-synch-l1-2-0.dll", &name("Sleep")),
            Some(Provenance::Host)
        );
        assert_eq!(
            r.classify("xmem.dll", &name("XMemSetAllocationHooks")),
            None
        );
    }

    #[cfg(windows)]
    #[test]
    fn overrides_win_over_host() {
        let r = HleResolver::default();
        assert_eq!(
            r.classify(
                "api-ms-win-core-libraryloader-l1-2-0.dll",
                &name("GetModuleHandleW")
            ),
            Some(Provenance::Hle)
        );
    }

    /// No graphics HLE is bound at all. The console page model, the
    /// console device, the BVH builder and the DStorage module are gone from
    /// this crate; the product's native host answers `xmem.dll`,
    /// `kernel32!VirtualFree` and the D3D12 root-signature API from its own
    /// import binds. The non-graphics HLE stays bound.
    #[test]
    fn the_resolver_binds_no_graphics_hle() {
        let r = HleResolver::new(HostPolicy::none());
        for (dll, symbol) in [
            ("xmem.dll", "XMemMapPhysicalPages"),
            ("xmem.dll", "XMemMapPhysicalPagesScatter"),
            ("xmem.dll", "XMemAllocatePhysicalPages"),
            ("xmem.dll", "XMemVirtualAlloc"),
            ("xmem.dll", "XMemVirtualQuery"),
            ("xmem.dll", "XMemAllocDefault"),
            ("xmem.dll", "XMemFreeDefault"),
            ("xmem.dll", "XMemGetWorkingSetStatistics"),
            ("kernel32.dll", "VirtualFree"),
            ("kernelbase.dll", "VirtualFree"),
            ("d3d12_xs.dll", "D3D12XboxCreateDevice"),
            ("d3d12_xs.dll", "D3D12ConfigureVirtualMemoryX"),
            ("d3d12_xs.dll", "D3D12SerializeVersionedRootSignature"),
            ("xcrdapi.dll", "DStorageGetFactory"),
        ] {
            assert_eq!(
                r.classify(dll, &name(symbol)),
                None,
                "must not bind {dll}!{symbol}"
            );
        }
        for (dll, symbol) in [
            ("XGameRuntime.dll", "XGameRuntimeInitialize"),
            ("acphal.dll", "AcpHalCreate"),
        ] {
            assert_eq!(
                r.classify(dll, &name(symbol)),
                Some(Provenance::Hle),
                "the non-graphics HLE stays bound: {dll}!{symbol}"
            );
        }
    }

    /// The console graphics HLE no longer exists in any build: no module
    /// exports the page-mapping model, the console device creation or the
    /// console BVH builder, and a feature must not bring them back.
    #[test]
    fn the_console_graphics_hle_is_not_bound() {
        let r = HleResolver::new(HostPolicy::none());
        for (dll, symbol) in [
            ("xmem.dll", "XMemMapPhysicalPages"),
            ("xmem.dll", "XMemMapPhysicalPagesScatter"),
            ("xmem.dll", "XMemAllocatePhysicalPages"),
            ("d3d12_xs.dll", "D3D12XboxCreateDevice"),
            ("d3d12_xs.dll", "D3D12ConfigureVirtualMemoryX"),
            (
                "xboxbvhbuilder.dll",
                "?Set64BitMortonCodes@XboxBvhBuilder@@QEAAX_N@Z",
            ),
        ] {
            assert_eq!(
                r.classify(dll, &name(symbol)),
                None,
                "the console graphics HLE must not bind {dll}!{symbol}"
            );
        }
    }

    #[test]
    fn the_rpc_runtime_is_implemented_here() {
        let r = HleResolver::new(HostPolicy::none());
        for call in [
            "UuidCreate",
            "UuidCreateSequential",
            "UuidFromStringA",
            "UuidFromStringW",
            "UuidToStringA",
            "UuidToStringW",
            "RpcStringFreeA",
            "RpcStringFreeW",
        ] {
            assert_eq!(
                r.classify("rpcrt4.dll", &name(call)),
                Some(Provenance::Hle),
                "{call}"
            );
        }
        assert_eq!(r.classify("rpcrt4.dll", &name("RpcServerRegisterIf")), None);
    }
}
