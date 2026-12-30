//! Keyboard and mouse in place of the title's pad.
//!
//! - [`controls`]: the controls of the pad the title reads, by name, the key
//!   that stands for each when the player chose none, and where the letters
//!   are on a keyboard.
//! - [`bindings`]: which key does what, the names of the keys, and the text
//!   file the player may edit. The launcher writes the file and the game
//!   reads it, both through here.
//!
//! Nothing here reads a key or a pad: the system layer's input (`enginehook-hle`,
//! `modules/gameinput`) does, the prompts (`enginehook-game`) draw the keys'
//! pictures, and the launcher's Keys page edits the file.

pub mod bindings;
pub mod controls;
