//! The translated shaders on disk, for the Preparation settings: what this
//! program's set and the old ones take, and the removal of the old ones. What
//! is old, and the removal itself, are the shader store's
//! (`enginehook_d3d12::pipeline::shader_sets`); this file holds the words.

use std::path::Path;

use anyhow::Result;
use enginehook_contract::refusal::Refusal;
use enginehook_d3d12::pipeline::{self, ShaderSets};
use enginehook_host::layout;

/// What the settings row shows.
#[derive(Clone, Debug, Default)]
pub(super) struct OldShaders {
    /// `None`: not looked yet. The error: why it cannot be told.
    pub sets: Option<Result<ShaderSets, String>>,
    /// The player pressed the button and has to confirm.
    pub confirm: bool,
    pub deleting: bool,
}

pub(super) fn amount(bytes: u64) -> String {
    match bytes {
        0..0x10_0000 => "less than 1 MB".to_owned(),
        0x10_0000..0x4000_0000 => format!("{} MB", bytes >> 20),
        _ => format!("{:.1} GB", bytes as f64 / f64::from(1u32 << 30)),
    }
}

fn why(refusal: Refusal) -> String {
    match refusal.name() {
        "shader-sets-device-unknown" | "cache-no-current-generation" => {
            "This version has not prepared its shaders yet, so it cannot tell which sets are old. Start the game or prepare first".to_owned()
        }
        "cache-in-use" => "The game or a preparation is using the shaders".to_owned(),
        name => format!("The shader sets could not be read or deleted ({name})"),
    }
}

/// Reads the sizes; for a thread that may wait for the disk.
pub(super) fn look(cache: &Path) -> Result<ShaderSets, String> {
    pipeline::shader_sets(&cache.join(layout::CONVERTED)).map_err(why)
}

/// Deletes the old sets and says how much they held, or why nothing went.
/// The lock of a running game or preparation is held meanwhile.
pub(super) fn delete(data: &Path, cache: &Path) -> Result<String, String> {
    let _held = crate::play::check_build().and_then(|()| crate::play::hold(data)).map_err(|e| format!("Nothing was deleted: {e:#}"))?;
    let freed = pipeline::delete_old_shader_sets(&cache.join(layout::CONVERTED)).map_err(|r| match why(r) {
        text if r.name() == "cache-io" => text,
        text => format!("Nothing was deleted: {text}"),
    })?;
    Ok(format!("The files of other versions were deleted: {} freed.", amount(freed)))
}

impl OldShaders {
    pub fn has_old(&self) -> bool {
        matches!(&self.sets, Some(Ok(sets)) if sets.old > 0 || sets.old_list)
    }

    /// The row's text.
    pub fn text(&self) -> String {
        let sets = match &self.sets {
            _ if self.deleting => return "Deleting the old sets".to_owned(),
            None => return "Looking at the cache".to_owned(),
            Some(Err(why)) => return why.clone(),
            Some(Ok(sets)) => sets,
        };
        let old = match (sets.old, sets.old_list) {
            (0, false) => return format!("In use: {}. There are no old sets", amount(sets.current)),
            (0, true) => "the pipeline list".to_owned(),
            (1, _) => "1 set".to_owned(),
            (n, _) => format!("{n} sets"),
        };
        if self.confirm {
            let again = if sets.old == 0 { "collect its pipelines" } else { "translate its shaders" };
            return format!("Delete {old}, {}? An older version of the program would have to {again} again", amount(sets.old_bytes));
        }
        format!("In use: {}. Old: {} in {old} of other versions, kept until you delete them", amount(sets.current), amount(sets.old_bytes))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_row_says_what_is_in_use_and_what_is_old() {
        let mut row = OldShaders::default();
        assert!(!row.has_old() && row.text() == "Looking at the cache");
        row.sets = Some(Ok(ShaderSets { current: 1 << 30, old: 3, old_list: true, old_bytes: 7 << 29 }));
        assert_eq!(row.text(), "In use: 1.0 GB. Old: 3.5 GB in 3 sets of other versions, kept until you delete them");
        row.confirm = true;
        assert!(row.has_old() && row.text().starts_with("Delete 3 sets, 3.5 GB?"));
        row.sets = Some(Ok(ShaderSets { current: 200 << 20, old: 0, old_list: false, old_bytes: 0 }));
        assert!(!row.has_old() && row.text() == "In use: 200 MB. There are no old sets");
        row.sets = Some(Ok(ShaderSets { current: 200 << 20, old: 0, old_list: true, old_bytes: 30 << 20 }));
        assert!(row.has_old() && row.text() == "Delete the pipeline list, 30 MB? An older version of the program would have to collect its pipelines again");
        row.confirm = false;
        assert_eq!(row.text(), "In use: 200 MB. Old: 30 MB in the pipeline list of other versions, kept until you delete them");
        row.sets = Some(look(Path::new(r"C:\no such cache")));
        assert!(!row.has_old() && row.text().contains("cannot tell which sets are old"));
    }

    /// The tests' own build may not touch a cache.
    #[test]
    fn the_program_of_cargo_test_deletes_nothing() {
        let dir = tempfile::tempdir().unwrap();
        let answer = delete(dir.path(), dir.path()).unwrap_err();
        assert!(answer.starts_with("Nothing was deleted: test-build"), "{answer}");
        assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 0);
    }
}
