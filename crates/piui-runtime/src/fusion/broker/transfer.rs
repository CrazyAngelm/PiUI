//! The broker half of moving a pair to another device (see
//! [`crate::fusion::transfer`] for the portable rules).
//!
//! A source runs [`FusionBroker::freeze_for_transfer`] **before** it takes
//! its own host operation gate: freezing waits for a follow-up already in
//! flight, and that follow-up needs the host gate to finish. The freeze
//! pauses the pair durably, closes admission (no new round, no resume, no
//! follow-up) and keeps reporting what finishes by itself. When the pair is
//! settled the source takes its gates, exports the journal
//! ([`TransferFreeze::checkpoint`]), captures Git with the same quiescent
//! histories, and rechecks the journal revision
//! ([`TransferFreeze::verify_unchanged`]). Cancelling before the signed
//! release restores the previous pause; after it the pair is released for
//! good ([`TransferFreeze::release`]) and never resumes here.
//!
//! A destination adopts the rebased journal with
//! [`FusionBroker::import_transferred`] before either session can run, so
//! the session hooks already know both roles when the person resumes.

use super::{
    Arc, FusionBroker, LeadSlot, Ordering, POLL, SidekickErrorCode, ToolError, error, now,
};
use crate::fusion::model::{FusionDocument, TransferRelease};
use crate::fusion::transfer::{self as rules, FusionExport, Settle, TransferRefusal};
use crate::workspace_runtime::PermissionMode;
use std::sync::Mutex;
use tokio::sync::oneshot;

pub(super) const FENCE_NONE: u8 = 0;
const FENCE_FROZEN: u8 = 1;
const FENCE_SEALED: u8 = 2;
pub(super) const FENCE_RELEASED: u8 = 3;

/// Any move state: admission closed, nothing resumes.
pub(super) fn fenced(slot: &LeadSlot) -> bool {
    slot.fence.load(Ordering::Acquire) != FENCE_NONE
}

/// The journal was exported or released: only reads are answered.
pub(super) fn sealed(slot: &LeadSlot) -> bool {
    slot.fence.load(Ordering::Acquire) >= FENCE_SEALED
}

/// A move is under way and may still be cancelled.
pub(super) fn in_flight(slot: &LeadSlot) -> bool {
    matches!(
        slot.fence.load(Ordering::Acquire),
        FENCE_FROZEN | FENCE_SEALED
    )
}

pub(super) fn moving_error() -> ToolError {
    error(
        SidekickErrorCode::PairStopping,
        "This pair is being moved to another device; no sidekick work can start here.",
    )
}

/// What the broker knows about a pair that may move.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TransferInfo {
    pub lead_session_id: String,
    pub sidekick_session_id: Option<String>,
    pub lead_mode: PermissionMode,
    pub sidekick_mode: PermissionMode,
}

/// The result of adopting a received journal.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Imported {
    Adopted,
    /// The same pair was adopted before (a lost acknowledgement, a recovery
    /// that ran twice). Nothing was written.
    AlreadyAdopted,
}

/// A held freeze of one pair. Dropping it without [`Self::release`] or
/// [`Self::cancel`] cancels the move (the pair becomes usable again).
pub struct TransferFreeze {
    broker: FusionBroker,
    slot: Arc<LeadSlot>,
    token: u64,
    /// Whether the pair was paused (by the person) before the freeze.
    previous_paused: bool,
    /// The pause epoch right after the freeze: a later person's stop changes
    /// it, and a cancelled move then keeps the pair stopped.
    pause_epoch: u64,
    sealed_revision: Mutex<Option<u64>>,
    finished: bool,
}

impl FusionBroker {
    /// Whether `lead` is a pair that can move at all, and with which ids and
    /// modes. A read: nothing is frozen or written.
    pub async fn transfer_eligibility(&self, lead: &str) -> Result<TransferInfo, TransferRefusal> {
        let slot = self.slot(lead).ok_or(TransferRefusal::NotFusionLead)?;
        let document = slot.document.lock().await;
        if slot.forgotten.load(Ordering::Acquire) {
            return Err(TransferRefusal::NotFusionLead);
        }
        rules::check_transferable(&document)?;
        Ok(TransferInfo {
            lead_session_id: document.lead_session_id.clone(),
            sidekick_session_id: super::current_session(&document)
                .map(|session| session.session_id.clone()),
            lead_mode: document.pair.lead.permission_mode,
            sidekick_mode: document.pair.sidekick.permission_mode,
        })
    }

    /// Freezes `lead`'s pair for a move. Call it before taking the host's
    /// operation gate (see the module docs).
    pub async fn freeze_for_transfer(&self, lead: &str) -> Result<TransferFreeze, TransferRefusal> {
        let slot = self.slot(lead).ok_or(TransferRefusal::NotFusionLead)?;
        let (token, previous_paused, pause_epoch) = {
            let mut document = slot.document.lock().await;
            if slot.forgotten.load(Ordering::Acquire) {
                return Err(TransferRefusal::NotFusionLead);
            }
            rules::check_transferable(&document)?;
            if slot.reserved.load(Ordering::Acquire) {
                return Err(TransferRefusal::Busy);
            }
            match slot.fence.compare_exchange(
                FENCE_NONE,
                FENCE_FROZEN,
                Ordering::AcqRel,
                Ordering::Acquire,
            ) {
                Ok(_) => {}
                Err(FENCE_RELEASED) => return Err(TransferRefusal::Fenced),
                Err(_) => return Err(TransferRefusal::Busy),
            }
            let token = slot.fence_token.fetch_add(1, Ordering::AcqRel) + 1;
            let previous_paused = document.paused;
            if !previous_paused {
                slot.pause_epoch.fetch_add(1, Ordering::AcqRel);
                document.paused = true;
                // The pause is durable before anything waits: a crash leaves
                // the pair stopped, never running.
                if !self.persist(&slot, &mut document).await {
                    document.paused = false;
                    slot.fence.store(FENCE_NONE, Ordering::Release);
                    return Err(TransferRefusal::Persist);
                }
            }
            (
                token,
                previous_paused,
                slot.pause_epoch.load(Ordering::Acquire),
            )
        };
        // A follow-up past its pause check finishes its send first. It needs
        // the host gate, so the caller must not hold it yet.
        drop(slot.delivery_gate.lock().await);
        Ok(TransferFreeze {
            broker: self.clone(),
            slot,
            token,
            previous_paused,
            pause_epoch,
            sealed_revision: Mutex::new(None),
            finished: false,
        })
    }

    /// Adopts a received, rebased and settled journal before either session
    /// of the pair can run. It is idempotent: the same pair again changes
    /// nothing, and a different pair under the same ids is refused.
    pub async fn import_transferred(
        &self,
        document: FusionDocument,
    ) -> Result<Imported, TransferRefusal> {
        let _gate = self.inner.import_gate.lock().await;
        if !document.paused || document.transferred.is_some() {
            return Err(TransferRefusal::Invalid);
        }
        rules::check_transferable(&document)?;
        if rules::settle_state(&document) != Settle::Settled {
            return Err(TransferRefusal::NotSettled);
        }
        if let Some(slot) = self.slot(&document.lead_session_id) {
            let existing = slot.document.lock().await;
            return if same_identity(&existing, &document) {
                Ok(Imported::AlreadyAdopted)
            } else {
                Err(TransferRefusal::Conflict)
            };
        }
        // No local id may already belong to another pair.
        {
            let members = self
                .inner
                .members
                .lock()
                .map_err(|_| TransferRefusal::Persist)?;
            let ids = std::iter::once(&document.lead_session_id)
                .chain(document.sessions.iter().map(|session| &session.session_id));
            for id in ids {
                if members.contains_key(id) {
                    return Err(TransferRefusal::Conflict);
                }
            }
        }
        let mut document = document;
        document.revision = document.revision.saturating_add(1);
        self.inner
            .store
            .save(&document)
            .map_err(|_| TransferRefusal::Persist)?;
        let revision = document.revision;
        let slot = self.install(document);
        self.publish_revision(&slot, revision);
        Ok(Imported::Adopted)
    }

    /// Fences a pair the destination now owns. Idempotent for the same
    /// release; a different release is refused. Needs no freeze, so a
    /// recovery after a restart can apply a release that the ownership
    /// store committed but the broker never recorded.
    pub async fn mark_transferred(
        &self,
        lead: &str,
        work: &str,
        generation: u64,
    ) -> Result<(), TransferRefusal> {
        let slot = self.slot(lead).ok_or(TransferRefusal::NotFusionLead)?;
        self.fence_released(&slot, None, work, generation).await
    }

    /// A move of this pair was cancelled durably, but no handle of its freeze
    /// is left to cancel it (the process restarted, or the handle was given up
    /// while the outcome was unknown). The fence clears, any stale handle is
    /// invalidated, and the pair stays paused: nothing resumes by itself, and
    /// a person decides. A released pair is refused and stays fenced for good.
    /// Call it only while no move of this device runs.
    pub async fn recover_cancelled_transfer(&self, lead: &str) -> Result<(), TransferRefusal> {
        let slot = self.slot(lead).ok_or(TransferRefusal::NotFusionLead)?;
        let mut document = slot.document.lock().await;
        if document.transferred.is_some() || slot.fence.load(Ordering::Acquire) == FENCE_RELEASED {
            return Err(TransferRefusal::Fenced);
        }
        slot.fence_token.fetch_add(1, Ordering::AcqRel);
        slot.fence.store(FENCE_NONE, Ordering::Release);
        if !document.paused {
            slot.pause_epoch.fetch_add(1, Ordering::AcqRel);
            document.paused = true;
            if !self.persist(&slot, &mut document).await {
                return Err(TransferRefusal::Persist);
            }
        }
        Ok(())
    }

    async fn fence_released(
        &self,
        slot: &Arc<LeadSlot>,
        token: Option<u64>,
        work: &str,
        generation: u64,
    ) -> Result<(), TransferRefusal> {
        let mut document = slot.document.lock().await;
        if let Some(release) = &document.transferred {
            return if release.work == work && release.generation == generation {
                slot.fence.store(FENCE_RELEASED, Ordering::Release);
                Ok(())
            } else {
                Err(TransferRefusal::Conflict)
            };
        }
        if let Some(token) = token
            && (slot.fence_token.load(Ordering::Acquire) != token
                || slot.fence.load(Ordering::Acquire) != FENCE_SEALED)
        {
            return Err(TransferRefusal::Fenced);
        }
        // The ownership store already committed the release, so this process
        // is fenced whatever the journal write does.
        slot.fence.store(FENCE_RELEASED, Ordering::Release);
        document.paused = true;
        document.transferred = Some(TransferRelease {
            work: work.to_owned(),
            generation,
            released_at: now(),
        });
        if self.persist(slot, &mut document).await {
            Ok(())
        } else {
            Err(TransferRefusal::Persist)
        }
    }

    async fn unfreeze(
        &self,
        slot: &Arc<LeadSlot>,
        token: u64,
        previous_paused: bool,
        pause_epoch: u64,
    ) -> Result<(), TransferRefusal> {
        {
            let mut document = slot.document.lock().await;
            if slot.fence_token.load(Ordering::Acquire) != token
                || !matches!(
                    slot.fence.load(Ordering::Acquire),
                    FENCE_FROZEN | FENCE_SEALED
                )
            {
                return Err(TransferRefusal::Fenced);
            }
            slot.fence.store(FENCE_NONE, Ordering::Release);
            // Restore the pause only if the freeze made it and the person
            // did not stop the pair meanwhile.
            if document.paused
                && !previous_paused
                && slot.pause_epoch.load(Ordering::Acquire) == pause_epoch
            {
                document.paused = false;
                self.persist(slot, &mut document).await;
            }
        }
        self.resume_slot_deliveries(slot).await;
        Ok(())
    }
}

/// The adopted pair is the one already installed: same lead, workspace and
/// sessions, with the same briefs bound to the same sidekick sessions.
fn same_identity(existing: &FusionDocument, incoming: &FusionDocument) -> bool {
    let sessions = |document: &FusionDocument| {
        document
            .sessions
            .iter()
            .map(|session| (session.session_id.clone(), session.retired))
            .collect::<Vec<_>>()
    };
    let briefs = |document: &FusionDocument| {
        document
            .briefs
            .iter()
            .map(|brief| {
                (
                    brief.brief_id.clone(),
                    brief.sidekick_session_id.clone(),
                    brief
                        .rounds
                        .iter()
                        .map(|round| round.round_id.clone())
                        .collect::<Vec<_>>(),
                )
            })
            .collect::<Vec<_>>()
    };
    // Later work on the destination may add sessions and briefs; what was
    // adopted must still be there, unchanged, in order.
    fn is_prefix<T: PartialEq>(earlier: &[T], later: &[T]) -> bool {
        later.starts_with(earlier)
    }
    existing.lead_session_id == incoming.lead_session_id
        && existing.workspace_id == incoming.workspace_id
        && existing.pair.lead.harness == incoming.pair.lead.harness
        && existing.pair.sidekick.harness == incoming.pair.sidekick.harness
        && is_prefix(&sessions(incoming), &sessions(existing))
        && is_prefix(&briefs(incoming), &briefs(existing))
}

impl TransferFreeze {
    /// The lead chat this freeze holds.
    #[must_use]
    pub fn lead_session_id(&self) -> &str {
        &self.slot.lead_session_id
    }

    fn owns(&self, expected: u8) -> Result<(), TransferRefusal> {
        if self.slot.fence_token.load(Ordering::Acquire) == self.token
            && self.slot.fence.load(Ordering::Acquire) == expected
        {
            Ok(())
        } else {
            Err(TransferRefusal::Fenced)
        }
    }

    async fn activity(&self) -> Settle {
        let document = self.slot.document.lock().await;
        let state = rules::settle_state(&document);
        if state != Settle::Settled {
            return state;
        }
        let waiting = self
            .slot
            .waiting
            .lock()
            .map_or(true, |waiting| !waiting.is_empty());
        if waiting || self.slot.reserved.load(Ordering::Acquire) {
            Settle::Wait
        } else {
            Settle::Settled
        }
    }

    /// Waits until the open round finishes and every delivery in flight
    /// ends, without interrupting anything. `Ok(false)`: `cancel` fired. A
    /// pair that needs the person (an approval, an uncertain round or
    /// delivery) is refused at once instead of waiting.
    pub async fn wait_settled(
        &self,
        cancel: &mut oneshot::Receiver<()>,
    ) -> Result<bool, TransferRefusal> {
        let mut changes = self.slot.revision.subscribe();
        loop {
            self.owns(FENCE_FROZEN)?;
            if self.slot.forgotten.load(Ordering::Acquire) {
                return Err(TransferRefusal::NotFusionLead);
            }
            match self.activity().await {
                Settle::Settled => return Ok(true),
                Settle::Refuse => return Err(TransferRefusal::NotSettled),
                Settle::Wait => {}
            }
            tokio::select! {
                _ = changes.changed() => {}
                () = tokio::time::sleep(POLL) => {}
                _ = &mut *cancel => return Ok(false),
            }
        }
    }

    /// The strict checkpoint: nothing open, stopping, sending or uncertain,
    /// no waiting call and no follow-up in flight. Seals the pair (only reads
    /// are answered from now on) and returns the journal to capture. Take it
    /// under the host's gates, after the sessions are closed.
    pub async fn checkpoint(&self) -> Result<FusionExport, TransferRefusal> {
        let document = self.slot.document.lock().await;
        self.owns(FENCE_FROZEN)?;
        if self.slot.forgotten.load(Ordering::Acquire) {
            return Err(TransferRefusal::NotFusionLead);
        }
        let waiting = self
            .slot
            .waiting
            .lock()
            .map_or(true, |waiting| !waiting.is_empty());
        if rules::settle_state(&document) != Settle::Settled
            || waiting
            || self.slot.reserved.load(Ordering::Acquire)
        {
            return Err(TransferRefusal::NotSettled);
        }
        // A delivery holds this gate to the end of its send. The document
        // lock is already held, so only a try: never wait for it here.
        let Ok(_delivery) = self.slot.delivery_gate.try_lock() else {
            return Err(TransferRefusal::NotSettled);
        };
        let export = rules::export_document(&document, document.revision)?;
        self.slot.fence.store(FENCE_SEALED, Ordering::Release);
        if let Ok(mut revision) = self.sealed_revision.lock() {
            *revision = Some(export.revision);
        }
        Ok(export)
    }

    /// The journal still has the revision the checkpoint exported. Call it
    /// after the Git capture: a changed journal cancels the move.
    pub async fn verify_unchanged(&self) -> Result<(), TransferRefusal> {
        let document = self.slot.document.lock().await;
        self.owns(FENCE_SEALED)?;
        let exported = self
            .sealed_revision
            .lock()
            .ok()
            .and_then(|revision| *revision);
        if exported == Some(document.revision) {
            Ok(())
        } else {
            Err(TransferRefusal::Changed)
        }
    }

    /// The destination owns the pair: fence it for good and persist the
    /// release. Call it right after the ownership store committed the signed
    /// release. A journal write failure is returned, but the pair is fenced
    /// in this process regardless. Never resumes anything.
    pub async fn release(mut self, work: &str, generation: u64) -> Result<(), TransferRefusal> {
        self.finished = true;
        self.broker
            .fence_released(&self.slot, Some(self.token), work, generation)
            .await
    }

    /// Gives up the handle without cancelling or releasing: the pair stays
    /// stopped (paused, sealed in this process) because the outcome of the
    /// move is not known. Nothing resumes it; the person decides after the
    /// ownership state is recovered.
    pub fn hold(mut self) {
        self.finished = true;
    }

    /// Cancels the move: the pair is usable here again, as it was (still
    /// stopped if the person stopped it meanwhile).
    pub async fn cancel(mut self) -> Result<(), TransferRefusal> {
        self.finished = true;
        self.broker
            .unfreeze(
                &self.slot,
                self.token,
                self.previous_paused,
                self.pause_epoch,
            )
            .await
    }
}

impl Drop for TransferFreeze {
    fn drop(&mut self) {
        if self.finished {
            return;
        }
        let broker = self.broker.clone();
        let slot = Arc::clone(&self.slot);
        let (token, previous_paused, pause_epoch) =
            (self.token, self.previous_paused, self.pause_epoch);
        if let Ok(runtime) = tokio::runtime::Handle::try_current() {
            runtime.spawn(async move {
                let _ = broker
                    .unfreeze(&slot, token, previous_paused, pause_epoch)
                    .await;
            });
        } else if slot.fence_token.load(Ordering::Acquire) == token
            && matches!(
                slot.fence.load(Ordering::Acquire),
                FENCE_FROZEN | FENCE_SEALED
            )
        {
            slot.fence.store(FENCE_NONE, Ordering::Release);
        }
    }
}
