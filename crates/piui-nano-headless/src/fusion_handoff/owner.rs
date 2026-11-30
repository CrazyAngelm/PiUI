//! The durable proof that this device still owns one received work.

use std::path::PathBuf;

use piui_remote_host::work_transfer::{Handover, OwnershipStore};

/// The accepted offer and the ownership database it was accepted in. Both
/// questions are read-only reads of the same store that decided the transfer,
/// so a stale process, a cancelled return, a released work or a later
/// generation can never look like an owner.
#[derive(Clone)]
pub(crate) struct Owner {
    db: PathBuf,
    offer: Handover,
}

impl Owner {
    pub(crate) fn new(db: PathBuf, offer: Handover) -> Self {
        Self { db, offer }
    }

    /// This device owns the exact accepted offer (no outgoing fence), and the
    /// generation the acceptance advanced to is the one that may execute.
    pub(crate) fn holds(&self) -> bool {
        let Some(generation) = self.offer.generation.checked_add(1) else {
            return false;
        };
        OwnershipStore::owns_received_at(&self.db, &self.offer.target, &self.offer).unwrap_or(false)
            && OwnershipStore::can_execute_generation_at(
                &self.db,
                &self.offer.target,
                &self.offer.work_id,
                generation,
            )
            .unwrap_or(false)
    }
}
