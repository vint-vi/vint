//! What watches the machine while the title runs: the memory of the card and
//! of Windows, the waits for the disk, and the time idle threads stay awake. Nothing here makes or fills a
//! resource; [`crate::resource`] calls in where a figure is counted.

pub mod card;
pub(crate) mod disk_waits;
pub mod idle_looks;
pub mod memory;
