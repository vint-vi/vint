//! Monotonic frame deadlines. Each host owns the timer and the presentation queue.
#![forbid(unsafe_code)]

pub mod enginehook;
pub mod motion;
pub mod smooth;
