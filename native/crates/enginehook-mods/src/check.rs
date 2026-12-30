//! `enginehook --check-mod <folder or zip>`: what an author is told about a
//! mod before giving it out, in plain words. Reads only.

use std::path::Path;

use crate::manifest::{Origin, Target};
use crate::texts::{self, Said};
use crate::{Layer, Status};

#[derive(Clone, Debug)]
pub struct Checked {
    /// Whether the mod would be used as it is.
    pub good: bool,
    pub lines: Vec<String>,
}

/// Checks the one mod at `path` as if it lay alone in a mods folder, with
/// every layer counted as served: the check is about the mod, not about what
/// this version of the program can replace.
pub fn check(path: &Path, target: &Target) -> Checked {
    let mut lines = Vec::new();
    let name = path.file_name().and_then(|n| n.to_str()).unwrap_or("");
    let is_zip = path.is_file() && name.to_ascii_lowercase().ends_with(".zip");
    if name.is_empty() || !(path.is_dir() || is_zip) {
        lines.push(Said::new(texts::CHECK_NOT_FOUND).with("path", path.display().to_string()).sentence());
        return Checked { good: false, lines };
    }
    // A zip is checked from its list of files; it is not unpacked.
    let mods_dir = path.parent().unwrap_or(Path::new("."));
    let mut m = crate::read_mod(mods_dir, name, path, is_zip, false);
    m.parked = false;
    let mut mods = vec![m];
    let mut notes = Vec::new();
    let chosen = crate::order::resolve(&mut mods, &crate::LoadOrder::default(), target, &mut notes);
    let m = &mods[0];
    let shown = m.shown();
    if m.status != Status::Unreadable {
        lines.push(Said::new(texts::CHECK_LAYOUT).with("layout", m.shape.words()).sentence());
        if m.manifest.origin == Origin::Folder {
            lines.push(Said::new(texts::CHECK_NO_MANIFEST).with("mod", shown.clone()).sentence());
        } else if m.manifest.targets.is_empty() && m.manifest.code_entry.is_none() {
            lines.push(Said::new(texts::CHECK_NO_TARGET).sentence());
        }
    }
    lines.extend(m.said.iter().map(Said::sentence));
    lines.extend(notes.iter().map(Said::sentence));
    let good = !chosen.is_empty();
    lines.push(if good {
        Said::new(texts::CHECK_GOOD)
            .with("mod", shown)
            .with("data", m.count(Layer::Data).to_string())
            .with("files", m.count(Layer::Files).to_string())
            .with("stream", m.count(Layer::Stream).to_string())
            .sentence()
    } else {
        Said::new(texts::CHECK_BAD).with("mod", shown).sentence()
    });
    Checked { good, lines }
}
