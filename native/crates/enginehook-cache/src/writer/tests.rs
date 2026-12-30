use std::time::Duration;

use super::*;

fn setup(cfg: WriterConfig, gate: Option<Receiver<()>>) -> (tempfile::TempDir, Arc<Index>, Arc<Packs>, Writer) {
    let dir = tempfile::tempdir().unwrap();
    let index = Arc::new(Index::empty());
    let packs = Arc::new(Packs::open(&dir.path().join("packs"), 1 << 20).unwrap());
    let w = Writer::spawn(index.clone(), packs.clone(), dir.path().join("index.bin"), cfg, gate);
    (dir, index, packs, w)
}

fn put(n: u32) -> Put {
    Put { key: Key::new(1, u64::from(n), 8, 1).unwrap(), kind: 2, raw_len: 8, stored: vec![n as u8; 8] }
}

#[test]
fn full_queue_refuses_by_name_without_blocking() {
    let cfg = WriterConfig { queue_bound: 2, ..WriterConfig::default() };
    let (gate_tx, gate_rx) = mpsc::channel();
    let (_dir, _index, _packs, w) = setup(cfg, Some(gate_rx));
    // The writer is held at the gate: nothing drains.
    assert_eq!(w.put(put(1)), Ok(()));
    assert_eq!(w.put(put(2)), Ok(()));
    assert_eq!(w.put(put(3)), Err(CACHE_WRITER_BACKLOG));
    gate_tx.send(()).unwrap();
    w.flush().unwrap();
    assert_eq!(w.put(put(3)), Ok(()));
}

#[test]
fn index_is_written_in_batches() {
    let cfg = WriterConfig { queue_bound: 16, flush_count: 2, flush_interval: Duration::from_secs(3600) };
    let (dir, _index, _packs, w) = setup(cfg, None);
    for n in 0..5 {
        w.put(put(n)).unwrap();
    }
    w.flush().unwrap();
    // After puts 2 and 4, plus the final flush with one pending entry.
    assert_eq!(w.index_writes(), 3);
    assert_eq!(Index::load(&dir.path().join("index.bin")).unwrap().len(), 5);
}

#[test]
fn drop_flushes_pending_entries() {
    let cfg = WriterConfig { queue_bound: 16, flush_count: 1000, flush_interval: Duration::from_secs(3600) };
    let (dir, _index, _packs, w) = setup(cfg, None);
    for n in 0..3 {
        w.put(put(n)).unwrap();
    }
    drop(w);
    assert_eq!(Index::load(&dir.path().join("index.bin")).unwrap().len(), 3);
}

#[test]
fn interval_flushes_a_quiet_writer() {
    let cfg = WriterConfig { queue_bound: 4, flush_count: 1000, flush_interval: Duration::from_millis(20) };
    let (_dir, _index, _packs, w) = setup(cfg, None);
    w.put(put(1)).unwrap();
    // Flush acks only after the queue is drained; the timer then has nothing
    // left, so wait on the observable write instead of sleeping blindly.
    let deadline = Instant::now() + Duration::from_secs(10);
    while w.index_writes() == 0 && Instant::now() < deadline {
        std::thread::yield_now();
    }
    assert_eq!(w.index_writes(), 1);
}

#[test]
fn put_wait_waits_for_room_instead_of_refusing() {
    let cfg = WriterConfig { queue_bound: 1, ..WriterConfig::default() };
    let (gate_tx, gate_rx) = mpsc::channel();
    let (_dir, index, _packs, w) = setup(cfg, Some(gate_rx));
    let w = Arc::new(w);
    assert_eq!(w.put_wait(put(1)), Ok(()));
    // The queue is full and the writer is held: a second wait blocks.
    let producer = {
        let w = Arc::clone(&w);
        std::thread::spawn(move || w.put_wait(put(2)))
    };
    std::thread::sleep(Duration::from_millis(50));
    assert!(!producer.is_finished(), "put_wait blocks on a full queue");
    gate_tx.send(()).unwrap();
    assert_eq!(producer.join().unwrap(), Ok(()));
    w.flush().unwrap();
    assert_eq!(index.len(), 2, "both entries are written, none dropped");
}

#[test]
fn a_failed_index_write_is_retried_not_latched() {
    let dir = tempfile::tempdir().unwrap();
    let index = Arc::new(Index::empty());
    let packs = Arc::new(Packs::open(&dir.path().join("packs"), 1 << 20).unwrap());
    // The index folder does not exist yet: the index write fails.
    let index_dir = dir.path().join("later");
    let cfg = WriterConfig { queue_bound: 16, flush_count: 1, flush_interval: Duration::from_secs(3600) };
    let w = Writer::spawn(index.clone(), packs, index_dir.join("index.bin"), cfg, None);
    w.put(put(1)).unwrap();
    assert_eq!(w.flush(), Err(crate::refusals::CACHE_IO));
    // Not final: puts are still taken and the next write carries everything.
    assert_eq!(w.put(put(2)), Ok(()));
    std::fs::create_dir_all(&index_dir).unwrap();
    assert_eq!(w.flush(), Ok(()));
    assert_eq!(w.index_writes(), 1);
    assert_eq!(Index::load(&index_dir.join("index.bin")).unwrap().len(), 2);
}

/// The stop path's flush from the writer thread itself is refused at once:
/// waiting there would be the writer waiting for its own answer.
#[test]
fn a_bounded_flush_on_the_writer_thread_is_skipped() {
    let cfg = WriterConfig { queue_bound: 16, flush_count: 1000, flush_interval: Duration::from_secs(3600) };
    let (dir, _index, _packs, w) = setup(cfg, None);
    let w = Arc::new(w);
    w.put(put(1)).unwrap();
    let (answer, answered) = mpsc::channel();
    let inner = w.clone();
    w.call_on_writer(move || {
        let started = Instant::now();
        let r = inner.flush_until(Instant::now() + Duration::from_secs(30));
        let _ = answer.send((r, started.elapsed()));
        // The clone goes on a thread of its own: dropping the last handle
        // joins the writer, which must not happen on the writer.
        std::thread::spawn(move || drop(inner));
    });
    let (r, took) = answered.recv_timeout(Duration::from_secs(10)).expect("the writer did not block on itself");
    assert_eq!(r, Err(CACHE_FLUSH_ON_WRITER));
    assert!(took < Duration::from_secs(1));
    // The same flush from another thread is done.
    assert_eq!(w.flush_until(Instant::now() + Duration::from_secs(30)), Ok(()));
    assert_eq!(Index::load(&dir.path().join("index.bin")).unwrap().len(), 1);
}

/// A writer that does not answer (held at the gate) ends the bounded flush at
/// its deadline, with the queue full or not.
#[test]
fn a_bounded_flush_gives_up_at_its_deadline() {
    for bound in [1usize, 16] {
        let cfg = WriterConfig { queue_bound: bound, flush_count: 1000, flush_interval: Duration::from_secs(3600) };
        let (gate_tx, gate_rx) = mpsc::channel();
        let (dir, _index, _packs, w) = setup(cfg, Some(gate_rx));
        w.put(put(1)).unwrap();
        let started = Instant::now();
        let r = w.flush_until(Instant::now() + Duration::from_millis(60));
        let took = started.elapsed();
        assert_eq!(r, Err(CACHE_FLUSH_TIMEOUT), "queue bound {bound}");
        assert!(took >= Duration::from_millis(60) && took < Duration::from_secs(2), "took {took:?}");
        // Once the writer runs again the same call is done and durable.
        gate_tx.send(()).unwrap();
        assert_eq!(w.flush_until(Instant::now() + Duration::from_secs(30)), Ok(()));
        assert_eq!(Index::load(&dir.path().join("index.bin")).unwrap().len(), 1);
    }
}

fn journal_records(dir: &std::path::Path) -> Vec<(Key, Entry)> {
    let bytes = std::fs::read(dir.join("index.journal")).unwrap();
    let base = Index::base_sum(&dir.join("index.bin")).unwrap();
    let mut out = Vec::new();
    crate::journal::scan(&bytes, base, |rec| out.push(crate::index::decode_record(rec))).expect("valid journal");
    out
}

/// Crash order: every record the journal holds names bytes that are already
/// in the pack file on disk with the stored checksum.
#[test]
fn a_journal_record_never_names_bytes_not_in_the_pack() {
    let cfg = WriterConfig { queue_bound: 16, flush_count: 3, flush_interval: Duration::from_secs(3600) };
    let (dir, _index, packs, w) = setup(cfg, None);
    for n in 0..10 {
        w.put_wait(put(n)).unwrap();
    }
    w.flush().unwrap();
    let recs = journal_records(dir.path());
    assert_eq!(recs.len(), 10);
    for (_, e) in recs {
        let file = std::fs::read(packs.path(e.pack)).unwrap();
        let at = e.offset as usize;
        assert_eq!(crate::checksum::checksum(&file[at..at + e.stored_len as usize]), e.checksum);
    }
}

/// An entry is in the in-RAM index only once its bytes are in the pack file.
#[test]
fn an_entry_is_visible_only_after_its_pack_write() {
    let cfg = WriterConfig { queue_bound: 16, flush_count: 1000, flush_interval: Duration::from_secs(3600) };
    let (_dir, index, packs, w) = setup(cfg, None);
    for n in 0..20 {
        w.put_wait(put(n)).unwrap();
        // Polled from this thread while the writer runs.
        for m in 0..=n {
            if let Some(e) = index.get(put(m).key) {
                let mut buf = [0u8; 8];
                packs.read_at(e.pack, e.offset, &mut buf).expect("a visible entry is readable");
                assert_eq!(buf, [m as u8; 8]);
            }
        }
    }
    w.flush().unwrap();
    assert_eq!(index.len(), 20);
}

#[test]
fn journal_compacts_into_index_bin_on_close_and_reopens() {
    let cfg = WriterConfig { queue_bound: 16, flush_count: 4, flush_interval: Duration::from_secs(3600) };
    let (dir, _index, _packs, w) = setup(cfg, None);
    for n in 0..9 {
        w.put_wait(put(n)).unwrap();
    }
    w.flush().unwrap();
    assert!(!dir.path().join("index.bin").exists(), "no full rewrite before close");
    assert_eq!(Index::load(&dir.path().join("index.bin")).unwrap().len(), 9);
    drop(w);
    assert!(dir.path().join("index.bin").exists());
    assert!(journal_records(dir.path()).is_empty());
    assert_eq!(Index::load(&dir.path().join("index.bin")).unwrap().len(), 9);
}

/// Index bytes written for N entries: the journal costs each record once;
/// the old scheme rewrote the whole index every `flush_count` entries.
#[test]
fn index_write_volume_is_linear_in_entries() {
    const N: u32 = 20_000;
    const BATCH: usize = 256;
    let cfg = WriterConfig { queue_bound: 1024, flush_count: BATCH, flush_interval: Duration::from_secs(3600) };
    let (_dir, _index, _packs, w) = setup(cfg, None);
    for n in 0..N {
        w.put_wait(put(n)).unwrap();
    }
    w.flush().unwrap();
    let written = w.index_bytes();
    let old_scheme: u64 = (1..=u64::from(N) / BATCH as u64)
        .map(|b| (crate::index::HEADER_LEN as u64) + b * BATCH as u64 * crate::index::RECORD_LEN as u64)
        .sum();
    println!("index bytes for {N} entries: journal {written}, previous full rewrites {old_scheme}");
    assert_eq!(written, u64::from(N) * crate::journal::RECORD as u64);
    assert!(written * 10 < old_scheme);
}
