use super::*;

fn at(presents: u64, draws: u64, creates: u64) -> Progress {
    let mut p = Progress::default();
    p.counts[Signal::Present as usize] = presents;
    p.counts[Signal::Draws as usize] = draws;
    p.counts[Signal::Create as usize] = creates;
    p
}

const LIMIT: u64 = 20_000;

fn with_inputs(mut p: Progress, inputs: u64) -> Progress {
    p.counts[Signal::Input as usize] = inputs;
    p
}

/// A black screen: 3 draws a frame, 30 frames a second, nothing else moves,
/// a key pressed at second 5 that nothing answers: boot-stalled once the
/// input is the limit old.
#[test]
fn an_unanswered_input_on_a_black_screen_is_boot_stalled_after_the_limit() {
    let mut w = Watch::new(LIMIT, 32, 0, at(0, 0, 100));
    for s in 1..25 {
        let inputs = u64::from(s >= 5);
        assert_eq!(w.step(s * 1000, with_inputs(at(30 * s, 90 * s, 100), inputs)), None, "second {s}");
    }
    assert_eq!(w.unanswered_input_ms, Some(5000));
    assert_eq!(w.step(25_000, with_inputs(at(750, 2250, 100), 1)), Some(Stall::BootStalled));
    assert_eq!(w.recent_draws, 3);
    assert!(!w.booted);
}

/// A start screen waiting for a key that never comes: frames go on, nothing
/// else moves, no input. Not a stall, however long.
#[test]
fn a_start_screen_without_input_is_not_a_stall() {
    let mut w = Watch::new(LIMIT, 32, 0, at(0, 0, 100));
    for s in 1..600 {
        assert_eq!(w.step(s * 1000, at(60 * s, 16 * 60 * s, 100)), None, "second {s}");
    }
    assert!(!w.booted);
}

/// An input that work follows is answered: no stall, and the next input
/// starts a fresh window.
#[test]
fn an_input_followed_by_work_is_answered() {
    let mut w = Watch::new(LIMIT, 32, 0, at(0, 0, 0));
    assert_eq!(w.step(1000, with_inputs(at(30, 90, 0), 1)), None);
    assert_eq!(w.unanswered_input_ms, Some(1000));
    assert_eq!(w.step(2000, with_inputs(at(60, 180, 1), 1)), None);
    assert_eq!(w.unanswered_input_ms, None);
    for s in 3..60 {
        assert_eq!(w.step(s * 1000, with_inputs(at(30 * s, 90 * s, 1), 1)), None, "second {s}");
    }
    // An input in the same sample as work counts as answered.
    assert_eq!(w.step(60_000, with_inputs(at(1800, 5400, 2), 2)), None);
    assert_eq!(w.unanswered_input_ms, None);
}

/// The harness presses Enter every few seconds: the first unanswered press
/// sets the window, later presses do not move it, so a hang still stops.
#[test]
fn periodic_inputs_do_not_hide_a_boot_hang() {
    let mut w = Watch::new(LIMIT, 32, 0, at(0, 0, 0));
    let mut stall = None;
    for s in 1..60 {
        let inputs = s / 3;
        stall = w.step(s * 1000, with_inputs(at(30 * s, 90 * s, 0), inputs));
        if stall.is_some() {
            assert_eq!(s, 23, "first press at 3 s, limit 20 s");
            break;
        }
    }
    assert_eq!(stall, Some(Stall::BootStalled));
}

/// Presents stop too: present-stalled, with or without input.
#[test]
fn stopped_presents_before_boot_are_present_stalled_whatever_the_input() {
    let mut w = Watch::new(LIMIT, 32, 0, at(0, 0, 0));
    assert_eq!(w.step(1000, with_inputs(at(30, 90, 0), 0)), None);
    assert_eq!(w.step(21_000, with_inputs(at(30, 90, 0), 0)), Some(Stall::PresentStalled));
}

/// A menu: the same few hundred draws every frame, nothing loads. Not a
/// stall once a frame drew like a real screen.
#[test]
fn a_steady_menu_is_not_a_stall() {
    let mut w = Watch::new(LIMIT, 32, 0, at(0, 0, 0));
    for s in 1..120 {
        assert_eq!(w.step(s * 1000, at(60 * s, 400 * 60 * s, 0)), None);
    }
    assert!(w.booted);
}

/// Loading: creates move, presents do not. Never a stall while work moves.
#[test]
fn loading_without_presents_is_progress() {
    let mut w = Watch::new(LIMIT, 32, 0, at(0, 0, 0));
    for s in 1..100 {
        assert_eq!(w.step(s * 1000, at(0, 0, s)), None);
    }
}

/// The conversion before play: steps that end are progress, however slow;
/// when they stop, so does the run.
#[test]
fn conversion_steps_are_progress_until_they_stop() {
    let step = |n| {
        let mut p = at(0, 0, 0);
        p.counts[Signal::Convert as usize] = n;
        p
    };
    let mut w = Watch::new(LIMIT, 32, 0, step(0));
    for s in 1..=100 {
        assert_eq!(w.step(s * 1000, step(s / 10)), None, "second {s}");
    }
    assert_eq!(w.step(119_999, step(10)), None);
    assert_eq!(w.step(120_000, step(10)), Some(Stall::PresentStalled));
}

/// A long PSO compile or translation in flight is progress.
#[test]
fn busy_work_is_progress() {
    let mut w = Watch::new(LIMIT, 32, 0, at(0, 0, 0));
    for s in 1..100 {
        let mut p = at(0, 0, 0);
        p.busy = 1;
        assert_eq!(w.step(s * 1000, p), None);
    }
}

/// Nothing at all for the limit: present-stalled, before or after boot.
#[test]
fn no_present_and_no_work_is_present_stalled() {
    let mut w = Watch::new(LIMIT, 32, 0, at(0, 0, 0));
    assert_eq!(w.step(19_999, at(0, 0, 0)), None);
    assert_eq!(w.step(20_000, at(0, 0, 0)), Some(Stall::PresentStalled));

    let mut booted = Watch::new(LIMIT, 32, 0, at(0, 0, 0));
    assert_eq!(booted.step(1000, at(60, 6000, 0)), None);
    assert!(booted.booted);
    assert_eq!(booted.step(20_999, at(60, 6000, 0)), None);
    assert_eq!(booted.step(21_000, at(60, 6000, 0)), Some(Stall::PresentStalled));
}

#[test]
fn a_wait_is_listed_until_it_returns() {
    fn probe(object: usize) -> u64 {
        object as u64 - 0x1000 + 5
    }
    let guard = waiting("test-fence", 9, 0x1000, Some(probe));
    let mut out = String::new();
    render_waits("  ", &mut out);
    assert!(out.contains("waits for test-fence value=9 object=0x1000"), "{out}");
    assert!(out.contains("completed=5 behind=4"), "{out}");
    drop(guard);
    let mut after = String::new();
    render_waits("  ", &mut after);
    assert!(!after.contains("test-fence"), "{after}");
}

#[test]
fn signals_count() {
    let before = snapshot();
    note(Signal::Pso);
    add(Signal::Draws, 7);
    let busy = Busy::enter();
    let now = snapshot();
    assert!(now.get(Signal::Pso) > before.get(Signal::Pso));
    assert!(now.get(Signal::Draws) >= before.get(Signal::Draws) + 7);
    assert!(now.busy >= 1);
    drop(busy);
    assert!(now.worked_since(&before));
}

/// After a real screen: frames go on, no load step moves, work is pending:
/// load-stalled. Nothing pending (an idle menu): no stall.
#[test]
fn pending_work_without_load_progress_after_boot_is_load_stalled() {
    let mut idle = Watch::new(LIMIT, 32, 0, at(0, 0, 0));
    let mut loading = Watch::new(LIMIT, 32, 0, at(0, 0, 0));
    let mut asked = 0;
    for s in 1..20 {
        let p = at(30 * s, 300 * 30 * s, 5);
        assert_eq!(idle.check(s * 1000, p, || 0), None);
        assert_eq!(loading.check(s * 1000, p, || { asked += 1; 2 }), None, "second {s}");
    }
    // The pending count is asked only once the work signals were idle the limit.
    assert_eq!(asked, 0);
    let p = at(600, 300 * 600, 5);
    assert_eq!(idle.check(21_000, p, || 0), None);
    assert_eq!(loading.check(21_000, p, || 2), Some(Stall::LoadStalled));
    assert_eq!(loading.pending, 2);
    assert_eq!(loading.moved_ms[Signal::Create as usize], 1000);
    assert_eq!(Stall::LoadStalled.refusal(), "load-stalled");
}

/// A load step that lands is progress, whatever is pending.
#[test]
fn a_landed_load_step_is_progress() {
    let mut w = Watch::new(LIMIT, 32, 0, at(0, 0, 0));
    for s in 1..60 {
        let mut p = at(30 * s, 300 * 30 * s, 0);
        p.counts[Signal::Load as usize] = s;
        assert_eq!(w.check(s * 1000, p, || 5), None, "second {s}");
    }
}

/// A device open that runs past its limit stops by name, whatever else moves.
#[test]
fn a_device_open_past_its_limit_stops_by_name() {
    let mut w = Watch::new(20_000, 32, 0, Progress::default());
    let mut p = Progress::default();
    p.busy = 1;
    p.open_since = 1;
    assert_eq!(w.step(179_000, p), None);
    assert_eq!(w.step(180_000, p), Some(Stall::DeviceOpenStalled));
    assert_eq!(Stall::DeviceOpenStalled.refusal(), "device-open-stalled");
}

fn waiting_since(mut p: Progress, since_ms: u64, completed: u64) -> Progress {
    p.storage = Some(StorageWait { since_ms, completed });
    p
}

/// Loading frames go on before the first real screen and a load never lands:
/// a named stop once the wait stood still for the limit, not before.
#[test]
fn a_load_that_never_lands_before_boot_is_a_named_stop() {
    let mut w = Watch::new(LIMIT, 32, 0, at(0, 0, 0));
    for s in 1..125 {
        assert_eq!(w.step(s * 1000, waiting_since(at(30 * s, 90 * s, 0), 5_000, 7)), None, "second {s}");
    }
    let stall = w.step(125_000, waiting_since(at(3750, 11250, 0), 5_000, 7));
    assert_eq!(stall, Some(Stall::StorageStalled));
    assert_eq!(Stall::StorageStalled.refusal(), "storage-wait-stalled");
}

/// A drive that needs 30 s to start, and then a long queue it works through:
/// the wait lasts minutes and is no stall while loads complete.
#[test]
fn a_slow_drive_before_boot_is_not_a_stall() {
    let mut w = Watch::new(LIMIT, 32, 0, at(0, 0, 0));
    for s in 1..300 {
        let completed = if s < 35 { 0 } else { s / 10 };
        assert_eq!(w.step(s * 1000, waiting_since(at(30 * s, 90 * s, 0), 5_000, completed)), None, "second {s}");
    }
}

/// Short waits one after another are not one long wait.
#[test]
fn storage_waits_that_end_are_not_a_stall() {
    let mut w = Watch::new(LIMIT, 32, 0, at(0, 0, 0));
    for s in 1..200 {
        let since = s / 20 * 20_000;
        assert_eq!(w.step(s * 1000, waiting_since(at(30 * s, 90 * s, 0), since, 7)), None, "second {s}");
    }
}

/// In a scene a drive wakes up and holds the frame: its own limit counts,
/// not the shorter present and load ones.
#[test]
fn a_drive_that_wakes_up_in_a_scene_is_not_a_stall() {
    for presents in [0, 30] {
        let mut w = Watch::new(LIMIT, 32, 0, at(0, 0, 0));
        assert_eq!(w.step(1000, waiting_since(at(30, 60_000, 0), 1_000, 7)), None);
        assert!(w.booted);
        let frame = |s: u64| at(30 + presents * s, 60_000, 0);
        for s in 2..121 {
            assert_eq!(w.check(s * 1000, waiting_since(frame(s), 1_000, 7), || 1), None, "second {s}");
        }
        assert_eq!(w.check(121_000, waiting_since(frame(121), 1_000, 7), || 1), Some(Stall::StorageStalled));
    }
}

/// Disk waits that keep beginning anew do not hide a frame that never ends.
#[test]
fn new_storage_waits_do_not_hide_a_hang() {
    let mut w = Watch::new(LIMIT, 32, 0, at(0, 0, 0));
    for s in 1..140 {
        assert_eq!(w.step(s * 1000, waiting_since(at(0, 0, 0), s * 1000, 7)), None, "second {s}");
    }
    assert_eq!(w.step(140_000, waiting_since(at(0, 0, 0), 140_000, 7)), Some(Stall::PresentStalled));
}

/// The sample sees the wait the storage module lists, with its fence's value.
#[test]
fn a_listed_storage_wait_is_sampled() {
    let guard = waiting(STORAGE_WAIT, 9, 4, Some(|object| object as u64));
    let seen = snapshot().storage.expect("a listed wait");
    assert_eq!(seen.completed, 4);
    assert!(seen.since_ms <= now_ms());
    drop(guard);
    assert_eq!(snapshot().storage, None);
}

fn on_disk(p: Progress, since: u64) -> Progress {
    Progress { disk_since: Some(since), ..p }
}

/// One write that a slow disk holds for minutes is not a hang; one that
/// never returns stops by its own name.
#[test]
fn a_write_held_by_a_slow_disk_is_not_a_stall() {
    let mut w = Watch::new(LIMIT, 32, 0, at(0, 0, 0));
    for s in 1..600 {
        assert_eq!(w.step(s * 1000, on_disk(at(0, 0, 0), 0)), None, "second {s}");
    }
    assert_eq!(w.step(600_000, on_disk(at(0, 0, 0), 0)), Some(Stall::DiskWorkStalled));
    assert_eq!(Stall::DiskWorkStalled.refusal(), "disk-work-stalled");
}

/// Once the disk call is over, the ordinary limit counts.
#[test]
fn a_hang_after_the_disk_work_still_stops() {
    let mut w = Watch::new(LIMIT, 32, 0, at(0, 0, 0));
    assert_eq!(w.step(100_000, on_disk(at(0, 0, 0), 0)), None);
    assert_eq!(w.step(101_000, at(0, 0, 0)), Some(Stall::PresentStalled));
}

/// A held guard is in the sample, and its end is work done.
#[test]
fn disk_work_is_sampled() {
    let guard = DiskWork::enter();
    assert!(snapshot().disk_since.is_some());
    let before = snapshot().get(Signal::Convert);
    drop(guard);
    assert!(snapshot().get(Signal::Convert) > before);
}

/// The preparation may stand still for minutes, whatever it waits for; it
/// stops by its own name when it never moves again.
#[test]
fn a_slow_preparation_is_not_a_stall() {
    let mut w = Watch::new(LIMIT, 32, 0, at(0, 0, 0));
    let p = Progress { preparing: true, ..at(0, 0, 0) };
    for s in 1..600 {
        assert_eq!(w.step(s * 1000, p), None, "second {s}");
    }
    assert_eq!(w.step(600_000, p), Some(Stall::PreparationStalled));
    assert_eq!(Stall::PreparationStalled.refusal(), "preparation-stalled");
}
