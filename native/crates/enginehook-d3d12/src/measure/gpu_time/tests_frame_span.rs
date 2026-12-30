use super::*;

#[test]
fn a_frame_is_the_first_begin_to_the_last_end_and_its_busy_sum() {
    let mut s = FrameSpan::default();
    assert_eq!(s.fold(3, Some((100, 150))), None);
    assert_eq!(s.fold(3, Some((200, 260))), None);
    assert_eq!(s.fold(3, None), None);
    let done = s.fold(4, Some((300, 310))).unwrap();
    assert_eq!(done, FrameGpu { frame: 3, span: Some(160), busy: 110, untimed: 1 });
    let done = s.fold(6, Some((400, 420))).unwrap();
    assert_eq!(done, FrameGpu { frame: 4, span: Some(10), busy: 10, untimed: 0 });
}

#[test]
fn a_torn_pair_is_untimed_and_an_untimed_frame_has_no_span() {
    let mut s = FrameSpan::default();
    s.fold(1, Some((0, 50)));
    s.fold(1, Some((90, 80)));
    let done = s.fold(2, Some((100, 110))).unwrap();
    assert_eq!(done, FrameGpu { frame: 1, span: None, busy: 0, untimed: 2 });
}

#[test]
fn an_older_frame_index_folds_into_the_current_frame() {
    let mut s = FrameSpan::default();
    s.fold(5, Some((100, 120)));
    assert_eq!(s.fold(4, Some((130, 140))), None);
    let done = s.fold(6, None).unwrap();
    assert_eq!(done, FrameGpu { frame: 5, span: Some(40), busy: 30, untimed: 0 });
}
