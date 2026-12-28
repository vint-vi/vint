//! Platform-level data formats, shared by every Xbox Series title.
//!
//! [`texture`] computes GPU layouts and copies between tiled and linear rows.
//! [`bcpack`] unpacks compressed texture blocks, [`xma`] decodes XMA2 audio
//! and [`gfx`] reads and rewrites vector shapes in Scaleform movies.

pub mod bcpack;
pub mod abc;
pub mod gfx;
pub mod texture;
pub mod xma;
