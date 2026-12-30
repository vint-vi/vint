//! Bounded routing for short uploads. The complete batch travels together:
//! pruning and the order of overlapping writes remain with the existing paths.
use super::CopyClass;
use std::sync::OnceLock;

#[derive(Default, Debug, PartialEq, Eq)]
pub(super) struct Policy {
    objects: u64,
    pieces: u64,
}

fn limit(raw: Option<&str>) -> u64 {
    raw.and_then(|v| v.trim().parse::<u64>().ok())
        .and_then(|n| n.checked_mul(1024))
        .unwrap_or(0)
}

pub(super) fn policy() -> &'static Policy {
    static CURRENT: OnceLock<Policy> = OnceLock::new();
    CURRENT.get_or_init(|| {
        let p = Policy::configured(
            std::env::var("VINT_GRAPHICS_UPLOAD_KIB").ok().as_deref(),
            std::env::var("VINT_GRAPHICS_PIECES_KIB").ok().as_deref(),
        );
        if p.enabled() {
            tracing::info!(
                objects = p.objects,
                pieces = p.pieces,
                "Vint graphics upload thresholds in bytes"
            );
        }
        p
    })
}

/// Isolate D3D12 write ownership of the large, shared geometry buffers.
/// Standalone buffers keep using the ordinary byte limits.
pub(super) fn shared_graphics() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    cfg!(test) && *ON.get_or_init(|| std::env::var_os("VINT_PIECES_SHARED_GRAPHICS").is_some_and(|v| v == "1"))
}

impl Policy {
    fn configured(objects: Option<&str>, pieces: Option<&str>) -> Self {
        Self {
            objects: objects.map_or(16 << 20, |v| limit(Some(v))),
            pieces: limit(pieces),
        }
    }

    pub(super) fn enabled(&self) -> bool {
        self.objects != 0 || self.pieces != 0
    }

    /// Keep graphics writes to different pieces in a shared buffer on
    /// one queue. Prior SDMA work still needs a signal and a graphics wait.
    pub(super) fn graphics_mask(
        &self,
        shared_on_graphics: bool,
        unsignalled: bool,
        ranges: impl IntoIterator<Item = (CopyClass, u64)>,
    ) -> Option<u64> {
        if shared_on_graphics {
            Some(1 << CopyClass::Pieces as usize)
        } else {
            self.route(unsignalled, ranges).map(|(mask, _)| mask)
        }
    }

    /// Never split a batch or force out a new signal for pending copy work.
    /// Count all the original requested ranges, before any overlap pruning.
    pub(super) fn route(
        &self,
        unsignalled: bool,
        ranges: impl IntoIterator<Item = (CopyClass, u64)>,
    ) -> Option<(u64, u64)> {
        if unsignalled {
            return None;
        }
        let mut pieces = None;
        let mut bytes = 0u64;
        let mut mask = 0u64;
        for (class, len) in ranges {
            let piece = match class {
                CopyClass::Object | CopyClass::Taken => false,
                CopyClass::Pieces => true,
                CopyClass::Heap => return None,
            };
            if pieces.is_some_and(|old| old != piece) {
                return None;
            }
            pieces = Some(piece);
            mask |= 1 << class as usize;
            bytes = bytes.checked_add(len)?;
            if len == 0 || bytes > if piece { self.pieces } else { self.objects } {
                return None;
            }
        }
        (bytes > 0).then_some((mask, bytes))
    }
}

/// Consecutive runs are separated by a write overlapping an earlier one.
/// Lists within a single ExecuteCommandLists call may overlap in time.
/// Keep all disjoint writes on the list already built for each run.
#[inline]
pub(super) fn submit_runs<T>(lists: &[T], mut execute: impl FnMut(&[T])) {
    for list in lists {
        execute(std::slice::from_ref(list));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use CopyClass::{Heap, Object, Pieces, Taken};

    #[test]
    fn copy_route_submits_only_overlapping_runs_separately() {
        let mut scratch = super::super::CopyRunsScratch::new();
        let mut submitted = |copies: &[(usize, u64, u64)], same| {
            super::super::copy_runs_into(copies, same, &mut scratch);
            let mut calls = Vec::new();
            submit_runs(&scratch.run_bounds, |lists| {
                assert_eq!(lists.len(), 1, "overlapping runs shared one submission");
                let (start, end) = lists[0];
                calls.push(scratch.runs_data[start..end].to_vec());
            });
            calls
        };
        assert!(submitted(&[], false).is_empty());
        assert!(submitted(&[(1, 0, 0)], true).is_empty());
        // Adjacent ranges, distinct resources and a fully superseded write.
        assert_eq!(
            submitted(&[(1, 0, 8), (1, 8, 8), (2, 0, 8), (1, 0, 8)], false),
            [vec![1, 2, 3]]
        );
        // Partial overwrites form two boundaries. Disjoint neighbours stay
        // together, whether or not the caller supplied a common destination.
        for same in [false, true] {
            assert_eq!(
                submitted(&[(1, 0, 8), (1, 4, 8), (1, 20, 4), (1, 8, 8)], same),
                [vec![0], vec![1, 2], vec![3]]
            );
        }
    }

    #[test]
    fn copy_route_default_objects_only_and_explicit_off() {
        let p = Policy::configured(None, None);
        assert_eq!(p.objects, 16 << 20);
        assert_eq!(p.pieces, 0);
        assert!(p.route(false, [(Object, 16 << 20)]).is_some());
        assert!(p.route(false, [(Object, (16 << 20) + 1)]).is_none());
        assert_eq!(Policy::configured(Some("0"), None), Policy::default());
        assert_eq!(Policy::configured(Some("bad"), None), Policy::default());
        assert_eq!(Policy::configured(Some("1"), Some("2")).pieces, 2048);
    }

    #[test]
    fn copy_route_shared_geometry_keeps_the_whole_batch_on_graphics() {
        let p = Policy::configured(None, Some("1"));
        let large = [(Pieces, 16), (Pieces, 2 << 20)];
        for pending in [false, true] {
            assert_eq!(p.graphics_mask(true, pending, large), Some(8));
            assert_eq!(p.graphics_mask(false, pending, large), None);
        }
        assert_eq!(p.graphics_mask(false, true, [(Pieces, 4)]), None);
        assert_eq!(p.graphics_mask(false, false, [(Pieces, 4)]), Some(8));
        assert_eq!(p.graphics_mask(false, false, [(Taken, 4)]), Some(4));
    }

    #[test]
    fn copy_route_invalid_limits_are_disabled() {
        for raw in [
            None,
            Some(""),
            Some("-1"),
            Some("all"),
            Some("18446744073709551615"),
        ] {
            assert_eq!(limit(raw), 0);
        }
        assert_eq!(limit(Some(" 2048 ")), 2 << 20);
        let p = Policy::default();
        assert!(!p.enabled());
        assert_eq!(p.route(false, [(Object, 8)]), None);
        assert_eq!(p.route(false, [(Pieces, 8)]), None);
    }

    #[test]
    fn copy_route_only_whole_compatible_batches_without_pending_work() {
        let p = Policy {
            objects: 8,
            pieces: 2,
        };
        assert_eq!(p.route(false, [(Object, 3), (Taken, 5)]), Some((6, 8)));
        assert_eq!(p.route(false, [(Object, 3), (Taken, 6)]), None);
        assert_eq!(p.route(false, [(Taken, 8)]), Some((4, 8)));
        assert_eq!(p.route(true, [(Object, 1)]), None);
        assert_eq!(p.route(false, [(Pieces, 2)]), Some((8, 2)));
        assert_eq!(p.route(false, [(Pieces, 3)]), None);
        assert_eq!(p.route(true, [(Pieces, 1)]), None);
        assert_eq!(p.route(false, [(Pieces, 1), (Taken, 1)]), None);
        assert_eq!(p.route(false, [(Heap, 1)]), None);
        assert_eq!(p.route(false, [(Object, 1), (Heap, 1)]), None);
        assert_eq!(p.route(false, [(Object, 0)]), None);
        assert_eq!(p.route(false, []), None);
        let huge = Policy {
            objects: u64::MAX,
            pieces: 0,
        };
        assert_eq!(huge.route(false, [(Object, u64::MAX), (Object, 1)]), None);
    }
}

/// Run in a fresh test process, once with no routing and once per threshold
/// combination. This uses the real queues, overlapping writes, a previous copy
/// signal waited on only by compute, then a still-unsignalled copy batch.
/// The oracle is the original, unpruned program executed on a CPU byte array.
#[cfg(test)]
#[test]
#[ignore = "requires an idle D3D12 adapter, no parallel host tests"]
fn copy_route_device_replay() {
    use super::{CopyUp, copy_on_graphics, host};
    use crate::hostmem::Pool;
    use crate::queues::{COMPUTE, GRAPHICS};
    use CopyClass::{Object, Pieces, Taken};
    use std::sync::atomic::Ordering;
    use std::time::{Duration, Instant};
    use windows::Win32::Graphics::Direct3D12::{D3D12_FENCE_FLAG_NONE, D3D12_RANGE, ID3D12Fence};

    const MIB: usize = 1024 * 1024;
    const SIZE: usize = 4 * MIB;
    const ROUNDS: usize = 8;
    let policy = policy();
    assert!(!copy_on_graphics());
    assert!([0, 2 << 20, 16 << 20].contains(&policy.objects));
    assert!([0, 2 << 20].contains(&policy.pieces));
    let h = host().expect("D3D12 device");
    if std::env::var_os("VINT_D3D12_DEBUG").is_some() {
        assert!(h.messages.is_some(), "D3D12 debug queue unavailable");
    }
    let mut lock = h.submitted.lock().unwrap();
    let source: Vec<_> = (0..2 * SIZE)
        .map(|i| ((i as u32).wrapping_mul(2654435761) >> 23) as u8)
        .collect();
    let mut staging = crate::staging::Staging::new("copy test", |_, _| {});
    let request = staging.cut(SIZE as u64).err().expect("new arena");
    let first = staging
        .cut_with(
            SIZE as u64,
            request.make_owned().expect("staging allocation"),
        )
        .ok()
        .unwrap();
    let second = staging.cut(SIZE as u64).ok().unwrap();
    assert_eq!(first.buffer, second.buffer);
    assert_eq!((first.offset, second.offset), (0, SIZE as u64));
    // SAFETY: two distinct mapped pieces of this arena, both private to
    // this test. The backing remains alive and mapped until completion.
    unsafe {
        std::ptr::copy_nonoverlapping(source.as_ptr(), first.data, SIZE);
        std::ptr::copy_nonoverlapping(source.as_ptr().add(SIZE), second.data, SIZE);
    }
    let upload = first.buffer;
    let mut props = windows::Win32::Graphics::Direct3D12::D3D12_HEAP_PROPERTIES::default();
    // SAFETY: querying the live source resource.
    unsafe { upload.GetHeapProperties(Some(&mut props), None) }.unwrap();
    let local = props.Type == windows::Win32::Graphics::Direct3D12::D3D12_HEAP_TYPE_GPU_UPLOAD;
    // Explicit replay arms must exercise their intended source. An ordinary
    // default launch can still fall back under pressure or on other adapters.
    match std::env::var("VINT_LOCAL_UPLOAD_MIB").as_deref() {
        Ok("128") => assert!(local),
        Ok("0") => assert!(!local),
        _ => assert!(!local || h.gpu_upload_supported()),
    }
    println!("GPU_UPLOAD source {local}");
    let device = h.uav_buffer(Pool::Diagnostics, SIZE as u64).unwrap();
    let mut oracle = vec![0u8; SIZE];
    let mut expected = Vec::new();
    let spans = crate::shadow::span::enabled();
    let extra = if spans { 4 } else { 0 };
    let back = h
        .read_back_buffer(Pool::ReadBack, (SIZE * (2 * ROUNDS + extra)) as u64)
        .unwrap();
    // SAFETY: local device, private fence.
    let fence: ID3D12Fence = unsafe { h.device.CreateFence(0, D3D12_FENCE_FLAG_NONE) }.unwrap();
    let mut keep = Vec::new();
    let mut mark = 0;
    let mut snapshot = |bytes: &[u8]| {
        let (lease, list) = h.small_list().unwrap();
        let offset = expected.len();
        mark += 1;
        // SAFETY: common-state buffer promotes to source. The destination is
        // a readback buffer and each fixed-size slice is used exactly once.
        unsafe {
            list.CopyBufferRegion(&back, offset as u64, &device, 0, SIZE as u64);
            list.Close().unwrap();
        }
        h.run_own(&list, &fence, mark).unwrap();
        keep.push((lease, list));
        expected.extend_from_slice(bytes);
    };
    let start = h.copy_sent.load(Ordering::Acquire);
    for round in 0..ROUNDS {
        let number = 1 + 4 * round as u64;
        let send = |n, ops: &[(CopyClass, usize, usize, usize)], cpu: &mut [u8]| {
            let copies: Vec<_> = ops
                .iter()
                .map(|&(class, offset, at, len)| {
                    cpu[at..at + len].copy_from_slice(&source[offset..offset + len]);
                    CopyUp {
                        class,
                        to: device.clone(),
                        from: upload.clone(),
                        offset: offset as u64,
                        at: at as u64,
                        len: len as u64,
                        requested: len as u64,
                    }
                })
                .collect();
            h.copy_send(n, &copies);
        };
        let seed = 4096 * round;
        // Even under the larger object policy exercise the prior copy
        // signal in half the rounds and a large direct send in the rest.
        let first_class = if policy.objects >= SIZE as u64 && round % 2 == 0 {
            Pieces
        } else {
            Object
        };
        send(number, &[(first_class, seed, 0, SIZE)], &mut oracle);
        h.behind_copies(COMPUTE);
        send(
            number + 1,
            &[
                (Object, SIZE, 16384, 512 * 1024),
                (Taken, 2 * MIB, 0, 256 * 1024),
                (Object, MIB + seed, 8192, 16384),
                (Object, 2 * MIB + seed, 8192, 32768),
                (Taken, SIZE + seed, 3 * MIB, 8192),
            ],
            &mut oracle,
        );
        h.behind_copies(GRAPHICS);
        h.sends_signal(&mut lock, true);
        snapshot(&oracle);
        // The second send must stay on copy because the first is pending.
        send(number + 2, &[(Pieces, seed + MIB, 0, 3 * MIB)], &mut oracle);
        send(
            number + 2,
            &[(Taken, SIZE + seed, 32768, 8192)],
            &mut oracle,
        );
        h.behind_copies(GRAPHICS);
        send(
            number + 3,
            &[(Pieces, 3 * MIB + seed, 4096, 65536)],
            &mut oracle,
        );
        h.behind_copies(GRAPHICS);
        h.sends_signal(&mut lock, true);
        snapshot(&oracle);
    }
    // Compare the reduced transfers against a full CPU copy after each
    // submission, including consecutive closes in one batch. Retain every
    // source through the final readback. At 2 MiB even short transfers of
    // this 4 MiB object must still take the original copy queue.
    let mut staged = Vec::new();
    if spans {
        let mut watched = crate::watch::TestWatch::new(SIZE);
        let rewrite = std::env::var("VINT_UPLOAD_MATCH").as_deref() == Ok("1");
        let identity = std::sync::Arc::new(());
        let mut samples = crate::shadow::span::Samples::new();
        for batch in 0..extra {
            let number = 1 + 4 * ROUNDS as u64 + batch as u64;
            let mut copies = Vec::new();
            let mut next_offset = None;
            for close in 0..if batch == 2 { 3 } else { 1 } {
                let title = watched.data();
                match batch {
                    0 => title.copy_from_slice(&source[..SIZE]),
                    1 if rewrite => title.copy_from_slice(&source[..SIZE]),
                    1 => {} // Unchanged
                    2 => {
                        title[MIB + 123] ^= 0xff;
                        title[MIB + 8192 * close + 57] ^= 0x88;
                    }
                    _ => title[SIZE - 1] ^= 0x32,
                }
                oracle.copy_from_slice(title);
                let piece = match staging.cut(SIZE as u64) {
                    Ok(piece) => piece,
                    Err(want) => staging
                        .cut_with(SIZE as u64, want.make_owned().unwrap())
                        .ok()
                        .unwrap(),
                };
                if let Some((arena, offset)) = next_offset {
                    assert_eq!((piece.arena, piece.offset), (arena, offset));
                }
                // SAFETY: disjoint from all retained upload prefixes.
                let into = unsafe { std::slice::from_raw_parts_mut(piece.data, SIZE) };
                let fine = crate::shadow::span::mode() == crate::shadow::span::Mode::KernelPages;
                let proposed = watched.take_at(fine);
                let read = |start: usize, bytes: &mut [u8]| {
                    bytes.copy_from_slice(&watched.data()[start..start + bytes.len()]);
                    true
                };
                let (at, ok) = if rewrite {
                    if batch == 1 {
                        assert_eq!(proposed, 0..SIZE);
                    }
                    samples.rewrite(&identity, into, proposed, true, read)
                } else {
                    crate::shadow::span::stage(into, proposed, read)
                };
                assert!(ok);
                let retained = (at.len() as u64).next_multiple_of(16);
                let returned = staging.reclaim_tail(&piece, SIZE as u64, at.len() as u64);
                assert_eq!(returned, SIZE as u64 - retained);
                // The three consecutive closes of batch 2 must share
                // one arena without overwriting any in-flight bytes.
                next_offset = Some((piece.arena, piece.offset + retained));
                if batch > 0 {
                    assert!(at.len() <= crate::watch::PAGE);
                    if fine {
                        let expected = if batch == 2 {
                            4096 + 8192 * close
                        } else {
                            4096
                        };
                        assert_eq!(at.len(), expected);
                    }
                }
                copies.push(CopyUp {
                    class: Object,
                    to: device.clone(),
                    from: piece.buffer.clone(),
                    offset: piece.offset,
                    at: at.start as u64,
                    len: at.len() as u64,
                    requested: SIZE as u64,
                });
                staged.push(piece);
            }
            h.copy_send(number, &copies);
            h.behind_copies(GRAPHICS);
            h.sends_signal(&mut lock, true);
            snapshot(&oracle);
        }
    }
    let deadline = Instant::now() + Duration::from_secs(20);
    loop {
        // SAFETY: status query on a live, non-shared fence.
        let done = unsafe { fence.GetCompletedValue() };
        assert_ne!(done, u64::MAX, "device removed");
        if done >= mark {
            break;
        }
        assert!(Instant::now() < deadline, "copy replay timed out");
        std::thread::sleep(Duration::from_millis(1));
    }
    if let Some(error) = h.log_messages() {
        panic!("D3D12 copy replay failed: {error}");
    }
    let mut mapped = std::ptr::null_mut();
    // SAFETY: all writes landed before the final signal and resources are
    // still held. Drop the read slice before releasing the mapping.
    let actual = unsafe {
        back.Map(0, None, Some(&mut mapped)).unwrap();
        let bytes = std::slice::from_raw_parts(mapped.cast::<u8>(), expected.len()).to_vec();
        back.Unmap(0, Some(&D3D12_RANGE { Begin: 0, End: 0 }));
        bytes
    };
    let signals = h.copy_sent.load(Ordering::Acquire) - start;
    let per_round = 2 + u64::from(policy.objects == 0) + u64::from(policy.pieces == 0);
    let first_direct = u64::from(policy.objects >= SIZE as u64) * (ROUNDS as u64 / 2);
    let span_signals = extra as u64 * u64::from(policy.objects < SIZE as u64);
    assert_eq!(
        signals,
        ROUNDS as u64 * per_round - first_direct + span_signals
    );
    let mismatch = actual.iter().zip(&expected).position(|(a, b)| a != b);
    assert_eq!(mismatch, None, "first mismatched byte");
    println!(
        "verified {} bytes in {} snapshots with {} copy signals",
        actual.len(),
        mark,
        signals
    );
}
