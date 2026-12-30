//! The streaming copy against `copy_from_slice` at every alignment edge,
//! and (ignored) a microbench on real write-combined memory.

use super::*;

/// Every kernel copies `[base + at, base + at + len)` exactly, for source
/// offsets around both block widths and lengths that end inside, at and
/// past a block. The source sits 64 bytes into a padded buffer, so the
/// aligned blocks around both edges stay inside the allocation.
#[test]
fn every_kernel_copies_exactly_the_asked_bytes() {
    let mut lengths: Vec<usize> = (0..=300).collect();
    lengths.extend([511, 512, 513, 1023, 4095, 4096, 4097, 4099, 4096 + 63, 8191, 65_537, 117_760]);
    let biggest = *lengths.iter().max().unwrap();
    let source: Vec<u8> = (0..biggest + 256).map(|i| (i * 131 + 7) as u8).collect();
    let mut dst = vec![0u8; biggest + 2];
    for kernel in Kernel::available() {
        for at in 64..128 {
            for &len in &lengths {
                if at > 64 + 3 && len > 4096 && at % 16 != 0 && at % 16 != 7 {
                    continue; // the big lengths at a few offsets suffice
                }
                dst.fill(0xEE);
                let want = &source[at..at + len];
                unsafe { copy_uncached_with(kernel, &mut dst[1..1 + len], source.as_ptr().add(at)) };
                assert_eq!(&dst[1..1 + len], want, "{kernel:?} at {at} len {len}");
                assert_eq!((dst[0], dst[1 + len]), (0xEE, 0xEE), "{kernel:?} wrote outside at {at} len {len}");
            }
        }
    }
}

#[test]
fn the_chosen_kernel_is_available_and_blocks_are_powers_of_two() {
    assert!(Kernel::available().contains(&Kernel::chosen()));
    for kernel in Kernel::available() {
        assert!(kernel.block().is_power_of_two());
    }
    let mut none: [u8; 0] = [];
    unsafe { copy_uncached(&mut none, std::ptr::null()) };
}

/// `cargo test -p enginehook-simd --release -- --ignored --nocapture
/// write_combined`: the BVH instance scan's shape (1,840 descriptors of 64
/// bytes, one 8-byte field each) on `PAGE_WRITECOMBINE` memory, read with
/// scalar loads versus one streaming copy and a scan of the cached copy.
#[cfg(windows)]
#[test]
#[ignore = "microbench: run by hand in release"]
fn write_combined_scalar_reads_versus_streaming_copy() {
    use std::time::Instant;
    use windows_sys::Win32::System::Memory::{
        MEM_COMMIT, MEM_RELEASE, MEM_RESERVE, PAGE_READWRITE, PAGE_WRITECOMBINE, VirtualAlloc, VirtualFree,
    };

    const COUNT: usize = 1840;
    const LEN: usize = COUNT * 64;
    const ROUNDS: u32 = 200;
    let base = unsafe { VirtualAlloc(std::ptr::null(), LEN, MEM_COMMIT | MEM_RESERVE, PAGE_READWRITE | PAGE_WRITECOMBINE) };
    assert!(!base.is_null());
    let wc = base.cast::<u8>();
    for i in 0..COUNT {
        unsafe { (wc.add(i * 64 + 56) as *mut u64).write_volatile(0x1_0000_0000 + i as u64 * 0x1_0000) };
    }

    let started = Instant::now();
    let mut sum = 0u64;
    for _ in 0..ROUNDS {
        for i in 0..COUNT {
            sum = sum.wrapping_add(unsafe { (wc.add(i * 64 + 56) as *const u64).read_volatile() });
        }
    }
    let scalar = started.elapsed() / ROUNDS;

    let mut scratch = vec![0u8; LEN];
    let mut report = Vec::new();
    for kernel in Kernel::available() {
        let started = Instant::now();
        let mut streamed = 0u64;
        for _ in 0..ROUNDS {
            unsafe { copy_uncached_with(kernel, &mut scratch, wc) };
            for i in 0..COUNT {
                let at = i * 64 + 56;
                streamed = streamed.wrapping_add(u64::from_le_bytes(scratch[at..at + 8].try_into().unwrap()));
            }
        }
        assert_eq!(streamed, sum, "{kernel:?} read other values");
        let per = started.elapsed() / ROUNDS;
        report.push(format!("{kernel:?} {:?} ({:.2} GB/s)", per, LEN as f64 / per.as_secs_f64() / 1e9));
    }
    unsafe { VirtualFree(base, 0, MEM_RELEASE) };
    println!(
        "write-combined {LEN} B, {COUNT} descriptors: scalar 8-byte reads {scalar:?} ({:.2} GB/s of lines); {}",
        LEN as f64 / scalar.as_secs_f64() / 1e9,
        report.join("; ")
    );
}
