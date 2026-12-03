//! Opt-in connected transfer operations for a local Nano Desktop controller.
//! A relay directory entry alone never grants access to a destination.

use std::sync::{Arc, Mutex};

use piui_nano::NanoError;
use piui_nano::connected_host::ConnectedExecutionHost;
use piui_nano::execution_hosts::HostRelayError;
use piui_nano::execution_pairing::{ControllerPairingPrompt, ExecutionPairingRelay};
use piui_nano::status::NanoAccountStatusV1;
use piui_remote_host::ids::{GrantId, HostId};
use piui_remote_host::work_transfer::{Handover, OutgoingRecovery, RetryDestination};
use serde::{Deserialize, Serialize};
use tauri::{AppHandle, Emitter, State, Url};
use tokio::sync::{mpsc, oneshot};
use uuid::Uuid;

use crate::state::HostState;
use crate::workspace_api::WorkspaceError;
use crate::workspace_api::work_transfer::{
    CheckpointWait as MoveWait, FusionMove, FusionMoveKind, GIT_STATE,
};

use super::{NanoHost, background_receive, browser};
use crate::workspace_api::work_transfer::SealedNanoWork;

#[derive(Clone, Copy, Debug, Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum ConnectedWorkError {
    SafeMode,
    SignInRequired,
    Unavailable,
    Unpaired,
    Busy,
    Invalid,
    /// The project has a Git operation or a file path the move cannot carry.
    GitState,
    /// A Fusion chat whose pair cannot move: not a Nano lead with a Nano
    /// sidekick in one folder, or a model this account is not entitled to.
    UnsupportedPair,
    /// The destination does not restore a Fusion pair (an older build). It is
    /// found before anything is frozen or stopped here.
    PeerWithoutFusion,
    /// The paired receiver cannot currently start this native provider.
    NativeDestinationUnavailable,
}

impl ConnectedWorkError {
    fn for_move_v1(self) -> Self {
        match self {
            Self::NativeDestinationUnavailable => Self::Unavailable,
            other => other,
        }
    }
}

/// Official local login for the separate provider profile used by transfers.
#[derive(Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum TransferNativeProvider {
    Codex,
    Antigravity,
}

#[tauri::command]
pub async fn nano_execution_native_sign_in_v1(
    state: State<'_, HostState>,
    provider: TransferNativeProvider,
) -> Result<(), ConnectedWorkError> {
    if state.safe_mode {
        return Err(ConnectedWorkError::SafeMode);
    }
    let root = state
        .workspace
        .execution_host_root()
        .map_err(|_| ConnectedWorkError::Unavailable)?;
    let format = match provider {
        TransferNativeProvider::Codex => piui_contracts::native_work::HistoryFormat::CodexRolloutV1,
        TransferNativeProvider::Antigravity => {
            piui_contracts::native_work::HistoryFormat::AntigravityConversationV1
        }
    };
    tauri::async_runtime::spawn_blocking(move || {
        let profile = piui_runtime::work_checkpoint::managed_native_profile(&root, format)
            .map_err(|_| ConnectedWorkError::Unavailable)?;
        let (launch, environment) =
            piui_runtime::workspace_runtime::resolve_work_vendor_login(format, &profile)
                .map_err(|_| ConnectedWorkError::NativeDestinationUnavailable)?;
        crate::terminal::open(&launch.program, &launch.args, &profile, &environment)
            .map_err(|_| ConnectedWorkError::Unavailable)
    })
    .await
    .map_err(|_| ConnectedWorkError::Unavailable)?
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ConnectedDevice {
    id: HostId,
    name: String,
    online: bool,
    paired: bool,
    grant: Option<GrantId>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct MoveWork {
    session_id: String,
    target: HostId,
    grant: GrantId,
    attachment_ids: Vec<String>,
}

#[derive(Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum MoveOutcome {
    Moved,
    StillOnThisDevice,
    WaitingForActivation,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct MoveRecovery {
    state: MoveOutcome,
    target: Option<HostId>,
    grant: Option<GrantId>,
}

const PAIRING_PROMPT: &str = "piui://nano-execution-pairing-v1";

#[derive(Default)]
pub(super) struct DesktopPairing(Mutex<Option<PairAttempt>>);

#[derive(Default)]
pub(super) struct CheckpointWait(Mutex<Option<(String, oneshot::Sender<()>)>>);

struct WaitingCheckpoint<'a>(&'a CheckpointWait);

impl Drop for WaitingCheckpoint<'_> {
    fn drop(&mut self) {
        if let Ok(mut slot) = self.0.0.lock() {
            *slot = None;
        }
    }
}

struct ActivePair<'a>(&'a DesktopPairing, Uuid);

impl Drop for ActivePair<'_> {
    fn drop(&mut self) {
        if let Ok(mut state) = self.0.0.lock()
            && state.as_ref().is_some_and(|current| current.id == self.1)
        {
            *state = None;
        }
    }
}

struct PairAttempt {
    id: Uuid,
    cancel: Option<oneshot::Sender<()>>,
    confirm: Option<oneshot::Sender<bool>>,
}

#[derive(Clone, Serialize)]
#[serde(
    tag = "type",
    rename_all = "kebab-case",
    rename_all_fields = "camelCase"
)]
enum PairPrompt {
    Code {
        attempt_id: Uuid,
        code: String,
    },
    Confirm {
        attempt_id: Uuid,
        fingerprint: String,
    },
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct PairDecision {
    attempt_id: Uuid,
    accept: bool,
}

#[tauri::command]
pub async fn nano_execution_pair_v1(
    app: AppHandle,
    host: State<'_, Arc<NanoHost>>,
    state: State<'_, HostState>,
    target: HostId,
) -> Result<(), ConnectedWorkError> {
    let _operation = execution_turn(&host).await?;
    let mut connected = connect(&host, &state).await?;
    let mut stream = connected.stream().await.map_err(relay_error)?;
    let directory = connected.directory().await.map_err(relay_error)?;
    if target == connected.registration().host_id
        || !directory
            .iter()
            .any(|row| row.host_id == target && row.online)
    {
        return Err(ConnectedWorkError::Unavailable);
    }
    let attempt = Uuid::new_v4();
    let (cancel, cancelled) = oneshot::channel();
    {
        let mut state = host
            .connected_pairing
            .0
            .lock()
            .map_err(|_| ConnectedWorkError::Busy)?;
        if state.is_some() {
            return Err(ConnectedWorkError::Busy);
        }
        *state = Some(PairAttempt {
            id: attempt,
            cancel: Some(cancel),
            confirm: None,
        });
    }
    let _attempt = ActivePair(&host.connected_pairing, attempt);
    let (prompts, mut messages) = mpsc::unbounded_channel();
    let (relay, identity, _, store) = connected.pairing_context();
    let mut pairing = ExecutionPairingRelay::new(relay, &mut stream, |_| {});
    let run = pairing.pair_controller(store, identity, target, &prompts, cancelled);
    tokio::pin!(run);

    loop {
        tokio::select! {
            result = &mut run => break result.map(|_| ()).map_err(|_| ConnectedWorkError::Unavailable),
            Some(prompt) = messages.recv() => {
                let event = match prompt {
                    ControllerPairingPrompt::ShowCode(code) => PairPrompt::Code {
                        attempt_id: attempt, code: code.to_string(),
                    },
                    ControllerPairingPrompt::ConfirmTarget { fingerprint, answer } => {
                        let mut current = host.connected_pairing.0.lock().map_err(|_| ConnectedWorkError::Busy)?;
                        if let Some(current) = current.as_mut().filter(|current| current.id == attempt) {
                            current.confirm = Some(answer);
                        }
                        PairPrompt::Confirm { attempt_id: attempt, fingerprint }
                    }
                };
                if app.emit_to("main", PAIRING_PROMPT, event).is_err() {
                    break Err(ConnectedWorkError::Unavailable);
                }
            }
        }
    }
}

#[tauri::command]
pub fn nano_execution_pair_decision_v1(
    host: State<'_, Arc<NanoHost>>,
    decision: PairDecision,
) -> Result<(), ConnectedWorkError> {
    host.live_account().map_err(account_error)?;
    let mut current = host
        .connected_pairing
        .0
        .lock()
        .map_err(|_| ConnectedWorkError::Busy)?;
    let attempt = current
        .as_mut()
        .filter(|current| current.id == decision.attempt_id)
        .ok_or(ConnectedWorkError::Invalid)?;
    if let Some(answer) = attempt.confirm.take() {
        answer
            .send(decision.accept)
            .map_err(|_| ConnectedWorkError::Invalid)?;
    } else if !decision.accept {
        attempt
            .cancel
            .take()
            .ok_or(ConnectedWorkError::Invalid)?
            .send(())
            .map_err(|_| ConnectedWorkError::Invalid)?;
    } else {
        return Err(ConnectedWorkError::Invalid);
    }
    Ok(())
}

#[tauri::command]
pub fn nano_execution_sign_in_v1(
    host: State<'_, Arc<NanoHost>>,
) -> Result<NanoAccountStatusV1, ConnectedWorkError> {
    let account = host.live_account().map_err(account_error)?;
    let allow_loopback = host.allow_loopback_http();
    account
        .begin_execution_host_sign_in(Box::new(move |url: &Url| {
            browser::open_external(url, allow_loopback)
        }))
        .map_err(account_error)
}

#[tauri::command]
pub async fn nano_execution_devices_v1(
    host: State<'_, Arc<NanoHost>>,
    state: State<'_, HostState>,
) -> Result<Vec<ConnectedDevice>, ConnectedWorkError> {
    let _operation = execution_turn(&host).await?;
    let connected = connect(&host, &state).await?;
    let directory = connected.directory().await.map_err(relay_error)?;
    Ok(directory
        .into_iter()
        .filter_map(|device| {
            if device.host_id == connected.registration().host_id {
                return None;
            }
            let paired = connected.paired(&device);
            Some(ConnectedDevice {
                id: device.host_id,
                name: device.name,
                online: device.online,
                grant: device.grant_id.filter(|_| paired),
                paired,
            })
        })
        .collect())
}

#[tauri::command]
pub async fn nano_execution_recovery_v1(
    state: State<'_, HostState>,
    session_id: String,
) -> Result<Option<MoveRecovery>, ConnectedWorkError> {
    let workspace = state.workspace.clone();
    let recovered_session = session_id.clone();
    let recovery =
        tokio::task::spawn_blocking(move || workspace.local_transfer_recovery(&recovered_session))
            .await
            .map_err(|_| ConnectedWorkError::Unavailable)?
            .map_err(|_| ConnectedWorkError::Unavailable)?;
    if recovery.as_ref().is_some_and(|recovery| recovery.released) {
        // A Fusion pair whose release the ownership store committed is fenced
        // in the broker too (idempotent; nothing resumes). An offer that was
        // never released is not: it can still be cancelled and the pair is
        // still this device's.
        state.workspace.reconcile_fusion_release(&session_id).await;
    }
    Ok(recovery.map(|recovery| {
        let state = if recovery.activated {
            MoveOutcome::Moved
        } else {
            MoveOutcome::WaitingForActivation
        };
        match recovery.destination {
            Some(destination) => MoveRecovery {
                state,
                target: Some(destination.host),
                grant: Some(destination.grant),
            },
            None => MoveRecovery {
                state,
                target: None,
                grant: None,
            },
        }
    }))
}

/// What the ownership store says about a move this device already sealed.
#[derive(Debug, Eq, PartialEq)]
enum RetryPlan {
    /// The destination already proved Active: nothing to send, nothing to run.
    Done,
    /// Send the sealed checkpoint again exactly as it was sealed. `released`:
    /// the durable release exists, so it can no longer be cancelled.
    Resend { released: bool },
}

fn retry_plan(recovery: &OutgoingRecovery) -> RetryPlan {
    if recovery.activated {
        RetryPlan::Done
    } else {
        RetryPlan::Resend {
            released: recovery.released,
        }
    }
}

/// What a send that returned an error left behind, read from the ownership
/// store. A lost reply (Ready, Active) can hide a committed release, so the
/// error alone never says the work is still here.
#[derive(Debug, Eq, PartialEq)]
enum FailedSend {
    /// The cancellation is committed: the work is usable here again.
    Cancelled,
    /// The release is durable: the destination owns the work.
    Released,
    /// Neither is known: stay stopped and sealed, resume nothing.
    Unknown,
}

fn failed_send(cancelled: bool, recovery: Option<&OutgoingRecovery>) -> FailedSend {
    if cancelled {
        FailedSend::Cancelled
    } else if recovery.is_some_and(|recovery| recovery.released) {
        FailedSend::Released
    } else {
        FailedSend::Unknown
    }
}

#[tauri::command]
pub async fn nano_execution_move_v1(
    host: State<'_, Arc<NanoHost>>,
    state: State<'_, HostState>,
    request: MoveWork,
) -> Result<MoveOutcome, ConnectedWorkError> {
    nano_execution_move_v2(host, state, request)
        .await
        .map_err(ConnectedWorkError::for_move_v1)
}

#[tauri::command]
pub async fn nano_execution_move_v2(
    host: State<'_, Arc<NanoHost>>,
    state: State<'_, HostState>,
    request: MoveWork,
) -> Result<MoveOutcome, ConnectedWorkError> {
    let _operation = execution_turn(&host).await?;
    host.live_account().map_err(account_error)?;
    // A move this device already sealed is sent again exactly as it was sealed:
    // the signed checkpoint is immutable, so nothing is frozen, stopped or
    // captured again. Only a fresh move asks the Fusion broker for anything.
    let recovery = {
        let workspace = state.workspace.clone();
        let session = request.session_id.clone();
        tokio::task::spawn_blocking(move || workspace.local_transfer_recovery(&session))
            .await
            .map_err(|_| ConnectedWorkError::Unavailable)?
            .map_err(|_| ConnectedWorkError::Unavailable)?
    };
    let resend = match recovery.as_ref().map(retry_plan) {
        Some(RetryPlan::Done) => {
            state
                .workspace
                .reconcile_fusion_release(&request.session_id)
                .await;
            return Ok(MoveOutcome::Moved);
        }
        Some(RetryPlan::Resend { released }) => Some(released),
        None => None,
    };
    let (abort, cancelled) = oneshot::channel();
    let mut pending = None;
    let mut cancelled = Some(cancelled);
    let mut fusion = None;
    let mut pair = false;
    let mut native_route = None;
    if resend.is_none() {
        native_route = state
            .workspace
            .native_move_route(&request.session_id)
            .map_err(|error| checkpoint_refusal(&error))?;
        pair = match state.workspace.fusion_move_kind(&request.session_id).await {
            FusionMoveKind::Plain => false,
            FusionMoveKind::Pair => true,
            FusionMoveKind::Unsupported => return Err(ConnectedWorkError::UnsupportedPair),
        };
        {
            let mut slot = host
                .checkpoint_wait
                .0
                .lock()
                .map_err(|_| ConnectedWorkError::Busy)?;
            *slot = Some((request.session_id.clone(), abort));
        }
        pending = Some(WaitingCheckpoint(&host.checkpoint_wait));
        // An ordinary chat waits for its settled turn first and connects after.
        // A Fusion pair asks the destination what it restores first, on the very
        // channel the move will use, and only then freezes and waits: an older
        // destination is found while the pair still runs.
        if !pair && native_route.is_none() {
            let waited = state
                .workspace
                .begin_nano_work_checkpoint(
                    &request.session_id,
                    cancelled.take().ok_or(ConnectedWorkError::Invalid)?,
                )
                .await
                .map_err(|error| checkpoint_refusal(&error));
            drop(pending.take());
            match waited? {
                MoveWait::Cancelled => return Ok(MoveOutcome::StillOnThisDevice),
                MoveWait::Ready(moved) => fusion = moved,
            }
        }
    }
    let mut connected = connect(&host, &state).await?;
    let mut events = connected.stream().await.map_err(relay_error)?;
    let target = connected
        .directory()
        .await
        .map_err(relay_error)?
        .into_iter()
        .find(|device| {
            device.host_id == request.target && device.grant_id.as_ref() == Some(&request.grant)
        })
        .filter(|device| connected.paired(device))
        .ok_or(ConnectedWorkError::Unpaired)?;
    if !target.online {
        return Err(ConnectedWorkError::Unavailable);
    }
    let mut owner = state
        .workspace
        .execution_owner_store(connected.identity())
        .map_err(|_| ConnectedWorkError::Unavailable)?;
    let mut other_events = Vec::new();
    let mut on_event = |event| other_events.push(event);
    for cancellation in owner
        .pending_cancellations()
        .map_err(|_| ConnectedWorkError::Unavailable)?
    {
        if cancellation.handover().target != target.identity_spki {
            continue;
        }
        let mut channel = connected
            .open_work_channel(
                &mut events,
                &request.target,
                request.grant.clone(),
                &mut on_event,
            )
            .await
            .map_err(relay_error)?;
        let delivered = channel.deliver_cancel(&mut owner, cancellation).await;
        let _ = channel.close().await;
        delivered.map_err(|_| ConnectedWorkError::Unavailable)?;
    }
    // The sealed checkpoint of a retry is found before anything else happens
    // on the channel, and a refusal there leaves everything as it was.
    let sealed_retry = if resend.is_some() {
        Some(
            state
                .workspace
                .sealed_retry(
                    connected.identity(),
                    &request.session_id,
                    &target.identity_spki,
                )
                .await
                .map_err(|error| seal_refusal(&error))?,
        )
    } else {
        None
    };
    let sealed_pair = sealed_retry.as_ref().is_some_and(|sealed| sealed.pair);
    if let Some(sealed) = &sealed_retry {
        native_route = sealed.native;
    }
    // Destination preflight happens before stopping or sealing the runtime.
    let destination = RetryDestination {
        host: request.target,
        grant: request.grant,
    };
    let mut channel = connected
        .open_work_channel(
            &mut events,
            &destination.host,
            destination.grant.clone(),
            &mut on_event,
        )
        .await
        .map_err(relay_error)?;
    // A pair, fresh or sealed already, is offered only to a peer that proved
    // version 3 on this very channel, as its first message and before staging.
    if pair || sealed_pair {
        match channel.probe_capabilities().await {
            Ok(capabilities) if capabilities.supports_fusion() => {}
            Ok(_) | Err(piui_nano::execution_work::WorkWireError::UnsupportedPeer) => {
                let _ = channel.close().await;
                return Err(ConnectedWorkError::PeerWithoutFusion);
            }
            Err(_) => {
                let _ = channel.close().await;
                return Err(ConnectedWorkError::Unavailable);
            }
        }
    }
    if let Some(route) = native_route
        && channel.probe_native(route).await.is_err()
    {
        let _ = channel.close().await;
        return Err(ConnectedWorkError::NativeDestinationUnavailable);
    }
    if pair || (native_route.is_some() && sealed_retry.is_none()) {
        let waited = state
            .workspace
            .begin_nano_work_checkpoint(
                &request.session_id,
                cancelled.take().ok_or(ConnectedWorkError::Invalid)?,
            )
            .await;
        drop(pending.take());
        match waited {
            Ok(MoveWait::Ready(moved)) => fusion = moved,
            Ok(MoveWait::Cancelled) => {
                let _ = channel.close().await;
                return Ok(MoveOutcome::StillOnThisDevice);
            }
            Err(error) => {
                let _ = channel.close().await;
                return Err(checkpoint_refusal(&error));
            }
        }
    }
    let sealed = match sealed_retry {
        Some(sealed) => SealedNanoWork {
            offer: sealed.offer,
            source: sealed.source,
            fusion: None,
        },
        None => {
            let sealed = state
                .workspace
                .seal_nano_work(
                    &state,
                    connected.identity(),
                    &request.session_id,
                    &target.identity_spki,
                    &request.attachment_ids,
                    fusion,
                    native_route,
                )
                .await;
            match sealed {
                Ok(sealed) => sealed,
                Err(error) => {
                    let _ = channel.close().await;
                    return Err(seal_refusal(&error));
                }
            }
        }
    };
    let SealedNanoWork {
        offer,
        source,
        fusion,
    } = sealed;
    let staged = match owner.remember_destination(&offer, &target.identity_spki, &destination) {
        Ok(()) => channel.stage_on_peer(&mut owner, &offer, &source).await,
        Err(error) => Err(error.into()),
    };
    let result = match staged {
        Ok(ready) => channel.release_after_stop(&mut owner, &offer, &ready).await,
        Err(error) => Err(error),
    };
    let outcome = if result.is_ok() {
        // The destination owns the pair: the broker is fenced here for good.
        // The ownership store is the authority; a failed journal write still
        // leaves the pair fenced in this process, and a later recovery
        // records it.
        fence_released_pair(&state, &request.session_id, &offer, fusion, sealed_pair).await;
        MoveOutcome::Moved
    } else {
        // It is safe to continue locally only after the durable cancellation.
        // A durable release is never cancelled. Any ambiguous target cleanup
        // remains in the durable outbox.
        let cancelled = resend != Some(true) && owner.cancel_outgoing(&offer).is_ok();
        let recovery = if cancelled {
            None
        } else {
            state
                .workspace
                .local_transfer_recovery(&request.session_id)
                .ok()
                .flatten()
        };
        match failed_send(cancelled, recovery.as_ref()) {
            FailedSend::Cancelled => {
                if let Some(fusion) = fusion {
                    fusion.cancel().await;
                } else if sealed_pair {
                    // A retry holds no freeze: the pair is usable again but
                    // stays paused until a person resumes it.
                    state
                        .workspace
                        .recover_cancelled_fusion(&request.session_id)
                        .await;
                }
                MoveOutcome::StillOnThisDevice
            }
            FailedSend::Released => {
                // The reply was lost after the release committed: the
                // destination owns the work, with this exact generation.
                fence_released_pair(&state, &request.session_id, &offer, fusion, sealed_pair).await;
                MoveOutcome::WaitingForActivation
            }
            FailedSend::Unknown => {
                // The release may have committed: the pair stays stopped and is
                // never resumed by this process.
                if let Some(fusion) = fusion {
                    fusion.hold();
                }
                MoveOutcome::WaitingForActivation
            }
        }
    };
    let _ = channel.close().await;
    drop(owner);
    for event in other_events {
        let _ = connected.apply_directory_event(&event).await;
    }
    Ok(outcome)
}

/// Fences the pair of a work whose release the ownership store committed: by
/// the frozen handle when this call holds one, otherwise by the exact
/// ownership generation of the offer.
async fn fence_released_pair(
    state: &HostState,
    session_id: &str,
    offer: &Handover,
    fusion: Option<FusionMove>,
    sealed_pair: bool,
) {
    if let Some(fusion) = fusion {
        let _ = fusion.release(offer).await;
    } else if sealed_pair {
        state
            .workspace
            .fence_fusion_release(session_id, &offer.work_id, offer.generation)
            .await;
    }
}

#[tauri::command]
pub fn nano_execution_cancel_checkpoint_v1(
    host: State<'_, Arc<NanoHost>>,
    session_id: String,
) -> Result<bool, ConnectedWorkError> {
    let mut slot = host
        .checkpoint_wait
        .0
        .lock()
        .map_err(|_| ConnectedWorkError::Busy)?;
    if slot
        .as_ref()
        .is_none_or(|(waiting, _)| waiting != &session_id)
    {
        return Ok(false);
    }
    Ok(slot.take().is_some_and(|(_, abort)| abort.send(()).is_ok()))
}

/// The wait for a checkpoint refused: a pair that cannot move is its own
/// error; anything else means the work is not settled here yet.
fn checkpoint_refusal(error: &WorkspaceError) -> ConnectedWorkError {
    if error.code == "NOT_SUPPORTED" {
        ConnectedWorkError::UnsupportedPair
    } else {
        ConnectedWorkError::Busy
    }
}

/// A seal refused for an unsupported Git state is its own error; any other
/// refusal means the work is not settled here yet.
fn seal_refusal(error: &WorkspaceError) -> ConnectedWorkError {
    if error.code == GIT_STATE {
        ConnectedWorkError::GitState
    } else {
        ConnectedWorkError::Busy
    }
}

/// The single relay stream of this device. A visible command that finds the
/// background listener holding it asks it to let go and waits briefly; one
/// that finds another visible command holding it is busy, as before.
pub(super) async fn execution_turn(
    host: &NanoHost,
) -> Result<tokio::sync::MutexGuard<'_, ()>, ConnectedWorkError> {
    if let Ok(turn) = host.execution_operation.try_lock() {
        return Ok(turn);
    }
    if !host.background.is_listening() {
        return Err(ConnectedWorkError::Busy);
    }
    host.background.request_yield();
    tokio::time::timeout(
        background_receive::YIELD_WAIT,
        host.execution_operation.lock(),
    )
    .await
    .map_err(|_| ConnectedWorkError::Busy)
}

pub(super) async fn connect(
    host: &NanoHost,
    state: &HostState,
) -> Result<ConnectedExecutionHost, ConnectedWorkError> {
    let account = host.live_account().map_err(account_error)?;
    let root = state
        .workspace
        .execution_host_root()
        .map_err(|_| ConnectedWorkError::Unavailable)?;
    ConnectedExecutionHost::register(account, state.safe_mode, &root)
        .await
        .map_err(relay_error)
}

fn account_error(error: NanoError) -> ConnectedWorkError {
    match error {
        NanoError::SafeMode => ConnectedWorkError::SafeMode,
        NanoError::SignInRequired => ConnectedWorkError::SignInRequired,
        NanoError::Busy => ConnectedWorkError::Busy,
        NanoError::Invalid => ConnectedWorkError::Invalid,
        _ => ConnectedWorkError::Unavailable,
    }
}

fn relay_error(error: piui_nano::connected_host::ConnectedHostError) -> ConnectedWorkError {
    match error {
        piui_nano::connected_host::ConnectedHostError::Relay(HostRelayError::Account(error)) => {
            account_error(error)
        }
        piui_nano::connected_host::ConnectedHostError::Grant => ConnectedWorkError::Unpaired,
        _ => ConnectedWorkError::Unavailable,
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn native_preflight_error_uses_the_original_v1_error_vocabulary() {
        use super::ConnectedWorkError;
        assert!(matches!(
            ConnectedWorkError::NativeDestinationUnavailable.for_move_v1(),
            ConnectedWorkError::Unavailable
        ));
        assert!(matches!(
            ConnectedWorkError::PeerWithoutFusion.for_move_v1(),
            ConnectedWorkError::PeerWithoutFusion
        ));
    }
    use super::*;

    #[test]
    fn an_unsupported_git_state_reaches_the_dialog_as_its_own_error() {
        let git = WorkspaceError {
            code: GIT_STATE,
            message: "refused",
            recoverable: true,
        };
        assert!(matches!(seal_refusal(&git), ConnectedWorkError::GitState));
        assert_eq!(
            serde_json::to_string(&ConnectedWorkError::GitState).unwrap(),
            "\"git-state\""
        );
        assert!(matches!(
            seal_refusal(&WorkspaceError::not_supported()),
            ConnectedWorkError::Busy
        ));
    }

    use piui_remote_host::identity::IdentityKey;
    use piui_remote_host::work_transfer::OwnershipStore;

    /// A source and a target store with one work offered to the target.
    struct Devices {
        _scratch: tempfile::TempDir,
        path: std::path::PathBuf,
        source: IdentityKey,
        target: IdentityKey,
        target_path: std::path::PathBuf,
    }

    impl Devices {
        fn new() -> Self {
            let scratch = tempfile::tempdir().unwrap();
            Self {
                path: scratch.path().join("source.sqlite3"),
                target_path: scratch.path().join("target.sqlite3"),
                _scratch: scratch,
                source: IdentityKey::generate().unwrap(),
                target: IdentityKey::generate().unwrap(),
            }
        }

        fn recovery(
            &self,
            work: &piui_remote_host::work_transfer::WorkId,
        ) -> Option<OutgoingRecovery> {
            OwnershipStore::recover_generation_at(&self.path, self.source.spki(), work, 0).unwrap()
        }
    }

    #[test]
    fn a_lost_active_is_a_release_that_a_retry_resends_and_never_cancels() {
        let devices = Devices::new();
        let mut source = OwnershipStore::open(&devices.path, &devices.source).unwrap();
        let mut target = OwnershipStore::open(&devices.target_path, &devices.target).unwrap();
        let work = source.create_work().unwrap();
        let offer = source.offer(&work, devices.target.spki(), [7; 32]).unwrap();

        // An offer alone: a retry resends it, and a failure can still cancel.
        let unsent = devices.recovery(&work).unwrap();
        assert_eq!(retry_plan(&unsent), RetryPlan::Resend { released: false });
        assert_eq!(failed_send(false, Some(&unsent)), FailedSend::Unknown);

        // Ready arrived and the release committed, then Active was lost.
        let ready = target
            .prepare(&offer, devices.source.spki(), [7; 32], &[])
            .unwrap();
        source.release_after_stop(&offer, &ready).unwrap();
        let released = devices.recovery(&work).unwrap();
        assert_eq!(retry_plan(&released), RetryPlan::Resend { released: true });
        assert!(
            source.cancel_outgoing(&offer).is_err(),
            "a released offer can no longer be cancelled"
        );
        assert_eq!(failed_send(false, Some(&released)), FailedSend::Released);
        assert_eq!(
            failed_send(false, Some(&released)),
            failed_send(false, devices.recovery(&work).as_ref()),
            "the verdict comes from the store, not from the error"
        );

        // A retry that is acknowledged ends the move without sending anything.
        source
            .acknowledge_activation(&offer, devices.target.spki())
            .unwrap();
        assert_eq!(
            retry_plan(&devices.recovery(&work).unwrap()),
            RetryPlan::Done
        );
    }

    #[test]
    fn only_a_durable_cancellation_returns_the_work_to_this_device() {
        let devices = Devices::new();
        let mut source = OwnershipStore::open(&devices.path, &devices.source).unwrap();
        let work = source.create_work().unwrap();
        let offer = source.offer(&work, devices.target.spki(), [7; 32]).unwrap();
        let cancelled = source.cancel_outgoing(&offer).is_ok();
        assert!(cancelled);
        assert_eq!(failed_send(cancelled, None), FailedSend::Cancelled);
        assert!(
            devices.recovery(&work).is_none(),
            "nothing is left to retry"
        );
        // A failed cancellation with no readable verdict stays stopped.
        assert_eq!(failed_send(false, None), FailedSend::Unknown);
    }
}
