use super::*;

#[test]
fn a_line_has_the_columns_of_the_header() {
    let mut row = Frame { frame: 7, at: 10_000_000, begin: 4_000_000, begin_to_execute: Some(500_000), ..Frame::default() };
    row.kinds[Kind::FenceWait as usize][Role::Render as usize] = (2_000_000, 3);
    row.kinds[Kind::FenceWait as usize][Role::Submit as usize] = (1_000_000, 1);
    row.watched[1] = (250_000, 128);
    row.cpu[4] = Some(7_100_000);
    let header = header(&["create", "upload"]);
    let line = line(&row, 2, 1e6, 0);
    let names: Vec<&str> = header.trim_end().split('\t').collect();
    let cells: Vec<&str> = line.trim_end_matches('\n').split('\t').collect();
    assert_eq!(names.len(), cells.len());
    let cell = |name: &str| cells[names.iter().position(|n| *n == name).unwrap()];
    assert_eq!(cell("begin_to_exec_ms"), "0.500");
    assert_eq!(cell("exec_to_present_ms"), "", "unknown stays empty");
    assert_eq!(cell("fence_wait_ms"), "3.000");
    assert_eq!(cell("fence_wait_n"), "4");
    assert_eq!(cell("fence_wait_by"), "render=2.000/3 submit=1.000/1");
    assert_eq!(cell("read_wait_by"), "");
    assert_eq!(cell("upload_n"), "128");
    assert_eq!(cell("upload_ms"), "0.250");
    assert_eq!(cell("cpu_rec0_ms"), "7.100");
    assert_eq!(cell("cpu_main_ms"), "");
}

#[test]
fn a_difference_moves_the_baseline() {
    let mut before = (10, 1);
    assert_eq!(since((15, 3), &mut before), (5, 2));
    assert_eq!(since((15, 3), &mut before), (0, 0));
}

/// The whole path once: a timed wait, two executes and a counter reach the
/// frame's row in the file.
#[test]
fn a_presented_frame_reaches_the_file() {
    static CREATES: Counter = Counter::new("test/frame-cpu-create");
    let dir = std::env::temp_dir().join(format!("eh-frame-cpu-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("frame-cpu.tsv");
    start(&path, &[("create", &CREATES)]).unwrap();
    presented(1, clock::ticks(), None);
    CREATES.add(0);
    executed(3);
    executed(2);
    {
        crate::by_role!(ListClose);
        std::hint::black_box((0..1000).sum::<u64>());
    }
    slept(1_000, 2_000);
    presented(2, clock::ticks(), Some(1000));
    let until = Instant::now() + Duration::from_secs(10);
    let row = loop {
        let text = std::fs::read_to_string(&path).unwrap();
        let names: Vec<String> = text.lines().next().unwrap().split('\t').map(str::to_owned).collect();
        if let Some(line) = text.lines().find(|l| l.starts_with("2\t")).filter(|_| text.ends_with('\n')) {
            break names.into_iter().zip(line.split('\t').map(str::to_owned)).collect::<std::collections::HashMap<_, _>>();
        }
        assert!(Instant::now() < until, "no row for frame 2");
        std::thread::sleep(Duration::from_millis(20));
    };
    assert_eq!((row["executes"].as_str(), row["lists"].as_str()), ("2", "5"));
    assert_eq!(row["create_n"], "1");
    assert_eq!(row["list_close_n"], "1");
    assert_eq!(row["sleep_n"], "1");
    assert!(row["list_close_by"].starts_with("other="), "an unnamed thread: {}", row["list_close_by"]);
}
