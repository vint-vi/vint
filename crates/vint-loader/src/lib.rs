//! Checked patches for [VINT weather](../../../docs/engineering/full-renderer.md#dynamic-weather-and-rain).
//! Image loading and thread setup belong to the native workspace's enginehook-loader.

mod detour;

pub use detour::{DetourError, detour, patch, replace};
