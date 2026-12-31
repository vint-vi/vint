//! VINT, 2026-12-31. The desktop launcher never parses manifests, unpacks
//! archives, edits load_order.json or infers activation from filenames.

use std::os::windows::fs::MetadataExt;
use std::path::Path;

use anyhow::{Context, Result, ensure};
use enginehook_mods::{Layer, LoadOrder, Mode, Scan, Target, held, report};

#[derive(clap::Args)]
pub(crate) struct Options {
    #[arg(value_enum, default_value = "list")]
    action: Action,
    /// A normalized ID from the report. Never a path.
    id: Option<String>,
}

#[derive(Clone, Copy, PartialEq, Eq, clap::ValueEnum)]
enum Action {
    List,
    Enable,
    Disable,
    Earlier,
    Later,
    Resume,
}

pub(crate) fn run(options: &Options) -> Result<()> {
    let config = enginehook_host::Config::load()?;
    enginehook_host::data_folder::check_place(&config)?;
    // Otherwise the running game's marker would look like a crash.
    let _lock = crate::play::hold(&config.data_dir)?;
    let dir = config.data_dir.join(enginehook_mods::DIR);
    let text = apply(&dir, options.action, options.id.as_deref())?;
    ensure!(text.len() <= 2 << 20, "The Direct mods report exceeds 2 MiB");
    println!("{text}");
    Ok(())
}

pub(super) fn check_folder(dir: &Path) -> Result<LoadOrder> {
    let own = dir.join(enginehook_mods::OWN_DIR);
    for path in [
        dir.to_owned(),
        dir.join(enginehook_mods::order::FILE),
        own.clone(),
        own.join("unpacked"),
        own.join("starting"),
        own.join("held-off"),
        own.join(report::FILE),
    ] {
        match path.symlink_metadata() {
            Ok(meta) => {
                ensure!(meta.file_attributes() & 0x400 == 0, "Direct mods require ordinary folders and files without links or junctions");
                if path.file_name() == Some(std::ffi::OsStr::new(enginehook_mods::order::FILE)) {
                    ensure!(meta.len() <= enginehook_mods::json::MAX_BYTES as u64, "The Direct mods load order is too large");
                }
            }
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(e) => return Err(e.into()),
        }
    }
    // A broken list cannot silently turn disabled data mods back on.
    Ok(LoadOrder::read(dir)
        .map_err(|e| anyhow::anyhow!("Check load_order.json at line {}: {}", e.line, e.what))?
        .unwrap_or_default())
}

fn apply(dir: &Path, action: Action, id: Option<&str>) -> Result<String> {
    let order = check_folder(dir)?;
    let target = Target::this_program();
    let preview = || enginehook_mods::scan(dir, &target, &Mode { unpack: false, no_mods: false, served: super::SERVED });
    // Only settle an interrupted run under the game lock. No preview can
    // otherwise clear the hold or create a first-run marker.
    let held = held::settle(dir)?;
    match action {
        Action::List => ensure!(id.is_none(), "List takes no mod ID"),
        Action::Resume => {
            ensure!(id.is_none() && held, "Refresh the Direct mods list");
            held::release(dir)?;
        }
        _ => {
            ensure!(!held, "Review the interrupted start and resume Direct mods first");
            edit(dir, &preview(), order, action, id.context("A mod ID is required")?)?;
        }
    }
    Ok(report::json_text(&preview(), &target, &[]))
}

fn edit(dir: &Path, scan: &Scan, mut order: LoadOrder, action: Action, id: &str) -> Result<()> {
    let item = scan.mods.iter().find(|m| m.manifest.id == id && m.status.can_switch() && m.count(Layer::Data) > 0)
        .context("This data mod is no longer available. Refresh the list.")?;
    let ids: Vec<_> = scan.active().map(|m| m.manifest.id.clone()).collect();
    order = order.with_all(&ids);
    match action {
        Action::Enable | Action::Disable => order.set_enabled(id, action == Action::Enable),
        Action::Earlier | Action::Later => {
            // The persisted order can also contain disabled or absent IDs.
            // Swap the two visible neighbours, preserving those other entries.
            let at = ids.iter().position(|entry| entry == &item.manifest.id).context("Only active data mods can move")?;
            let next = at.checked_add_signed(if action == Action::Earlier { -1 } else { 1 })
                .and_then(|i| ids.get(i)).context("Already at the end of the list")?;
            let a = order.rank(id).context("Missing mod ID")?;
            let b = order.rank(next).context("Missing neighbouring ID")?;
            order.entries.swap(a, b);
        }
        _ => anyhow::bail!("Expected a mod edit"),
    }
    ensure!(order.text().len() <= enginehook_mods::json::MAX_BYTES, "The load order is too large");
    order.write(dir)?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use clap::Parser;
    use enginehook_mods::json::{Value, parse};

    #[test]
    fn data_files_are_an_explicit_play_only_selection() {
        let play = crate::Cli::try_parse_from(["vint-native", "play", "--progress-json"]).unwrap();
        assert!(matches!(play.command, crate::Command::Play(options) if !options.vint_data_mods));
        assert!(crate::Cli::try_parse_from(["vint-native", "play", "--vint-data-mods"]).is_ok());
        assert!(crate::Cli::try_parse_from(["vint-native", "play", "--vint-data-mods", "--no-mods"]).is_err());
        assert!(crate::Cli::try_parse_from(["vint-native", "play", "--vint-data-mods", "--vint-vise", "menu"]).is_err());
        assert!(crate::Cli::try_parse_from(["vint-native", "benchmark", "--vint-data-mods"]).is_err());
        assert!(crate::Cli::try_parse_from(["vint-native", "direct-mods", "enable", "rain"]).is_ok());
    }

    #[test]
    fn desktop_actions_use_the_runners_order_conflicts_and_crash_hold() {
        let root = tempfile::tempdir().unwrap();
        let dir = root.path().join("mods");
        let report = |action, id| parse(&apply(&dir, action, id).unwrap()).unwrap();
        let empty = report(Action::List, None);
        assert_eq!(empty.get("mods"), Some(&Value::Array(vec![])));
        assert_eq!(empty.get("hooks"), Some(&Value::Array(vec![])));
        assert!(!dir.exists());
        for p in ["a/data/common/rain.xml", "b/data/common/rain.xml", "c/stream/other.zft", "tool.dll"] {
            let path = dir.join(p);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, "test").unwrap();
        }
        let winner = |r: Value| r.get("conflicts").unwrap().as_array().unwrap()[0].get("winner").unwrap().clone();
        assert_eq!(winner(report(Action::List, None)), Value::String("b".into()));
        let moved = report(Action::Later, Some("a"));
        let mods = moved.get("mods").unwrap().as_array().unwrap();
        assert_eq!(mods[0].get("rank"), Some(&Value::Number(2.0)));
        assert_eq!(mods[2].get("switchable"), Some(&Value::Bool(false)));
        assert_eq!(winner(moved), Value::String("a".into()));
        assert!(apply(&dir, Action::Enable, Some("c")).is_err());
        assert!(apply(&dir, Action::Enable, Some("../tool.dll")).is_err());
        assert_eq!(report(Action::Disable, Some("a")).get("conflicts"), Some(&Value::Array(vec![])));
        assert_eq!(winner(report(Action::Enable, Some("a"))), Value::String("a".into()));
        held::starting(&dir, &["a".into()]).unwrap();
        assert_eq!(report(Action::List, None).get("held_off"), Some(&Value::Bool(true)));
        assert!(apply(&dir, Action::Enable, Some("a")).is_err());
        assert_eq!(report(Action::Resume, None).get("held_off"), Some(&Value::Bool(false)));
        let order = dir.join(enginehook_mods::order::FILE);
        for broken in ["{", "{}", r#"{"order":[{"id":"a","enabled":"no"}]}"#] {
            std::fs::write(&order, broken).unwrap();
            assert!(check_folder(&dir).is_err());
            assert!(apply(&dir, Action::Disable, Some("a")).is_err());
            assert_eq!(std::fs::read_to_string(&order).unwrap(), broken);
        }
        assert_eq!(std::fs::read_to_string(dir.join("tool.dll")).unwrap(), "test");
    }
}
