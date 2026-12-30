//! The loss report's lines; no device.

use enginehook_contract::plan::StoredCodec;

use super::*;

fn record(value: u64, dst: Dst, at_ms: u64) -> Record {
    Record { value, slot: 0, file: 2, offset: 0x1000 * value, stored_len: 4096, raw_len: 65536, codec: StoredCodec::GDeflate, dst, resource: 0xABC0, enqueued: 0, at_ms }
}

fn view<'a>(open: &'a VecDeque<Record>, finished: &'a VecDeque<(Record, u64)>, deferred: usize) -> View<'a> {
    View { kind: LoadLane::Buffers, now_ms: 10_000, seen: (8, 4_800), opened: 11, signalled: 10, again: None, unsubmitted: 1, deferred, batches: 3, open, finished }
}

#[test]
fn every_open_load_says_where_it_stands() {
    let buffer = |value, at| record(value, Dst::Buffer { offset: 0x200 }, at);
    let texture = record(10, Dst::Texture { first: 3, count: 2, top: 0 }, 4_795);
    let open = VecDeque::from([buffer(8, 4_700), buffer(9, 4_790), texture, buffer(11, 4_796), buffer(11, 4_797)]);
    let finished = VecDeque::from([(buffer(7, 4_600), 4_650)]);
    let said = view(&open, &finished, 1).lines(("driver", "compute"));
    assert_eq!(
        said[0],
        "DirectStorage buffers: 5 loads in 3 batches not proven, 20 KiB on disk, 320 unpacked (by driver, D3D12 queue compute); \
         fence at 8 (reached 5200 ms ago) of 10 signalled, 11 opened; 1 loads wait on the CPU, 1 entries not submitted"
    );
    let places = ["finished, its proof not read", "with DirectStorage", "with DirectStorage", "in the queue, its batch still open", "on the CPU, no free place"];
    for (line, place) in said[1..6].iter().zip(places) {
        assert!(line.contains(place), "{line}: {place}");
    }
    assert!(said[2].starts_with("DirectStorage buffers load 2 of 5:"), "{}", said[2]);
    assert!(said[2].ends_with("value 9, handed over 5210 ms ago: 65536 bytes into buffer 0xabc0 at 0x200, from 4096 of file 2 at 0x9000"), "{}", said[2]);
    assert!(said[3].contains("into texture 0xabc0 subresources 3 to 4,"), "{}", said[3]);
    assert!(said[6].starts_with("DirectStorage buffers finished 5350 ms ago: value 7, handed over 5400 ms ago: "), "{}", said[6]);
    assert_eq!(said.len(), 7);
}

#[test]
fn a_batch_on_its_second_try_says_so() {
    let open = VecDeque::from([record(7, Dst::Buffer { offset: 0 }, 0), record(8, Dst::Buffer { offset: 0 }, 0)]);
    let said = View { again: Some(7), ..view(&open, &VecDeque::new(), 0) }.lines(("driver", "compute"));
    assert!(said[1].contains("failed once, on its second try, value 7,"), "{}", said[1]);
    assert!(said[2].contains("finished, its proof not read, value 8,"), "{}", said[2]);
}

#[test]
fn a_long_list_shows_the_oldest_loads_and_an_idle_queue_one_line() {
    let open: VecDeque<Record> = (0..40).map(|n| record(9, Dst::Buffer { offset: n }, 0)).collect();
    let none = VecDeque::new();
    let said = view(&open, &none, 0).lines(("driver", "compute"));
    assert_eq!(said.len(), 1 + LISTED);
    assert!(said[1].contains("load 1 of 40") && said[1].contains("at 0x0,"), "{}", said[1]);
    let idle = VecDeque::new();
    let said = View { seen: (0, 0), ..view(&idle, &none, 0) }.lines(("driver", "compute"));
    assert_eq!(said.len(), 1);
    assert!(said[0].contains("0 loads in 3 batches") && said[0].contains("fence at 0 (never moved)"), "{}", said[0]);
}
