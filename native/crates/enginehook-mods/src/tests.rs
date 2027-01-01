use std::path::{Path, PathBuf};

use crate::layout::{Layer, Shape, safe_relative};
use crate::manifest::{Manifest, Target, normalize_id, version_triple};
use crate::{Mode, Status, held, json, scan};

fn put(root: &Path, rel: &str, text: &str) {
    let path = rel.split('/').fold(root.to_path_buf(), |p, part| p.join(part));
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(path, text).unwrap();
}

fn target() -> Target {
    Target { title: "gta6".into(), platform: "xbox-series".into(), build: "1.0.2.1".into(), program: "3.0.0".into() }
}

const ALL: Mode<'static> = Mode { unpack: true, no_mods: false, served: &Layer::ALL };

#[test]
fn mod_names_are_literal_in_reports() {
    let values = [("mod", "{file}{file}".into()), ("file", "data.xml".into())];
    assert_eq!(
        crate::texts::fill("{mod} {file} {unknown} {", &values),
        "{file}{file} data.xml {unknown} {"
    );
}

#[test]
fn json_reads_what_manifests_hold_and_refuses_the_rest() {
    let v = json::parse("\u{feff}{ \"a\": [1, -2.5e1, true, null], \"s\": \"x\\n\\u00e8\\ud83d\\ude00\", \"a\": \"last\" }").unwrap();
    assert_eq!(v.get("a").and_then(json::Value::as_str), Some("last"));
    assert_eq!(v.get("s").and_then(json::Value::as_str), Some("x\n\u{e8}\u{1f600}"));
    for bad in ["", "{", "{\"a\" 1}", "[1,]", "{\"a\":1} x", "\"\\ud800\"", "\"line\nbreak\"", "nul", "1e999"] {
        assert!(json::parse(bad).is_err(), "{bad:?}");
    }
    let deep = "[".repeat(100) + &"]".repeat(100);
    assert_eq!(json::parse(&deep).unwrap_err().what, "too many levels");
    let round = json::parse(&json::write(&v)).unwrap();
    assert_eq!(round.get("s"), v.get("s"));
    assert_eq!(json::parse(&json::quote("a\"b\\c\u{1}")).unwrap().as_str(), Some("a\"b\\c\u{1}"));
}

#[test]
fn a_path_cannot_leave_its_folder() {
    assert_eq!(safe_relative("data/common/./x.meta").unwrap(), ["data", "common", "x.meta"]);
    assert_eq!(safe_relative("a\\b").unwrap(), ["a", "b"]);
    for bad in ["", "/a", "\\a", "..", "a/../b", "C:/a", "a/b:c", "a/NUL", "a/com1.txt", "a/b.", "a/b ", "a/\u{1}", "a/b?c", "."] {
        assert!(safe_relative(bad).is_none(), "{bad:?}");
    }
}

#[test]
fn ids_and_versions() {
    assert_eq!(normalize_id("  My Cool  Mod! "), "my-cool-mod");
    assert_eq!(normalize_id("???"), "mod");
    assert_eq!(crate::manifest::stem("Pack.zip.disabled"), "Pack");
    assert_eq!(version_triple("v3.1"), Some([3, 1, 0]));
    assert_eq!(version_triple("3.0.2-beta+1"), Some([3, 0, 2]));
    assert_eq!(version_triple("three"), None);
}

#[test]
fn the_standard_manifest_is_read_and_a_path_out_of_the_mod_is_refused() {
    let text = r#"{ "schema": "openrage-mod/1", "id": "Brighter Nights", "name": "Brighter Nights", "version": "1.0.0",
        "author": "someone", "targets": [{ "title": "gta6", "platform": "xbox-series", "builds": ["1.0.2.1"] }],
        "requires": ["Base Pack"], "mounts": { "data": "payload/data" },
        "replacements": [{ "virtual": "data/common/data/a.xml", "source": "alt/a.xml" }],
        "enginehook": { "min_version": "3.0" } }"#;
    let m = Manifest::parse(text, "brighter").unwrap();
    assert_eq!((m.id.as_str(), m.data.as_str(), m.requires[0].as_str()), ("brighter-nights", "payload/data", "base-pack"));
    assert!(m.targets[0].matches(&target()) && m.mounts_named);
    assert_eq!(m.min_program.as_deref(), Some("3.0"));
    let escaped = text.replace("payload/data", "../outside");
    assert_eq!(Manifest::parse(&escaped, "brighter").unwrap_err().text.name, "mods.left-out.path");
    assert_eq!(Manifest::parse("{ \"schema\": \"other/9\" }", "x").unwrap_err().text.name, "mods.left-out.schema");
    assert_eq!(Manifest::parse("{ oops", "x").unwrap_err().text.name, "mods.left-out.manifest");
    // Another loader's plugin manifest is known as code.
    let plugin = Manifest::parse(r#"{ "spec": 1, "kind": "plugin", "entry": "cool.asi" }"#, "x").unwrap();
    assert_eq!(plugin.code_entry.as_deref(), Some("cool.asi"));
}

#[test]
fn data_remaps_cannot_reintroduce_code_or_whole_archives() {
    let dir = tempfile::tempdir().unwrap();
    let mods = dir.path().join("mods");
    put(&mods, "sample/mod.json", r#"{"replacements":[
        {"virtual":"data/common/a.xml","source":"payload/tool.asi"},
        {"virtual":"data/common/b.xml","source":"payload/full.rpf"},
        {"virtual":"data/common/tool.dll","source":"payload/a.xml"}]}"#);
    for path in ["sample/payload/tool.asi", "sample/payload/full.rpf", "sample/payload/a.xml"] {
        put(&mods, path, "test");
    }
    assert!(scan(&mods, &target(), &ALL).index.is_empty());
}

#[test]
fn three_layouts_give_the_same_names() {
    let dir = tempfile::tempdir().unwrap();
    let mods = dir.path().join("mods");
    put(&mods, "a-standard/data/common/data/Handling.meta", "a");
    put(&mods, "a-standard/files/data/ttdb/ui/ui.ttpf", "tex");
    put(&mods, "a-standard/stream/cars/My_Car.zft", "model");
    put(&mods, "a-standard/stream/cars/readme.txt", "note");
    put(&mods, "b-mounts/mods/common/data/handling.meta", "b");
    put(&mods, "b-mounts/mods/g/movies/intro.bk2", "movie");
    put(&mods, "b-mounts/scripts/spawn.luau", "code");
    put(&mods, "c-loose/loose/pack/platform/data/gameconfig.xml", "c");
    put(&mods, "c-loose/loose/pack/patch/levels.rpf/one.bin", "bytes");
    put(&mods, "c-loose/rpf/common.rpf", "archive");
    let s = scan(&mods, &target(), &ALL);
    let shapes: Vec<Shape> = s.mods.iter().map(|m| m.shape).collect();
    assert_eq!(shapes, [Shape::Standard, Shape::MountFolders, Shape::Loose]);
    assert!(s.mods.iter().all(|m| m.status == Status::Active), "{:?}", s.sentences());
    // The later folder wins the shared file, and the clash is told.
    let handling = s.index.data_for("common:/data/HANDLING.meta").unwrap();
    assert_eq!(std::fs::read_to_string(&handling.path).unwrap(), "b");
    assert_eq!(s.conflicts.len(), 1);
    assert!(s.sentences().iter().any(|l| l.contains("\"b-mounts\" and \"a-standard\" both change data/common/data/handling.meta")));
    assert!(s.index.data_for("platform:\\data\\gameconfig.xml").is_some());
    assert!(s.index.files.contains_key("data/ttdb/ui/ui.ttpf") && s.index.files.contains_key("movies/intro.bk2"));
    assert_eq!(s.index.stream_names.get("my_car.zft").map(String::as_str), Some("cars/my_car.zft"));
    assert_eq!(s.index.stream.len(), 1, "notes in stream/ are not assets");
    // Programs and disk changes are named, never taken.
    let said = s.sentences().join("\n");
    assert!(said.contains("spawn.luau") && said.contains("is a program and is not loaded"));
    assert!(said.contains("changes bytes of a game file on disk") && said.contains("replaces a whole archive"));
    assert!(s.index.data_for("../common/data/handling.meta").is_none());
}

#[test]
fn what_is_not_content_is_left_out_by_name() {
    let dir = tempfile::tempdir().unwrap();
    let mods = dir.path().join("mods");
    put(&mods, "trainer/Trainer.asi", "code");
    put(&mods, "nothing/readme.txt", "hello");
    put(&mods, "old-build/mod.json", r#"{ "schema": "openrage-mod/1", "targets": [{ "title": "gta6", "builds": ["1.0.3.0"] }] }"#);
    put(&mods, "old-build/data/common/a.xml", "x");
    put(&mods, "newer/mod.json", r#"{ "schema": "openrage-mod/1", "enginehook": { "min_version": "9.0" } }"#);
    put(&mods, "newer/data/common/a.xml", "x");
    put(&mods, "broken/mod.json", "{ not json");
    put(&mods, "broken/data/common/a.xml", "x");
    put(&mods, "parked.disabled/data/common/a.xml", "x");
    put(&mods, "loose.dll", "code");
    put(&mods, ".hidden/data/common/a.xml", "x");
    let s = scan(&mods, &target(), &ALL);
    let status = |folder: &str| s.mods.iter().find(|m| m.folder == folder).unwrap().status;
    assert_eq!(status("trainer"), Status::CodeOnly);
    assert_eq!(status("nothing"), Status::Empty);
    assert_eq!(status("old-build"), Status::OtherTarget);
    assert_eq!(status("newer"), Status::NeedsNewerProgram);
    assert_eq!(status("broken"), Status::Unreadable);
    assert_eq!(status("parked.disabled"), Status::Parked);
    assert_eq!(s.mods.len(), 6);
    assert!(s.index.is_empty() && s.order.is_empty());
    assert!(s.sentences().iter().any(|l| l.starts_with("\"loose.dll\" in the mods folder is a program")));
    for line in s.sentences() {
        assert!(!line.contains('{'), "an unfilled sentence: {line}");
    }
}

#[test]
fn a_layer_that_is_not_served_is_said_and_stays_out_of_the_table() {
    let dir = tempfile::tempdir().unwrap();
    let mods = dir.path().join("mods");
    put(&mods, "car/stream/car.zft", "model");
    put(&mods, "car/data/common/data/handling.meta", "h");
    let s = scan(&mods, &target(), &Mode { unpack: false, no_mods: false, served: &[Layer::Data] });
    assert_eq!((s.index.data.len(), s.index.stream.len()), (1, 0));
    assert!(s.sentences().iter().any(|l| l.contains("its 1 files under stream/ are not used yet")));
    // With no kind served the mod is good, named, and not in use.
    let s = scan(&mods, &target(), &Mode { unpack: false, no_mods: false, served: &[] });
    assert_eq!((s.mods[0].status, s.order.len(), s.index.is_empty()), (Status::NotYet, 0, true));
    assert_eq!(crate::report::log_lines(&s)[0], "mods: 0 in use of 1 found");
}

#[test]
fn no_folder_and_no_mods_mean_an_empty_table() {
    let dir = tempfile::tempdir().unwrap();
    let s = scan(&dir.path().join("mods"), &target(), &ALL);
    assert!(s.mods.is_empty() && s.index.is_empty() && s.notes.is_empty());
    assert!(!dir.path().join("mods").exists(), "reading makes no folder");
}

#[test]
fn a_game_that_does_not_end_in_order_holds_every_mod_off() {
    let dir = tempfile::tempdir().unwrap();
    let mods = dir.path().join("mods");
    put(&mods, "one/data/common/a.xml", "x");
    assert!(!held::settle(&mods).unwrap());
    held::starting(&mods, &["one".into()]).unwrap();
    // A good start clears the marker.
    held::ended_in_order(&mods).unwrap();
    assert!(!held::settle(&mods).unwrap());
    // A start that stops on the way does not.
    held::starting(&mods, &["one".into()]).unwrap();
    assert!(held::settle(&mods).unwrap());
    assert_eq!(held::held_ids(&mods), ["one"]);
    let s = scan(&mods, &target(), &ALL);
    assert!(s.held && s.index.is_empty());
    assert_eq!(s.mods[0].status, Status::Held);
    assert_eq!(s.notes[0].text.name, "mods.held");
    held::release(&mods).unwrap();
    assert_eq!(scan(&mods, &target(), &ALL).mods[0].status, Status::Active);
    // One start without mods keeps the choices.
    let once = scan(&mods, &target(), &Mode { no_mods: true, ..ALL });
    assert_eq!(once.mods[0].status, Status::NotThisStart);
    assert!(once.index.is_empty());
}

#[test]
fn the_report_and_the_log_name_every_mod() {
    let dir = tempfile::tempdir().unwrap();
    let mods = dir.path().join("mods");
    put(&mods, "one/data/common/a.xml", "x");
    put(&mods, "two/data/common/a.xml", "y");
    put(&mods, "tool/tool.exe", "code");
    let s = scan(&mods, &target(), &ALL);
    let lines = crate::report::log_lines(&s);
    assert_eq!(lines[0], "mods: 2 in use of 3 found");
    assert!(lines.iter().any(|l| l.starts_with("mods: use 2 id=\"two\"")));
    assert!(lines.iter().any(|l| l == "mods: skip id=\"tool\" folder=\"tool\" status=code_only"));
    assert!(lines.iter().any(|l| l == "mods: shared data/common/a.xml winner=\"two\" over=\"one\""));
    crate::report::write(&mods, &s, &target(), &["mods-data"]).unwrap();
    let report = json::parse(&std::fs::read_to_string(mods.join(".enginehook").join("report.json")).unwrap()).unwrap();
    assert_eq!(report.get("schema").and_then(json::Value::as_str), Some("openrage-loader-report/1"));
    assert_eq!(report.get("mods").and_then(json::Value::as_array).map(<[json::Value]>::len), Some(3));
    // The report's own folder is not a mod.
    assert_eq!(scan(&mods, &target(), &ALL).mods.len(), 3);
}

#[test]
fn the_check_speaks_in_plain_words() {
    let dir = tempfile::tempdir().unwrap();
    put(dir.path(), "good/mod.json", r#"{ "schema": "openrage-mod/1", "name": "Good One", "targets": [{ "title": "gta6" }] }"#);
    put(dir.path(), "good/data/common/data/a.xml", "x");
    put(dir.path(), "plain.disabled/common/data/a.xml", "x");
    put(dir.path(), "empty/notes.txt", "x");
    let good = crate::check::check(&dir.path().join("good"), &target());
    assert!(good.good);
    assert_eq!(good.lines.last().unwrap(), "\"Good One\" is in order: 1 data files, 0 whole files, 0 streamed files.");
    let plain = crate::check::check(&dir.path().join("plain.disabled"), &target());
    assert!(plain.good && plain.lines.iter().any(|l| l.starts_with("No mod.json")));
    let empty = crate::check::check(&dir.path().join("empty"), &target());
    assert!(!empty.good && empty.lines.iter().any(|l| l.contains("no file of the game was found")));
    assert!(!crate::check::check(&dir.path().join("absent"), &target()).good);
}

#[cfg(windows)]
#[test]
fn a_link_inside_a_mod_is_not_followed() {
    let dir = tempfile::tempdir().unwrap();
    let mods = dir.path().join("mods");
    put(&mods, "one/data/common/a.xml", "x");
    put(dir.path(), "outside/secret.xml", "s");
    // A junction needs no rights; made with the system's own tool.
    let link = mods.join("one").join("data").join("common").join("out");
    let made = std::process::Command::new("cmd").args(["/c", "mklink", "/J"]).arg(&link).arg(dir.path().join("outside")).output();
    if !made.is_ok_and(|o| o.status.success()) {
        return;
    }
    let s = scan(&mods, &target(), &ALL);
    assert_eq!(s.index.data.len(), 1);
    assert!(s.sentences().iter().any(|l| l.contains("is a link to another place")));
    std::fs::remove_dir(&link).unwrap();
}

#[cfg(any(unix, windows))]
#[test]
fn a_linked_manifest_is_not_a_missing_manifest() {
    for root in [PathBuf::from("one"), PathBuf::from("one").join("wrapper")] {
        let dir = tempfile::tempdir().unwrap();
        let outside = dir.path().join("outside");
        std::fs::create_dir(&outside).unwrap();
        let mods = dir.path().join("mods");
        let folder = mods.join(root);
        put(&folder, "data/common/test.xml", "x");
        let link = folder.join("Mod.JSON");
        #[cfg(windows)]
        {
            let made = std::process::Command::new("cmd")
                .current_dir(&folder)
                .args(["/d", "/c", "mklink", "/J", "Mod.JSON"])
                .arg(&outside)
                .output().unwrap();
            assert!(made.status.success(), "{made:?}");
        }
        #[cfg(unix)]
        std::os::unix::fs::symlink(&outside, &link).unwrap();
        let result = scan(&mods, &target(), &ALL);
        assert_eq!(result.mods[0].status, Status::Unreadable);
        assert!(result.index.is_empty());
        assert!(result.sentences().iter().any(|s| s.contains("Mod.JSON is a link")));
        #[cfg(windows)]
        std::fs::remove_dir(&link).unwrap();
        #[cfg(unix)]
        std::fs::remove_file(&link).unwrap();
    }
}

#[test]
fn a_packed_file_is_told_from_a_plain_one_by_its_mark() {
    use crate::layout::packed;
    assert_eq!(packed(b"RSC8\0\0"), Some("a packed resource"));
    assert_eq!(packed(b"9CSR"), Some("a packed resource"));
    assert_eq!(packed(b"9FPR...."), Some("an archive"));
    assert_eq!(packed(b"RPF9"), Some("an archive"));
    assert_eq!(packed(b"<?xml version"), None);
    assert_eq!(packed(b"RS"), None);
}
