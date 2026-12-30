//! The shared worker pool, device-free: priority order, the background
//! limit, callers that help, no lost job under concurrency, shutdown drain.

use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Condvar, Mutex};

use enginehook_contract::refusal::Refusal;

use super::{BACKGROUND_ROOM, Job, MAX_BACKGROUND, MAX_WORKERS, MIN_WORKERS, Pool, TITLE_BUSY, background_limit, offline_worker_count, worker_count};

/// A latch the test opens once.
#[derive(Default)]
struct Gate {
    open: Mutex<bool>,
    changed: Condvar,
}

impl Gate {
    fn wait(&self) {
        let mut open = self.open.lock().unwrap();
        while !*open {
            open = self.changed.wait(open).unwrap();
        }
    }
    fn open(&self) {
        *self.open.lock().unwrap() = true;
        self.changed.notify_all();
    }
}

/// Signals `started`, then blocks until `gate` opens.
struct Block {
    started: Arc<AtomicUsize>,
    gate: Arc<Gate>,
}

impl Job for Block {
    fn run(self) {
        self.started.fetch_add(1, Ordering::SeqCst);
        self.gate.wait();
    }
}

/// Appends its tag to the shared log.
struct Record {
    tag: u32,
    log: Arc<Mutex<Vec<u32>>>,
}

impl Job for Record {
    fn run(self) {
        self.log.lock().unwrap().push(self.tag);
    }
}

struct Add(Arc<AtomicUsize>);

impl Job for Add {
    fn run(self) {
        self.0.fetch_add(1, Ordering::Relaxed);
    }
}

fn wait_for(counter: &AtomicUsize, value: usize) {
    while counter.load(Ordering::SeqCst) < value {
        std::thread::yield_now();
    }
}

#[test]
fn the_pool_has_room_for_the_title_and_a_bounded_size() {
    assert_eq!(worker_count(16), 16 - TITLE_BUSY);
    assert_eq!(worker_count(4), MIN_WORKERS, "never below the minimum");
    assert_eq!(worker_count(64), MAX_WORKERS, "never above the counters' maximum");
    assert_eq!(background_limit(MIN_WORKERS), 1);
    assert_eq!(background_limit(6), 3);
    assert_eq!(background_limit(MAX_WORKERS), MAX_BACKGROUND);
}

#[test]
fn waited_jobs_run_before_background_jobs_posted_earlier() {
    let pool = Pool::start(1, 1, "test-order").unwrap();
    let (started, gate) = (Arc::new(AtomicUsize::new(0)), Arc::new(Gate::default()));
    pool.post(Block { started: started.clone(), gate: gate.clone() });
    wait_for(&started, 1);
    let log = Arc::new(Mutex::new(Vec::new()));
    pool.post_background(Record { tag: 10, log: log.clone() }).ok().unwrap();
    pool.post_background(Record { tag: 11, log: log.clone() }).ok().unwrap();
    pool.post(Record { tag: 1, log: log.clone() });
    pool.post(Record { tag: 2, log: log.clone() });
    gate.open();
    pool.shutdown();
    assert_eq!(*log.lock().unwrap(), [1, 2, 10, 11]);
}

#[test]
fn background_jobs_never_take_more_than_their_limit_and_yield_to_waited_work() {
    let pool = Pool::start(3, 1, "test-limit").unwrap();
    let (started, gate) = (Arc::new(AtomicUsize::new(0)), Arc::new(Gate::default()));
    for _ in 0..3 {
        pool.post_background(Block { started: started.clone(), gate: gate.clone() }).ok().unwrap();
    }
    wait_for(&started, 1);
    // Two threads stay free for waited work while one compresses.
    let done = Arc::new(AtomicUsize::new(0));
    for _ in 0..50 {
        pool.post(Add(done.clone()));
    }
    wait_for(&done, 50);
    assert_eq!(started.load(Ordering::SeqCst), 1, "only one background job at a time");
    gate.open();
    pool.shutdown();
    assert_eq!(started.load(Ordering::SeqCst), 3);
}

#[test]
fn a_waiting_caller_runs_queued_waited_jobs_but_never_background_ones() {
    let pool = Pool::start(1, 1, "test-help").unwrap();
    let (started, gate) = (Arc::new(AtomicUsize::new(0)), Arc::new(Gate::default()));
    pool.post(Block { started: started.clone(), gate: gate.clone() });
    wait_for(&started, 1);
    let log = Arc::new(Mutex::new(Vec::new()));
    pool.post_background(Record { tag: 10, log: log.clone() }).ok().unwrap();
    pool.post(Record { tag: 1, log: log.clone() });
    assert!(pool.help(), "the queued waited job ran on the caller");
    assert!(!pool.help(), "background work is not the caller's");
    assert_eq!(*log.lock().unwrap(), [1]);
    // The only pool thread is blocked: the batch runs on the caller alone.
    let ran = AtomicUsize::new(0);
    let helped = pool
        .run_batch(
            40,
            &|_| {
                ran.fetch_add(1, Ordering::Relaxed);
                Ok(())
            },
            Refusal::new("test-panicked"),
        )
        .unwrap();
    assert_eq!((ran.load(Ordering::Relaxed), helped), (40, 0));
    gate.open();
    pool.shutdown();
    assert_eq!(*log.lock().unwrap(), [1, 10]);
}

#[test]
fn a_batch_answers_the_first_refusal_and_names_an_unwind() {
    let pool = Pool::start(2, 1, "test-batch").unwrap();
    let failed = Refusal::new("test-failed");
    let got = pool.run_batch(64, &|i| if i == 5 { Err(failed) } else { Ok(()) }, Refusal::new("test-panicked"));
    assert_eq!(got.unwrap_err(), failed);
    let got = pool.run_batch(64, &|i| if i == 7 { panic!("job defect") } else { Ok(()) }, Refusal::new("test-panicked"));
    assert_eq!(got.unwrap_err().name(), "test-panicked");
    pool.shutdown();
}

#[test]
fn no_job_is_lost_under_concurrent_posts_batches_and_helpers() {
    const POSTERS: usize = 6;
    const EACH: usize = 3000;
    let pool = Arc::new(Pool::start(4, 2, "test-stress").unwrap());
    let (waited, background, batched) = (Arc::new(AtomicUsize::new(0)), Arc::new(AtomicUsize::new(0)), Arc::new(AtomicUsize::new(0)));
    let posters: Vec<_> = (0..POSTERS)
        .map(|p| {
            let (pool, waited, background, batched) = (pool.clone(), waited.clone(), background.clone(), batched.clone());
            std::thread::spawn(move || {
                for i in 0..EACH {
                    match (p + i) % 4 {
                        0 => {
                            let mut job = Add(background.clone());
                            // A full background queue gives the job back.
                            while let Err(back) = pool.post_background(job) {
                                job = back;
                                pool.help();
                                std::thread::yield_now();
                            }
                        }
                        1 if i % 64 == 1 => {
                            let ran = AtomicUsize::new(0);
                            pool.run_batch(
                                33,
                                &|_| {
                                    ran.fetch_add(1, Ordering::Relaxed);
                                    Ok(())
                                },
                                Refusal::new("test-panicked"),
                            )
                            .unwrap();
                            batched.fetch_add(ran.load(Ordering::Relaxed), Ordering::Relaxed);
                        }
                        3 => {
                            pool.post(Add(waited.clone()));
                            pool.help();
                        }
                        _ => pool.post(Add(waited.clone())),
                    }
                }
            })
        })
        .collect();
    for poster in posters {
        poster.join().unwrap();
    }
    pool.shutdown();
    let (mut w, mut b, mut batches) = (0, 0, 0);
    for p in 0..POSTERS {
        for i in 0..EACH {
            match (p + i) % 4 {
                0 => b += 1,
                1 if i % 64 == 1 => batches += 1,
                _ => w += 1,
            }
        }
    }
    assert_eq!(waited.load(Ordering::Relaxed), w);
    assert_eq!(background.load(Ordering::Relaxed), b);
    assert_eq!(batched.load(Ordering::Relaxed), 33 * batches);
}

#[test]
fn shutdown_runs_every_queued_job_first() {
    let pool = Pool::start(1, 1, "test-drain").unwrap();
    let (started, gate) = (Arc::new(AtomicUsize::new(0)), Arc::new(Gate::default()));
    pool.post(Block { started: started.clone(), gate: gate.clone() });
    wait_for(&started, 1);
    let done = Arc::new(AtomicUsize::new(0));
    for i in 0..100 {
        if i % 2 == 0 {
            pool.post(Add(done.clone()));
        } else {
            pool.post_background(Add(done.clone())).ok().unwrap();
        }
    }
    gate.open();
    pool.shutdown();
    assert_eq!(done.load(Ordering::SeqCst), 100);
}

#[test]
fn a_full_background_queue_gives_the_job_back() {
    let pool = Pool::start(1, 1, "test-room").unwrap();
    let (started, gate) = (Arc::new(AtomicUsize::new(0)), Arc::new(Gate::default()));
    pool.post(Block { started: started.clone(), gate: gate.clone() });
    wait_for(&started, 1);
    let done = Arc::new(AtomicUsize::new(0));
    for _ in 0..BACKGROUND_ROOM {
        pool.post_background(Add(done.clone())).ok().unwrap();
    }
    assert!(pool.post_background(Add(done.clone())).is_err());
    gate.open();
    pool.shutdown();
    assert_eq!(done.load(Ordering::SeqCst), BACKGROUND_ROOM);
}

#[test]
fn the_offline_pool_counts_the_caller_among_the_conversions_threads() {
    assert_eq!(offline_worker_count(16), 15);
    assert_eq!(offline_worker_count(64), 63, "no play cap: the title is closed");
    assert_eq!(offline_worker_count(1), 1, "background work needs a thread of the pool");
}

#[test]
fn a_batch_ends_on_its_caller_alone() {
    let pool = Pool::start(0, 0, "test-alone").unwrap();
    let ran = AtomicUsize::new(0);
    let run = |_: usize| {
        ran.fetch_add(1, Ordering::SeqCst);
        Ok(())
    };
    assert_eq!(pool.run_batch(5, &run, super::JOB_PANICKED), Ok(0));
    assert_eq!(ran.load(Ordering::SeqCst), 5);
    pool.shutdown();
}
