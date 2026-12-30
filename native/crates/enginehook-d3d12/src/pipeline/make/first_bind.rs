//! The bind of a host pipeline, as the build's card needs it: on NVIDIA the
//! first bind of each is one thread's alone (`first_bind/alone.rs`), on every
//! other card the bind and nothing else.

#[cfg(feature = "nvidia")]
mod alone;
#[cfg(feature = "nvidia")]
pub(crate) use alone::FirstBinds;

/// Nothing held: a field of no size.
#[cfg(not(feature = "nvidia"))]
#[derive(Default)]
pub(crate) struct FirstBinds;

#[cfg(not(feature = "nvidia"))]
impl FirstBinds {
    /// Runs `bind`.
    #[inline(always)]
    pub(crate) fn run(&self, _host: usize, bind: impl FnOnce()) {
        bind()
    }
}
