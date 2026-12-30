// Text to the console goes through the privacy filter. No `println!` here today:
// the name stays, so that a new one is filtered too.
#[allow(unused_imports)]
#[macro_use(println, eprintln)]
extern crate enginehook_contract;

pub mod config;
pub mod conversion_threads;
pub mod cpus;
pub mod data_folder;
pub mod layout;
pub mod log_format;
pub mod logging;
pub mod policy;
pub mod privacy;

pub use config::Config;
pub use policy::{PolicyError, ensure_outside_repo};
