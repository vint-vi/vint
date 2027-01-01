//! The wave under parallel decode: every coded read is decoded on the pool,
//! markers run in command order only after every earlier read landed, and a
//! failure names the first failing read in command order after every read in
//! flight was waited out.

use enginehook_contract::proof::Proof;

use crate::dstorage::title::com::{self, Command, Status};
use crate::dstorage::title::request::{ConsoleRequest, Read, decode, options};
use super::super::tests::{bcpack_requests, pattern, request, rig};
use super::*;

fn deflate(raw: &[u8]) -> Vec<u8> {
    let mut packed = vec![0u8; zlib_rs::compress_bound(raw.len())];
    let (packed, code) = zlib_rs::compress_slice(&mut packed, raw, zlib_rs::DeflateConfig::default());
    assert_eq!(code, zlib_rs::ReturnCode::Ok);
    packed.to_vec()
}

#[test]
fn last_decoder_can_signal_after_the_queue_releases_its_event() {
    use enginehook_d3d12::workers::Job;
    use windows_sys::Win32::Foundation::WAIT_OBJECT_0;
    use windows_sys::Win32::System::Threading::WaitForSingleObject;

    let context = Context::new().unwrap();
    let observe = context.wake.try_clone().unwrap();
    let source = deflate(b"done");
    let mut dest = [0u8; 4];
    let outcome = Outcome::default();
    let task = Task {
        read: Read {
            codec: Codec::Zlib,
            offset: 0,
            source_size: source.len() as u32,
            destination: dest.as_mut_ptr(),
            destination_size: dest.len() as u32,
        },
        source: source.as_ptr(),
        source_len: source.len(),
        #[cfg(feature = "telemetry")]
        posted: enginehook_telemetry::stamp(),
        outcome: &outcome,
        wake: Arc::clone(&context.wake),
    };
    // Keep the buffers and outcome outside the context so we can force the
    // queue's handle release before the signal without racing two threads.
    drop(context);
    task.run();
    // SAFETY: observe owns a separate handle to the same auto-reset event.
    assert_eq!(unsafe { WaitForSingleObject(observe.as_raw_handle(), 0) }, WAIT_OBJECT_0);
    assert_eq!(outcome.take(), Some(Ok(())));
    assert_eq!(&dest, b"done");
}

fn read_command(file: *mut std::ffi::c_void, req: &ConsoleRequest) -> Command {
    Command::Read { read: decode(req).unwrap(), file: file.cast::<com::File>().cast_const() }
}

/// A status slot `index` pending in `status` (no reference taken: the test
/// runs the wave directly, nothing releases).
fn status_command(status: &Status, index: u32) -> Command {
    status.enqueue(index);
    Command::Status { status, index }
}

/// `count` zlib streams of distinct content, back to back in one file.
struct Streams {
    file: Vec<u8>,
    raws: Vec<Vec<u8>>,
    spans: Vec<(u64, u32)>,
}

fn streams(count: usize) -> Streams {
    let mut file = vec![0x11u8; 64];
    let (mut raws, mut spans) = (Vec::new(), Vec::new());
    for i in 0..count {
        let raw: Vec<u8> = pattern(20_000 + 97 * i).into_iter().map(|b| b ^ i as u8).collect();
        let packed = deflate(&raw);
        spans.push((file.len() as u64, packed.len() as u32));
        file.extend_from_slice(&packed);
        raws.push(raw);
    }
    Streams { file, raws, spans }
}

/// More coded reads than the ring holds, split by a load marker and two
/// statuses: everything decodes in parallel, each status completes after all
/// its earlier reads, and the proof the second status sees is the marker's.
#[test]
fn parallel_decode_completes_every_status_after_its_reads() {
    let s = streams(150);
    let rig = rig(&s.file);
    let status = Status::new(2);
    let mut destinations: Vec<Vec<u8>> = s.raws.iter().map(|r| vec![0u8; r.len()]).collect();
    let requests: Vec<ConsoleRequest> = destinations
        .iter_mut()
        .zip(&s.spans)
        .map(|(d, &(offset, size))| request(rig.file, options::ZLIB, offset, size, d))
        .collect();
    let mut commands: Vec<Command> = requests[..80].iter().map(|r| read_command(rig.file, r)).collect();
    commands.push(status_command(&status, 0));
    commands.push(Command::Loaded { proof: Proof::copy(7) });
    commands.extend(requests[80..].iter().map(|r| read_command(rig.file, r)));
    commands.push(status_command(&status, 1));
    let last = ProofCell::default();
    run(&commands, &last).expect("every read lands");
    assert_eq!(status.hresult(0), com::S_OK, "no load before the first status");
    assert_eq!(status.slots[1].state(), crate::dstorage::title::status_word::State::Landed(Proof::copy(7)), "the marker ran before the second status");
    for (i, (d, raw)) in destinations.iter().zip(&s.raws).enumerate() {
        assert_eq!(d, raw, "read {i}");
    }
}

/// BCPack and zlib + BCPack reads of every BC format in one batch decode on
/// the pool to the kept bytes.
#[test]
fn bcpack_reads_decode_on_the_pool() {
    let kept = bcpack_requests();
    let mut file = Vec::new();
    let mut spans = Vec::new();
    for (bc, packed, _, _) in &kept {
        spans.push((*bc, 0u64, file.len() as u64, packed.len() as u32));
        file.extend_from_slice(packed);
        let deflated = deflate(packed);
        spans.push((*bc, options::ZLIB, file.len() as u64, deflated.len() as u32));
        file.extend_from_slice(&deflated);
    }
    let rig = rig(&file);
    let mut destinations: Vec<Vec<u8>> = spans.iter().map(|&(bc, ..)| vec![0u8; kept[usize::from(bc) - 1].2]).collect();
    let requests: Vec<ConsoleRequest> = destinations
        .iter_mut()
        .zip(&spans)
        .map(|(d, &(bc, zlib, offset, size))| request(rig.file, zlib | u64::from(bc) << 1, offset, size, d))
        .collect();
    let commands: Vec<Command> = requests.iter().map(|r| read_command(rig.file, r)).collect();
    run(&commands, &ProofCell::default()).expect("every read lands");
    for (d, &(bc, ..)) in destinations.iter().zip(&spans) {
        assert_eq!(super::super::tests::fnv(d), kept[usize::from(bc) - 1].3, "BC{bc}");
    }
}

/// A failing read between two statuses: the earlier status completed, the
/// later one never does, and the stop names the first failing read in
/// command order even though later reads (one failing too) decoded first.
#[test]
fn a_failure_names_the_first_failing_read_and_completes_nothing_after_it() {
    let s = streams(40);
    let mut file = s.file.clone();
    // Two corrupt streams: a zlib header that does not parse.
    let bad_at = file.len() as u64;
    file.extend_from_slice(&[0xFFu8; 64]);
    let rig = rig(&file);
    let status = Status::new(2);
    let mut destinations: Vec<Vec<u8>> = s.raws.iter().map(|r| vec![0u8; r.len()]).collect();
    let (mut bad_a, mut bad_b) = (vec![0u8; 4096], vec![0u8; 8192]);
    let bad_first = request(rig.file, options::ZLIB, bad_at, 64, &mut bad_a);
    let bad_later = request(rig.file, options::ZLIB, bad_at, 64, &mut bad_b);
    let requests: Vec<ConsoleRequest> = destinations
        .iter_mut()
        .zip(&s.spans)
        .map(|(d, &(offset, size))| request(rig.file, options::ZLIB, offset, size, d))
        .collect();
    let mut commands: Vec<Command> = requests[..20].iter().map(|r| read_command(rig.file, r)).collect();
    commands.push(status_command(&status, 0));
    commands.push(read_command(rig.file, &bad_first));
    commands.extend(requests[20..].iter().map(|r| read_command(rig.file, r)));
    commands.push(read_command(rig.file, &bad_later));
    commands.push(status_command(&status, 1));
    let failed = run(&commands, &ProofCell::default()).expect_err("a corrupt stream does not land");
    assert_eq!(failed.refusal, crate::dstorage::title::decode_pool::INFLATE_FAILED);
    let (read, identity) = failed.read.expect("the failing read is named");
    let first: Read = decode(&bad_first).unwrap();
    assert_eq!(read, first, "the first failure in command order");
    assert_eq!(identity, com::our_file(rig.file).unwrap().identity());
    assert_eq!(status.hresult(0), com::S_OK, "the status before the failure completed");
    assert_ne!(status.hresult(1), com::S_OK, "no status after the failing read completes");
    for (i, (d, raw)) in destinations[..20].iter().zip(&s.raws).enumerate() {
        assert_eq!(d, raw, "read {i} before the failure landed");
    }
}

/// A read of a closed file is refused by name, and the wave still returns
/// only after the reads already in flight were waited out.
#[test]
fn a_closed_file_is_refused_by_name() {
    let s = streams(10);
    let open = rig(&s.file);
    let closed = rig(&s.file);
    com::our_file(closed.file).unwrap().close();
    let mut destinations: Vec<Vec<u8>> = s.raws.iter().map(|r| vec![0u8; r.len()]).collect();
    let mut late = vec![0u8; s.raws[0].len()];
    let late_request = request(closed.file, options::ZLIB, s.spans[0].0, s.spans[0].1, &mut late);
    let requests: Vec<ConsoleRequest> = destinations
        .iter_mut()
        .zip(&s.spans)
        .map(|(d, &(offset, size))| request(open.file, options::ZLIB, offset, size, d))
        .collect();
    let mut commands: Vec<Command> = requests.iter().map(|r| read_command(open.file, r)).collect();
    commands.push(read_command(closed.file, &late_request));
    let failed = run(&commands, &ProofCell::default()).expect_err("a closed file is no source");
    assert_eq!(failed.refusal, com::FILE_CLOSED);
    for (i, (d, raw)) in destinations.iter().zip(&s.raws).enumerate() {
        assert_eq!(d, raw, "read {i} issued before the refusal landed");
    }
    // The ring is clean for the next batch of this thread.
    let mut again = vec![0u8; s.raws[1].len()];
    let again_request = request(open.file, options::ZLIB, s.spans[1].0, s.spans[1].1, &mut again);
    run(&[read_command(open.file, &again_request)], &ProofCell::default()).expect("the next batch lands");
    assert_eq!(again, s.raws[1]);
}

/// Every source buffer of a batch is back in the pool when it ends, a failed
/// batch included: this thread's ring holds none.
#[test]
fn no_source_buffer_stays_with_the_ring() {
    let s = streams(100);
    let mut file = s.file.clone();
    let bad_at = file.len() as u64;
    file.extend_from_slice(&[0xFFu8; 64]);
    let rig = rig(&file);
    let mut destinations: Vec<Vec<u8>> = s.raws.iter().map(|r| vec![0u8; r.len()]).collect();
    let mut commands: Vec<Command> = destinations
        .iter_mut()
        .zip(&s.spans)
        .map(|(d, &(offset, size))| read_command(rig.file, &request(rig.file, options::ZLIB, offset, size, d)))
        .collect();
    let held = || CONTEXT.with_borrow(|c| c.as_ref().unwrap().slots.iter().filter(|slot| slot.source.is_some()).count());
    run(&commands, &ProofCell::default()).expect("every read lands");
    assert_eq!(held(), 0);
    let mut bad = vec![0u8; 4096];
    commands.insert(50, read_command(rig.file, &request(rig.file, options::ZLIB, bad_at, 64, &mut bad)));
    run(&commands, &ProofCell::default()).expect_err("a corrupt stream does not land");
    assert_eq!(held(), 0);
}
