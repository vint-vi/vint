//! A picture wider than 16:9: what the output seam does for it.
//!
//! - [`shape`]: the camera and gameplay code sees the shape the picture has.
//! - [`root`]: the interface's root keeps the authored height and takes the
//!   output's shape.
//! - [`map_cursor`]: the pause-map cursor in its centred pane's units.
//! - [`wide_canvas`]: full-screen stretch canvases and the loading art keep
//!   their shape.
//!
//! The rows are in the seam's one table and are installed by its one
//! installer ([`super::install`]); on a 16:9 start none of the interface rows
//! is written.

pub(super) mod map_cursor;
pub(super) mod root;
pub(super) mod shape;
pub(super) mod wide_canvas;

#[cfg(test)]
mod tests {
    mod map_cursor;
    mod shape;
    mod wide_canvas;
}
