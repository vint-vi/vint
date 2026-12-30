//! The game's saves on the disk, and what a player does with them outside the
//! game.
//!
//! - [`store`]: the versioned layout of a save's folder, and the one way a
//!   version is written (staged, flushed, renamed).
//! - [`title_rules`]: what the title itself asks of a save before it takes it.
//! - [`copies`]: copies of all saves, bounded automatic ones, and a restore
//!   that is whole or nothing.
//! - [`import`]: saves of another program that runs the same title.
//! - [`photos`]: the phone's photos as picture files.
//!
//! No system call of the title is answered here and nothing is hooked: the
//! game save provider (`enginehook-hle`, `modules/xgamesave`) and the
//! `enginehook saves` command are the two callers.

pub mod copies;
pub mod import;
pub mod photos;
pub mod store;
pub mod title_rules;

#[cfg(test)]
mod tests {
    mod copies;
    mod import;
    mod photos;
}
