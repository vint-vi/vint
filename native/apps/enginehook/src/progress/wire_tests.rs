use super::super::{PIECES, PIPELINES, SHADERS};
use super::*;

fn snapshot(stage: Stage, step: usize, name: &str) -> Snapshot {
    Snapshot { stage, step, name: name.into(), index: 2, count: 7, done: 5, total: 155_714, seconds: 61 }
}

fn error(line: &str) -> String {
    format!("{:#}", Message::decode(line).unwrap_err())
}

#[test]
fn every_message_comes_back_as_it_was() {
    let unskippable = Stage { skip: false, ..PIPELINES };
    for message in [
        Message::Hello,
        Message::Done,
        Message::At(snapshot(PIECES, 0, "pack/story000/levels.rpf")),
        Message::At(snapshot(COMPACT, 1, "textures")),
        Message::At(snapshot(CHECK, 0, "pack/story000/levels.rpf")),
        Message::At(snapshot(super::super::FLIGHT, 0, "Measured flight")),
        Message::At(snapshot(super::super::REPORT, 0, "enginehook-benchmark-20261231-120000.txt")),
        Message::At(snapshot(PIPELINES, 3, "")),
        Message::At(snapshot(unskippable, 3, "Pipelines used so far")),
    ] {
        let line = message.encode();
        assert!(line.ends_with('\n') && line.matches('\n').count() == 1);
        assert_eq!(Message::decode(line.trim_end_matches('\n')).unwrap(), message);
    }
}

#[test]
fn a_name_never_breaks_its_line() {
    let line = Message::At(snapshot(SHADERS, 2, &format!("a\tb\nc{}", "\u{e9}".repeat(5000)))).encode();
    assert!((line.len() as u64) < LINE && line.matches('\n').count() == 1);
    let Message::At(back) = Message::decode(line.trim_end()).unwrap() else { panic!("{line}") };
    assert!(back.name.starts_with("a b c\u{e9}"));
}

#[test]
fn what_is_not_understood_is_an_error_by_name() {
    assert!(error("enginehook-progress 1").starts_with("launcher-channel-version"));
    assert!(error("enginehook-progress").starts_with("launcher-channel-version"));
    let good = Message::At(snapshot(PIECES, 0, "a")).encode();
    let good = good.trim_end();
    for bad in [
        String::new(),
        "Log: a file".into(),
        good.replace("pieces", "movies"),
        good.replacen("\t0\t", "\t4\t", 1),
        good.replacen("\t0\t0\t", "\t0\t1\t", 1),
        good.replace("155714", "many"),
        good.rsplit_once('\t').unwrap().0.into(),
    ] {
        assert!(error(&bad).starts_with("launcher-channel-message"), "{bad}");
    }
    assert_eq!(Command::decode("stop").unwrap(), Command::Stop);
    assert_eq!(Command::decode(Command::Skip.line().trim_end()).unwrap(), Command::Skip);
    assert!(Command::decode("STOP").is_err());
}

#[test]
fn the_handles_are_checked_with_their_version() {
    assert_eq!(option(188, 204), "--launcher-channel=2:188:204");
    assert_eq!(handles("2:188:204").unwrap(), (188, 204));
    for (bad, name) in [("1:188:204", "version"), ("", "version"), ("2:188", "handle"), ("2:0:4", "handle"), ("2:1:2:3", "handle"), ("2:x:4", "handle")] {
        assert!(handles(bad).unwrap_err().to_string().starts_with(&format!("launcher-channel-{name}")), "{bad}");
    }
}

#[test]
fn lines_end_with_the_other_end_and_an_endless_one_is_refused() {
    let mut lines = Lines::of(&b"stop\nskip\nsto"[..]);
    assert_eq!(lines.next().unwrap().as_deref(), Some("stop"));
    assert_eq!(lines.next().unwrap().as_deref(), Some("skip"));
    assert_eq!(lines.next().unwrap(), None, "cut in the middle");
    let endless = vec![b'x'; 10_000];
    assert!(Lines::of(&endless[..]).next().is_err());
}
