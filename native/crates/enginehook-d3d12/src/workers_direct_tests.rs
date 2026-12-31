//! VINT, 2026-12-30. Direct scheduling on synthetic jobs, with no game.

use super::*;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::mpsc::{Sender, Receiver, channel};

struct Add(Arc<AtomicUsize>);

impl Job for Add {
    fn run(self) {
        self.0.fetch_add(1, Ordering::SeqCst);
    }
}

struct Block(Sender<()>, Receiver<()>);

impl Job for Block {
    fn run(self) {
        self.0.send(()).unwrap();
        let _ = self.1.recv_timeout(Duration::from_secs(5));
    }
}

#[test]
fn sizes_use_available_cores_and_keep_an_urgent_slot() {
    for (logical, cores, expected, cap) in [(12, 6, 2, 1), (16, 8, 6, 2), (32, 16, 8, 4), (10, 10, 2, 1)] {
        let workers = worker_count(logical).min(cores.max(MIN_WORKERS));
        let schedule = Schedule::new(workers, cores);
        assert_eq!((workers, schedule.texture_limit), (expected, cap));
    }
}

#[test]
fn small_first_unless_the_head_aged_or_a_coarse_level_needs_priority() {
    let read = |bytes, coarse| Read::new(Once::new(Add(Arc::default())), bytes, coarse);
    let mut queue = VecDeque::from([read(8192, false), read(4, false), read(512, true), read(20, false)]);
    // Fix arrival times to avoid depending on the test runner's scheduling.
    for entry in &mut queue {
        entry.queued = Instant::now() + Duration::from_secs(1);
    }
    assert_eq!(pick(&mut queue).unwrap().bytes, 512);
    assert_eq!(pick(&mut queue).unwrap().bytes, 4);
    queue[0].queued = Instant::now() - MAX_AGE;
    assert_eq!(pick(&mut queue).unwrap().bytes, 8192);
    assert_eq!(pick(&mut queue).unwrap().bytes, 20);
}

#[test]
fn full_upload_queue_cannot_block_a_synchronous_read_and_shutdown_drains() {
    let pool = Pool::start_placed(2, 1, "direct-test", false, Some(6)).unwrap();
    let (started, first) = channel();
    let (open, gate) = channel();
    let count = Arc::new(AtomicUsize::new(0));
    let add = || Add(Arc::clone(&count));
    assert!(pool.post_texture(Block(started, gate), TEXTURE_BYTES as u32, true).is_ok());
    first.recv_timeout(Duration::from_secs(5)).unwrap();
    assert!(pool.post_texture(add(), 1, false).is_err());
    pool.post_geometry(add(), 12);
    pool.post_decode(add(), 32, false);
    let (began, second) = channel();
    let (release, urgent) = channel();
    pool.post_decode(Block(began, urgent), 24, true);
    second.recv_timeout(Duration::from_secs(5)).unwrap();
    pool.post_decode(add(), 4, true);
    assert!(!pool.help_urgent(), "all slots already in use");
    assert_eq!(count.load(Ordering::SeqCst), 0);
    release.send(()).unwrap();
    open.send(()).unwrap();
    pool.shutdown();
    assert_eq!(count.load(Ordering::SeqCst), 3);
    assert!(pool.post_texture(add(), 32, false).is_err());
}

#[test]
fn queue_limit_rejects_without_losing_ownership() {
    let pool = Pool::start_placed(2, 1, "direct-test", false, Some(6)).unwrap();
    let (started, first) = channel();
    let (open, gate) = channel();
    assert!(pool.post_texture(Block(started, gate), 1, true).is_ok());
    first.recv_timeout(Duration::from_secs(5)).unwrap();
    let count = Arc::new(AtomicUsize::new(0));
    for _ in 0..BACKGROUND_ROOM {
        assert!(pool.post_texture(Add(count.clone()), 1, false).is_ok());
    }
    let refused = pool.post_texture(Add(count.clone()), 1, false).unwrap_err();
    open.send(()).unwrap();
    pool.shutdown();
    assert_eq!(count.load(Ordering::SeqCst), BACKGROUND_ROOM);
    refused.run();
    assert_eq!(count.load(Ordering::SeqCst), BACKGROUND_ROOM + 1);
}
