//! The received pairs of this process: start (adopt, bind, activate), the
//! console surfaces, and the quiesce step of a return.

use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use piui_nano::connected_host::ConnectedExecutionHost;
use piui_nano::{NanoAccount, Relay};
use piui_remote_host::ids::CommandId;
use piui_remote_host::work_transfer::{Handover, WorkId};
use piui_runtime::fusion::broker::TurnState;
use piui_runtime::fusion::model::{DeliveryState, FusionRoleName as Role, RoundState};
use piui_runtime::fusion::transfer::TransferRefusal;
use piui_runtime::fusion::{FileFusionStore, FusionBroker, TransferFreeze};
use piui_runtime::work_checkpoint::PreparedCheckpoint;
use piui_runtime::workspace_runtime::{
    NativeTaskStatus, PermissionMode, SessionStatus, TurnOutcome,
};
use tokio::sync::oneshot;

use super::admit::{Admitted, Refusal, rebase};
use super::owner::Owner;
use crate::fusion_local::{
    Host, Inner, Line, Live, Spec, Teardown, command, locked, received_spec, workspace_key,
};
use crate::permission::Permission;
use crate::{Error, Settings, expect_account, native, private_directory};

/// `fusion <transfer UUID> <command>`: the console surface of one received
/// pair. The command is exactly one of the local Fusion console lines
/// (`state`, `stop`, `resume`, `prompt <text>`, `reconcile <round>`, ...).
pub(crate) fn parse(line: &str) -> Option<(CommandId, &str)> {
    let line = line.trim();
    if line.chars().any(char::is_control) {
        return None;
    }
    let rest = line.strip_prefix("fusion ")?.trim_start();
    let (id, command) = rest.split_once(char::is_whitespace)?;
    let command = command.trim();
    (!command.is_empty()).then_some((CommandId::parse(id).ok()?, command))
}

/// What a quiesced, exported pair hands to the checkpoint capture.
pub(crate) struct Sealed {
    /// The exact journal bytes the signed manifest will hash.
    pub journal: Vec<u8>,
    /// The sidekick's own native history. Absent only when the pair has no
    /// sidekick session at all.
    pub sidekick: Option<SidekickSeal>,
}

pub(crate) struct SidekickSeal {
    pub session_id: String,
    pub native_id: String,
    pub history: PathBuf,
}

/// One received pair: the host role, its broker, and the return state.
pub(crate) struct Pair {
    offer: Handover,
    inner: Arc<Inner>,
    broker: FusionBroker,
    lead: String,
    /// The sessions a quiesce closed, for `reopen` after a cancelled return.
    closed: Mutex<Vec<String>>,
    /// The broker's freeze of a return in progress. Dropping it cancels the
    /// move, so it is only ever dropped on purpose.
    held: tokio::sync::Mutex<Option<TransferFreeze>>,
    _teardown: Teardown,
}

#[derive(Default)]
pub(crate) struct Pairs(BTreeMap<CommandId, Arc<Pair>>);

pub(crate) struct Start<'a> {
    pub account: &'a NanoAccount,
    pub settings: &'a Settings,
    /// The installation root (`~/.nano-harness-host`).
    pub root: &'a Path,
    pub offer: &'a Handover,
    pub prepared: &'a PreparedCheckpoint,
    pub admitted: Admitted,
}

fn text(refusal: TransferRefusal) -> &'static str {
    match refusal {
        TransferRefusal::NotFusionLead => "this is not a Fusion pair of this host",
        TransferRefusal::Unsupported => {
            "this pair cannot be moved: only a Nano lead with its Nano sidekick moves"
        }
        TransferRefusal::Busy => "the pair is busy: a reset, reconcile or another move holds it",
        TransferRefusal::NotSettled => {
            "a round, report or approval is still open; wait for it or decide it first"
        }
        TransferRefusal::Changed => "the pair changed while it was captured",
        TransferRefusal::Fenced => "the pair is already released or fenced",
        TransferRefusal::Invalid => "the Fusion journal is not valid",
        TransferRefusal::Ceiling => "the pair's modes are outside what a move may carry",
        TransferRefusal::Persist => "the Fusion journal could not be written durably",
        TransferRefusal::Conflict => "a different pair already uses these ids",
    }
}

/// The work as the broker names it in its release fence: stable for one
/// WorkId, so a repeated or recovered release is the same release.
pub(crate) fn work_text(work: &WorkId) -> Result<String, Error> {
    serde_json::to_string(work).map_err(|_| Error::Local)
}

impl Live {
    /// Graceful disposal, then the owned process tree. `true` only when the
    /// native session closed by itself; either way no process is left.
    async fn stop_clean(&self) -> bool {
        self.runtime.begin_retirement();
        let clean = self.runtime.dispose().await.is_ok();
        if !clean {
            let _ = self.runtime.terminate().await;
        }
        self.abort();
        clean
    }

    /// The session is idle after a turn that completed (or after none at all)
    /// at exactly the history the pair registered, with nothing pending.
    /// Returns the identity the history is bound to.
    async fn settled(&self, spec: &Spec) -> Result<String, &'static str> {
        const NOT_IDLE: &str = "a Fusion session is not idle after a completed turn";
        let TurnState {
            generation,
            status,
            outcome,
        } = *self.turns.borrow();
        if status != SessionStatus::Idle
            || (generation != 0 && outcome != Some(TurnOutcome::Succeeded))
        {
            return Err(NOT_IDLE);
        }
        let snapshot = self
            .runtime
            .snapshot()
            .await
            .map_err(|_| "a Fusion session did not answer")?;
        let path = snapshot
            .native_path
            .as_deref()
            .and_then(|path| fs::canonicalize(path).ok());
        let expected = fs::canonicalize(&spec.native_path).ok();
        let tasks = snapshot
            .tasks
            .iter()
            .any(|task| task.status == NativeTaskStatus::Running);
        if snapshot.status != SessionStatus::Idle
            || snapshot.materialized != Some(true)
            || !snapshot.approvals.is_empty()
            || tasks
            || expected.is_none()
            || path != expected
            || spec
                .native_id
                .as_deref()
                .is_some_and(|identity| identity != snapshot.native_id)
        {
            return Err(NOT_IDLE);
        }
        Ok(snapshot.native_id)
    }
}

impl Pair {
    pub(crate) fn offer(&self) -> &Handover {
        &self.offer
    }

    pub(crate) fn running(&self) -> bool {
        self.inner.live_of(&self.lead).is_ok()
    }

    /// Everything a return can reject without touching a session: ownership,
    /// the modes this host can carry back, a decision the person still owes,
    /// and a sidekick whose history does not exist. Nothing is frozen, paused
    /// or stopped by it.
    pub(crate) async fn eligibility(&self) -> Result<(), &'static str> {
        if !self.inner.holds_work() {
            return Err("this device no longer owns this work");
        }
        if !self.running() {
            return Err("the Fusion lead is not running");
        }
        let info = self
            .broker
            .transfer_eligibility(&self.lead)
            .await
            .map_err(text)?;
        if info.lead_mode != PermissionMode::ReadOnly
            || info.sidekick_mode != PermissionMode::ReadOnly
        {
            return Err("this host hands back a Fusion pair only read-only");
        }
        let state = self
            .broker
            .state(&self.lead)
            .await
            .ok_or("the pair is not known to the broker")?;
        let owes = state
            .briefs
            .iter()
            .flat_map(|brief| &brief.rounds)
            .any(|round| {
                matches!(
                    round.state,
                    RoundState::Uncertain | RoundState::WaitingApproval
                ) || round
                    .delivery
                    .as_ref()
                    .is_some_and(|delivery| delivery.state == DeliveryState::Uncertain)
            });
        if owes {
            return Err(
                "a round or report needs your decision first: type fusion <id> state, then reconcile, check-delivery or dismiss-report",
            );
        }
        if let Some(sidekick) = &info.sidekick_session_id {
            let spec = self
                .inner
                .spec_of(sidekick)
                .await
                .ok_or("the sidekick session is unknown to this host")?;
            if !fs::symlink_metadata(&spec.native_path).is_ok_and(|meta| meta.is_file()) {
                return Err("the sidekick has no history to hand back");
            }
        }
        Ok(())
    }

    /// Freezes the pair, waits for what is in flight, closes both sessions
    /// and exports the journal at that exact revision. On any failure the
    /// caller cancels the freeze and reopens (`cancel_freeze`, `reopen`).
    /// Unlike a plain session this closes the sidekick first, then the lead.
    pub(crate) async fn quiesce(&self) -> Result<Sealed, &'static str> {
        // The freeze comes before the host gate: it waits for a follow-up
        // that needs the gate to finish.
        let freeze = self
            .broker
            .freeze_for_transfer(&self.lead)
            .await
            .map_err(text)?;
        let mut held = self.held.lock().await;
        *held = Some(freeze);
        let freeze = held.as_ref().ok_or("the pair was not frozen")?;
        let (_keep, mut cancel) = oneshot::channel::<()>();
        if !freeze.wait_settled(&mut cancel).await.map_err(text)? {
            return Err("the return was cancelled");
        }
        let _gate = self.inner.gate.lock().await;
        let current = self
            .broker
            .transfer_eligibility(&self.lead)
            .await
            .map_err(text)?
            .sidekick_session_id;
        // Verify first, stop after: a pair with a busy member stays running.
        let mut stopping: Vec<(String, Arc<Live>, Spec, String)> = Vec::new();
        for id in current.iter().chain(std::iter::once(&self.lead)) {
            let spec = self
                .inner
                .spec_of(id)
                .await
                .ok_or("a Fusion session is unknown to this host")?;
            match self.inner.live_of(id) {
                Ok(live) => {
                    let native_id = live.settled(&spec).await?;
                    stopping.push((id.clone(), live, spec, native_id));
                }
                // Only a sidekick that was never opened here may be absent,
                // and only if its history is the one that was received.
                Err(_) if id != &self.lead && spec.native_id.is_some() => {}
                Err(_) => return Err("the Fusion lead is not running"),
            }
        }
        for (id, live, _, _) in &stopping {
            let clean = live.stop_clean().await;
            if let Ok(mut closed) = self.closed.lock() {
                closed.push(id.clone());
            }
            locked(&self.inner.live).retain(|_, current| !Arc::ptr_eq(current, live));
            if !clean {
                return Err("a Fusion session did not stop cleanly");
            }
        }
        let export = freeze.checkpoint().await.map_err(text)?;
        let sidekick = match export.sidekick_session_id.as_deref() {
            None => None,
            Some(id) => {
                let spec = self
                    .inner
                    .spec_of(id)
                    .await
                    .ok_or("the sidekick session is unknown to this host")?;
                let native_id = stopping
                    .iter()
                    .find(|(live_id, ..)| live_id == id)
                    .map(|(_, _, _, native_id)| native_id.clone())
                    .or(spec.native_id.clone())
                    .ok_or("the sidekick history has no identity")?;
                Some(SidekickSeal {
                    session_id: id.to_owned(),
                    native_id,
                    history: spec.native_path,
                })
            }
        };
        Ok(Sealed {
            journal: export.journal,
            sidekick,
        })
    }

    /// After the capture: the journal still has the revision exported.
    pub(crate) async fn verify_unchanged(&self) -> Result<(), &'static str> {
        let held = self.held.lock().await;
        match held.as_ref() {
            Some(freeze) => freeze.verify_unchanged().await.map_err(text),
            None => Err("the pair is not frozen"),
        }
    }

    /// The offer is cancelled and this device owns the work again: the pair
    /// is usable here, paused as it was before the freeze.
    pub(crate) async fn cancel_freeze(&self) {
        let freeze = self.held.lock().await.take();
        if let Some(freeze) = freeze {
            let _ = freeze.cancel().await;
        }
    }

    /// The release committed: this pair never runs here again, and a restart
    /// reads the same fence from its journal.
    pub(crate) async fn released(&self) -> Result<(), Error> {
        let work = work_text(&self.offer.work_id)?;
        let fenced = self
            .broker
            .mark_transferred(&self.lead, &work, self.offer.generation)
            .await;
        // Dropped after the fence: a released pair ignores the stale freeze.
        drop(self.held.lock().await.take());
        fenced.map_err(|_| Error::Handback("the release was recorded only in the ownership store"))
    }

    /// Opens again every session a cancelled return closed, in the pair's
    /// own directories. The pair stays as paused as the freeze left it.
    pub(crate) async fn reopen(&self) -> Result<(), Error> {
        let _gate = self.inner.gate.lock().await;
        let mut all = vec![self.lead.clone()];
        if let Ok(closed) = self.closed.lock() {
            all.extend(closed.iter().filter(|id| **id != self.lead).cloned());
        }
        for id in all {
            self.inner.open(&id).await.map_err(|_| Error::Startup)?;
        }
        if let Ok(mut closed) = self.closed.lock() {
            closed.clear();
        }
        Ok(())
    }
}

impl Pairs {
    /// A pair whose lead session runs now.
    pub(crate) fn contains(&self, id: CommandId) -> bool {
        self.0.get(&id).is_some_and(|pair| pair.running())
    }

    /// Any pair, running or being handed back, of this exact work.
    pub(crate) fn has_work(&self, work: &WorkId) -> bool {
        self.0.values().any(|pair| &pair.offer.work_id == work)
    }

    pub(crate) fn get(&self, id: CommandId) -> Option<Arc<Pair>> {
        self.0.get(&id).cloned()
    }

    pub(crate) fn remove(&mut self, id: CommandId) {
        self.0.remove(&id);
    }

    /// Adopts the journal, binds both histories and activates the pair. The
    /// caller acknowledges Active only after `Ok`. Any failure closes what
    /// started; the durable acceptance stays, so a replay or a restart starts
    /// the same pair again and the broker recognises the adopted journal.
    pub(crate) async fn start(&mut self, start: Start<'_>) -> Result<(), Error> {
        let Start {
            account,
            settings,
            root,
            offer,
            prepared,
            admitted,
        } = start;
        let id = offer.id;
        let fusion = prepared
            .fusion
            .as_ref()
            .ok_or(Error::Fusion(Refusal::NotAPair.reason()))?;
        if self.contains(id) {
            return Err(Error::Startup);
        }
        // One pair, one owner, per work: whatever transfer named it.
        if self
            .0
            .iter()
            .any(|(other, pair)| *other != id && pair.offer.work_id == offer.work_id)
        {
            return Err(Error::Startup);
        }
        if let Some(stale) = self.0.remove(&id) {
            stale.inner.close_all().await;
        }
        expect_account(account, &settings.email)?;
        native::workspace_gate(account, settings)?;
        let work = root.join("work").join(id.to_string());
        let state = private_directory(&work.join("fusion-live"))?;
        let store = FileFusionStore::open(&state).map_err(|_| Error::Local)?;
        let relay = Relay::start(account.clone()).await?;
        let workspace_id = workspace_key(&settings.workspace, &prepared.project_path);
        let plan = rebase(id, workspace_id, &admitted)
            .map_err(|refusal| Error::Fusion(refusal.reason()))?;
        let (lead_id, sidekick_id) = (
            plan.lead_session_id.clone(),
            plan.sidekick_session_id.clone(),
        );
        let document = admitted
            .document
            .rebase(&plan)
            .map_err(|refusal| Error::Fusion(text(refusal)))?;
        let inner = Arc::new(Inner {
            account: account.clone(),
            settings: settings.clone(),
            project: prepared.project_path.clone(),
            state: state.clone(),
            relay,
            broker: std::sync::OnceLock::new(),
            specs: Mutex::new(std::collections::HashMap::new()),
            live: Mutex::new(std::collections::HashMap::new()),
            gate: tokio::sync::Mutex::new(()),
            owner: Some(Owner::new(root.join("ownership.sqlite3"), offer.clone())),
            tag: Some(id.to_string()),
        });
        let teardown = Teardown(Arc::clone(&inner));
        // False: this host has no Codex role, so no Codex sandbox is claimed.
        let broker = FusionBroker::new(Arc::new(Host(Arc::clone(&inner))), Arc::new(store), false);
        inner
            .broker
            .set(broker.clone())
            .map_err(|_| Error::Fusion("the Fusion broker was already set"))?;
        // The journal first: both roles are known to the session hooks before
        // any process starts. The same pair again changes nothing.
        broker
            .import_transferred(document)
            .await
            .map_err(|refusal| Error::Fusion(text(refusal)))?;
        if broker
            .state(&lead_id)
            .await
            .is_some_and(|state| !state.paused)
            && !broker
                .pause_pair(&lead_id)
                .await
                .map_err(|_| Error::Startup)?
        {
            return Err(Error::Startup);
        }
        let read_only = Permission::ReadOnly;
        let mut specs = vec![(
            lead_id.clone(),
            received_spec(
                &state,
                &lead_id,
                &lead_id,
                (&prepared.native_id, &prepared.native_path),
                (Role::Lead, admitted.lead_model, read_only),
            )?,
        )];
        if let (Some(session), Some(signed)) = (&sidekick_id, &fusion.sidekick) {
            specs.push((
                session.clone(),
                received_spec(
                    &state,
                    &lead_id,
                    session,
                    (&signed.native_id, &signed.native_path),
                    (Role::Sidekick, admitted.sidekick_model, read_only),
                )?,
            ));
        }
        {
            let mut known = locked(&inner.specs);
            for (session, spec) in &specs {
                known.insert(session.clone(), spec.clone());
            }
        }
        let opened = {
            let _gate = inner.gate.lock().await;
            let mut result = Ok(());
            for (session, _) in &specs {
                result = inner.open(session).await;
                if result.is_err() {
                    break;
                }
            }
            result
        };
        // Every native binding confirmed, and the owner is still this device.
        if opened.is_err()
            || !inner.holds_work()
            || specs.iter().any(|(s, _)| inner.live_of(s).is_err())
        {
            inner.close_all().await;
            return Err(Error::Startup);
        }
        println!(
            "Nano received a read-only Fusion pair ({id}). It is paused: type `fusion {id} state`, then `fusion {id} resume` to let the sidekick work."
        );
        self.0.insert(
            id,
            Arc::new(Pair {
                offer: offer.clone(),
                inner,
                broker,
                lead: lead_id,
                closed: Mutex::new(Vec::new()),
                held: tokio::sync::Mutex::new(None),
                _teardown: teardown,
            }),
        );
        Ok(())
    }

    /// Reopens an accepted pair after a restart: the recorded admission, the
    /// exact durable ownership, a freshly prepared checkpoint, and the same
    /// checks a first receipt makes. Sends no prompt and replays no call.
    pub(crate) async fn resume(
        &mut self,
        host: &ConnectedExecutionHost,
        account: &NanoAccount,
        settings: &Settings,
        id: CommandId,
    ) -> Result<(), Error> {
        let record = crate::admitted(host, settings, id)?;
        let owned = host
            .owner_store()?
            .owns_received(&record.handover)
            .map_err(piui_nano::connected_host::ConnectedHostError::from)?;
        if !owned {
            return Err(Error::Refused);
        }
        let prepared = piui_runtime::work_checkpoint::prepare_installed_checkpoint(
            &settings.native.node,
            &settings.native.cli,
            host.root(),
            &id.to_string(),
            record.handover.manifest_sha256,
        )
        .await
        .map_err(|_| Error::Startup)?;
        let (_, modes) = native::workspace_gate(account, settings)?;
        let admitted =
            super::admit(&prepared, &modes).map_err(|refusal| Error::Fusion(refusal.reason()))?;
        self.start(Start {
            account,
            settings,
            root: host.root(),
            offer: &record.handover,
            prepared: &prepared,
            admitted,
        })
        .await
    }

    /// `fusion <id> <line>` or `prompt <id> <text>`: the same exact console
    /// lines as the local pair, for one received pair. `false`: not a pair.
    pub(crate) async fn command(&self, id: CommandId, line: &str) -> bool {
        let Some(pair) = self.get(id) else {
            return false;
        };
        let line = crate::fusion_local::parse(line);
        if line == Line::Transfer {
            eprintln!("Fusion: hand this work back with the top-level command: return {id}");
            return true;
        }
        command(&pair.inner, &pair.broker, &pair.lead, line).await;
        true
    }

    /// A prompt for the lead of a received pair, with the same idle-only and
    /// ownership rules as every other operation. `false`: not a pair.
    pub(crate) async fn prompt(&self, id: CommandId, text: &str) -> bool {
        let Some(pair) = self.get(id) else {
            return false;
        };
        command(&pair.inner, &pair.broker, &pair.lead, Line::Prompt(text)).await;
        true
    }

    pub(crate) async fn close_all(&mut self) {
        for (_, pair) in std::mem::take(&mut self.0) {
            pair.inner.close_all().await;
        }
    }
}
