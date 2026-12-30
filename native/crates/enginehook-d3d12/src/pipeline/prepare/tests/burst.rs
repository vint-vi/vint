//! The title's load burst: the creates between its first and second present.

use std::time::Duration;

use super::Burst;

#[test]
fn the_burst_ends_at_the_second_present_with_the_creates_since_the_first() {
    let burst = Burst::default();
    burst.created();
    burst.answered(Duration::from_millis(900));
    assert!(burst.presented(1).is_none());
    burst.created();
    burst.created();
    burst.answered(Duration::from_millis(30));
    burst.answered(Duration::from_millis(7));
    let ended = burst.presented(2).expect("the second present ends it");
    assert_eq!(ended.creates, 2, "the one before the first present is not the burst's");
    assert_eq!(ended.longest, Duration::from_millis(30), "nor is its time");
    assert!(burst.presented(3).is_none(), "once");
}
