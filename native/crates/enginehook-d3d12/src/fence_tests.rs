//! The wait that ends only when the clock stands still, without a device.

use std::cell::Cell;
use std::time::{Duration, Instant};

use super::*;

const STILL_MS: u32 = 60;

fn not_yet() -> Result<()> {
    Err(Error::WaitUnsatisfied { step: Step::FenceWait, value: 9 })
}

fn sleep(ms: u32) {
    std::thread::sleep(Duration::from_millis(u64::from(ms)));
}

#[test]
fn a_clock_that_moves_is_waited_for_past_any_bound() {
    let clock = Cell::new(0);
    let begun = Instant::now();
    let answer = wait_while_moving(STILL_MS, || clock.get(), |ms| {
        sleep(ms);
        clock.set(clock.get() + 1);
        if clock.get() < 6 { not_yet() } else { Ok(()) }
    });
    assert!(answer.is_ok() && clock.get() == 6);
    assert!(begun.elapsed() > Duration::from_millis(3 * u64::from(STILL_MS)));
}

#[test]
fn a_clock_that_stands_is_not_reached_and_never_before_its_time() {
    let begun = Instant::now();
    let answer = wait_while_moving(STILL_MS, || 7, |ms| {
        sleep(ms);
        not_yet()
    });
    assert!(matches!(answer, Err(Error::WaitUnsatisfied { step: Step::FenceWait, value: 9 })));
    // The awake clock steps with the timer interrupt, 16 ms at most.
    assert!(begun.elapsed() >= Duration::from_millis(u64::from(STILL_MS) - 16), "{:?}", begun.elapsed());
}

#[test]
fn a_lost_device_ends_the_wait_at_its_first_answer() {
    let asked = Cell::new(0);
    let answer = wait_while_moving(60_000, || 7, |_| {
        asked.set(asked.get() + 1);
        Err(Error::WaitUnsatisfied { step: Step::DeviceLost, value: 9 })
    });
    assert!(matches!(answer, Err(Error::WaitUnsatisfied { step: Step::DeviceLost, .. })) && asked.get() == 1);
}

#[test]
fn a_long_limit_is_looked_at_in_short_steps() {
    let most = Cell::new(0);
    let answer = wait_while_moving(60_000, || 7, |ms| {
        most.set(ms);
        Ok(())
    });
    assert!(answer.is_ok() && most.get() == LOOK_MS);
}
