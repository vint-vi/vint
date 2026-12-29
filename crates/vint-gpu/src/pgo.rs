//! Offline compiler training for builders without an indoor profile.
//! These are generated inputs for VINT's CPU hot paths. No title, adapter,
//! graphics driver, recorded assets or local pipeline history is needed.

use crate::shadow::span;
use crate::watch::{PAGE, TestWatch};

// The normal release has no LLVM instrumentation. A trainer runs in a
// fresh private working directory with LLVM_PROFILE_FILE set by the tool.
// Only the first explicitly stopped recording qualifies, never the implicit
// dump at process exit or a benchmark snapshot.
#[cfg(vint_pgo_train)]
pub(crate) fn start_capture() -> bool {
    use std::sync::atomic::{AtomicBool, Ordering};
    static TAKEN: AtomicBool = AtomicBool::new(false);
    if std::env::var_os("VINT_PGO_CAPTURE").as_deref() != Some("1".as_ref())
        || std::env::var_os("VINT_DRIVE_BENCH").is_some()
        || TAKEN.swap(true, Ordering::Relaxed)
    {
        return false;
    }
    unsafe extern "C" {
        fn __llvm_profile_reset_counters();
    }
    // SAFETY: the training build links the LLVM runtime, one writer only.
    unsafe { __llvm_profile_reset_counters() };
    true
}

#[cfg(vint_pgo_train)]
pub(crate) fn finish_capture(frames: u64) -> std::io::Result<()> {
    use std::io::{Error, Write};
    unsafe extern "C" {
        fn __llvm_profile_dump() -> i32;
    }
    let folder = std::env::current_dir()?;
    vint_core::ensure_outside_repo(&folder).map_err(Error::other)?;
    // SAFETY: paired with the single reset above. LLVM marks a successful
    // dump complete so shutdown cannot overwrite the measured interval.
    if unsafe { __llvm_profile_dump() } != 0 {
        return Err(Error::other("Could not save compiler profile"));
    }
    let mut marker = std::fs::File::create_new(folder.join("capture.complete"))?;
    writeln!(marker, "{frames}")
}

pub fn exercise() {
    crate::descriptor::exercise_shapes();
    crate::host::exercise_copy_runs(cfg!(test));
    exercise_uploads();
}

pub(crate) fn exercise_uploads() {
    for pages in [2, 8, 32] {
        let len = pages * PAGE;
        let mut source = TestWatch::new(len);
        let mut staging = vec![0; len];
        let mut device = vec![0; len];
        for n in 0..256 {
            // Include full replacements, small edits, separated writes
            // and closes which wrote nothing since the last transfer.
            let at = n * 1237 % (len - 1024);
            match n % 16 {
                0 => source.data().fill(n as u8),
                1 => {}
                2 => {
                    source.data()[at] = n as u8;
                    source.data()[len - 1] = n as u8;
                }
                _ => source.data()[at..at + 1024].fill(n as u8),
            }
            let changed = source.take_at(n % 8 == 7);
            let (sent, ok) = span::stage(&mut staging, changed, |at, dst| {
                dst.copy_from_slice(&source.data()[at..at + dst.len()]);
                true
            });
            assert!(ok);
            device[sent.clone()].copy_from_slice(&staging[..sent.len()]);
            assert_eq!(device, source.data());
        }
    }
}

#[test]
fn offline_exercise_preserves_every_image() {
    exercise();
}

pub mod virage;
