//! The per-second lock contention report of the measuring build
//! (`--features telemetry`): the measured locks
//! (`enginehook_telemetry::lock::TimedMutex`) with the most wait time in the
//! last second as one `[perf] locks` line, and every lock taken in the second
//! as rows of `locks.tsv` in the telemetry directory. Its own thread reads the
//! running totals; nothing on the frame path formats.
//!
//! ```text
//! locks console/queue-fence=31.2k/12c/0.41ms(max 0.20ms) upload/lane=...
//! ```
//!
//! A field is `acquisitions / contended acquisitions (a try_lock found it
//! held) / wait in the second (longest single wait since start)`.
//!
//! `lock-waits.tsv` has one row per wait of 200 us or longer: the lock, who
//! waited, who held the lock when the wait began, and how much processor time
//! the holder got during the wait. `holder_ran_pct` near 100 with `passed` 0:
//! the holder worked in its section for the whole wait; near 0: it had the
//! lock and did not run: `holder_was` then says what the scheduler had it as
//! when the wait began (`ready`: it had lost the processor; `waiting:<why>`:
//! it was blocked inside its section) and `holder_switches` how many times it
//! got a processor during the wait. `tsc` joins the row to `frame-cpu.tsv`
//! and to the blocks of an A/B trial.

use std::collections::HashMap;
use std::fmt::Write as _;
use std::io::Write as _;
use std::path::Path;
use std::time::{Duration, Instant};

use enginehook_telemetry::lock::{LockRow, LongWait, long_waits, snapshot};
#[cfg(test)]
use enginehook_telemetry::lock::Scheduled;
use enginehook_telemetry::roles;

/// Locks shown on the line; every lock that ran goes to the TSV.
const TOP: usize = 6;

/// Starts the reporter thread writing `dir/locks.tsv`.
pub fn start(dir: &Path) {
    let path = dir.join("locks.tsv");
    let file = match std::fs::File::create(&path) {
        Ok(mut file) => {
            let _ = file.write_all(b"second\tlock\tacquires\tcontended\twait_us\tmax_wait_us\tmax_hold_us\n");
            Some(file)
        }
        Err(error) => {
            eprintln!("telemetry: locks.tsv not created: {error}");
            None
        }
    };
    let waits = match std::fs::File::create(dir.join("lock-waits.tsv")) {
        Ok(mut file) => {
            let _ = file.write_all(WAITS_HEAD.as_bytes());
            Some(file)
        }
        Err(error) => {
            eprintln!("telemetry: lock-waits.tsv not created: {error}");
            None
        }
    };
    let spawned = std::thread::Builder::new().name("telemetry-locks".into()).spawn(move || run(file, waits));
    if let Err(error) = spawned {
        eprintln!("telemetry: lock report not started: {error}");
    }
}

fn run(mut file: Option<std::fs::File>, mut waits: Option<std::fs::File>) {
    let begin = Instant::now();
    let mut previous: HashMap<&'static str, LockRow> = HashMap::new();
    loop {
        std::thread::sleep(Duration::from_secs(1));
        let second = begin.elapsed().as_secs();
        let (long, lost) = long_waits();
        if let Some(out) = waits.as_mut().filter(|_| !long.is_empty() || lost != 0) {
            let _ = out.write_all(waits_tsv(second, &long, lost, thread).as_bytes());
        }
        let rows = window(&mut previous, snapshot());
        if rows.is_empty() {
            continue;
        }
        enginehook_contract::elog!(perf, info, "{}", line(&rows));
        if let Some(out) = file.as_mut() {
            let _ = out.write_all(tsv(second, &rows).as_bytes());
        }
    }
}

/// The second's deltas of every lock taken in it, most wait first (then most
/// acquisitions). `max_wait_ns` and `max_hold_ns` stay the
/// running maxima.
fn window(previous: &mut HashMap<&'static str, LockRow>, now: Vec<LockRow>) -> Vec<LockRow> {
    let mut rows: HashMap<&'static str, LockRow> = HashMap::new();
    // Lock kinds can share a name across crates: sum them.
    for row in now {
        let sum = rows.entry(row.name).or_insert(LockRow { acquires: 0, contended: 0, wait_ns: 0, max_wait_ns: 0, max_hold_ns: 0, ..row });
        sum.acquires += row.acquires;
        sum.contended += row.contended;
        sum.wait_ns += row.wait_ns;
        sum.max_wait_ns = sum.max_wait_ns.max(row.max_wait_ns);
        sum.max_hold_ns = sum.max_hold_ns.max(row.max_hold_ns);
    }
    let mut out = Vec::new();
    for (name, row) in rows {
        let before = previous.insert(name, row);
        let base = before.unwrap_or(LockRow { acquires: 0, contended: 0, wait_ns: 0, max_wait_ns: 0, max_hold_ns: 0, ..row });
        let delta = LockRow {
            acquires: row.acquires.saturating_sub(base.acquires),
            contended: row.contended.saturating_sub(base.contended),
            wait_ns: row.wait_ns.saturating_sub(base.wait_ns),
            ..row
        };
        if delta.acquires != 0 {
            out.push(delta);
        }
    }
    out.sort_by(|a, b| b.wait_ns.cmp(&a.wait_ns).then(b.acquires.cmp(&a.acquires)).then(a.name.cmp(b.name)));
    out
}

fn line(rows: &[LockRow]) -> String {
    let mut out = String::from("locks");
    for row in rows.iter().take(TOP) {
        let _ = write!(
            out,
            " {}={}/{}c/{:.2}ms(max {:.2}ms)",
            row.name,
            count(row.acquires),
            row.contended,
            row.wait_ns as f64 / 1e6,
            row.max_wait_ns as f64 / 1e6
        );
    }
    out
}

fn count(n: u64) -> String {
    match n {
        0..1_000 => n.to_string(),
        1_000..1_000_000 => format!("{:.1}k", n as f64 / 1e3),
        _ => format!("{:.2}M", n as f64 / 1e6),
    }
}

fn tsv(second: u64, rows: &[LockRow]) -> String {
    let mut out = String::new();
    for row in rows {
        let _ = writeln!(
            out,
            "{second}\t{}\t{}\t{}\t{}\t{}\t{}",
            row.name,
            row.acquires,
            row.contended,
            row.wait_ns / 1_000,
            row.max_wait_ns / 1_000,
            row.max_hold_ns / 1_000
        );
    }
    out
}

const WAITS_HEAD: &str = "second\ttsc\tlock\tasked\twaiter\twaiter_priority\tholder\tholder_priority\twait_us\tholder_ran_us\tholder_ran_pct\tpassed\tholder_was\tholder_switches\n";

/// A thread as `role/id`.
fn thread(tid: u32) -> String {
    format!("{}/{tid}", roles::role_of(tid).map_or("other", roles::Role::name))
}

/// The rows of the second's long waits (`tsc`: when the lock was taken); a
/// last row `lost` says how many more there were.
fn waits_tsv(second: u64, waits: &[LongWait], lost: u64, thread: impl Fn(u32) -> String) -> String {
    let mut out = String::new();
    for wait in waits {
        let ticks = wait.end.saturating_sub(wait.start).max(1);
        let asked = if wait.shared { "shared" } else { "alone" };
        let holder = if wait.holder == 0 { "-".to_owned() } else { thread(wait.holder) };
        let priority = wait.holder_priority.map_or("-".to_owned(), |p| p.to_string());
        // The holder's time is in ticks of the clock the wait was timed with.
        let (ran_us, ran_pct) = match wait.holder_ran {
            Some(ran) => {
                let share = ran as f64 / ticks as f64;
                (format!("{:.0}", share * wait.wait_ns as f64 / 1e3), format!("{:.0}", share * 100.0))
            }
            None => ("-".to_owned(), "-".to_owned()),
        };
        let was = wait.holder_was.map_or("-".to_owned(), |was| was.text());
        let switches = wait.holder_switches.map_or("-".to_owned(), |n| n.to_string());
        let _ = writeln!(
            out,
            "{second}\t{}\t{}\t{asked}\t{}\t{}\t{holder}\t{priority}\t{}\t{ran_us}\t{ran_pct}\t{}\t{was}\t{switches}",
            wait.end,
            wait.lock,
            thread(wait.waiter),
            wait.waiter_priority,
            wait.wait_ns / 1_000,
            wait.passed
        );
    }
    if lost != 0 {
        let _ = writeln!(out, "{second}\t0\tlost\t-\t-\t-\t-\t-\t-\t-\t-\t{lost}\t-\t-");
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn row(name: &'static str, acquires: u64, contended: u64, wait_ns: u64) -> LockRow {
        LockRow { name, acquires, contended, wait_ns, max_wait_ns: wait_ns, max_hold_ns: 7_000 }
    }

    #[test]
    fn window_is_the_delta_sorted_by_wait() {
        let mut previous = HashMap::new();
        let first = window(&mut previous, vec![row("a", 10, 0, 0), row("b", 5, 1, 900)]);
        assert_eq!(first.iter().map(|r| r.name).collect::<Vec<_>>(), ["b", "a"]);
        let second = window(&mut previous, vec![row("a", 30, 2, 5_000), row("b", 5, 1, 900)]);
        assert_eq!(second.len(), 1, "a lock not taken in the second is left out");
        assert_eq!((second[0].acquires, second[0].contended, second[0].wait_ns), (20, 2, 5_000));
        assert!(line(&second).starts_with("locks a=20/2c/0.01ms"));
        assert_eq!(tsv(3, &second), "3\ta\t20\t2\t5\t5\t7\n");
    }

    #[test]
    fn a_long_wait_is_a_row_with_the_holders_share() {
        let wait = LongWait {
            lock: "upload/lane",
            shared: false,
            start: 1_000,
            end: 5_000,
            wait_ns: 2_000_000,
            waiter: 7,
            holder: 9,
            holder_ran: Some(1_000),
            passed: 0,
            waiter_priority: 2,
            holder_priority: Some(-1),
            holder_was: Some(Scheduled { state: 1, reason: 0, switches: 40 }),
            holder_switches: Some(0),
        };
        let waiting = Scheduled { state: 5, reason: 9, switches: 0 };
        assert_eq!((waiting.text(), Scheduled { reason: 99, ..waiting }.text()), ("waiting:page-in".to_owned(), "waiting:99".to_owned()));
        let unknown =
            LongWait { shared: true, holder: 0, holder_ran: None, holder_priority: None, passed: 3, holder_was: None, holder_switches: None, ..wait };
        let text = waits_tsv(4, &[wait, unknown], 2, |tid| format!("t/{tid}"));
        let rows: Vec<&str> = text.lines().collect();
        assert_eq!(rows[0], "4\t5000\tupload/lane\talone\tt/7\t2\tt/9\t-1\t2000\t500\t25\t0\tready\t0");
        assert_eq!(rows[1], "4\t5000\tupload/lane\tshared\tt/7\t2\t-\t-\t2000\t-\t-\t3\t-\t-");
        assert_eq!(rows[2], "4\t0\tlost\t-\t-\t-\t-\t-\t-\t-\t-\t2\t-\t-");
        assert_eq!(WAITS_HEAD.split('\t').count(), rows[0].split('\t').count());
    }
}
