//! Private D3D12 correctness check. No game, saves or shaders required.
use super::*;
use crate::queues::{COMPUTE, GRAPHICS, allocator_kind};
use crate::shadow::Shadow;
use crate::watch::{PAGE, TestWatch};
use std::sync::Arc;

#[test]
#[ignore = "requires D3D12, VINT_NATIVE_OWNER=1 and a fresh process"]
fn native_owner_roundtrip() {
    let h = host().expect("D3D12");
    assert!(!crate::queues::one());
    const SIZE: usize = 6 * PAGE;
    // The reservation registry retains committed heaps for the process.
    // Keep this 384 KiB allocation live for that same lifetime, otherwise
    // another test can inherit its classification through address reuse.
    let mut title = std::mem::ManuallyDrop::new(TestWatch::new(SIZE));
    let base = title.data().as_ptr() as usize;
    // Synthetic coherent reservation, committed and write-watched.
    crate::regions::reserved(base, SIZE, 0x3000, 0, 0x20004, false);
    // Exercise the actual lock-close path. An older alias consumes the
    // kernel dirty bits before this copy, so the journal must retain them.
    let sample = |since, hit| {
        let before = crate::bufobj::native_owner::upload_hits();
        let result = crate::watch::upload_span(base + 9, SIZE - 12, since).unwrap();
        assert_eq!(crate::bufobj::native_owner::upload_hits() > before, hit);
        result
    };
    title.data().fill(0x11);
    let (first, full) = sample(0, false);
    assert_eq!(full, 0..SIZE - 12);
    let (second, clean) = sample(first, true);
    assert_eq!(clean, 0..4096);
    title.data()[4 * PAGE + 1] ^= 0x23;
    title.data()[PAGE + 4] ^= 0x45;
    let (third, changed) = sample(second, true);
    assert_eq!(changed, PAGE - 9..5 * PAGE - 9);
    assert_eq!(sample(second, false).1, changed);
    title.data()[0] ^= 0x67;
    assert_eq!(sample(third, true).1, 0..PAGE - 9);
    crate::watch::ask_once(&[(base, base + SIZE)]);
    assert!(crate::watch::upload_span(base, SIZE, third).is_none());
    crate::watch::ask_once_end();

    let make = || Arc::new(crate::shadow::mirrored(base as u64, SIZE as u64).unwrap());
    let a = make();
    let b = make();
    let read = |s: &Arc<Shadow>, queue, expected: &[u8], hit| {
        let before = crate::bufobj::native_owner::hits();
        let list = h.new_list_for(allocator_kind(queue)).unwrap();
        let back = h.read_back_buffer(Pool::ReadBack, SIZE as u64).unwrap();
        list.defer_refresh(s, base, SIZE, Ask::sized(Who::Indirect, SIZE as u64));
        // SAFETY: the fresh readback and source remain alive through completion.
        unsafe {
            list.list
                .CopyBufferRegion(&back, 0, &s.buffer, 0, SIZE as u64);
        }
        list.close();
        let (_lock, sent) = h.submit(&[&list], true, true, queue, [0; 2]).unwrap();
        // SAFETY: null event waits synchronously on this submission's queue.
        unsafe {
            h.fences[queue]
                .SetEventOnCompletion(sent.fence, HANDLE::default())
                .unwrap();
            h.device.GetDeviceRemovedReason().unwrap();
            let mut ptr = std::ptr::null_mut();
            back.Map(0, None, Some(&mut ptr)).unwrap();
            let bytes = std::slice::from_raw_parts(ptr.cast::<u8>(), SIZE);
            assert_eq!(bytes.iter().zip(expected).position(|(a, b)| a != b), None);
            back.Unmap(0, None);
        }
        assert_eq!(crate::bufobj::native_owner::hits() > before, hit);
    };
    title.data().fill(0x83);
    read(&a, GRAPHICS, title.data(), false);
    read(&a, COMPUTE, title.data(), true);
    read(&b, GRAPHICS, title.data(), false);
    // Alias b resets the kernel observation. A must still see that edit.
    title.data()[PAGE - 2..PAGE + 2].copy_from_slice(b"edit");
    read(&b, COMPUTE, title.data(), false);
    read(&a, GRAPHICS, title.data(), false);
    read(&a, GRAPHICS, title.data(), true);
    // Recheck a layer write made after the submission's kernel sample.
    crate::watch::ask_once(&[(base, base + SIZE)]);
    title.data()[2 * PAGE + 4] = 0x71;
    crate::watch::wrote(base + 2 * PAGE + 4, 1);
    assert_eq!(a.update(base, SIZE), PAGE);
    crate::watch::ask_once_end();
    read(&a, GRAPHICS, title.data(), false);
    read(&a, COMPUTE, title.data(), true);
    // Exact reads and pending writers both force the normal path.
    a.take_exact(&[(base, base + 4)]);
    read(&a, GRAPHICS, title.data(), false);
    a.closing(base, PAGE);
    crate::watch::ask_once(&[(base, base + SIZE)]);
    let before = crate::bufobj::native_owner::hits();
    assert_eq!(a.update(base + PAGE, SIZE - PAGE), 0);
    assert_eq!(crate::bufobj::native_owner::hits(), before);
    crate::watch::ask_once_end();
    a.copy_back_done(&[(base, base + PAGE)]);
    read(&a, COMPUTE, title.data(), false);
    let (upload, ptr) = h.upload_buffer(Pool::Upload, 4).unwrap();
    let list = h.new_list().unwrap();
    // Declare a GPU write and keep the range protected until copy-back.
    a.writing(base + 64, 4);
    crate::shadow::take_snapshots();
    // SAFETY: the upload mapping and exact destination span are live,
    // nonoverlapping and both held until synchronous execution completes.
    unsafe {
        std::ptr::copy_nonoverlapping(b"card".as_ptr(), ptr, 4);
        list.list.CopyBufferRegion(&a.buffer, 64, &upload, 0, 4);
    }
    list.close();
    h.execute(&[&list]);
    let range = (base + 64, base + 68);
    let diff = crate::shadow::find_all(&[(a.clone(), range.0, range.1)])
        .pop()
        .unwrap();
    a.copy_back_with(range.0, 4, diff);
    a.copy_back_done(&[range]);
    assert_eq!(&title.data()[64..68], b"card");
    read(&a, COMPUTE, title.data(), false);
    read(&a, GRAPHICS, title.data(), true);
    read(&b, GRAPHICS, title.data(), false);
    let retired = Arc::downgrade(&a);
    drop(a);
    drop(b);
    assert!(retired.upgrade().is_none());
    // A new mirror at the same title address needs a full first refresh.
    for _ in 0..3 {
        let fresh = make();
        read(&fresh, GRAPHICS, title.data(), false);
        read(&fresh, COMPUTE, title.data(), true);
    }
}
