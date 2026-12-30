use enginehook_pe::ImportSymbol;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Provenance {
    Hle,
    Host,
    Title,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Resolution {
    Found {
        address: usize,
        provenance: Provenance,
    },
    Missing,
}

pub trait ImportResolver {
    fn resolve(&self, dll: &str, symbol: &ImportSymbol) -> Resolution;

    /// Whether an unresolved `dll!symbol` must stop by name when called,
    /// whatever the run's unimplemented policy (a zero return would be a fake
    /// success). Only meaningful for a [`Resolution::Missing`] answer.
    fn stops_by_name(&self, _dll: &str, _symbol: &ImportSymbol) -> bool {
        false
    }
}
