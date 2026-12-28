use super::*;
use std::time::{Duration, Instant};

#[test]
fn slow_storage_cannot_block_the_game_or_mix_recordings() {
    let (tx, rx) = std::sync::mpsc::sync_channel(1);
    let stream = Stream::new(71, tx);
    let at = Instant::now();
    assert!(!stream.send(70, Event::Mark(at, 1)));
    assert!(stream.send(71, Event::Mark(at, 2)));
    assert!(!stream.send(71, Event::Mark(at, 3)));
    assert_eq!(stream.lost.load(Relaxed), 1);
    assert!(matches!(rx.try_recv(), Ok(Event::Mark(_, 2))));
    assert!(rx.try_recv().is_err());
}

#[test]
fn runtime_v9_group_uses_capture_clock() {
    let at = Instant::now();
    let mut out = record::Log::new(Vec::new(), at);
    let g = crate::runtime_v9::Group { session:1, token:2, lists:3, times:[0,0,13,14,15,16,17,18] };
    out.event(Event::Group(at+Duration::from_micros(10),7,0,Box::new(g))).unwrap();
    assert!(String::from_utf8(out.out).unwrap().contains("[0, 0, 5, 6, 7, 8, 9, 10]"));
}

#[test]
fn runtime_v8_gap_records_idle_start_state() {
    let at = Instant::now();
    let mut out = record::Log::new(Vec::new(), at);
    out.event(Event::GpuGap(at, 7, 3200, 450, 4, 1)).unwrap();
    assert_eq!(String::from_utf8(out.out).unwrap().trim(), r#"{"type":"gpu_gap","t_us":0,"token":7,"idle_us":3200,"busy_us":450,"ready":4,"waiting":1}"#);
}

#[test]
fn runtime_v5_rejected_command_preserves_key_and_kind() {
    let at = Instant::now();
    let mut out = record::Log::new(Vec::new(), at);
    out.event(Event::Rejected(at, 77, 26, 0xabcd, 1, "argument_buffer"))
        .unwrap();
    let line = String::from_utf8(out.out).unwrap();
    assert_eq!(line.trim(), r#"{"type":"rejected","t_us":0,"token":77,"kind":26,"key":"0000000000000000000000000000abcd","state":1,"reason":"argument_buffer"}"#);
}

#[test]
fn a_stall_is_observed_without_a_future_frame() {
    let start = Instant::now();
    let mut out = record::Log::new(Vec::new(), start);
    let ms = |n| start + Duration::from_millis(n);
    out.event(Event::Frame(ms(5), Frame::default())).unwrap();
    out.tick(ms(504), 0).unwrap();
    assert!(!String::from_utf8_lossy(&out.out).contains("\"stall\""));
    out.tick(ms(505), 0).unwrap();
    out.tick(ms(750), 0).unwrap();
    let text = String::from_utf8_lossy(&out.out);
    assert_eq!(text.matches("\"stall\"").count(), 1);
    assert!(text.contains("\"gap_us\":500000"));
    out.event(Event::Frame(ms(1200), Frame::default())).unwrap();
    out.tick(ms(1250), 0).unwrap();
    assert_eq!(
        String::from_utf8_lossy(&out.out)
            .matches("\"stall\"")
            .count(),
        1
    );
}

#[test]
fn refuses_repo_output_and_does_not_truncate_other_sessions() {
    let repo = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("logs/profiles");
    assert!(record::create(&repo, "test").is_err());
    let folder = std::env::temp_dir().join(format!("vint-profile-{}", std::process::id()));
    let (one, path) = record::create(&folder, "session").unwrap();
    drop(one);
    std::fs::write(&path, b"old").unwrap();
    let (two, other) = record::create(&folder, "session").unwrap();
    drop(two);
    assert_ne!(path, other);
    assert_eq!(std::fs::read(&path).unwrap(), b"old");
    std::fs::remove_file(path).unwrap();
    std::fs::remove_file(other).unwrap();
    let _ = std::fs::remove_dir(folder);
}

#[test]
fn dynamic_values_cannot_inject_keys_or_paths() {
    assert_eq!(record::version("2026.12.15.1"), "2026.12.15.1");
    assert_eq!(record::version(r#"c:\users\secrets"#), "");
    assert_eq!(record::version("some\n\"thing"), "");
    assert_eq!(record::version("4.1.2"), "4.1.2");
}

#[test]
fn incomplete_write_returns_an_error() {
    let start = Instant::now();
    let mut tiny = [0_u8; 4];
    let mut log = record::Log::new(&mut tiny[..], start);
    assert!(log.event(Event::Mark(start, 1)).is_err());
}

#[test]
#[ignore = "uses global recording controls, run alone"]
fn play_profile_limit_and_failed_open() {
    let folder = std::env::temp_dir().join(format!("vint-profile-limit-{}", std::process::id()));
    let id = NEXT.fetch_add(1, Relaxed);
    CONTROL.write().unwrap().status.phase = Phase::Starting;
    let writer = std::thread::spawn(move || record::run(id, &folder, 1));
    let at = Instant::now();
    while !active() {
        assert!(at.elapsed() < Duration::from_secs(3));
        std::thread::yield_now();
    }
    assert!(mark());
    finish(writer.join().unwrap());
    let p = status();
    assert_eq!(p.phase, Phase::Limit);
    assert!(!active());
    let folder = std::env::temp_dir().join(format!("vint-profile-limit-{}", std::process::id()));
    let path = folder.join(p.file);
    let body = std::fs::read_to_string(&path).unwrap();
    assert!(body.contains("\"reason\":\"limit\""));
    CONTROL.write().unwrap().status.phase = Phase::Starting;
    finish(record::run(id + 1, &path, 1));
    assert_eq!(status().phase, Phase::Failed);
    assert_eq!(std::fs::read_to_string(&path).unwrap(), body);
    std::fs::remove_file(path).unwrap();
    let _ = std::fs::remove_dir(folder);
}

#[test]
#[ignore = "isolated D3D12 device and profile state, VINT_V2_PROFILE=1"]
fn runtime_v2_timestamps_survive_reset_and_stop() {
    use crate::{cardzones, runtime_v2};
    assert!(runtime_v2::profile());
    let host = crate::host::host().expect("adapter");
    let list = host.new_list().unwrap();
    let before = runtime_v2::GPU_LISTS.load(Relaxed);
    for (i, active) in [1, 0, 2].into_iter().enumerate() {
        if i != 0 {
            list.reset();
        }
        ACTIVE.store(active, Release);
        cardzones::own(&list, cardzones::START);
        cardzones::own(&list, "second");
        list.close();
        host.execute(&[&list]);
        cardzones::landed(crate::queues::GRAPHICS, &list, Default::default());
    }
    if crate::runtime_v4::profile() {
        let spans = crate::runtime_v4::snapshot();
        assert!(spans.contains("\"second\""), "{spans}");
        assert!(!crate::runtime_v4::snapshot().contains("second"));
    }
    ACTIVE.store(0, Release);
    assert_eq!(runtime_v2::GPU_LISTS.load(Relaxed) - before, 2);
}
