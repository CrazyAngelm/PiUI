//! A local, explicit return of received work to the device that sent it.
//!
//! The source stays the owner until the durable release record: the native
//! session stops only after the destination preflight, the sealed checkpoint
//! is written before an offer fences execution, and any failure before the
//! durable release cancels the offer and reopens the session here. This reuses
//! the same work channel, ownership store and native checkout as receiving.
//!
//! The snapshot carries the permission the native session actually ran with
//! here, never the mode its sender signed. `cancel-return` is the owner's way
//! out of a fenced return that was never released; after the release it only
//! reports status, and nothing here restarts a runtime that was handed away.

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use piui_nano::connected_host::{ConnectedExecutionHost, ConnectedHostError};
use piui_nano::execution_hosts::{ExecutionHost, HostEventStream, RelayEvent};
use piui_nano::execution_work::{
    WorkChannel, verify_checkpoint, verify_checkpoint_with_fusion, verify_native_checkpoint,
};
use piui_nano::{NanoAccount, Relay};
use piui_remote_host::identity::Spki;
use piui_remote_host::ids::{CommandId, GrantId};
use piui_remote_host::work_transfer::{Handover, OwnershipStore, RetryDestination, TransferError};
use piui_runtime::fusion::{FileFusionStore, FusionBroker, OfflineHost};
use piui_runtime::git::GitRunner;
use piui_runtime::work_checkpoint::{
    self, AttachmentSource, NativeCapture, NativeHistoryFormat, NativeWorkRoute, PermissionMode,
    PreparedCheckpoint, capture_git_native_work, capture_git_work, capture_git_work_v2,
    preflight_git_work, prepare_installed_checkpoint, verify_claude_transcript,
};
use piui_runtime::work_checkpoint::{
    FusionCapture, FusionSidekickCapture, capture_git_fusion_work,
};
use tokio::sync::OnceCell;

use crate::admission::Admission;
use crate::fusion_local::handoff::{self, Pair, Pairs};
use crate::permission::Permission;
use crate::{Error, Settings, native, private_directory};

#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Outcome {
    /// The destination confirmed Active; this device no longer owns the work.
    Returned,
    /// The release may have committed. Never run the work here until the
    /// outcome is reconciled by repeating the command.
    Waiting,
}

pub(crate) struct Hosting<'a> {
    pub host: &'a ConnectedExecutionHost,
    pub account: &'a NanoAccount,
    pub settings: &'a Settings,
    pub model_relay: &'a OnceCell<Relay>,
}

/// The one paired, online device whose pinned key is the sender of the work.
/// A name, an address or a relay-supplied hint never selects a destination.
pub(crate) fn select_destination<'a>(
    directory: &'a [ExecutionHost],
    sender: &Spki,
    paired: impl Fn(&ExecutionHost) -> bool,
) -> Option<&'a ExecutionHost> {
    let mut found = directory.iter().filter(|candidate| {
        &candidate.identity_spki == sender
            && candidate.grant_id.is_some()
            && candidate.online
            && paired(candidate)
    });
    let first = found.next()?;
    found.next().is_none().then_some(first)
}

/// Why no return destination could be chosen, in words for the owner.
fn missing_destination(
    directory: &[ExecutionHost],
    sender: &Spki,
    paired: impl Fn(&ExecutionHost) -> bool,
) -> &'static str {
    let mut same = directory
        .iter()
        .filter(|candidate| &candidate.identity_spki == sender);
    match (same.next(), same.next()) {
        (None, _) => "no device is registered under the key that sent this work",
        (Some(_), Some(_)) => "two registrations use the sending device's key",
        (Some(device), None) if !device.online => "the sending device is offline",
        (Some(device), None) if device.grant_id.is_none() || !paired(device) => {
            "the sending device is not paired for return; type pair-return with this transfer ID while Nano Desktop waits to receive work"
        }
        (Some(_), None) => "the return grant is unavailable",
    }
}

/// The mode a hand back captures: what the live session ran with, and never
/// more than the sender signed, so a lowered session is never raised again.
fn snapshot_mode(live: Permission, signed: PermissionMode) -> Permission {
    live.min(Permission::from(signed))
}

fn hex(digest: &[u8; 32]) -> String {
    digest.iter().map(|byte| format!("{byte:02x}")).collect()
}

fn portable(path: &Path) -> Option<String> {
    let mut parts = Vec::new();
    for part in path.components() {
        parts.push(part.as_os_str().to_str()?);
    }
    Some(parts.join("/"))
}

/// Hand the received work back to its sender. `directory` receives relay
/// events the caller must still apply to its directory state.
pub(crate) async fn hand_back(
    hosting: &Hosting<'_>,
    stream: &mut HostEventStream,
    running: &mut native::Sessions,
    id: CommandId,
    directory: &mut Vec<RelayEvent>,
) -> Result<Outcome, Error> {
    let (host, account, settings, model_relay) = (
        hosting.host,
        hosting.account,
        hosting.settings,
        hosting.model_relay,
    );
    let record = crate::admitted(host, settings, id)?;
    let work = record.handover.work_id.clone();
    let own = host.identity().spki().clone();
    let (owned, pending) = {
        let owner = host.owner_store()?;
        (
            owner
                .owns_received(&record.handover)
                .map_err(ConnectedHostError::from)?,
            owner.outgoing(&work).map_err(ConnectedHostError::from)?,
        )
    };
    // A previous attempt may have fenced execution with an exact offer to the
    // same sender. Repeating the command reconciles that offer.
    let pending = match pending {
        Some(offer) if !owned && offer.source == own && offer.target == record.handover.source => {
            let recovery = OwnershipStore::recover_generation_at(
                &host.root().join("ownership.sqlite3"),
                &own,
                &work,
                offer.generation,
            )
            .map_err(ConnectedHostError::from)?;
            if recovery.is_some_and(|recovery| recovery.activated) {
                return Ok(Outcome::Returned);
            }
            Some(offer)
        }
        None if owned => None,
        _ => return Err(Error::Refused),
    };
    let listed = host.directory().await?;
    let destination = select_destination(&listed, &record.handover.source, |candidate| {
        host.paired(candidate)
    })
    .ok_or_else(|| {
        Error::Handback(missing_destination(
            &listed,
            &record.handover.source,
            |candidate| host.paired(candidate),
        ))
    })?;
    let grant = destination
        .grant_id
        .clone()
        .ok_or(Error::Handback("the return grant is unavailable"))?;
    let retry = RetryDestination {
        host: destination.host_id.clone(),
        grant: grant.clone(),
    };
    let mut owner = host.owner_store()?;
    let mut on_event = |event| crate::keep_directory(event, directory);
    // Cancellations delivered first: a stale staged offer would block this one.
    deliver_cancellations(
        host,
        stream,
        &mut owner,
        (destination, &grant),
        &mut on_event,
    )
    .await?;
    // Preflight before anything stops.
    let mut channel = host
        .open_work_channel(stream, &destination.host_id, grant.clone(), &mut on_event)
        .await?;
    let mut stopped = false;
    let mut offered = pending.clone();
    let result = exchange(
        &Exchange {
            host,
            settings,
            id,
            record: &record,
            retry: &retry,
            target: &destination.identity_spki,
        },
        &mut channel,
        &mut owner,
        running,
        pending,
        (&mut stopped, &mut offered),
    )
    .await;
    let _ = channel.close().await;
    match result {
        Ok(()) => Ok(Outcome::Returned),
        Err(error) => {
            // Safe to continue here only after the durable cancellation. The
            // release itself cannot be cancelled once it committed.
            let mut cancelled = true;
            if let Some(offer) = &offered {
                cancelled = owner.cancel_outgoing(offer).is_ok();
            }
            drop(owner);
            if !cancelled {
                eprintln!("Nano hand back stopped, ownership is unresolved: {error}");
                return Ok(Outcome::Waiting);
            }
            if !running.contains(id)
                && (stopped || offered.is_some())
                && let Err(reopen) =
                    crate::resume_work(host, account, settings, model_relay, running, id).await
            {
                eprintln!("Nano could not reopen transfer {id} here: {reopen}");
            }
            if running.contains(id) {
                eprintln!("Nano kept transfer {id} on this device.");
            }
            Err(error)
        }
    }
}

/// Hand a received Fusion pair back to its sender: one WorkId, one journal,
/// two histories, the same atomic source fence as a plain return. Everything
/// a pair cannot carry is rejected before anything stops; a failure before the
/// durable release cancels the offer and reopens both sessions, and after the
/// release the pair is fenced for good. Nothing unknown is retried.
pub(crate) async fn hand_back_pair(
    hosting: &Hosting<'_>,
    stream: &mut HostEventStream,
    pairs: &mut Pairs,
    id: CommandId,
    directory: &mut Vec<RelayEvent>,
) -> Result<Outcome, Error> {
    let (host, account, settings) = (hosting.host, hosting.account, hosting.settings);
    let record = crate::admitted(host, settings, id)?;
    let work = record.handover.work_id.clone();
    let own = host.identity().spki().clone();
    let (owned, pending) = {
        let owner = host.owner_store()?;
        (
            owner
                .owns_received(&record.handover)
                .map_err(ConnectedHostError::from)?,
            owner.outgoing(&work).map_err(ConnectedHostError::from)?,
        )
    };
    let pending = match pending {
        Some(offer) if !owned && offer.source == own && offer.target == record.handover.source => {
            let recovery = OwnershipStore::recover_generation_at(
                &host.root().join("ownership.sqlite3"),
                &own,
                &work,
                offer.generation,
            )
            .map_err(ConnectedHostError::from)?;
            if recovery.is_some_and(|recovery| recovery.activated) {
                fence_released(host.root(), pairs.get(id).as_deref(), &record).await;
                pairs.remove(id);
                return Ok(Outcome::Returned);
            }
            Some(offer)
        }
        None if owned => None,
        _ => return Err(Error::Refused),
    };
    // Before the destination, before any freeze or stop: what this pair
    // cannot carry back is refused while it still runs untouched.
    let pair = pairs.get(id);
    if pending.is_none() {
        pair.as_deref()
            .ok_or(Error::Handback(
                "there is no live Fusion pair for this transfer",
            ))?
            .eligibility()
            .await
            .map_err(Error::Handback)?;
    }
    let listed = host.directory().await?;
    let destination = select_destination(&listed, &record.handover.source, |candidate| {
        host.paired(candidate)
    })
    .ok_or_else(|| {
        Error::Handback(missing_destination(
            &listed,
            &record.handover.source,
            |candidate| host.paired(candidate),
        ))
    })?;
    let grant = destination
        .grant_id
        .clone()
        .ok_or(Error::Handback("the return grant is unavailable"))?;
    let retry = RetryDestination {
        host: destination.host_id.clone(),
        grant: grant.clone(),
    };
    let mut owner = host.owner_store()?;
    let mut on_event = |event| crate::keep_directory(event, directory);
    deliver_cancellations(
        host,
        stream,
        &mut owner,
        (destination, &grant),
        &mut on_event,
    )
    .await?;
    let mut channel = host
        .open_work_channel(stream, &destination.host_id, grant.clone(), &mut on_event)
        .await?;
    let mut stopped = false;
    let mut offered = pending.clone();
    let result = exchange_pair(
        &Exchange {
            host,
            settings,
            id,
            record: &record,
            retry: &retry,
            target: &destination.identity_spki,
        },
        &mut channel,
        &mut owner,
        pair.as_deref(),
        pending,
        (&mut stopped, &mut offered),
    )
    .await;
    let _ = channel.close().await;
    match result {
        Ok(()) => {
            drop(owner);
            fence_released(host.root(), pair.as_deref(), &record).await;
            pairs.remove(id);
            Ok(Outcome::Returned)
        }
        Err(error) => {
            // `State` is the only answer once the release committed.
            let mut released = false;
            let mut cancelled = true;
            if let Some(offer) = &offered {
                match owner.cancel_outgoing(offer) {
                    Ok(_) => {}
                    Err(TransferError::State) => {
                        released = true;
                        cancelled = false;
                    }
                    Err(_) => cancelled = false,
                }
            }
            drop(owner);
            if released {
                // Committed, only the destination's confirmation is missing:
                // fence the pair here and wait. Nothing starts.
                fence_released(host.root(), pair.as_deref(), &record).await;
                pairs.remove(id);
                eprintln!(
                    "Nano Fusion hand back is released, the sender has not confirmed: {error}"
                );
                return Ok(Outcome::Waiting);
            }
            if !cancelled {
                // Unresolved: the pair stays frozen (fail closed) until the
                // owner repeats the command or cancels it.
                eprintln!("Nano hand back stopped, ownership is unresolved: {error}");
                return Ok(Outcome::Waiting);
            }
            if stopped || offered.is_some() {
                let reopened = match &pair {
                    Some(pair) => {
                        pair.cancel_freeze().await;
                        pair.reopen().await
                    }
                    None => pairs.resume(host, account, settings, id).await,
                };
                if let Err(reopen) = reopened {
                    eprintln!(
                        "Nano could not reopen the Fusion pair of transfer {id} here: {reopen}"
                    );
                }
            } else if let Some(pair) = &pair {
                pair.cancel_freeze().await;
            }
            if pairs.contains(id) {
                eprintln!("Nano kept the Fusion pair of transfer {id} on this device, paused.");
            }
            Err(error)
        }
    }
}

/// Record the committed release in the pair's journal: through the live pair
/// when there is one, otherwise through a broker that only reads the journal
/// (after a restart no session exists to fence). Best effort and idempotent:
/// the ownership store, not the journal, is what stops this device.
async fn fence_released(root: &Path, pair: Option<&Pair>, record: &Admission) {
    if let Some(pair) = pair {
        if let Err(error) = pair.released().await {
            eprintln!("Nano Fusion: {error}");
        }
        return;
    }
    let transfer = record.handover.id;
    let Ok(live) = private_directory(
        &root
            .join("work")
            .join(transfer.to_string())
            .join("fusion-live"),
    ) else {
        return;
    };
    let Ok(store) = FileFusionStore::open(&live) else {
        return;
    };
    let broker = FusionBroker::new(Arc::new(OfflineHost), Arc::new(store), false);
    let (lead, _) = handoff::local_ids(transfer, false);
    if let Ok(work) = handoff::work_text(&record.handover.work_id) {
        let _ = broker
            .mark_transferred(&lead, &work, record.handover.generation)
            .await;
    }
}

/// Deliver every cancellation of an offer to this destination that it has
/// not yet acknowledged.
async fn deliver_cancellations(
    host: &ConnectedExecutionHost,
    stream: &mut HostEventStream,
    owner: &mut OwnershipStore<'_>,
    (destination, grant): (&ExecutionHost, &GrantId),
    on_event: &mut (dyn FnMut(RelayEvent) + Send),
) -> Result<(), Error> {
    let cancellations = owner
        .pending_cancellations()
        .map_err(ConnectedHostError::from)?;
    for cancellation in cancellations {
        if cancellation.handover().target != destination.identity_spki {
            continue;
        }
        let mut channel = host
            .open_work_channel(stream, &destination.host_id, grant.clone(), on_event)
            .await?;
        let delivered = channel.deliver_cancel(owner, cancellation).await;
        let _ = channel.close().await;
        delivered?;
    }
    Ok(())
}

#[derive(Debug, PartialEq, Eq)]
pub(crate) enum CancelOutcome {
    /// No return was pending and the work already runs here.
    Nothing,
    /// The offer is cancelled, so this device owns the work. `reopened` says
    /// whether its native session runs again, `awaiting_delivery` whether the
    /// sender has still to be told. A later command delivers it again.
    Kept {
        reopened: bool,
        awaiting_delivery: bool,
    },
    /// The release committed, so a cancellation is impossible. Nothing was
    /// started here; `activated` is the destination's confirmation, if any.
    Released { activated: bool },
}

/// Abandon a fenced return that was never released and keep the work here.
/// `directory` receives relay events the caller must still apply.
pub(crate) async fn cancel_return(
    hosting: &Hosting<'_>,
    stream: &mut HostEventStream,
    running: &mut native::Sessions,
    id: CommandId,
    directory: &mut Vec<RelayEvent>,
) -> Result<CancelOutcome, Error> {
    let live = running.contains(id);
    let (host, account, settings, model_relay) = (
        hosting.host,
        hosting.account,
        hosting.settings,
        hosting.model_relay,
    );
    cancel_core(
        hosting,
        stream,
        id,
        directory,
        live,
        async || match crate::resume_work(host, account, settings, model_relay, running, id).await {
            Ok(()) => true,
            Err(error) => {
                eprintln!("Nano could not reopen transfer {id} here: {error}");
                false
            }
        },
    )
    .await
}

/// The same cancellation for a received Fusion pair. Reopening starts both
/// sessions again, paused as the freeze left them; after a restart there is
/// no pair in memory, so the accepted transfer is resumed from disk.
pub(crate) async fn cancel_return_pair(
    hosting: &Hosting<'_>,
    stream: &mut HostEventStream,
    pairs: &mut Pairs,
    id: CommandId,
    directory: &mut Vec<RelayEvent>,
) -> Result<CancelOutcome, Error> {
    let live = pairs.contains(id);
    let (host, account, settings) = (hosting.host, hosting.account, hosting.settings);
    let pair = pairs.get(id);
    cancel_core(hosting, stream, id, directory, live, async || {
        let reopened = match &pair {
            Some(pair) => {
                pair.cancel_freeze().await;
                pair.reopen().await
            }
            None => pairs.resume(host, account, settings, id).await,
        };
        match reopened {
            Ok(()) => true,
            Err(error) => {
                eprintln!("Nano could not reopen the Fusion pair of transfer {id} here: {error}");
                false
            }
        }
    })
    .await
}

async fn cancel_core(
    hosting: &Hosting<'_>,
    stream: &mut HostEventStream,
    id: CommandId,
    directory: &mut Vec<RelayEvent>,
    live: bool,
    reopen: impl AsyncFnOnce() -> bool,
) -> Result<CancelOutcome, Error> {
    let (host, settings) = (hosting.host, hosting.settings);
    let record = crate::admitted(host, settings, id)?;
    let work = record.handover.work_id.clone();
    let own = host.identity().spki().clone();
    let mut owner = host.owner_store()?;
    let owned = owner
        .owns_received(&record.handover)
        .map_err(ConnectedHostError::from)?;
    let pending = owner.outgoing(&work).map_err(ConnectedHostError::from)?;
    let mut cancelled_now = false;
    if let Some(offer) = pending {
        if owned || offer.source != own || offer.target != record.handover.source {
            return Err(Error::Refused);
        }
        match owner.cancel_outgoing(&offer) {
            Ok(_) => cancelled_now = true,
            // The only answer after the release: ask for status, start nothing.
            Err(TransferError::State) => {
                let db = host.root().join("ownership.sqlite3");
                let activated =
                    OwnershipStore::recover_generation_at(&db, &own, &work, offer.generation)
                        .ok()
                        .flatten()
                        .is_some_and(|recovery| recovery.activated);
                return Ok(CancelOutcome::Released { activated });
            }
            Err(other) => return Err(ConnectedHostError::from(other).into()),
        }
    } else if !owned {
        return Err(Error::Refused);
    }
    drop(owner);
    let reopened = live || reopen().await;
    // Only now, best effort: a slow or absent sender must never keep the work
    // stopped on this device.
    let mut owner = host.owner_store()?;
    let awaiting_delivery =
        !deliver_to_sender(hosting, stream, &mut owner, &record, directory).await;
    if live && !cancelled_now {
        return Ok(CancelOutcome::Nothing);
    }
    Ok(CancelOutcome::Kept {
        reopened,
        awaiting_delivery,
    })
}

/// Best effort: tell the sender about cancellations it has not acknowledged.
/// True once none is left waiting for it.
async fn deliver_to_sender(
    hosting: &Hosting<'_>,
    stream: &mut HostEventStream,
    owner: &mut OwnershipStore<'_>,
    record: &Admission,
    directory: &mut Vec<RelayEvent>,
) -> bool {
    let host = hosting.host;
    let sender = &record.handover.source;
    let waiting = |owner: &OwnershipStore<'_>| {
        owner
            .pending_cancellations()
            .map(|all| all.iter().any(|item| &item.handover().target == sender))
            .unwrap_or(true)
    };
    if !waiting(&*owner) {
        return true;
    }
    let Ok(listed) = host.directory().await else {
        return false;
    };
    let Some(destination) = select_destination(&listed, sender, |candidate| host.paired(candidate))
    else {
        return false;
    };
    let Some(grant) = destination.grant_id.clone() else {
        return false;
    };
    let mut on_event = |event| crate::keep_directory(event, directory);
    let delivered =
        deliver_cancellations(host, stream, owner, (destination, &grant), &mut on_event).await;
    delivered.is_ok() && !waiting(&*owner)
}

struct Exchange<'a> {
    host: &'a ConnectedExecutionHost,
    settings: &'a Settings,
    id: CommandId,
    record: &'a Admission,
    retry: &'a RetryDestination,
    target: &'a Spki,
}

async fn exchange(
    context: &Exchange<'_>,
    channel: &mut WorkChannel<'_>,
    owner: &mut OwnershipStore<'_>,
    running: &mut native::Sessions,
    pending: Option<Handover>,
    (stopped, offered): (&mut bool, &mut Option<Handover>),
) -> Result<(), Error> {
    let root = context.host.root();
    let returns = private_directory(&root.join("returns"))?;
    let parent = private_directory(&returns.join(context.id.to_string()))?;
    let (offer, kind) = match pending {
        Some(offer) => {
            let source = parent.join(hex(&offer.manifest_sha256));
            let kind = if let Ok(route) =
                verify_native_checkpoint(&source, &offer.manifest_sha256).await
            {
                channel.probe_native(route).await?;
                ReturnCheckpoint::Native(route)
            } else {
                ReturnCheckpoint::Single
            };
            (offer, kind)
        }
        None => {
            let prepared = context
                .settings
                .native
                .prepare(root, context.id, context.record.handover.manifest_sha256)
                .await?;
            let git = GitRunner::resolve(private_directory(&root.join("git-hooks"))?)
                .map_err(|_| Error::Handback("Git is unavailable on this device"))?;
            let staging = tempfile::tempdir_in(&parent).map_err(|_| Error::Local)?;
            let attached = attachments(&prepared)?;
            let sources = attached
                .iter()
                .map(|(id, path, source)| AttachmentSource { id, path, source })
                .collect::<Vec<_>>();
            // Fail early, while the session still runs, on a project that a
            // capture would refuse.
            preflight_git_work(&git, &prepared.project_path)
                .await
                .map_err(|_| Error::Handback("the project cannot be captured as it is"))?;
            // The mode this exact native process ran with, read before the
            // quiesce removes the session. It can only be at or below the
            // signed mode, and the snapshot never claims more than that.
            let mode = running
                .permission(context.id)
                .map(|live| snapshot_mode(live, prepared.permission_mode))
                .ok_or(Error::Handback(
                    "there is no live session for this transfer",
                ))?;
            let history = running.history_path(context.id).ok_or(Error::Startup)?;
            let (kind, producer, profile) = if let Some(previous) = &prepared.native {
                let profile = if previous.format == NativeHistoryFormat::ClaudeTranscriptV1 {
                    None
                } else {
                    Some(
                        work_checkpoint::managed_native_profile(root, previous.format)
                            .map_err(|_| Error::Startup)?,
                    )
                };
                let producer = match previous.format {
                    NativeHistoryFormat::ClaudeTranscriptV1 => {
                        verify_claude_transcript(&history, &prepared.native_id)
                            .map_err(|_| Error::Startup)?;
                        piui_runtime::workspace_runtime::claude_work_installation(root).await
                    }
                    NativeHistoryFormat::CodexRolloutV1 => {
                        work_checkpoint::verify_codex_rollout(
                            &history,
                            previous,
                            &prepared.native_id,
                        )
                        .map_err(|_| Error::Startup)?;
                        piui_runtime::workspace_runtime::codex_work_installation(
                            root,
                            profile.as_deref(),
                        )
                        .await
                    }
                    NativeHistoryFormat::AntigravityConversationV1 => {
                        work_checkpoint::verify_antigravity_database(&history, &prepared.native_id)
                            .map_err(|_| Error::Startup)?;
                        piui_runtime::workspace_runtime::antigravity_work_installation(
                            profile.as_deref().ok_or(Error::Startup)?,
                        )
                        .await
                    }
                };
                let mut producer = producer.map_err(|_| Error::Startup)?;
                producer
                    .rollout_file_name
                    .clone_from(&previous.rollout_file_name);
                let permission_mode =
                    piui_runtime::work_checkpoint::NativeWorkPermission::parse(mode.as_str())
                        .ok_or(Error::Startup)?;
                let route = NativeWorkRoute::from_manifest(&producer, permission_mode);
                channel.probe_native(route).await?;
                (ReturnCheckpoint::Native(route), Some(producer), profile)
            } else {
                (ReturnCheckpoint::Single, None, None)
            };
            // Set first: a failed stop can end the session, and the owner
            // still holds the work, so the caller must reopen it.
            *stopped = true;
            running
                .quiesce(context.id, &prepared.native_id, &history)
                .await?;
            // A read-only snapshot stays a version 1 manifest, which receivers
            // read as read-only; any other mode is named in a version 2 one.
            let captured = match (kind, producer.as_ref(), mode) {
                (ReturnCheckpoint::Native(route), Some(producer), _) => {
                    if let Some(profile) = &profile {
                        let received = &context.record.handover;
                        let generation =
                            received.generation.checked_add(1).ok_or(Error::Startup)?;
                        work_checkpoint::retire_managed_native_history(
                            profile,
                            producer,
                            &prepared.native_id,
                            &history,
                            native::managed_generation(&received.work_id, generation)?,
                        )
                        .map_err(|_| Error::Startup)?;
                    }
                    let backing = tempfile::tempdir_in(&parent).map_err(|_| Error::Local)?;
                    let source = match route.format {
                        NativeHistoryFormat::ClaudeTranscriptV1 => {
                            verify_claude_transcript(&history, &prepared.native_id)
                                .map_err(|_| Error::Startup)?;
                            history.clone()
                        }
                        NativeHistoryFormat::CodexRolloutV1 => {
                            work_checkpoint::verify_codex_rollout(
                                &history,
                                producer,
                                &prepared.native_id,
                            )
                            .map_err(|_| Error::Startup)?;
                            history.clone()
                        }
                        NativeHistoryFormat::AntigravityConversationV1 => {
                            work_checkpoint::snapshot_antigravity_database(
                                &history,
                                &prepared.native_id,
                                backing.path(),
                            )
                            .map_err(|_| Error::Startup)?
                        }
                    };
                    capture_git_native_work(
                        &git,
                        &prepared.project_path,
                        NativeCapture {
                            producer,
                            permission_mode: route.permission_mode,
                            native_id: &prepared.native_id,
                            history: &source,
                        },
                        &sources,
                        staging.path(),
                    )
                    .await
                }
                (ReturnCheckpoint::Single, _, Permission::ReadOnly) => {
                    capture_git_work(
                        &git,
                        &prepared.project_path,
                        &prepared.native_id,
                        &prepared.native_path,
                        &sources,
                        staging.path(),
                    )
                    .await
                }
                (ReturnCheckpoint::Single, _, mode) => {
                    capture_git_work_v2(
                        &git,
                        &prepared.project_path,
                        &prepared.native_id,
                        &prepared.native_path,
                        &sources,
                        staging.path(),
                        PermissionMode::from(mode),
                    )
                    .await
                }
                _ => return Err(Error::Startup),
            };
            let sealed = captured
                .map_err(|_| Error::Handback("the final checkpoint could not be captured"))?;
            publish(&parent, staging.path(), &sealed.manifest_sha256, kind).await?;
            // The write is durable before the fence below can name it.
            let offer = owner
                .offer(
                    &context.record.handover.work_id,
                    context.target,
                    sealed.manifest_sha256,
                )
                .map_err(ConnectedHostError::from)?;
            (offer, kind)
        }
    };
    stage_and_release(context, channel, owner, offer, &parent, offered, kind).await
}

#[derive(Clone, Copy)]
enum ReturnCheckpoint {
    Single,
    Fusion,
    Native(NativeWorkRoute),
}

impl ReturnCheckpoint {
    async fn verify(self, source: &Path, digest: &[u8; 32]) -> Result<(), Error> {
        match self {
            Self::Single => verify_checkpoint(source, digest).await?,
            Self::Fusion => verify_checkpoint_with_fusion(source, digest).await?,
            Self::Native(route) => {
                if verify_native_checkpoint(source, digest).await? != route {
                    return Err(Error::Startup);
                }
            }
        }
        Ok(())
    }
}

/// Make the sealed checkpoint durable below the return directory, under the
/// name of its digest. An existing one is verified, never overwritten.
async fn publish(
    parent: &Path,
    staging: &Path,
    digest: &[u8; 32],
    checkpoint: ReturnCheckpoint,
) -> Result<(), Error> {
    let source = parent.join(hex(digest));
    if source.try_exists().map_err(|_| Error::Local)? {
        checkpoint.verify(&source, digest).await?;
    } else {
        fs::rename(staging, &source).map_err(|_| Error::Local)?;
        #[cfg(unix)]
        fs::File::open(parent)
            .and_then(|directory| directory.sync_all())
            .map_err(|_| Error::Local)?;
    }
    Ok(())
}

/// The part every return shares once the offer fenced the source: verify the
/// sealed checkpoint again, remember the destination, stage it on the peer
/// and release. The release is the atomic fence of the whole work.
async fn stage_and_release(
    context: &Exchange<'_>,
    channel: &mut WorkChannel<'_>,
    owner: &mut OwnershipStore<'_>,
    offer: Handover,
    parent: &Path,
    offered: &mut Option<Handover>,
    checkpoint: ReturnCheckpoint,
) -> Result<(), Error> {
    *offered = Some(offer.clone());
    let source: PathBuf = parent.join(hex(&offer.manifest_sha256));
    checkpoint.verify(&source, &offer.manifest_sha256).await?;
    owner
        .remember_destination(&offer, context.target, context.retry)
        .map_err(ConnectedHostError::from)?;
    let ready = channel.stage_on_peer(owner, &offer, &source).await?;
    channel.release_after_stop(owner, &offer, &ready).await?;
    Ok(())
}

/// The sealed pair: one worktree, one journal, the lead's and the sidekick's
/// histories, all quiescent, captured as one version 3 checkpoint and
/// published exactly as a plain one. Only reached after the return was
/// accepted for this pair, so the destination preflight already passed.
async fn exchange_pair(
    context: &Exchange<'_>,
    channel: &mut WorkChannel<'_>,
    owner: &mut OwnershipStore<'_>,
    pair: Option<&Pair>,
    pending: Option<Handover>,
    (stopped, offered): (&mut bool, &mut Option<Handover>),
) -> Result<(), Error> {
    if !channel.probe_capabilities().await?.supports_fusion() {
        return Err(Error::Handback(
            "the sending Desktop cannot receive a Fusion pair on this connection",
        ));
    }
    let root = context.host.root();
    let returns = private_directory(&root.join("returns"))?;
    let parent = private_directory(&returns.join(context.id.to_string()))?;
    let offer = match pending {
        Some(offer) => offer,
        None => {
            let pair = pair.ok_or(Error::Handback(
                "there is no live Fusion pair for this transfer",
            ))?;
            let prepared = prepare_installed_checkpoint(
                &context.settings.native.node,
                &context.settings.native.cli,
                root,
                &context.id.to_string(),
                context.record.handover.manifest_sha256,
            )
            .await
            .map_err(|_| Error::Startup)?;
            let git = GitRunner::resolve(private_directory(&root.join("git-hooks"))?)
                .map_err(|_| Error::Handback("Git is unavailable on this device"))?;
            let staging = tempfile::tempdir_in(&parent).map_err(|_| Error::Local)?;
            let attached = attachments(&prepared)?;
            let sources = attached
                .iter()
                .map(|(id, path, source)| AttachmentSource { id, path, source })
                .collect::<Vec<_>>();
            preflight_git_work(&git, &prepared.project_path)
                .await
                .map_err(|_| Error::Handback("the project cannot be captured as it is"))?;
            // Set first: a failed stop can end a session, and the owner still
            // holds the work, so the caller must reopen it.
            *stopped = true;
            let sealed = pair.quiesce().await.map_err(Error::Handback)?;
            // Pairs run and return read-only here (see `handoff::admit`).
            let capture = FusionCapture {
                journal: &sealed.journal,
                sidekick: sealed
                    .sidekick
                    .as_ref()
                    .map(|sidekick| FusionSidekickCapture {
                        session_id: &sidekick.session_id,
                        native_id: &sidekick.native_id,
                        history: &sidekick.history,
                        permission_mode: PermissionMode::ReadOnly,
                    }),
            };
            let captured = capture_git_fusion_work(
                &git,
                &prepared.project_path,
                &prepared.native_id,
                &prepared.native_path,
                &sources,
                staging.path(),
                PermissionMode::ReadOnly,
                &capture,
            )
            .await
            .map_err(|_| Error::Handback("the final checkpoint could not be captured"))?;
            // A journal that moved after the export cancels the return.
            pair.verify_unchanged().await.map_err(Error::Handback)?;
            publish(
                &parent,
                staging.path(),
                &captured.manifest_sha256,
                ReturnCheckpoint::Fusion,
            )
            .await?;
            owner
                .offer(
                    &context.record.handover.work_id,
                    context.target,
                    captured.manifest_sha256,
                )
                .map_err(ConnectedHostError::from)?
        }
    };
    stage_and_release(
        context,
        channel,
        owner,
        offer,
        &parent,
        offered,
        ReturnCheckpoint::Fusion,
    )
    .await
}

/// The attachments that came with the work, named by their portable paths.
fn attachments(prepared: &PreparedCheckpoint) -> Result<Vec<(String, String, PathBuf)>, Error> {
    let stage = prepared
        .native_path
        .parent()
        .and_then(Path::parent)
        .ok_or(Error::Startup)?;
    let base = stage.join("attachments");
    prepared
        .attachments
        .iter()
        .map(|attachment| {
            let path = attachment
                .path
                .strip_prefix(&base)
                .ok()
                .and_then(portable)
                .ok_or(Error::Startup)?;
            Ok((attachment.id.clone(), path, attachment.path.clone()))
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use piui_remote_host::identity::IdentityKey;
    use piui_remote_host::ids::{AccountId, DeviceId, GrantId, HostId};
    use piui_runtime::fusion::transfer::TransferRefusal;
    use piui_runtime::workspace_runtime::PermissionMode as RuntimeMode;

    use super::*;
    use crate::fusion_local::handoff::tests as pair;

    fn device(spki: &Spki, name: &str, online: bool, grant: bool) -> ExecutionHost {
        ExecutionHost {
            host_id: HostId::parse("hst_AAECAwQFBgcICQoLDA0ODw").unwrap(),
            device_id: DeviceId::parse("dev_EBESExQVFhcYGRobHB0eHw").unwrap(),
            name: name.to_owned(),
            identity_spki: spki.clone(),
            online,
            grant_id: grant.then(|| GrantId::generate().unwrap()),
        }
    }

    #[test]
    fn only_the_paired_online_sender_is_a_return_destination() {
        let sender = IdentityKey::generate().unwrap();
        let other = IdentityKey::generate().unwrap();
        let sender = sender.spki();
        let other = other.spki();
        let always = |_: &ExecutionHost| true;

        // A look-alike name or a different key is never chosen.
        let listing = vec![
            device(other, "Desktop", true, true),
            device(sender, "Desktop", true, true),
        ];
        let chosen = select_destination(&listing, sender, always).unwrap();
        assert_eq!(&chosen.identity_spki, sender);
        assert!(select_destination(&listing[..1], sender, always).is_none());

        // The sender must be online, hold a grant and be pinned locally.
        assert!(select_destination(&[device(sender, "d", false, true)], sender, always).is_none());
        assert!(select_destination(&[device(sender, "d", true, false)], sender, always).is_none());
        assert!(
            select_destination(&[device(sender, "d", true, true)], sender, |_| false).is_none()
        );

        // Two registrations under one key are ambiguous, not a free choice.
        let twice = vec![
            device(sender, "a", true, true),
            device(sender, "b", true, true),
        ];
        assert!(select_destination(&twice, sender, always).is_none());
    }

    #[test]
    fn a_missing_destination_names_its_exact_cause() {
        let sender = IdentityKey::generate().unwrap();
        let other = IdentityKey::generate().unwrap();
        let sender = sender.spki();
        fn cause(listing: &[ExecutionHost], sender: &Spki, paired: bool) -> &'static str {
            missing_destination(listing, sender, |_| paired)
        }

        assert!(
            cause(&[device(other.spki(), "d", true, true)], sender, true).contains("no device")
        );
        assert!(cause(&[device(sender, "d", false, true)], sender, true).contains("offline"));
        let twice = [
            device(sender, "a", true, true),
            device(sender, "b", true, true),
        ];
        assert!(cause(&twice, sender, true).contains("two registrations"));
        // Unpaired, by the relay's grant list or by the local pin, points at pair-return.
        assert!(cause(&[device(sender, "d", true, false)], sender, true).contains("pair-return"));
        assert!(cause(&[device(sender, "d", true, true)], sender, false).contains("pair-return"));
        // Every check passed: only the grant itself can still be missing.
        assert_eq!(
            cause(&[device(sender, "d", true, true)], sender, true),
            "the return grant is unavailable"
        );
    }

    #[test]
    fn the_snapshot_never_claims_more_than_the_session_ran_with() {
        // The regression: a read-only session of full-access work used to be
        // captured as full access, handing the sender a mode it never had.
        assert_eq!(
            snapshot_mode(Permission::ReadOnly, PermissionMode::FullAccess),
            Permission::ReadOnly
        );
        assert_eq!(
            snapshot_mode(Permission::ReadOnly, PermissionMode::Native),
            Permission::ReadOnly
        );
        assert_eq!(
            snapshot_mode(Permission::FullAccess, PermissionMode::FullAccess),
            Permission::FullAccess
        );
        // A session cannot exceed the signature either.
        assert_eq!(
            snapshot_mode(Permission::FullAccess, PermissionMode::ReadOnly),
            Permission::ReadOnly
        );
        assert_eq!(
            snapshot_mode(Permission::Native, PermissionMode::FullAccess),
            Permission::Native
        );
    }

    #[test]
    fn digest_and_attachment_names_are_portable() {
        assert_eq!(hex(&[0xab; 32]), "ab".repeat(32));
        assert_eq!(
            portable(Path::new("notes").join("a.txt").as_path()).as_deref(),
            Some("notes/a.txt")
        );
    }

    #[tokio::test]
    async fn a_committed_release_is_fenced_in_the_journal_after_a_restart_without_a_live_pair() {
        // After a restart no session or broker exists, but the ownership
        // store may already have committed the release. The journal must say
        // so, however often the recovery runs, and the pair never resumes.
        let (moved, _target) = pair::moved();
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().canonicalize().unwrap();
        let transfer = moved.offer.id;
        let work = private_directory(&root.join("work")).unwrap();
        let work = private_directory(&work.join(transfer.to_string())).unwrap();
        let live = private_directory(&work.join("fusion-live")).unwrap();

        let doc = pair::document(RuntimeMode::ReadOnly, None);
        let staged = pair::staged(&doc, None);
        let admitted = handoff::admit(&staged.prepared, &pair::modes()).unwrap();
        let plan = handoff::rebase(transfer, "nano-local".into(), &admitted).unwrap();
        let lead = plan.lead_session_id.clone();
        let adopted = admitted.rebased(&plan).unwrap();
        let broker = FusionBroker::new(
            Arc::new(OfflineHost),
            Arc::new(FileFusionStore::open(&live).unwrap()),
            false,
        );
        broker.import_transferred(adopted).await.unwrap();
        drop(broker);

        let record = Admission {
            handover: moved.offer.clone(),
            account: AccountId::parse("headless-test").unwrap(),
            workspace: "workspace".into(),
            permission: Permission::default(),
        };
        let reopened = || {
            FusionBroker::new(
                Arc::new(OfflineHost),
                Arc::new(FileFusionStore::open(&live).unwrap()),
                false,
            )
        };
        // Before the fence the pair is movable; after it, never again.
        assert!(reopened().transfer_eligibility(&lead).await.is_ok());
        fence_released(&root, None, &record).await;
        fence_released(&root, None, &record).await;
        let restarted = reopened();
        assert_eq!(
            restarted.freeze_for_transfer(&lead).await.err(),
            Some(TransferRefusal::Fenced)
        );
        assert_eq!(
            restarted.transfer_eligibility(&lead).await.err(),
            Some(TransferRefusal::Fenced)
        );
        // A different transfer's record cannot rewrite the fence.
        let mut elsewhere = record;
        elsewhere.handover.generation += 1;
        fence_released(&root, None, &elsewhere).await;
        assert_eq!(
            reopened().freeze_for_transfer(&lead).await.err(),
            Some(TransferRefusal::Fenced)
        );
    }
}
