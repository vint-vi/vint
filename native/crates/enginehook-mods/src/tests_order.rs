use std::path::Path;

use crate::layout::Layer;
use crate::manifest::Target;
use crate::order::LoadOrder;
use crate::{Mode, Status, scan};

fn target() -> Target {
    Target { title: "gta6".into(), platform: "xbox-series".into(), build: "1.0.2.1".into(), program: "3.0.0".into() }
}

const ALL: Mode<'static> = Mode { unpack: false, no_mods: false, served: &Layer::ALL };

fn a_mod(mods: &Path, folder: &str, fields: &str) {
    let dir = mods.join(folder).join("data").join("common");
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("shared.xml"), folder).unwrap();
    std::fs::write(mods.join(folder).join("mod.json"), format!("{{ \"schema\": \"openrage-mod/1\" {fields} }}")).unwrap();
}

fn ids(mods: &Path) -> Vec<String> {
    scan(mods, &target(), &ALL).active().map(|m| m.manifest.id.clone()).collect()
}

#[test]
fn folder_names_then_the_players_list_then_the_mods_wishes() {
    let dir = tempfile::tempdir().unwrap();
    let mods = dir.path().join("mods");
    a_mod(&mods, "Bravo", "");
    a_mod(&mods, "alpha", "");
    a_mod(&mods, "charlie", "");
    assert_eq!(ids(&mods), ["alpha", "bravo", "charlie"]);
    std::fs::write(mods.join("load_order.json"), r#"{ "schema": "openrage-load-order/1", "order": ["charlie", { "id": "alpha", "enabled": false }] }"#).unwrap();
    assert_eq!(ids(&mods), ["charlie", "bravo"]);
    // A mod's own wish moves it within the list.
    a_mod(&mods, "charlie", ", \"load_after\": [\"bravo\"]");
    assert_eq!(ids(&mods), ["bravo", "charlie"]);
    a_mod(&mods, "bravo", ", \"load_before\": [\"alpha\"], \"load_after\": [\"charlie\"]");
    let s = scan(&mods, &target(), &ALL);
    assert!(s.notes.iter().any(|n| n.text.name == "mods.order.cycle"), "bravo and charlie wait for each other");
    assert_eq!(s.order.len(), 2);
    // The last of the order wins the shared file.
    let winner = s.index.data_for("common:/shared.xml").unwrap().owner;
    assert_eq!(winner, *s.order.last().unwrap());
}

#[test]
fn needs_conflicts_and_twins() {
    let dir = tempfile::tempdir().unwrap();
    let mods = dir.path().join("mods");
    a_mod(&mods, "a-base", "");
    a_mod(&mods, "b-rival", ", \"conflicts\": [\"a-base\"]");
    a_mod(&mods, "c-addon", ", \"requires\": [\"b-rival\"]");
    a_mod(&mods, "d-twin", ", \"id\": \"a-base\"");
    a_mod(&mods, "e-early", ", \"requires\": [\"z-late\"]");
    a_mod(&mods, "z-late", "");
    let s = scan(&mods, &target(), &ALL);
    let status = |folder: &str| s.mods.iter().find(|m| m.folder == folder).unwrap().status;
    assert_eq!(status("b-rival"), Status::DeclaredConflict);
    assert_eq!(status("c-addon"), Status::MissingDependency, "its needed mod was left out");
    assert_eq!(status("d-twin"), Status::DuplicateId);
    let order: Vec<&str> = s.active().map(|m| m.folder.as_str()).collect();
    assert_eq!(order, ["a-base", "z-late", "e-early"], "a needed mod comes first");
    let said = s.sentences().join("\n");
    assert!(said.contains("\"c-addon\" is not used: it needs the mod \"b-rival\""));
    assert!(said.contains("\"b-rival\" is not used: it says it cannot run together with \"a-base\""));
}

#[test]
fn the_players_switches_and_moves_are_kept_in_the_standards_file() {
    let dir = tempfile::tempdir().unwrap();
    let mods = dir.path().join("mods");
    a_mod(&mods, "one", "");
    a_mod(&mods, "two", ", \"enabled\": false");
    a_mod(&mods, "three.disabled", "");
    assert_eq!(ids(&mods), ["one"]);
    crate::set_enabled(&mods, "two", true).unwrap();
    crate::set_enabled(&mods, "three", true).unwrap();
    crate::set_enabled(&mods, "one", false).unwrap();
    assert_eq!(ids(&mods), ["two", "three"]);
    assert!(crate::shift(&mods, &ids(&mods), "three", -1).unwrap());
    assert_eq!(ids(&mods), ["three", "two"]);
    assert!(!crate::shift(&mods, &ids(&mods), "three", -1).unwrap(), "already first");
    let file = LoadOrder::read(&mods).unwrap().unwrap();
    assert_eq!(LoadOrder::parse(&file.text()).unwrap(), file);
    // A file that cannot be read is said, and folder names decide.
    std::fs::write(mods.join("load_order.json"), "{").unwrap();
    let s = scan(&mods, &target(), &ALL);
    assert_eq!(s.notes[0].text.name, "mods.order.not-read");
    assert_eq!(s.order.len(), 1);
}
