use super::*;

#[test]
fn our_own_work_keeps_processors_free_on_a_small_pc() {
    let own = |logical| count(Phase::Own, logical, None);
    assert_eq!([1, 2, 4, 6, 8, 12, 16, 24, 32].map(own), [1, 1, 2, 4, 6, 10, 16, 24, 32]);
}

#[test]
fn the_driver_compiles_leave_processors_free() {
    let compiles = |logical| count(Phase::Pipelines, logical, None);
    assert_eq!([1, 2, 4, 8, 12, 16, 24, 32].map(compiles), [1, 1, 2, 5, 10, 14, 22, 30]);
}

#[test]
fn the_users_number_is_kept_within_the_processors() {
    for phase in [Phase::Own, Phase::Pipelines] {
        assert_eq!(count(phase, 16, Some(4)), 4);
        assert_eq!(count(phase, 8, Some(200)), 8);
        assert_eq!(count(phase, 8, Some(0)), 1);
    }
}

#[test]
fn there_is_always_a_worker_and_more_never_gives_fewer() {
    for phase in [Phase::Own, Phase::Pipelines] {
        let mut last = 0;
        for logical in 0..=256 {
            let workers = count(phase, logical, None);
            assert!(workers >= last.max(1) && workers <= logical.max(1), "{phase:?} on {logical}");
            last = workers;
        }
    }
}

#[cfg(windows)]
#[test]
fn the_os_says_how_much_memory_is_available() {
    assert!(available().is_some_and(|bytes| bytes > 0));
}
