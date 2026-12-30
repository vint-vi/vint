//! The port's settings: the model and its file, the title's own quality
//! levels, the F9 performance overlay ([`hud`]: the counter and the notices as
//! shapes) and the F10 menu (state, keys, layout).
//!
//! Engine-free and platform-free but for two host queries ([`locale`], the
//! Windows display language behind `language = auto`, and [`monitor`], the
//! main monitor's size, the largest `internal_resolution` and the `wide_output` sizes offered); the
//! refresh rate behind the automatic frame cap ([`cap`]) is the shared fact of the contract: the title-settings seam
//! (`enginehook-adapter::title_settings`) reads and asks the title's levels,
//! the present path draws the quads ([`layout::Quad`]) this crate lays out,
//! and the title client's message handler hands keys to [`hub::key`].

pub mod cap;
mod renderer;
pub mod effects;
pub mod file;
pub mod first_person;
pub mod first_start;
pub mod fixes;
pub mod group;
pub mod hub;
pub mod hud;
pub mod input;
pub mod knobs;
pub mod layout;
pub mod locale;
pub mod menu;
pub mod menu_view;
pub mod model;
pub mod monitor;
pub mod profiles;
pub mod texture_detail;
pub mod untested;
pub mod upscaling;
pub mod wide;
pub mod words;

#[cfg(test)]
mod menu_tests;
#[cfg(test)]
mod tests;
#[cfg(test)]
mod language_tests;
#[cfg(test)]
mod start_tests;
