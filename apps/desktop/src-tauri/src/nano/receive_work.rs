//! Receives one authorized delivery in the local main window.

use std::sync::{Arc, Mutex};

use piui_nano::connected_host::ConnectedExecutionHost;
use piui_nano::execution_hosts::{ChannelPurpose, HostEventStream, RelayEvent};
use piui_nano::execution_pairing::{ExecutionPairingRelay, TargetPairingPrompt};
use piui_nano::execution_work::IncomingWork;
use serde::{Deserialize, Serialize};
use tauri::{AppHandle, Emitter, State};
use tokio::sync::{mpsc, oneshot};
use uuid::Uuid;

use crate::state::HostState;
use crate::workspace_api::{event_publisher, work_transfer::IncomingNanoWork};

use super::{
    NanoHost,
    connected_work::{ConnectedWorkError, connect, execution_turn},
};

const INCOMING_EVENT: &str = "piui://nano-execution-incoming-v1";

#[derive(Default)]
pub(super) struct DesktopReceiver(Mutex<Option<(Uuid, mpsc::Sender<ReceiveReply>)>>);

struct ReceiveAttempt<'a>(&'a DesktopReceiver, Uuid);

impl Drop for ReceiveAttempt<'_> {
    fn drop(&mut self) {
        if let Ok(mut state) = self.0.0.lock()
            && state.as_ref().is_some_and(|(id, _)| *id == self.1)
        {
            *state = None;
        }
    }
}

enum Received {
    Continue,
    Stopped,
    Active(String),
}

#[derive(Clone, Serialize)]
#[serde(
    tag = "type",
    rename_all = "kebab-case",
    rename_all_fields = "camelCase"
)]
enum IncomingPrompt {
    Listening {
        attempt_id: Uuid,
    },
    PairCode {
        attempt_id: Uuid,
    },
    PairMatched {
        attempt_id: Uuid,
    },
    Admit {
        attempt_id: Uuid,
        prompt_id: Uuid,
        transfer_id: String,
    },
    TrustProject {
        attempt_id: Uuid,
        prompt_id: Uuid,
        workspace_id: String,
        project_path: String,
        /// The work is a Fusion pair: a lead and its sidekick, both stopped
        /// until the person resumes the pair here.
        pair: bool,
    },
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ReceiveReply {
    attempt_id: Uuid,
    decision: ReceiveDecision,
}

#[derive(Deserialize)]
#[serde(
    tag = "type",
    rename_all = "kebab-case",
    rename_all_fields = "camelCase"
)]
enum ReceiveDecision {
    Stop,
    PairCode { code: String },
    Confirm { prompt_id: Uuid, accept: bool },
}

#[tauri::command]
pub async fn nano_execution_receive_v1(
    app: AppHandle,
    nano: State<'_, Arc<NanoHost>>,
    host: State<'_, HostState>,
) -> Result<Option<String>, ConnectedWorkError> {
    if !nano.can_launch() {
        return Err(ConnectedWorkError::SignInRequired);
    }
    let _operation = execution_turn(&nano).await?;
    let mut connected = connect(&nano, &host).await?;
    // Work whose signed release was accepted before an earlier crash gets its
    // catalog row now. It needs no sender and starts no process. A failure
    // leaves the approval pending and never blocks listening.
    let _ = host.workspace.recover_incoming_nano_work(&host).await;
    let mut stream = connected
        .stream()
        .await
        .map_err(|_| ConnectedWorkError::Unavailable)?;
    let attempt = Uuid::new_v4();
    let (sender, mut receiver) = mpsc::channel(1); // At most one response per visible prompt.
    {
        let mut state = nano
            .connected_receiver
            .0
            .lock()
            .map_err(|_| ConnectedWorkError::Busy)?;
        if state.is_some() {
            return Err(ConnectedWorkError::Busy);
        }
        *state = Some((attempt, sender));
    }
    let _attempt = ReceiveAttempt(&nano.connected_receiver, attempt);
    receive_once(
        &app,
        &nano,
        &host,
        &mut connected,
        &mut stream,
        attempt,
        &mut receiver,
    )
    .await
}

#[tauri::command]
pub fn nano_execution_receive_reply_v1(
    nano: State<'_, Arc<NanoHost>>,
    reply: ReceiveReply,
) -> Result<(), ConnectedWorkError> {
    nano.live_account()
        .map_err(|_| ConnectedWorkError::Unavailable)?;
    let state = nano
        .connected_receiver
        .0
        .lock()
        .map_err(|_| ConnectedWorkError::Busy)?;
    let sender = state
        .as_ref()
        .filter(|(id, _)| *id == reply.attempt_id)
        .map(|(_, sender)| sender)
        .ok_or(ConnectedWorkError::Invalid)?;
    sender.try_send(reply).map_err(|_| ConnectedWorkError::Busy)
}

async fn receive_once(
    app: &AppHandle,
    nano: &NanoHost,
    host: &HostState,
    connected: &mut ConnectedExecutionHost,
    stream: &mut HostEventStream,
    attempt: Uuid,
    receiver: &mut mpsc::Receiver<ReceiveReply>,
) -> Result<Option<String>, ConnectedWorkError> {
    emit(
        app,
        IncomingPrompt::Listening {
            attempt_id: attempt,
        },
    )?;
    loop {
        let event = tokio::select! {
            event = stream.next() => event.map_err(|_| ConnectedWorkError::Unavailable)?,
            response = receiver.recv() => {
                if response.is_none_or(|reply| matches!(reply.decision, ReceiveDecision::Stop)) {
                    return Ok(None);
                }
                continue;
            }
        };
        match event {
            event @ RelayEvent::ChannelOpen {
                purpose: ChannelPurpose::Pairing,
                ..
            } => {
                pair_as_target(app, connected, stream, event, attempt, receiver).await?;
                emit(
                    app,
                    IncomingPrompt::Listening {
                        attempt_id: attempt,
                    },
                )?;
            }
            event @ RelayEvent::ChannelOpen {
                purpose: ChannelPurpose::Grant { .. },
                ..
            } => {
                let mut other_events = Vec::new();
                let outcome = {
                    let mut on_event = |event| other_events.push(event);
                    let mut channel = connected
                        .accept_work_channel(stream, event, &mut on_event)
                        .await
                        .map_err(|_| ConnectedWorkError::Unpaired)?;
                    let outcome =
                        accept_work(app, nano, host, connected, &mut channel, attempt, receiver)
                            .await;
                    let _ = channel.close().await;
                    outcome
                };
                for event in other_events {
                    connected
                        .apply_directory_event(&event)
                        .await
                        .map_err(|_| ConnectedWorkError::Unavailable)?;
                }
                match outcome? {
                    Received::Continue => continue,
                    Received::Stopped => return Ok(None),
                    Received::Active(id) => return Ok(Some(id)),
                }
            }
            event => connected
                .apply_directory_event(&event)
                .await
                .map_err(|_| ConnectedWorkError::Unavailable)?,
        }
    }
}

async fn pair_as_target(
    app: &AppHandle,
    connected: &mut ConnectedExecutionHost,
    stream: &mut HostEventStream,
    event: RelayEvent,
    attempt: Uuid,
    receiver: &mut mpsc::Receiver<ReceiveReply>,
) -> Result<(), ConnectedWorkError> {
    let mut directory_events = Vec::new();
    let result = async {
        let (relay, identity, registration, store) = connected.pairing_context();
        let (prompts, mut messages) = mpsc::unbounded_channel();
        let (cancel, cancelled) = oneshot::channel();
        let mut pair = ExecutionPairingRelay::new(relay, stream, |event| {
            if matches!(event, RelayEvent::GrantRevoked { .. }) {
                directory_events.push(event);
            }
        });
        let run = pair.pair_target(store, identity, registration, event, &prompts, cancelled);
        tokio::pin!(run);
        let mut cancel = Some(cancel);
        let mut code = None;
        loop {
        tokio::select! {
            result = &mut run => return result.map(|_| ()).map_err(|_| ConnectedWorkError::Unavailable),
            Some(message) = messages.recv() => match message {
                TargetPairingPrompt::EnterCode { answer } => {
                    code = Some(answer);
                    emit(app, IncomingPrompt::PairCode { attempt_id: attempt })?;
                }
                TargetPairingPrompt::CodeMatched => {
                    emit(app, IncomingPrompt::PairMatched { attempt_id: attempt })?;
                }
                TargetPairingPrompt::InvalidCode => {}
            },
            response = receiver.recv() => match response.map(|reply| reply.decision) {
                Some(ReceiveDecision::PairCode { code: value }) => {
                    if let Some(answer) = code.take() {
                        let _ = answer.send(zeroize::Zeroizing::new(value));
                    }
                }
                Some(ReceiveDecision::Confirm { .. }) => {}
                Some(ReceiveDecision::Stop) | None => {
                    if let Some(cancel) = cancel.take() { let _ = cancel.send(()); }
                }
            },
        }
        }
    }.await;
    for event in directory_events {
        connected
            .apply_directory_event(&event)
            .await
            .map_err(|_| ConnectedWorkError::Unavailable)?;
    }
    result
}

async fn accept_work(
    app: &AppHandle,
    nano: &NanoHost,
    host: &HostState,
    connected: &ConnectedExecutionHost,
    channel: &mut piui_nano::execution_work::WorkChannel<'_>,
    attempt: Uuid,
    receiver: &mut mpsc::Receiver<ReceiveReply>,
) -> Result<Received, ConnectedWorkError> {
    let mut store = host
        .workspace
        .execution_owner_store(connected.identity())
        .map_err(|_| ConnectedWorkError::Unavailable)?;
    // This visible dialog is where a Fusion pair is accepted: it tells the
    // person what arrives and keeps both sessions stopped. The choice is
    // sent to the source before it freezes anything (a capability probe).
    let work = channel
        .receive_offer_with_native(
            &mut store,
            host.workspace.supports_fusion_transfer(),
            |route| async move {
                piui_runtime::work_checkpoint::preflight_native_route(connected.root(), route, true)
                    .await
                    .is_ok()
            },
        )
        .await
        .map_err(|_| ConnectedWorkError::Unavailable)?;
    let incoming = match work {
        IncomingWork::Offer(offer) => offer,
        IncomingWork::Cancel(cancellation) => {
            channel
                .acknowledge_cancel(&mut store, &cancellation)
                .await
                .map_err(|_| ConnectedWorkError::Unavailable)?;
            // The tombstone now refuses this offer, so its approval is moot.
            let _ = host
                .workspace
                .discard_incoming_nano_intent(&cancellation.handover().id.text());
            return Ok(Received::Continue);
        }
    };
    let offer = incoming.handover();
    let prompt = Uuid::new_v4();
    emit(
        app,
        IncomingPrompt::Admit {
            attempt_id: attempt,
            prompt_id: prompt,
            transfer_id: offer.id.text(),
        },
    )?;
    if !approved(prompt, receiver).await {
        return Ok(Received::Stopped);
    }
    channel
        .receive_checkpoint(&incoming, connected.root())
        .await
        .map_err(|_| ConnectedWorkError::Unavailable)?;
    let operation = if incoming.native_route().is_some() {
        piui_runtime::work_checkpoint::prepare_desktop_native_checkpoint(
            &nano.connector_home("runtime"),
            connected.root(),
            &offer.id.text(),
            offer.manifest_sha256,
        )
        .await
    } else {
        piui_runtime::work_checkpoint::prepare_bundled_checkpoint(
            &nano.connector_home("runtime"),
            connected.root(),
            &offer.id.text(),
            offer.manifest_sha256,
        )
        .await
    };
    let prepared = operation.map_err(|_| ConnectedWorkError::Unavailable)?;
    let workspace_id = host
        .workspace
        .register_prepared_nano_project(host, offer, &prepared)
        .await
        .map_err(|_| ConnectedWorkError::Unavailable)?;
    let prompt = Uuid::new_v4();
    emit(
        app,
        IncomingPrompt::TrustProject {
            attempt_id: attempt,
            prompt_id: prompt,
            workspace_id: workspace_id.clone(),
            project_path: piui_runtime::git::plain_path(&prepared.project_path)
                .to_string_lossy()
                .into_owned(),
            pair: prepared.fusion.is_some(),
        },
    )?;
    if !approved(prompt, receiver).await {
        return Ok(Received::Stopped);
    }
    let request = IncomingNanoWork {
        offer,
        prepared: &prepared,
        local_workspace_id: &workspace_id,
    };
    host.workspace
        .preflight_incoming_nano_work(host, &request)
        .await
        .map_err(|_| ConnectedWorkError::Unavailable)?;
    if !nano.can_launch() {
        return Err(ConnectedWorkError::SignInRequired);
    }
    // Local trust and preflight are done. Make the approval durable before
    // the ownership store can commit the accepted release: a crash after
    // that commit must still find what this device agreed to.
    let native_gate = if prepared.native.is_some() {
        let gate = host.live_runtime_operation_gate.lock().await;
        if !nano.can_launch() {
            return Err(ConnectedWorkError::SignInRequired);
        }
        host.workspace
            .record_incoming_nano_intent_locked(host, connected.identity(), &request)
            .map_err(|_| ConnectedWorkError::Unavailable)?;
        Some(gate)
    } else {
        host.workspace
            .record_incoming_nano_intent(host, connected.identity(), &request)
            .await
            .map_err(|_| ConnectedWorkError::Unavailable)?;
        None
    };
    channel
        .accept_from_peer(&mut store, &incoming, prepared.manifest_sha256)
        .await
        .map_err(|_| ConnectedWorkError::Unavailable)?;
    let result = host
        .workspace
        .register_incoming_nano_work(
            host,
            connected.identity(),
            request,
            event_publisher(app.clone()),
            native_gate,
        )
        .await
        .map_err(|_| ConnectedWorkError::Unavailable)?;
    // Local activation is already durable. A lost reply cannot undo it.
    let _ = channel.acknowledge_active(&mut store, &incoming).await;
    Ok(Received::Active(result.session.id))
}

async fn approved(pending: Uuid, receiver: &mut mpsc::Receiver<ReceiveReply>) -> bool {
    while let Some(reply) = receiver.recv().await {
        match reply.decision {
            ReceiveDecision::Stop => return false,
            ReceiveDecision::Confirm { prompt_id, accept } if prompt_id == pending => {
                return accept;
            }
            _ => {}
        }
    }
    false
}

fn emit(app: &AppHandle, prompt: IncomingPrompt) -> Result<(), ConnectedWorkError> {
    app.emit_to("main", INCOMING_EVENT, prompt)
        .map_err(|_| ConnectedWorkError::Unavailable)
}
