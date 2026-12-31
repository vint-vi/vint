//! What is written about the mods of a start: the lines of the log (fixed
//! English words, one line a mod) and `report.json` in the form of the
//! standard's status report, for launchers and bug reports.

use std::path::Path;

use crate::json::{self, Value};
use crate::manifest::{Origin, Target};
use crate::{Layer, OWN_DIR, Scan, Status};

pub const FILE: &str = "report.json";
pub const SCHEMA: &str = "openrage-loader-report/1";

/// The log's lines: mods in use in their order, then each mod left out with
/// its status, then each shared file.
pub fn log_lines(scan: &Scan) -> Vec<String> {
    let mut lines = Vec::new();
    lines.push(format!("mods: {} in use of {} found{}", scan.order.len(), scan.mods.len(), if scan.held { " (held off after a game that did not end in order)" } else { "" }));
    for (rank, m) in scan.active().enumerate() {
        lines.push(format!(
            "mods: use {} id=\"{}\" version=\"{}\" folder=\"{}\" data={} files={} stream={} bytes={}",
            rank + 1,
            m.manifest.id,
            m.manifest.version,
            m.folder,
            m.count(Layer::Data),
            m.count(Layer::Files),
            m.count(Layer::Stream),
            m.bytes()
        ));
    }
    for m in scan.mods.iter().filter(|m| m.status != Status::Active) {
        lines.push(format!("mods: skip id=\"{}\" folder=\"{}\" status={}", m.manifest.id, m.folder, m.status.name()));
    }
    for c in &scan.conflicts {
        let losers = c.losers.iter().map(|&i| scan.mods[i].manifest.id.as_str()).collect::<Vec<_>>().join(",");
        lines.push(format!("mods: shared {}/{} winner=\"{}\" over=\"{}\"", c.layer.name(), c.key, scan.mods[c.winner].manifest.id, losers));
    }
    lines
}

fn text(s: &str) -> Value {
    Value::String(s.to_owned())
}

fn number(n: usize) -> Value {
    Value::Number(n as f64)
}

/// The report as JSON text. `seams` are the hooks installed for this start,
/// by name.
pub fn json_text(scan: &Scan, target: &Target, seams: &[&str]) -> String {
    let counts = |data: usize, stream: usize, files: usize| Value::Object(vec![("data".into(), number(data)), ("stream".into(), number(stream)), ("files".into(), number(files)), ("archive_patches".into(), number(0))]);
    let mods = scan
        .mods
        .iter()
        .enumerate()
        .map(|(i, m)| {
            Value::Object(vec![
                ("id".into(), text(&m.manifest.id)),
                ("name".into(), text(&m.shown())),
                ("version".into(), text(&m.manifest.version)),
                ("folder".into(), text(&m.folder)),
                ("status".into(), text(m.status.name())),
                // VINT, 2026-12-31. Enumeration is by folder, not resolved load order.
                ("rank".into(), number(scan.order.iter().position(|&n| n == i).map_or(0, |r| r + 1))),
                ("switchable".into(), Value::Bool(m.status.can_switch() && m.count(Layer::Data) > 0)),
                ("enabled".into(), Value::Bool(!matches!(m.status, Status::Off | Status::Parked))),
                ("manifest_origin".into(), text(if m.manifest.origin == Origin::ModJson { "mod_json_v1" } else { "implicit_folder" })),
                ("counts".into(), counts(m.count(Layer::Data), m.count(Layer::Stream), m.count(Layer::Files))),
                ("notes".into(), Value::Array(m.said.iter().map(|s| text(&s.sentence())).collect())),
            ])
        })
        .collect();
    let conflicts = scan
        .conflicts
        .iter()
        .map(|c| {
            Value::Object(vec![
                ("virtual".into(), text(&format!("{}/{}", c.layer.name(), c.key))),
                ("winner".into(), text(&scan.mods[c.winner].manifest.id)),
                ("overridden".into(), Value::Array(c.losers.iter().map(|&i| text(&scan.mods[i].manifest.id)).collect())),
            ])
        })
        .collect();
    let root = Value::Object(vec![
        ("schema".into(), text(SCHEMA)),
        ("loader".into(), text("enginehook")),
        ("loader_version".into(), text(&target.program)),
        ("target".into(), Value::Object(vec![("title".into(), text(&target.title)), ("platform".into(), text(&target.platform)), ("build".into(), text(&target.build))])),
        ("used_load_order_file".into(), Value::Bool(scan.used_load_order_file)),
        ("held_off".into(), Value::Bool(scan.held)),
        ("totals".into(), counts(scan.index.data.len(), scan.index.stream.len(), scan.index.files.len())),
        ("hooks".into(), Value::Array(seams.iter().map(|s| Value::Object(vec![("name".into(), text(s)), ("active".into(), Value::Bool(true))])).collect())),
        ("mods".into(), Value::Array(mods)),
        ("conflicts".into(), Value::Array(conflicts)),
        ("diagnostics".into(), Value::Array(scan.notes.iter().map(|s| text(&s.sentence())).collect())),
    ]);
    json::write(&root)
}

/// Writes the report into the mods folder's own folder, whole, then into place.
pub fn write(mods_dir: &Path, scan: &Scan, target: &Target, seams: &[&str]) -> std::io::Result<()> {
    let dir = mods_dir.join(OWN_DIR);
    std::fs::create_dir_all(&dir)?;
    enginehook_contract::durable::save(&dir.join(FILE), enginehook_contract::privacy::scrub(&json_text(scan, target, seams)).as_bytes())
}
