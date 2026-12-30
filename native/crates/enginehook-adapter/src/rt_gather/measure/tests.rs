//! The text of the file, the turns and the sums.

use enginehook_rt_gather::compare::Difference;

use super::*;

#[test]
fn the_file_names_every_count_and_the_first_differences() {
    let mut sum = Tally { general: 5, same_geometry: 7, same_strand: 9, total_different: 1, ..Tally::default() };
    sum.given[ARMS.iter().position(|a| a.1 == "kind-8").unwrap()] = 3;
    (sum.same_near, sum.same_tail) = ([2, 6], 4);
    sum.different[5] = 1;
    sum.first.push(Difference { what: "geometry-flags", kind: 5, entity: 0x10, piece: 0x20, which: 2, ours: 1, theirs: 3 });
    let mut out = String::new();
    report(4, &sum, "title-function-calls\tkind-2\t6\n", &mut out);
    assert!(out.starts_with("what\tname\tcount\ntitle-function-calls\tkind-2\t6\nwalks\t-\t4\n"));
    assert!(out.contains("walks\t-\t4\n"));
    assert!(out.contains("records\tgeneral\t5\n"));
    assert!(out.contains("records-given-to-title-function\tkind-8\t3\n"));
    assert!(out.contains("calls-equal-title-function\tnear-for-a-strand\t6\n"));
    assert!(out.contains("calls-equal-title-function\tafter-the-loop\t4\n"));
    assert!(out.contains("calls-equal\tgeometry\t7\n"));
    assert!(out.contains("calls-equal\tstrand\t9\n"));
    assert!(out.contains("differences-by-kind\t5\t1\n"));
    assert!(out.ends_with("geometry-flags\t5\t0x10\t0x20\t2\t0x1\t0x3\n"));
}

#[test]
fn the_time_inside_is_kept_for_every_call_or_for_the_timed_walks_only() {
    let (every, sampled) = (calls::Inside::new(), calls::Inside::new());
    assert_eq!(every.run(|| 5), 5);
    // The first walk of a thread is timed, the next fifteen are not.
    for walk in 0..17 {
        calls::begin_walk();
        assert_eq!(sampled.sampled(|| walk), walk);
    }
    let mut out = String::new();
    every.lines("a", &mut out);
    sampled.lines("b", &mut out);
    assert!(out.contains("title-function-calls\ta\t1\n") && out.contains("title-function-calls\tb\t2\n"), "{out}");
    let mut all = String::new();
    calls::lines(&mut all);
    assert!(all.contains("title-function-calls\tnear-for-an-entity\t0\n") && all.contains("timed-call-clock-nanoseconds\t-\t"));
}

#[test]
fn a_second_looks_sums_name_the_fields_that_changed() {
    use enginehook_rt_gather::again::Again;
    let sum = Again { records: 9, equal: 6, lists_changed: 1, changed: vec![("strand-mask", 2), ("entry-radius", 1)], first: vec![(0x40, 6, "strand-mask")] };
    let mut out = String::new();
    again::text("look-again-after-the-walk", 3, 0, &sum, &mut out);
    assert!(out.contains("look-again-after-the-walk\twalks\t3\n") && out.contains("\trecords-equal\t6\n"));
    assert!(out.contains("\tchanged-strand-mask\t2\n") && out.contains("\tchanged-entry-radius\t1\n"));
    assert!(out.ends_with("look-again-after-the-walk\tfirst-kind-6-strand-mask\t0x40\n"));
    assert!(calls::looked_twice(8) && !calls::looked_twice(0) && !calls::looked_twice(16));
    assert!(calls::is_plain(4) && calls::is_plain(20) && !calls::is_plain(0) && !calls::is_plain(8));
    assert_eq!(calls::plain_walk(700, || 3).0, 3);
    let mut all = String::new();
    calls::lines(&mut all);
    assert!(all.contains("title-walk-alone-walks\trecords-below-1000\t1\n") && all.contains("title-walk-alone-walks\trecords-from-4000\t0\n"));
}

#[test]
fn the_frames_turns_pair_the_titles_walk_with_ours_and_hand_the_helpers_round() {
    use super::super::helpers::Help;
    use super::turns::{self, Sum, Turn};
    // Places by the frame's number in sixteen and by the help handed.
    let mut places = [[0u32; 2]; 16];
    let (mut others, mut titles, mut pairs) = (0u32, 0, 0);
    for frame in 0..16 * 4 {
        let turn = turns::turn(frame, others);
        others += u32::from(!turn.pair);
        titles += u32::from(turn.title);
        pairs += u32::from(turn.pair);
        if turn.pair {
            let other = turns::turn(if frame % 16 == 4 || frame % 16 == 12 { frame + 1 } else { frame - 1 }, others);
            assert!(other.pair && other.title != turn.title, "frame {frame}");
            assert!(turn.title || turn.help == Help::Whole);
        } else {
            places[(frame % 16) as usize][usize::from(turn.help == Help::Whole)] += 1;
        }
    }
    assert_eq!((titles, pairs, others), (8, 16, 48));
    // Both forms have had every place twice.
    assert!(places.iter().enumerate().all(|(place, by)| matches!(place, 4 | 5 | 12 | 13) || *by == [2; 2]), "{places:?}");

    // Fourteen frames of two scenes: all the walks of a frame have its
    // turn, and the two frames of a pair give each scene one pair.
    const SCENES: [(u64, u32); 2] = [(0x7000, 900), (0x8000, 2_500)];
    let mut seen = Vec::new();
    for frame in 0..14u32 {
        for (scene, records) in SCENES {
            let turn = turns::begin(1_000 + frame);
            seen.push(turn);
            turns::end(scene, turn, if turn.title { 3_000_000 } else { 2_000_000 + u64::from(frame) * 100_000 }, records);
        }
    }
    assert!(seen.chunks(2).all(|frame| frame[0] == frame[1]));
    assert_eq!((seen[8], seen[10]), (Turn { title: true, help: Help::Nothing, pair: true }, Turn { title: false, help: Help::Whole, pair: true }));
    let mut out = String::new();
    turns::lines(&mut out);
    for line in [
        "title-against-ours-pairs\trecords-below-1000\t2\n",
        "title-against-ours-pairs\trecords-below-4000\t2\n",
        "title-against-ours-pairs\tall-sizes\t4\n",
        // Ours in the pairs: frames 5 and 12, 2.5 and 3.2 ms.
        "title-against-ours-title-median-nanoseconds\trecords-below-1000\t3000000\n",
        "title-against-ours-ours-median-nanoseconds\trecords-below-1000\t2850000\n",
        "title-against-ours-mean-of-ours-less-title-nanoseconds\trecords-below-1000\t-150000\n",
        "walk-by-turn-walks\ttitle-records-below-1000\t2\n",
        "walk-by-turn-walks\twhole-in-pairs-records-below-4000\t2\n",
        "walk-to-read\trecords-below-1000-title\tmean 3.0000 ms, count 2, less the title's +0.0000 +-0.0000 ms",
        "frame-first-walk-to-the-next-frames-to-read\ttitle\tmean ",
    ] {
        assert!(out.contains(line), "{line} in {out}");
    }
    // Differences -1000 and -600: spread 282.8, 1.96 of it over root 2.
    assert_eq!(turns::summary(&[(900, 3_000, 2_000), (905, 3_100, 2_500)]), (2, 3_050, 2_250, -800, 392));
    assert_eq!(turns::summary(&[]), (0, 0, 0, 0, 0));
    // Two sets apart: means 2 and 5, the variance of each mean 1.
    let (a, b) = (Sum { n: 2.0, sum: 4.0, squares: 10.0 }, Sum { n: 2.0, sum: 10.0, squares: 52.0 });
    let (less, half) = a.less(b);
    assert!((less + 3.0).abs() < 1e-9 && (half - 1.96 * 2f64.sqrt()).abs() < 1e-9, "{less} {half}");
}

#[test]
fn the_helpers_sums_say_what_a_walk_got_and_paid() {
    use enginehook_rt_gather::handover::Waited;
    crew::inside(Duration::from_micros(1_500));
    crew::woke(true);
    crew::woke(false);
    crew::closed(20, 9, 1, Duration::from_micros(12), Waited { turns: 40, sleeps: 0 }, [3, 0, 0, 0]);
    crew::closed(20, 11, 1, Duration::from_micros(28), Waited { turns: 90, sleeps: 1 }, [0; 4]);
    crew::without(helpers::Without::OneBlock);
    let mut out = String::new();
    crew::lines(&mut out);
    for line in [
        "helper-wakes\t-\t2\n",
        "helper-wakes-that-found-no-block\t-\t1\n",
        "walks-without-their-helper\tone-block\t1\n",
        "helped-walk\tblocks-the-helper-looked-at\t22\n",
        "helped-walk-records-left-for\thandle-test\t3\n",
        "helper-to-read\t-\twalks 2, a walk: 20.0 blocks, 11.0 looked at by the helper, 1.000 answers dropped, the close 20.00 us (longest 28.0 us, 1 slept), the helper was inside 0.7500 ms\n",
    ] {
        assert!(out.contains(line), "{line} in {out}");
    }
}
