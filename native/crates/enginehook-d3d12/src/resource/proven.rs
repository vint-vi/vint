//! The proof of streamed content, read from its own producers: a load by its
//! DirectStorage queue, an upload by the clock of its route. A batch's proof is
//! the sum of many ([`Proof::and`] keeps the newest value of each only), so the
//! uploads are asked for on the clocks that stand below a held record not run
//! yet ([`Uploader::completed`]), never on the raw fences.

use enginehook_contract::plan::LoadLane;
use enginehook_contract::proof::{DIRECT_ROUTE, Proof};
use enginehook_contract::refusal::Refusal;

use super::backend::STORAGE_NOT_INSTALLED;
use super::upload::{Engine, Uploader};
use crate::storage::GpuStorage;

/// The producers a [`Proof`] names: the uploader and the DirectStorage
/// queues (`D3d12Backend::proofs`).
#[derive(Clone, Copy)]
pub struct ProofReader<'a> {
    pub(crate) uploader: &'a Uploader,
    pub(crate) storage: Option<&'a GpuStorage>,
}

impl ProofReader<'_> {
    fn storage(&self) -> Result<&GpuStorage, Refusal> {
        self.storage.ok_or(STORAGE_NOT_INSTALLED)
    }

    /// Sends the producers of `proof` on their way: the open DirectStorage
    /// batches, and the open uploads when its copies are not submitted yet (one
    /// held behind a load leaves with whoever asks once that landed). Nothing
    /// open: no queue call.
    pub fn start(&self, proof: &Proof) -> Result<(), Refusal> {
        if let Some(storage) = self.storage {
            storage.flush();
        }
        if proof.copy.max(proof.direct) > self.uploader.signalled() {
            self.uploader.submit_open()?;
        }
        Ok(())
    }

    /// Whether every producer of `proof` finished its part: each named
    /// DirectStorage queue proved its load, the upload routes ran their records.
    /// Work nobody submitted yet is submitted (a poller would wait forever).
    /// A failed load is its queue's stop.
    pub fn reached(&self, proof: &Proof) -> Result<bool, Refusal> {
        for lane in LoadLane::ALL {
            let value = proof.loads[lane.index()];
            if value != 0 && self.storage()?.proven(lane) < value {
                return Ok(false);
            }
        }
        if self.uploaded(proof) {
            return Ok(true);
        }
        // Nothing to send: a few loads.
        self.uploader.submit_open()?;
        Ok(self.uploaded(proof))
    }

    /// Whether the uploads of `proof` ran.
    fn uploaded(&self, proof: &Proof) -> bool {
        self.uploader.reached(proof.copy) && self.uploader.reached(proof.direct | DIRECT_ROUTE)
    }

    /// The values the producers' fences passed, for a failure report: never
    /// submits, locks or waits. A failed load's fence passes too.
    pub fn passed_seen(&self) -> Proof {
        let loads = LoadLane::ALL.map(|lane| self.storage.and_then(|s| s.completed(lane).ok()).unwrap_or(0));
        let uploads = self.uploader.timeline();
        Proof { copy: uploads.completed_report(Engine::Copy), direct: uploads.completed_report(Engine::Direct), loads }
    }
}
