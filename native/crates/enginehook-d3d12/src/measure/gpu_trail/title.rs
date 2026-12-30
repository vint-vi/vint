//! The title's own watchdog block (`console/list/markers.rs`): 3 frame slots x
//! 18 `u32`. Cell 0 is the frame value the engine writes, cell 1 the last pass
//! marker the direct queue reached in that frame (a marker comes before its
//! pass's work, and lands when all work before it is done: the pass itself may
//! still run), the rest belong to contexts the title gives a cell of their
//! own. The CPU zeroes a slot when it starts recording its frame.

use std::fmt::Write as _;

use super::names;

/// Cells per frame slot.
pub const CELLS: usize = 18;
/// Words of the whole block.
pub const WORDS: usize = 3 * CELLS;

/// One frame slot, decoded.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct FrameMarks {
    /// The frame value; 0: the GPU has not begun the slot's frame.
    pub frame: u32,
    /// The last pass marker the frame's lists reached; 0: none yet.
    pub pass: u32,
    /// Other cells that hold a marker.
    pub others: u32,
    /// The GPU began a later frame, so this one's direct work is done.
    pub passed: bool,
}

/// The three slots, oldest frame first (slots not begun come first). Frames
/// compare by signed difference, as the title's reader does, so a wrap of the
/// frame value keeps the order.
pub fn title_frames(words: &[u32; WORDS]) -> [FrameMarks; 3] {
    let mut frames = [FrameMarks::default(); 3];
    for (slot, out) in frames.iter_mut().enumerate() {
        let cells = &words[slot * CELLS..(slot + 1) * CELLS];
        *out = FrameMarks {
            frame: cells[0],
            pass: cells[1],
            others: cells[2..].iter().filter(|v| **v != 0).count() as u32,
            passed: false,
        };
    }
    frames.sort_by(|a, b| match (a.frame, b.frame) {
        (0, 0) => std::cmp::Ordering::Equal,
        (0, _) => std::cmp::Ordering::Less,
        (_, 0) => std::cmp::Ordering::Greater,
        (a, b) => (a.wrapping_sub(b) as i32).cmp(&0),
    });
    frames[0].passed = frames[0].frame != 0;
    frames[1].passed = frames[1].frame != 0;
    frames
}

/// One line for the three slots.
pub fn title_line(frames: &[FrameMarks; 3]) -> String {
    let mut out = String::from("title markers (direct queue):");
    if frames.iter().all(|f| f.frame == 0) {
        out.push_str(" no frame begun");
        return out;
    }
    for f in frames.iter().filter(|f| f.frame != 0) {
        let state = if f.passed { "done" } else { "stopped here" };
        let _ = write!(out, " frame {} {state}, last pass begun=", f.frame);
        match f.pass {
            0 => out.push_str("none"),
            value => names::write(&mut out, value),
        }
        if f.others != 0 {
            let _ = write!(out, " other-cells={}", f.others);
        }
        out.push(';');
    }
    out
}
