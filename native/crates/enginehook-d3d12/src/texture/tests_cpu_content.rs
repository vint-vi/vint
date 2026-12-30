//! A CPU-written texture keeps its content across locks:
//! the engine's mode-2
//! lock is a write on the texture's content, and the UI glyph atlas writes
//! only its new glyphs into it.

use enginehook_contract::plan::{Decode, Dimension, Purpose, TextureFlags, TexturePlan, TextureShape};

use super::cpu::{CPU_IMAGE, CpuImage, CpuSide, SLOTS};
use super::tests_cpu::{allocator_on, mapped_bytes, read_subresource};
use super::*;
use crate::resource::tests::{ring_test_device, wait_fence};

/// A8_UNORM 256x64, one level: the glyph atlas's shape, smaller.
fn atlas() -> TexturePlan {
    TexturePlan {
        shape: TextureShape { dimension: Dimension::Texture2D, width: 256, height: 64, depth_or_array: 1, mips: 1, samples: 1 },
        format: 65,
        flags: TextureFlags::default(),
        purpose: Purpose::Upload { persistent_map: false },
        decode: Decode::None,
        cast: 0,
        layout: enginehook_contract::plan::InitialLayout::ShaderResource,
        clear: None,
    }
}

/// Writes `value` into the `w`x`h` rectangle at (`x`, `y`) of the locked rows.
fn glyph(rows: &super::cpu::Rows, (x, y): (usize, usize), (w, h): (usize, usize), value: u8) {
    for row in y..y + h {
        // SAFETY: inside the locked level (256 bytes per row, 64 rows).
        unsafe { std::ptr::write_bytes((rows.ptr + row * rows.row_pitch as usize + x) as *mut u8, value, w) };
    }
}

#[test]
fn a_lock_after_an_unlock_hands_back_the_content_written_before() {
    let device = ring_test_device();
    let up = crate::resource::tests::bound_uploader(&device);
    let allocator = allocator_on(&device);
    let host = create_texture(&allocator, &atlas()).unwrap();
    let CpuSide::Write(write) = host.cpu() else { panic!("an upload texture has a CPU-write side") };
    let rows = write.lock(0, &up).unwrap();
    glyph(&rows, (0, 0), (16, 16), 0xA5);
    write.commit(0, &up, &host).unwrap();
    let again = write.lock(0, &up).unwrap();
    assert_eq!(again.ptr, rows.ptr);
    // SAFETY: inside the locked level.
    let kept = unsafe { std::slice::from_raw_parts((again.ptr + 15 * again.row_pitch as usize) as *const u8, 16) };
    assert!(kept.iter().all(|&b| b == 0xA5), "the earlier write is still in the rows");
    write.commit(0, &up, &host).unwrap();
    let last = up.flush().unwrap();
    wait_fence(&up, last);
}

#[test]
fn glyphs_written_in_separate_locks_all_reach_the_texture() {
    let device = ring_test_device();
    let up = crate::resource::tests::bound_uploader(&device);
    let allocator = allocator_on(&device);
    let host = create_texture(&allocator, &atlas()).unwrap();
    let CpuSide::Write(write) = host.cpu() else { panic!("an upload texture has a CPU-write side") };
    let f = write.footprints()[0];
    // More writes than staging slots, each adding one glyph only: every slot
    // is used and reused, and the last copy still carries every glyph.
    let count = SLOTS * 2 + 1;
    let mut value = 0;
    for g in 0..count {
        let rows = write.lock(0, &up).unwrap();
        glyph(&rows, (g * 16, 8), (12, 20), 0x10 + g as u8);
        value = write.commit(0, &up, &host).unwrap();
    }
    up.flush().unwrap();
    wait_fence(&up, value);
    let got = mapped_bytes(&read_subresource(&up, &host, 0, &f), f.size() as usize);
    for g in 0..count {
        for row in 8..28 {
            let at = row * f.row_pitch as usize + g * 16;
            assert!(got[at..at + 12].iter().all(|&b| b == 0x10 + g as u8), "glyph {g} row {row}");
        }
    }
    assert_eq!(got[4 * f.row_pitch as usize], 0, "never written texels stay zero");
}

#[test]
fn an_image_that_cannot_be_allocated_is_refused_by_name() {
    assert_eq!(CpuImage::new(u64::MAX).err(), Some(CPU_IMAGE));
    assert_eq!(CpuImage::new(4096).unwrap().len(), 4096);
}
