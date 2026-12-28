//! Fixed-work samples for tools/workload.py. Each test runs in a fresh process.
use crate::{barriers, host, hostmem::Pool, indirect};
use std::time::{Duration, Instant};

fn measure(name: &str, mut run: impl FnMut(usize) -> Duration) {
    let samples = std::env::var("VINT_WORKLOAD_SAMPLES")
        .unwrap_or_else(|_| "7".into())
        .parse::<usize>()
        .unwrap();
    assert!((1..=100).contains(&samples));
    // Prime the thread-local caches, kernel pages and pipelines before timing.
    run(0);
    for i in 1..=samples {
        let ns = run(i).as_nanos();
        println!("\nVINT_SAMPLE {name} {i} {ns}");
    }
}

#[test]
#[ignore = "isolated CPU measurements via tools/workload.py"]
fn cpu() {
    host::exercise_copy_runs(true);
    for (name, exercise) in [
        ("descriptors", crate::descriptor::exercise_shapes as fn()),
        ("copies", || host::exercise_copy_runs(false)),
        ("uploads", crate::pgo::exercise_uploads),
    ] {
        measure(name, |_| {
            let start = Instant::now();
            exercise();
            start.elapsed()
        });
    }
}

const LISTS: usize = 8;
const RECORDS: usize = 32;
const PARTS: usize = 8;
const WORDS: usize = 3;
const BYTES: usize = WORDS * size_of::<u32>();
const OUT_BYTES: usize = RECORDS * PARTS * BYTES;

// Fixed counts on either side of the dispatch limit, including the 1440p
// gather. Rotate between submissions so stale output cannot pass by reuse.
fn groups(record: usize) -> u32 {
    [1, 65_534, 65_535, 65_536, 115_200, 129_600, 131_071, 0][record % 8]
}

fn reference(record: usize) -> [[u32; WORDS]; PARTS] {
    let mut left = groups(record);
    std::array::from_fn(|_| {
        let x = left.min(65_535);
        left -= x;
        [x, 1, 1]
    })
}

#[test]
fn gather_covers_all_tiles_and_fits_each_list_budget() {
    let gather = reference(4);
    assert_eq!(gather[..2], [[65_535, 1, 1], [49_665, 1, 1]]);
    assert_eq!(gather[2..], [[0, 1, 1]; 6]);
    for offset in 0..8 {
        let mut cost = 0;
        for i in offset..offset + RECORDS {
            let total = reference(i).iter().map(|v| v[0]).sum::<u32>();
            assert_eq!(total, groups(i));
            cost += total * 64;
        }
        assert!(cost < 1 << 29);
    }
}

#[test]
#[ignore = "requires D3D12 with indirect dispatch"]
fn native_gather() {
    // Include a 4K split across the two variants, a full screen, and
    // all eight parts. Charge the list once per source in both layouts.
    const CASES: [u32; 9] = [
        0, 1, 65_534, 65_535, 65_536, 218_624, 40_576, 259_200, 524_280,
    ];
    const WORDS_PER_CASE: usize = PARTS * (3 + 4);
    const SCRATCH: usize = CASES.len() * WORDS_PER_CASE;
    let h = host::host().expect("D3D12 adapter");
    let (root, pso) = indirect::gather_probe(&h.device);
    let batch = indirect::GatherBatch::prepare(&h.device, &root, (0, 3)).unwrap();
    assert!(batch.matches((0, 3)));
    assert!(!batch.matches((1, 3)) && !batch.matches((0, 2)));
    let list = h.new_list().unwrap();
    let words = 1 + CASES.iter().map(|x| *x as usize + 1).sum::<usize>();
    let bytes = (words * 4) as u64;
    let scratch_bytes = (SCRATCH * 4) as u64;
    let scratch = list.indirect_scratch(scratch_bytes).unwrap();
    let hits = h.uav_buffer(Pool::Bind, bytes).unwrap();
    let back = h
        .read_back_buffer(Pool::ReadBack, bytes + scratch_bytes)
        .unwrap();
    let init = (CASES.len() * BYTES) as u64;
    let (input, data) = h
        .upload_buffer(Pool::Upload, init + bytes + scratch_bytes)
        .unwrap();
    // SAFETY: the private upload initializes both buffers, including poison
    // in every scratch slot, then supplies the original uint3 records.
    unsafe {
        data.add(init as usize).write_bytes(0, bytes as usize);
        data.add((init + bytes) as usize)
            .write_bytes(0xff, scratch_bytes as usize);
        for (i, x) in CASES.into_iter().enumerate() {
            data.cast::<[u32; 3]>().add(i).write([x, 1, 1]);
        }
        input.Unmap(0, None);
        list.list.CopyBufferRegion(&hits, 0, &input, init, bytes);
        list.list
            .CopyBufferRegion(&scratch, 0, &input, init + bytes, scratch_bytes);
    }
    barriers::wait(&list, barriers::Wait::CopyAfter);
    let mut start = 1u32;
    for (i, x) in CASES.into_iter().enumerate() {
        let src = (&input, (i * BYTES) as u64);
        let (regular, at) = indirect::bound_split(&list, src).unwrap();
        assert_eq!(regular, scratch);
        assert_eq!(at, (i * WORDS_PER_CASE * 4) as u64);
        let (args, offset) = batch.bound_split(&list, src).unwrap();
        assert_eq!(args, scratch);
        assert_eq!(offset, at + (PARTS * BYTES) as u64);
        let constants = [start, x, 123, u32::MAX, 0, 456];
        // SAFETY: the probe uses only b0 and u0 of this signature. The
        // root and the private UAV remain live through execution.
        unsafe {
            list.list.SetComputeRootSignature(&root);
            list.list.SetPipelineState(&pso);
            list.list
                .SetComputeRoot32BitConstants(0, 6, constants.as_ptr().cast(), 0);
            list.list
                .SetComputeRootUnorderedAccessView(3, hits.GetGPUVirtualAddress());
        }
        batch.execute(&list, &args, offset);
        // SAFETY: mirror the normal reset and follow with a direct dispatch
        // that checks the base and both adjacent root constants.
        unsafe {
            list.list.SetComputeRoot32BitConstant(0, 0, 3);
            list.list.SetComputeRoot32BitConstant(0, 1, 4);
            list.list.Dispatch(1, 1, 1);
        }
        start += x + 1;
    }
    drop(batch); // The list itself must retain the signature.
    barriers::wait(&list, barriers::Wait::CopyBefore);
    // SAFETY: disjoint readback regions, copied after all indirect work.
    unsafe {
        list.list.CopyBufferRegion(&back, 0, &hits, 0, bytes);
        list.list
            .CopyBufferRegion(&back, bytes, &scratch, 0, scratch_bytes);
    }
    list.close();
    h.execute(&[&list]);
    let mut mapped = std::ptr::null_mut();
    // SAFETY: execution is synchronous and the readback covers the entire
    // mapped range. No writes occur before unmapping.
    unsafe {
        h.device.GetDeviceRemovedReason().unwrap();
        back.Map(0, None, Some(&mut mapped)).unwrap();
        let values = std::slice::from_raw_parts(mapped.cast::<u32>(), words + SCRATCH);
        let (hits, records) = values.split_at(words);
        assert_eq!(hits[0], 0, "invalid base, guard or tail dispatch");
        for (i, &n) in hits.iter().enumerate().skip(1) {
            assert_eq!(n, 1, "missing or repeated group at {i}");
        }
        for (x, case) in CASES.into_iter().zip(records.chunks_exact(WORDS_PER_CASE)) {
            let (old, new) = case.split_at(PARTS * 3);
            for part in 0..PARTS {
                let base = part as u32 * 65_535;
                let count = x.saturating_sub(base).min(65_535);
                assert_eq!(old[3 * part..][..3], [count, 1, 1]);
                assert_eq!(new[4 * part..][..4], [base, count, 1, 1]);
            }
        }
        back.Unmap(0, None);
    }
}

#[test]
#[ignore = "isolated hardware measurement via tools/workload.py"]
fn dispatch() {
    use windows::Win32::Graphics::Direct3D12::D3D12_RANGE;

    let h = host::host().expect("D3D12 adapter");
    println!("\nVINT_ADAPTER {}", h.workload_adapter());
    let (input, data) = h.upload_buffer(Pool::Upload, (8 * BYTES) as u64).unwrap();
    let back = h
        .read_back_buffer(Pool::ReadBack, (LISTS * OUT_BYTES) as u64)
        .unwrap();
    // SAFETY: the private upload has exactly eight uint3 records. It stays
    // alive and immutable through the final synchronous submission.
    unsafe {
        for i in 0..8 {
            data.cast::<[u32; WORDS]>().add(i).write([groups(i), 1, 1]);
        }
        input.Unmap(0, None);
    }
    let lists: Vec<_> = (0..LISTS).map(|_| h.new_list().unwrap()).collect();
    let runs: Vec<_> = lists.iter().collect();
    let submit = |sample: usize| {
        let start = Instant::now();
        for (index, list) in lists.iter().enumerate() {
            if sample != 0 {
                list.reset();
            }
            let scratch = list.indirect_scratch(OUT_BYTES as u64).unwrap();
            for i in 0..RECORDS {
                let at = ((sample + index + i) % 8 * BYTES) as u64;
                let (dst, offset) = indirect::bound_split(list, (&input, at)).unwrap();
                assert_eq!(dst, scratch);
                assert_eq!(offset, (i * PARTS * BYTES) as u64);
            }
            barriers::wait(list, barriers::Wait::CopyBefore);
            // SAFETY: all scratch writes precede this copy. Each list has
            // a disjoint readback region, retained until execute returns.
            unsafe {
                list.list.CopyBufferRegion(
                    &back,
                    (index * OUT_BYTES) as u64,
                    &scratch,
                    0,
                    OUT_BYTES as u64,
                );
            }
            list.close();
        }
        let elapsed = start.elapsed();
        // Synchronous submission and readback verify each recording. Keep
        // GPU clocks and host fence wakeups out of the recording timer.
        h.execute(&runs);
        let mut mapped = std::ptr::null_mut();
        // SAFETY: execute waits for completion. Check every uint3 before
        // unmapping, with no CPU writes or outstanding GPU references.
        unsafe {
            h.device.GetDeviceRemovedReason().unwrap();
            back.Map(0, None, Some(&mut mapped)).unwrap();
            let records =
                std::slice::from_raw_parts(mapped.cast::<[[u32; WORDS]; PARTS]>(), LISTS * RECORDS);
            for (n, record) in records.iter().enumerate() {
                let expected = reference(sample + n / RECORDS + n % RECORDS);
                assert_eq!(record, &expected, "sample {sample}, record {n}");
            }
            back.Unmap(0, Some(&D3D12_RANGE { Begin: 0, End: 0 }));
        }
        elapsed
    };
    // Each measured batch goes through all eight input rotations four times.
    const SUBMISSIONS: usize = 32;
    measure("record", |batch| {
        (0..SUBMISSIONS)
            .map(|i| submit(batch * SUBMISSIONS + i))
            .sum()
    });
}
