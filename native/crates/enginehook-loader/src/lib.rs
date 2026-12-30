// Text to the console goes through the privacy filter.
#[allow(unused_imports)]
#[macro_use(print, println, eprint, eprintln)]
extern crate enginehook_contract;

#[cfg(windows)]
pub mod callhook;
#[cfg(windows)]
mod console_cpu;
pub mod detail;
pub mod frame_rate;
pub mod load;
mod report;
#[cfg(windows)]
pub mod save_capture;
pub mod scenes;
pub mod title_rows;

#[cfg(windows)]
pub use report::crash::{
    locate, log_crash, log_crashes_to, note_title_output, report_crashes, report_unhandled,
};
#[cfg(all(windows, feature = "diagnostics"))]
pub use report::crash::save_on_crash;
pub use load::prepare::{PrepareError, PreparedImage, prepare};
pub use load::resolve::{ImportResolver, Provenance, Resolution};
#[cfg(all(windows, feature = "diagnostics"))]
pub use report::stacks::{dump_stacks, dump_stacks_on_schedule};
#[cfg(all(windows, feature = "diagnostics"))]
pub use report::profile::profile_on_schedule;
#[cfg(all(windows, feature = "diagnostics"))]
pub use report::sampler::sample_on_request;
#[cfg(all(windows, feature = "telemetry"))]
pub use report::sampler::roles::sample_roles_on_request;
#[cfg(windows)]
pub use report::stall_threads::register_stall_report;
#[cfg(windows)]
pub use load::threads::disable_thread_calls;
#[cfg(windows)]
pub use load::threads::exit_notices;
#[cfg(windows)]
pub use load::thunks::UnimplementedPolicy;
#[cfg(windows)]
pub use load::windows::{
    BindReport, LoadedImage, MissingImport, SlotError, WithTitleDlls, load, load_title_dll,
    load_title_dlls,
};

pub const DLL_PROCESS_ATTACH: u32 = 1;
pub const DLL_PROCESS_DETACH: u32 = 0;
