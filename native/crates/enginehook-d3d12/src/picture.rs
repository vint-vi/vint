//! Picture selections supplied by the runner before it starts any workers.
//! A standalone device or replay without a runner keeps the original defaults.
use std::sync::OnceLock;

#[derive(Default)]
pub struct Options {
    pub background: Option<String>,
    pub accent: Option<String>,
    pub exposure: Option<String>,
    pub generation: Option<String>,
}

static OPTIONS: OnceLock<Options> = OnceLock::new();

pub fn configure(options: Options) {
    OPTIONS.get_or_init(|| options);
}

pub(crate) fn current() -> &'static Options {
    OPTIONS.get_or_init(Options::default)
}
