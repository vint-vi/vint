//! What measures and explains the GPU work: times by pass, counts, names, the
//! trail read at a hang, the removal data and the captures. Most of it is in the
//! measuring and diagnostics builds only; each module says which.

#[cfg(feature = "shader-capture")]
pub mod capture;
/// Which programs read chosen buffers, list by list (measuring build).
#[cfg(feature = "telemetry")]
pub mod buffer_readers;
/// Diagnostics builds only: every different message of the debug layer, once with its count.
#[cfg(feature = "diagnostics")]
pub(crate) mod debug_messages;
#[cfg(feature = "diagnostics")]
pub mod debug_name;
/// Diagnostics builds only: work that traces a top-level structure before its first build.
#[cfg(feature = "diagnostics")]
pub mod first_trace;
/// Device-removed diagnostics (DRED): the page fault in measuring builds, the
/// breadcrumbs too in diagnostics builds.
#[cfg(any(feature = "telemetry", feature = "diagnostics"))]
pub mod dred;
/// No DRED in the product: no fault VA to report.
#[cfg(not(any(feature = "telemetry", feature = "diagnostics")))]
pub mod dred {
    /// What DRED recorded for a page fault (none in this build).
    #[derive(Clone, Debug, Default, PartialEq, Eq)]
    pub struct PageFault {
        pub va: u64,
        pub flags: i32,
        pub existing: Vec<Allocation>,
        pub freed: Vec<Allocation>,
    }
    /// One DRED allocation node.
    #[derive(Clone, Debug, PartialEq, Eq)]
    pub struct Allocation {
        pub kind: i32,
        pub object: u64,
        pub name: String,
    }
    /// Always `None`: the device publishes no DRED data in this build.
    pub fn page_fault() -> Option<PageFault> {
        None
    }
}
/// Names in the GPU timeline, for a profiler; off unless asked for.
pub mod gpu_events;
/// How busy the system says the GPU is with this process.
pub(crate) mod gpu_load;
pub mod gpu_time;
/// Which pass each queue was executing when the GPU hung: read at the stop.
pub mod gpu_trail;
/// Diagnostics builds only: which GPU wait each queue stands in.
#[cfg(feature = "diagnostics")]
pub(crate) mod gpu_waits;
/// The pipeline change before a mesh execute (measuring and diagnostics).
#[cfg(any(test, feature = "telemetry", feature = "diagnostics"))]
pub mod mesh_change;
/// Group counts of the GPU-written mesh records (measuring and diagnostics).
#[cfg(any(test, feature = "telemetry", feature = "diagnostics"))]
pub mod mesh_groups;
/// Who may read a texture whose layout an upload list moves (measuring build).
#[cfg(feature = "telemetry")]
pub mod relayout;
/// What the title's local-light shadow maps draw, and why (measuring build).
#[cfg(any(test, feature = "telemetry", feature = "diagnostics"))]
pub mod shadow_lights;
#[cfg(feature = "telemetry")]
pub(crate) mod sync_trace;
/// The GPU addresses the title hands to a list, checked against the live
/// booked resources (`gpu-va-outside-resource`): a diagnostics build stops.
/// Absent from every other build, the measuring one too.
#[cfg(feature = "diagnostics")]
pub(crate) mod va_check;
