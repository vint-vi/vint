//! The probe on the software device, and the words of its lines.

use super::*;

const SMALL: Size = Size { groups: 16, alu_steps: 2, copy_bytes: 1 << 20, rounds: 2 };

/// The whole path, with a thousandth of the work.
#[test]
fn every_part_of_the_probe_is_timed_on_warp() {
    let device = crate::texture::gpu_detile::tests::warp_device();
    let gpu_upload = has_gpu_upload(&device);
    let times = run(&device, SMALL, gpu_upload).unwrap();
    println!("{}", words(&times, SMALL));
    assert!(times.iter().flatten().all(|t| t.is_finite()), "{times:?}");
    assert_eq!(times.iter().flatten().count(), if gpu_upload { TIMES } else { TIMES - READS });
}

/// A card without GPU-upload heaps answers a create there with
/// `E_INVALIDARG`: the probe does not ask, and measures the rest.
#[test]
fn a_card_without_gpu_upload_heaps_is_measured_without_that_kind() {
    let device = crate::texture::gpu_detile::tests::warp_device();
    let times = run(&device, SMALL, false).unwrap();
    assert!(times[2 + READS..2 + 2 * READS].iter().all(Option::is_none), "{times:?}");
    assert_eq!(times.iter().flatten().count(), TIMES - READS);
    let line = words(&times, SMALL);
    assert!(line.contains(" gpu-upload none/none/none upload "), "{line}");
}

#[test]
fn the_figures_are_rates() {
    let size = Size { groups: 1000, alu_steps: 1000, copy_bytes: 2_000_000_000, rounds: 1 };
    let mut times = [Some(1.0); TIMES];
    times[0] = Some(0.004_096);
    times[TIMES - 1] = Some(0.000_016_384);
    let line = words(&times, size);
    assert!(line.starts_with("alu 1000 Gmad/s, copy 2 GB/s, "), "{line}");
    assert!(line.ends_with(" arena 0.0/0.0/1000.0"), "{line}");
    assert_eq!(KINDS.iter().filter(|kind| line.contains(&format!(" {kind} "))).count(), KINDS.len());
}
