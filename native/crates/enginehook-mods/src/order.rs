//! Which mods are used and in which order: `load_order.json` and the eight
//! steps of the `openrage-mod/1` standard, so that every loader that follows
//! it gives the same answer for the same folder.

use std::collections::{BTreeSet, HashMap, HashSet};
use std::path::Path;

use crate::json::{self, Value};
use crate::manifest::{Target, version_triple};
use crate::texts::{self, Said};
use crate::{Mod, Status};

pub const FILE: &str = "load_order.json";
pub const SCHEMA: &str = "openrage-load-order/1";

/// One line of the player's list.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Entry {
    pub id: String,
    /// `Some` when the file says it in so many words.
    pub enabled: Option<bool>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct LoadOrder {
    pub entries: Vec<Entry>,
}

impl LoadOrder {
    pub fn parse(text: &str) -> Result<Self, json::Fault> {
        let root = json::parse(text)?;
        let invalid = || json::Fault { line: 1, what: "expected an openrage-load-order/1 order list" };
        if root.get("schema").is_some_and(|v| v.as_str() != Some(SCHEMA)) {
            return Err(invalid());
        }
        let mut entries: Vec<Entry> = Vec::new();
        for item in root.get("order").and_then(Value::as_array).ok_or_else(invalid)? {
            let entry = match item {
                Value::String(id) => Entry { id: crate::manifest::normalize_id(id), enabled: None },
                Value::Object(_) => match item.get("id").and_then(Value::as_str) {
                    Some(id) => Entry { id: crate::manifest::normalize_id(id), enabled: item.get("enabled").map(|v| v.as_bool().ok_or_else(invalid)).transpose()? },
                    None => return Err(invalid()),
                },
                _ => return Err(invalid()),
            };
            if !entries.iter().any(|e| e.id == entry.id) {
                entries.push(entry);
            }
        }
        Ok(Self { entries })
    }

    pub fn text(&self) -> String {
        let order = self
            .entries
            .iter()
            .map(|e| match e.enabled {
                None => Value::String(e.id.clone()),
                Some(on) => Value::Object(vec![("id".into(), Value::String(e.id.clone())), ("enabled".into(), Value::Bool(on))]),
            })
            .collect();
        json::write(&Value::Object(vec![("schema".into(), Value::String(SCHEMA.into())), ("order".into(), Value::Array(order))]))
    }

    pub fn rank(&self, id: &str) -> Option<usize> {
        self.entries.iter().position(|e| e.id == id)
    }

    pub fn enabled(&self, id: &str) -> Option<bool> {
        self.entries.iter().find(|e| e.id == id).and_then(|e| e.enabled)
    }

    /// Reads the file of `mods_dir`; none is an empty list.
    pub fn read(mods_dir: &Path) -> Result<Option<Self>, json::Fault> {
        match std::fs::read_to_string(mods_dir.join(FILE)) {
            Ok(text) => Self::parse(&text).map(Some),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
            Err(_) => Err(json::Fault { line: 1, what: "the file cannot be opened" }),
        }
    }

    /// Writes the file whole: the old one or the new one, never half.
    pub fn write(&self, mods_dir: &Path) -> std::io::Result<()> {
        std::fs::create_dir_all(mods_dir)?;
        enginehook_contract::durable::save(&mods_dir.join(FILE), self.text())
    }

    /// Makes the list hold every id of `ids` (the order in use), so that a
    /// switch or a move has a line to change.
    pub fn with_all(mut self, ids: &[String]) -> Self {
        for id in ids {
            if self.rank(id).is_none() {
                self.entries.push(Entry { id: id.clone(), enabled: None });
            }
        }
        self
    }

    pub fn set_enabled(&mut self, id: &str, on: bool) {
        match self.entries.iter_mut().find(|e| e.id == id) {
            Some(e) => e.enabled = Some(on),
            None => self.entries.push(Entry { id: id.to_owned(), enabled: Some(on) }),
        }
    }

    /// Moves `id` one place earlier (`-1`) or later (`1`); a later mod wins.
    pub fn shift(&mut self, id: &str, by: i32) -> bool {
        let Some(at) = self.rank(id) else { return false };
        let to = at as i64 + i64::from(by.signum());
        if to < 0 || to as usize >= self.entries.len() {
            return false;
        }
        self.entries.swap(at, to as usize);
        true
    }
}

/// Steps 2 to 7: fills `status` and `said` of each mod and returns the
/// indexes of the mods in use, first to last (the last wins a shared file).
/// `mods` must be sorted by folder name (step 1).
pub fn resolve(mods: &mut [Mod], order: &LoadOrder, target: &Target, notes: &mut Vec<Said>) -> Vec<usize> {
    let lower = |m: &Mod| m.folder.to_ascii_lowercase();

    // 2. One id, one mod: the first folder keeps it.
    let mut seen: HashMap<String, usize> = HashMap::new();
    for i in 0..mods.len() {
        if mods[i].status != Status::Candidate {
            continue;
        }
        match seen.get(&mods[i].manifest.id) {
            Some(&first) => {
                let other = mods[first].folder.clone();
                let said = Said::new(texts::SAME_ID).with("mod", mods[i].shown()).with("other", other).with("id", mods[i].manifest.id.clone());
                mods[i].leave_out(Status::DuplicateId, said);
            }
            None => {
                seen.insert(mods[i].manifest.id.clone(), i);
            }
        }
    }

    // 3. Switches, then what the mod is made for.
    let program = version_triple(&target.program).unwrap_or([0; 3]);
    for m in mods.iter_mut().filter(|m| m.status == Status::Candidate) {
        let chosen = order.enabled(&m.manifest.id);
        if chosen == Some(false) {
            m.status = Status::Off;
        } else if m.parked && chosen != Some(true) {
            m.status = Status::Parked;
        } else if !m.manifest.enabled && chosen != Some(true) {
            m.status = Status::Off;
        } else if !m.manifest.targets.is_empty() && !m.manifest.targets.iter().any(|t| t.matches(target)) {
            let made_for = m.manifest.targets.iter().map(|t| t.words()).collect::<Vec<_>>().join(" / ");
            let said = Said::new(texts::OTHER_GAME).with("mod", m.shown()).with("made_for", made_for).with("this", target.words());
            m.leave_out(Status::OtherTarget, said);
        } else if let Some(needs) = m.manifest.min_program.clone().filter(|v| version_triple(v).is_some_and(|v| v > program)) {
            let said = Said::new(texts::NEEDS_NEWER).with("mod", m.shown()).with("needs", needs).with("this", target.program.clone());
            m.leave_out(Status::NeedsNewerProgram, said);
        }
    }

    // 4. The base order: the player's list, then folder names.
    let mut base: Vec<usize> = (0..mods.len()).filter(|&i| mods[i].status == Status::Candidate).collect();
    base.sort_by_key(|&i| (order.rank(&mods[i].manifest.id).unwrap_or(usize::MAX), lower(&mods[i]), mods[i].folder.clone()));
    let rank: HashMap<usize, usize> = base.iter().enumerate().map(|(r, &i)| (i, r)).collect();

    loop {
        // 5. A mod whose needed mod is not in use is not used, and so on.
        loop {
            let active: HashSet<&str> = mods.iter().filter(|m| m.status == Status::Candidate).map(|m| m.manifest.id.as_str()).collect();
            let missing = mods
                .iter()
                .enumerate()
                .filter(|(_, m)| m.status == Status::Candidate)
                .find_map(|(i, m)| m.manifest.requires.iter().find(|r| !active.contains(r.as_str())).map(|r| (i, r.clone())));
            let Some((i, other)) = missing else { break };
            let said = Said::new(texts::NEEDS_MOD).with("mod", mods[i].shown()).with("other", other);
            mods[i].leave_out(Status::MissingDependency, said);
        }

        // 6. Wishes about the order, ties by the base order.
        let active: Vec<usize> = base.iter().copied().filter(|&i| mods[i].status == Status::Candidate).collect();
        let by_id: HashMap<&str, usize> = active.iter().map(|&i| (mods[i].manifest.id.as_str(), i)).collect();
        let mut after: HashMap<usize, BTreeSet<usize>> = HashMap::new();
        let mut waits: HashMap<usize, usize> = active.iter().map(|&i| (i, 0)).collect();
        let mut edge = |from: usize, to: usize, after: &mut HashMap<usize, BTreeSet<usize>>| {
            if from != to && after.entry(from).or_default().insert(to) {
                *waits.entry(to).or_default() += 1;
            }
        };
        for &i in &active {
            for earlier in mods[i].manifest.requires.iter().chain(&mods[i].manifest.load_after) {
                if let Some(&e) = by_id.get(earlier.as_str()) {
                    edge(e, i, &mut after);
                }
            }
            for later in &mods[i].manifest.load_before {
                if let Some(&l) = by_id.get(later.as_str()) {
                    edge(i, l, &mut after);
                }
            }
        }
        let mut ready: BTreeSet<(usize, usize)> = active.iter().filter(|i| waits[*i] == 0).map(|&i| (rank[&i], i)).collect();
        let mut sorted: Vec<usize> = Vec::with_capacity(active.len());
        while let Some((r, i)) = ready.iter().next().copied() {
            ready.remove(&(r, i));
            sorted.push(i);
            for &next in after.get(&i).into_iter().flatten() {
                let left = waits.get_mut(&next).expect("every active mod has a count");
                *left -= 1;
                if *left == 0 {
                    ready.insert((rank[&next], next));
                }
            }
        }
        if sorted.len() < active.len() {
            let stuck: Vec<usize> = active.iter().copied().filter(|i| !sorted.contains(i)).collect();
            let names = stuck.iter().map(|&i| format!("\"{}\"", mods[i].shown())).collect::<Vec<_>>().join(", ");
            let said = Said::new(texts::ORDER_CYCLE).with("mods", names);
            if !notes.contains(&said) {
                notes.push(said);
            }
            sorted.extend(stuck);
        }

        // 7. Declared conflicts: the later one is left out; then step 5 again.
        let mut accepted: Vec<usize> = Vec::new();
        let mut dropped = false;
        for &i in &sorted {
            let clash = accepted.iter().copied().find(|&a| mods[i].manifest.conflicts.contains(&mods[a].manifest.id) || mods[a].manifest.conflicts.contains(&mods[i].manifest.id));
            match clash {
                Some(a) => {
                    let said = Said::new(texts::CONFLICTS_WITH).with("mod", mods[i].shown()).with("other", mods[a].shown());
                    mods[i].leave_out(Status::DeclaredConflict, said);
                    dropped = true;
                }
                None => accepted.push(i),
            }
        }
        if !dropped {
            return accepted;
        }
    }
}
