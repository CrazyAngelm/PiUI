//! The stable Fusion operations (`FusionCommandV1` → `FusionResultV1`) over
//! the broker, shared by every host. Desktop's Tauri command and a headless
//! CLI call the same functions; each supplies only what is its own:
//!
//! * the safe-mode flag ([`guard`]);
//! * for [`create_chat`], how a lead session is started;
//! * for [`stop_pair`], how the lead's running turn is interrupted;
//! * the session ids themselves.
//!
//! Nothing here starts a process, runs a shell command or retries an outcome
//! it does not know: an uncertain round or delivery stays uncertain until the
//! person reconciles it, and a refusal is returned as a typed
//! [`FusionError`] with the same codes Desktop always returned.

use super::broker::FusionBroker;
use super::capability::{self, Admitted, Refused};
use super::error::FusionError;
use super::model::{
    FusionCommandV1, FusionPair, FusionResultV1, FusionRoleName, SidekickErrorCode,
};
use crate::workspace_runtime::HarnessKind;

/// Longest id accepted for a chat or a round (the id alphabet is the
/// session-id alphabet).
const MAX_ID_BYTES: usize = 128;

/// An id the person or a caller names: `[A-Za-z0-9_-]`, 1–128 bytes.
pub fn validate_id(id: &str) -> Result<(), FusionError> {
    (!id.is_empty()
        && id.len() <= MAX_ID_BYTES
        && id
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || byte == b'-' || byte == b'_'))
    .then_some(())
    .ok_or_else(FusionError::invalid)
}

/// The workspace error a broker refusal is reported as.
#[must_use]
pub const fn refused(code: SidekickErrorCode) -> FusionError {
    match code {
        SidekickErrorCode::UnknownRound | SidekickErrorCode::UnknownBrief => {
            FusionError::not_found()
        }
        SidekickErrorCode::Uncertain | SidekickErrorCode::RoundFinished => FusionError::conflict(),
        _ => FusionError::not_supported(),
    }
}

/// Whether a command changes anything. Reads work in safe mode.
#[must_use]
pub fn changes_state(command: &FusionCommandV1) -> bool {
    !matches!(
        command,
        FusionCommandV1::CheckPair { .. }
            | FusionCommandV1::State { .. }
            | FusionCommandV1::Find { .. }
    )
}

/// Refusals that precede every side effect, in the order Desktop applied
/// them: a change is refused in safe mode, and a Nano lead never takes the
/// native-subagents option (the Nano harness has none to hand over).
pub fn guard(command: &FusionCommandV1, safe_mode: bool) -> Result<(), FusionError> {
    if changes_state(command) && safe_mode {
        return Err(FusionError::safe_mode());
    }
    if let FusionCommandV1::CheckPair { pair, .. } | FusionCommandV1::CreateChat { pair, .. } =
        command
        && pair.lead.harness == HarnessKind::Nano
        && pair.options.lead_native_subagents
    {
        return Err(FusionError::not_supported());
    }
    Ok(())
}

/// The `pairCheck` result of an admission.
#[must_use]
pub fn pair_check(admission: Result<Admitted, Refused>) -> FusionResultV1 {
    match admission {
        Ok(admitted) => FusionResultV1::PairCheck {
            ok: true,
            refusal: None,
            role: None,
            dimension: None,
            sidekick_mode: Some(admitted.sidekick_mode),
            capabilities: admitted.capabilities,
        },
        Err((refusal, role, dimension)) => FusionResultV1::PairCheck {
            ok: false,
            refusal: Some(refusal),
            role: Some(role),
            dimension,
            sidekick_mode: None,
            capabilities: None,
        },
    }
}

/// The current state of a chat as a result (`NOT_FOUND`: not a Fusion lead).
pub async fn state_of(
    broker: &FusionBroker,
    lead_session_id: &str,
) -> Result<FusionResultV1, FusionError> {
    broker
        .state(lead_session_id)
        .await
        .map(|state| FusionResultV1::State {
            state: Box::new(state),
        })
        .ok_or_else(FusionError::not_found)
}

/// Creates a Fusion chat. `allocate` gives the new lead session's id (called
/// only once the pair is admitted, so a refusal consumes nothing); `start`
/// starts that lead session from the admitted pair (the sidekick's preset is
/// the narrowed one). A refused pair is a `pairCheck` result, never an error;
/// a lead that fails to start is forgotten before the failure is returned.
pub async fn create_chat(
    broker: &FusionBroker,
    workspace_id: String,
    mut pair: FusionPair,
    allocate: impl FnOnce() -> String,
    start: impl AsyncFnOnce(String, FusionPair) -> Result<(), FusionError>,
) -> Result<FusionResultV1, FusionError> {
    validate_id(&workspace_id)?;
    match capability::admit(&pair, broker.codex_sandbox()) {
        // The narrowed preset is the one the sidekick launches with and the
        // frozen pair records.
        Ok(admitted) => pair.sidekick.permission_mode = admitted.sidekick_mode,
        refused @ Err(_) => return Ok(pair_check(refused)),
    }
    let lead_session_id = allocate();
    broker
        .register_lead(&lead_session_id, &workspace_id, pair.clone())
        .map_err(|()| FusionError::io())?;
    if let Err(error) = start(lead_session_id.clone(), pair).await {
        broker.forget_lead(&lead_session_id);
        return Err(error);
    }
    let state = broker
        .state(&lead_session_id)
        .await
        .ok_or_else(FusionError::io)?;
    Ok(FusionResultV1::Created {
        lead_session_id,
        state: Box::new(state),
    })
}

/// Stops a pair. Only a Fusion lead is stopped: any other id is refused
/// before the first side effect (a sidekick is never interrupted behind the
/// broker's stop barrier). The pair is paused first (ADR-076), so no
/// follow-up wakes the lead and no brief is admitted while the stop runs;
/// then `interrupt_lead` stops the lead's turn and the broker's barrier stops
/// the sidekick whatever the interrupt returned. Each failure is reported,
/// never acknowledged as a stop. A failed journal write keeps the pause in
/// this process, the stop still runs, and the failure is returned after it.
pub async fn stop_pair(
    broker: &FusionBroker,
    lead_session_id: &str,
    interrupt_lead: impl AsyncFnOnce() -> Result<(), FusionError>,
) -> Result<FusionResultV1, FusionError> {
    validate_id(lead_session_id)?;
    if !matches!(
        broker.membership(lead_session_id),
        Some((FusionRoleName::Lead, ..))
    ) {
        return Err(FusionError::not_found());
    }
    let saved = broker.pause_pair(lead_session_id).await.map_err(refused)?;
    let lead = interrupt_lead().await;
    let sidekick = broker.stop_sidekick(lead_session_id).await;
    sidekick.map_err(refused)?;
    lead?;
    if !saved {
        return Err(FusionError::io());
    }
    Ok(FusionResultV1::Accepted {})
}

/// Every command the broker alone can serve. [`FusionCommandV1::CreateChat`]
/// and [`FusionCommandV1::StopPair`] need the host's sessions and go through
/// [`create_chat`] and [`stop_pair`]; here they are `NOT_SUPPORTED` so a
/// caller that forgot to route them fails closed.
pub async fn broker_command(
    broker: &FusionBroker,
    command: FusionCommandV1,
) -> Result<FusionResultV1, FusionError> {
    match command {
        FusionCommandV1::CheckPair { workspace_id, pair } => {
            validate_id(&workspace_id)?;
            Ok(pair_check(capability::admit(&pair, broker.codex_sandbox())))
        }
        FusionCommandV1::State { lead_session_id } => state_of(broker, &lead_session_id).await,
        FusionCommandV1::Find { session_id } => Ok(match broker.membership(&session_id) {
            Some((role, lead, ..)) => FusionResultV1::Membership {
                role: Some(role),
                lead_session_id: Some(lead),
            },
            None => FusionResultV1::Membership {
                role: None,
                lead_session_id: None,
            },
        }),
        FusionCommandV1::StopSidekick { lead_session_id } => {
            broker
                .person_stop_sidekick(&lead_session_id)
                .await
                .map_err(refused)?;
            Ok(FusionResultV1::Accepted {})
        }
        FusionCommandV1::ChangeSidekick {
            lead_session_id,
            change,
        } => {
            validate_id(&lead_session_id)?;
            let task_broker = broker.clone();
            let lead = lead_session_id.clone();
            // Complete the journal transaction and any cleanup even if the
            // caller (a closed panel, a dropped request) goes away.
            tokio::spawn(async move { task_broker.change_sidekick(&lead, change, false).await })
                .await
                .map_err(|_| FusionError::io())??;
            state_of(broker, &lead_session_id).await
        }
        FusionCommandV1::ResetSidekick { lead_session_id } => {
            broker
                .reset_sidekick(&lead_session_id)
                .await
                .map_err(refused)?;
            Ok(FusionResultV1::Accepted {})
        }
        FusionCommandV1::ReconcileRound {
            lead_session_id,
            round_id,
        } => {
            broker
                .reconcile(&lead_session_id, &round_id)
                .await
                .map_err(refused)?;
            state_of(broker, &lead_session_id).await
        }
        FusionCommandV1::AbandonRound {
            lead_session_id,
            round_id,
        } => {
            broker
                .abandon(&lead_session_id, &round_id)
                .await
                .map_err(refused)?;
            state_of(broker, &lead_session_id).await
        }
        FusionCommandV1::ResumePair { lead_session_id } => {
            validate_id(&lead_session_id)?;
            broker
                .resume_pair(&lead_session_id)
                .await
                .map_err(refused)?;
            state_of(broker, &lead_session_id).await
        }
        FusionCommandV1::CheckDelivery {
            lead_session_id,
            round_id,
        } => {
            validate_id(&lead_session_id)?;
            broker
                .check_delivery(&lead_session_id, &round_id)
                .await
                .map_err(refused)?;
            state_of(broker, &lead_session_id).await
        }
        FusionCommandV1::DeliverAgain {
            lead_session_id,
            round_id,
        } => {
            validate_id(&lead_session_id)?;
            broker
                .deliver_again(&lead_session_id, &round_id)
                .await
                .map_err(refused)?;
            state_of(broker, &lead_session_id).await
        }
        FusionCommandV1::DismissReport {
            lead_session_id,
            round_id,
        } => {
            validate_id(&lead_session_id)?;
            broker
                .dismiss_report(&lead_session_id, &round_id)
                .await
                .map_err(refused)?;
            state_of(broker, &lead_session_id).await
        }
        FusionCommandV1::SteerSidekick {
            lead_session_id,
            text,
        } => {
            validate_id(&lead_session_id)?;
            broker
                .person_steer(&lead_session_id, &text)
                .await
                .map_err(refused)?;
            Ok(FusionResultV1::Accepted {})
        }
        FusionCommandV1::CreateChat { .. } | FusionCommandV1::StopPair { .. } => {
            Err(FusionError::not_supported())
        }
    }
}
