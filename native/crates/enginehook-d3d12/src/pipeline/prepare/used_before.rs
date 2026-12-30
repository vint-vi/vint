//! The variants that earlier builds saw a draw ask for, taken over once under the
//! names this one uses.
//!
//! Those builds named a variant by its record's id on their host. The id is made of
//! stage keys, and these change with what the translator is told of the card: when
//! the builds began to ask how the card samples a point, every name became another
//! one, and all that had been drawn counted as never asked for. The walk left it
//! out, and the driver compiled it in play. A recipe's key in the list
//! ([`list::List::keys`]) says nothing of the host.
//!
//! The names are in `used.log` and, of still earlier builds, in a file of their
//! own ([`OLD`]). Each is looked for among the ids of the listed variants, as they
//! are here and as they were before that change; one of an older translator is not
//! found and stays without a use. The mark [`TAKEN`] is written last: one stopped in
//! the middle is done again.

use std::collections::HashSet;
use std::io;
use std::path::Path;
use std::time::{Duration, Instant};

use enginehook_cache::pipeline_logs::{Opened, Used, Writer};
use enginehook_cache::{Sealed, read_sealed};
use enginehook_core::pipelines::Form;

use super::precreate::LIST_KIND;
use super::precreate::list::{self, Id, List, Record};
use super::super::{stage::{stage_key, stage_store}, variant::variants};

/// The mark of a finished takeover.
pub(in crate::pipeline) const TAKEN: &str = "uses-by-recipe";
/// The file of earlier versions, beside their list, and the tag of its layout.
const OLD: &str = "variants-used-recipes";
const OLD_TAG: u64 = 1;
/// The takeover waits this long for the disk.
const LONG: Duration = Duration::from_secs(60);

type Keys = HashSet<u128, foldhash::fast::RandomState>;

/// The names in the old file under `root`; none without one.
fn old_file(root: &Path) -> Vec<u128> {
    match read_sealed(&root.join(LIST_KIND).join(OLD), OLD_TAG) {
        Ok(Sealed::Payload(bytes)) => bytes.as_chunks::<16>().0.iter().map(|id| u128::from_le_bytes(*id)).collect(),
        Ok(Sealed::Missing | Sealed::Stale | Sealed::Corrupt) => Vec::new(),
        Err(refusal) => {
            tracing::warn!(refusal = refusal.name(), "pipeline: file of the used variants not read");
            Vec::new()
        }
    }
}

/// The id `record` of this host had before the stage keys said how the card samples
/// a point; `None` where they do not say it.
fn earlier(record: &Record) -> Option<u128> {
    let before = list::rekey(record, |key| stage_key::source_of(key).and_then(|source| stage_key::before_points_cut(&source)))?;
    match before.id() {
        Id::Pso(id) => Some(id),
        Id::Root(_) => None,
    }
}

/// Writes the uses that earlier builds left under `root` into the logs just
/// `opened`, once, by the keys of `list`. Answers the recipes no walk of these
/// builds took for used: their names had been lost.
pub(in crate::pipeline) fn take_over(root: &Path, writer: &Writer, opened: &mut Opened, list: &List) -> Keys {
    if opened.recipes.marked(TAKEN) {
        return Keys::default();
    }
    let mut names = variants::recipes_used(&opened.used);
    names.extend(old_file(root));
    let (mut found, mut lost) = (0, Keys::default());
    let mut keep = |record: &Record, id: u128, key: u128| {
        let form = record.form();
        if form == Form::Base {
            return;
        }
        if names.contains(&id) {
            found += 1;
        } else if earlier(record).is_some_and(|id| names.contains(&id)) {
            lost.insert(key);
        } else {
            return;
        }
        writer.used(key, form as u8);
    };
    if !names.is_empty() {
        for ((record, id), key) in list.records.iter().zip(&list.ids).zip(&list.keys) {
            if let Id::Pso(id) = id {
                keep(record, *id, *key);
            }
        }
    }
    let ended = || -> io::Result<Used> {
        let named = |refusal: enginehook_contract::refusal::Refusal| io::Error::other(refusal.name());
        writer.flush_until(Instant::now() + LONG).map_err(named)?;
        let used = Used::read(&stage_store::folder(root))?;
        writer.mark(TAKEN);
        writer.flush_until(Instant::now() + LONG).map_err(named)?;
        Ok(used)
    };
    match ended() {
        Ok(used) => {
            tracing::info!(names = names.len(), found, lost = lost.len(), "pipeline: the variants earlier builds drew with are taken over by recipe");
            opened.used = used;
        }
        Err(error) => tracing::warn!(%error, "pipeline: the variants earlier builds drew with were not taken over; the next start does it again"),
    }
    lost
}

#[cfg(test)]
#[path = "tests/used_before.rs"]
mod tests;
