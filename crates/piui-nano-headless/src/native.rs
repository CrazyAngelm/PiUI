use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Weak};

use piui_nano::agent_dir::prepare_pi_bundled_assets;
use piui_nano::{
    AccountGeneration, NanoAccount, NanoModeV1, Relay, RelaySession, prepare_pi_agent_dir,
};
use piui_remote_host::ids::CommandId;
use piui_remote_host::work_transfer::{Handover, OwnershipStore, WorkId};
use piui_runtime::nano::{NANO_BUNDLED_ASSETS, NANO_GUARD_EXTENSION_SOURCE};
use piui_runtime::script_runner::process_directory;
use piui_runtime::work_checkpoint::{
    self, ManagedGeneration, NativeHistoryFormat, NativeWorkPermission, NativeWorkRoute,
    PreparedCheckpoint, install_claude_transcript, manifest_admission,
    prepare_installed_checkpoint, prepare_native_checkpoint,
};
use piui_runtime::workspace_runtime::{
    ApprovalDecision, BlockKind, BlockStatus, HarnessKind, NanoRelayKey, NanoRuntimeLaunch,
    NativeEvent, NativeEventReceiver, NativeRuntime, NativeRuntimeConfig, NativeTaskStatus,
    PromptMode, SessionStatus, TurnOutcome, WorkspaceModel, native_work_harness,
    work_antigravity_command,
};
use serde::Deserialize;
use sha2::{Digest as _, Sha256};
use tokio::sync::{OnceCell, mpsc, oneshot};
use tokio::task::JoinHandle;

use crate::permission::Permission;
use crate::web_send;
use crate::{Error, Settings, expect_account, expect_account_status, is_link, private_directory};

#[derive(Clone)]
pub(crate) struct Installed {
    pub node: PathBuf,
    pub cli: PathBuf,
}

impl Installed {
    pub fn open(node: PathBuf, package: PathBuf) -> Result<Self, Error> {
        let node = direct(&node, false)?;
        let package = direct(&package, true)?;
        #[derive(Deserialize)]
        struct Manifest {
            name: String,
        }
        let manifest = direct(&package.join("package.json"), false)?;
        let json = fs::read(manifest).map_err(|_| Error::Local)?;
        let manifest: Manifest = serde_json::from_slice(&json).map_err(|_| Error::Local)?;
        if manifest.name != "@nanoagents/nano-harness" {
            return Err(Error::Local);
        }
        Ok(Self {
            node,
            cli: direct(&package.join("cli.js"), false)?,
        })
    }

    pub async fn prepare(
        &self,
        root: &Path,
        id: CommandId,
        digest: [u8; 32],
    ) -> Result<PreparedCheckpoint, Error> {
        let text = id.to_string();
        let manifest = direct(&root.join("inbox").join(&text).join("manifest.json"), false)?;
        let bytes = fs::read(manifest).map_err(|_| Error::Local)?;
        let (_, provider) = manifest_admission(&bytes, &digest).map_err(|_| Error::Startup)?;
        let receipt = if provider.is_some() {
            prepare_native_checkpoint(&self.node, root, &text, digest).await
        } else {
            prepare_installed_checkpoint(&self.node, &self.cli, root, &text, digest).await
        };
        receipt.map_err(|_| Error::Startup)
    }
}

pub(crate) fn direct(path: &Path, directory: bool) -> Result<PathBuf, Error> {
    let canonical = fs::canonicalize(path).map_err(|_| Error::Local)?;
    let meta = fs::symlink_metadata(path).map_err(|_| Error::Local)?;
    if !path.is_absolute()
        || is_link(&meta)
        || process_directory(&canonical) != process_directory(path)
        || (directory && !meta.is_dir())
        || (!directory && !meta.is_file())
    {
        return Err(Error::Local);
    }
    Ok(canonical)
}

pub(crate) async fn select_workspace(
    account: &NanoAccount,
    settings: &Settings,
) -> Result<(), Error> {
    let mut changes = account.subscribe();
    account.select_workspace(&settings.workspace).await?;
    loop {
        let status = changes.borrow_and_update().clone();
        expect_account(account, &settings.email)?;
        if status.selected_workspace_id.as_deref() == Some(&settings.workspace)
            && status.entitlements.is_some()
        {
            return workspace_gate(account, settings).map(|_| ());
        }
        if status.last_error.is_some() {
            return Err(Error::Workspace);
        }
        changes.changed().await.map_err(|_| Error::Workspace)?;
    }
}

pub(crate) fn workspace_gate(
    account: &NanoAccount,
    settings: &Settings,
) -> Result<(AccountGeneration, Vec<NanoModeV1>), Error> {
    let (generation, status) = account.status_with_generation();
    let modes = workspace_modes(status, &settings.email, &settings.workspace, &settings.mode)?;
    Ok((generation, modes))
}

fn workspace_modes(
    status: piui_nano::NanoAccountStatusV1,
    email: &str,
    workspace: &str,
    mode: &str,
) -> Result<Vec<NanoModeV1>, Error> {
    verify_transport_status(&status, email, workspace)?;
    let entitlements = status
        .entitlements
        .filter(|entitled| {
            entitled.workspace_id == workspace
                && entitled.features.local_agent
                && entitled
                    .modes
                    .iter()
                    .any(|entry| entry.available && entry.id.as_str() == mode)
        })
        .ok_or(Error::Workspace)?;
    Ok(entitlements.modes)
}

pub(crate) fn transport_gate(
    account: &NanoAccount,
    settings: &Settings,
) -> Result<AccountGeneration, Error> {
    let (generation, status) = account.status_with_generation();
    verify_transport_status(&status, &settings.email, &settings.workspace)?;
    Ok(generation)
}

fn verify_transport_status(
    status: &piui_nano::NanoAccountStatusV1,
    email: &str,
    workspace: &str,
) -> Result<(), Error> {
    expect_account_status(status, email)?;
    if status.selected_workspace_id.as_deref() != Some(workspace) {
        return Err(Error::Workspace);
    }
    Ok(())
}

pub(crate) fn managed_generation(
    work: &WorkId,
    generation: u64,
) -> Result<ManagedGeneration, Error> {
    let encoded = serde_json::to_vec(work).map_err(|_| Error::Local)?;
    Ok(ManagedGeneration {
        work: Sha256::digest(encoded).into(),
        generation,
    })
}

pub(crate) async fn preflight_received_native(
    root: &Path,
    offer: &Handover,
    prepared: &PreparedCheckpoint,
    permission: Permission,
    already_owned: bool,
) -> Result<(), Error> {
    let producer = prepared.native.as_ref().ok_or(Error::Startup)?;
    let mode =
        NativeWorkPermission::parse(prepared.permission_mode.as_str()).ok_or(Error::Startup)?;
    let route = NativeWorkRoute::from_manifest(producer, mode);
    work_checkpoint::preflight_native_route(root, route, permission == Permission::Native)
        .await
        .map_err(|_| Error::Startup)?;
    work_checkpoint::verify_native_history(prepared).map_err(|_| Error::Startup)?;
    if producer.format != NativeHistoryFormat::ClaudeTranscriptV1 {
        let profile = work_checkpoint::managed_native_profile(root, producer.format)
            .map_err(|_| Error::Startup)?;
        let owner = managed_generation(
            &offer.work_id,
            offer.generation.checked_add(1).ok_or(Error::Startup)?,
        )?;
        work_checkpoint::check_managed_native_transfer(prepared, &profile, owner)
            .map_err(|_| Error::Startup)?;
    } else if already_owned {
        work_checkpoint::owned_claude_transcript(prepared).map_err(|_| Error::Startup)?;
    } else {
        work_checkpoint::check_claude_transcript_target(prepared).map_err(|_| Error::Startup)?;
    }
    Ok(())
}

#[derive(Default)]
pub(crate) struct Sessions(BTreeMap<CommandId, Session>);

struct Session {
    work: WorkId,
    /// The mode this exact native process was started with. A hand back
    /// captures this, never the sender's signed mode.
    permission: Permission,
    runner: JoinHandle<()>,
    input: Option<mpsc::Sender<String>>,
    control: mpsc::Sender<Control>,
    /// What `web-send` may know without asking the session: its native
    /// identity, its project and the attachments its checkpoint prepared.
    known: web_send::Known,
    native_path: PathBuf,
    native_provider: bool,
}

/// A request only the owning runner may carry out, because only it holds the
/// native process and sees every event in order.
enum Control {
    /// Verify that the session is settled at the expected native identity and
    /// stop it completely. The answer is sent only after the final stop.
    Quiesce {
        native_id: String,
        native_path: PathBuf,
        reply: oneshot::Sender<Result<(), &'static str>>,
    },
    /// A typed snapshot of the history for `web-send`, only while idle at the
    /// expected native identity. Nothing is stopped or changed.
    Snapshot {
        native_id: String,
        native_path: PathBuf,
        reply: web_send::Reply,
    },
}

const STOP_FAILED: &str = "the native session did not stop cleanly";

/// Tracks whether the native session is idle after a turn that explicitly
/// completed successfully. A session that merely started, a failed or
/// interrupted turn and a prompt still in flight never qualify.
struct TurnGate {
    idle: bool,
    completed: bool,
}

impl TurnGate {
    fn new() -> Self {
        Self {
            idle: true,
            completed: false,
        }
    }

    fn status(&mut self, status: SessionStatus) {
        self.idle = status == SessionStatus::Idle;
        if status == SessionStatus::Running {
            self.completed = false;
        }
    }

    fn turn(&mut self, outcome: TurnOutcome) {
        self.completed = outcome == TurnOutcome::Succeeded;
    }

    fn prompt_sent(&mut self) {
        self.idle = false;
        self.completed = false;
    }

    fn settled(&self) -> bool {
        self.idle && self.completed
    }
}

impl Sessions {
    pub fn contains(&self, id: CommandId) -> bool {
        self.0
            .get(&id)
            .is_some_and(|session| !session.runner.is_finished())
    }

    /// Stop one session for a hand back. The session refuses, and keeps
    /// running, unless it is idle after an explicitly completed turn at the
    /// expected native identity. `Ok` means the native process tree is gone.
    pub async fn quiesce(
        &mut self,
        id: CommandId,
        native_id: &str,
        native_path: &Path,
    ) -> Result<(), Error> {
        const ENDED: Error = Error::Handback("the session ended before it could be stopped");
        let control = self
            .0
            .get(&id)
            .filter(|session| !session.runner.is_finished())
            .map(|session| session.control.clone())
            .ok_or(Error::Handback(
                "there is no live session for this transfer",
            ))?;
        let (reply, answer) = oneshot::channel();
        control
            .send(Control::Quiesce {
                native_id: native_id.to_owned(),
                native_path: native_path.to_owned(),
                reply,
            })
            .await
            .map_err(|_| ENDED)?;
        match answer.await {
            Ok(Ok(())) => {}
            Ok(Err(reason)) => {
                // A failed disposal ends the runner after it terminated the
                // process tree. Wait for it, so the caller sees the session as
                // gone and can reopen the work it still owns.
                if reason == STOP_FAILED
                    && let Some(session) = self.0.remove(&id)
                {
                    let _ = session.runner.await;
                }
                return Err(Error::Handback(reason));
            }
            Err(_) => return Err(ENDED),
        }
        if let Some(session) = self.0.remove(&id) {
            let _ = session.runner.await;
        }
        Ok(())
    }

    /// What `web-send` knows of the live session of `id` without asking it.
    pub fn send_known(&self, id: CommandId) -> Option<web_send::Known> {
        self.0
            .get(&id)
            .filter(|session| !session.native_provider && !session.runner.is_finished())
            .map(|session| session.known.clone())
    }

    /// A typed, idle snapshot of the live session of `id`, taken by its own
    /// task at the identity it was started with.
    pub async fn idle_snapshot(&self, id: CommandId) -> Result<web_send::Idle, &'static str> {
        const GONE: &str = "the session ended before it could answer";
        let (control, native_id, native_path) = self
            .0
            .get(&id)
            .filter(|session| !session.runner.is_finished())
            .map(|session| {
                (
                    session.control.clone(),
                    session.known.native_id.clone(),
                    session.native_path.clone(),
                )
            })
            .ok_or("there is no live session for this transfer")?;
        let (reply, answer) = oneshot::channel();
        control
            .send(Control::Snapshot {
                native_id,
                native_path,
                reply,
            })
            .await
            .map_err(|_| GONE)?;
        answer.await.map_err(|_| GONE)?
    }

    /// The mode a live session actually runs with.
    pub fn permission(&self, id: CommandId) -> Option<Permission> {
        self.0
            .get(&id)
            .filter(|session| !session.runner.is_finished())
            .map(|session| session.permission)
    }

    pub fn history_path(&self, id: CommandId) -> Option<PathBuf> {
        self.0
            .get(&id)
            .filter(|session| !session.runner.is_finished())
            .map(|session| session.native_path.clone())
    }

    pub fn submit(&self, id: CommandId, text: String) {
        let Some(input) = self.0.get(&id).and_then(|session| session.input.as_ref()) else {
            eprintln!("Nano transfer {id} has no local session available for prompts.");
            return;
        };
        if input.try_send(text).is_err() {
            eprintln!("Nano transfer {id} cannot accept a prompt right now.");
        }
    }

    pub async fn start(
        &mut self,
        account: &NanoAccount,
        settings: &Settings,
        model_relay: &OnceCell<Relay>,
        root: &Path,
        offer: &Handover,
        (mut prepared, permission): (PreparedCheckpoint, Permission),
    ) -> Result<(), Error> {
        let id = offer.id;
        // The one place a native process starts: never above what the sender
        // signed or what this installation's owner allowed.
        if permission > Permission::from(prepared.permission_mode)
            || permission
                > settings.ceiling(prepared.native.as_ref().map(|provider| provider.format))
        {
            return Err(Error::Startup);
        }
        if self.contains(id) {
            return Err(Error::Startup);
        }
        self.0.retain(|_, session| !session.runner.is_finished());
        // One native session per work, whatever transfer named it.
        if self.0.values().any(|session| session.work == offer.work_id) {
            return Err(Error::Startup);
        }
        let native_provider = prepared.native.is_some();
        let generation = transport_gate(account, settings)?;
        let (runtime, mut events, lease_probe) = if let Some(format) =
            prepared.native.as_ref().map(|provider| provider.format)
        {
            if !OwnershipStore::owns_received_at(
                &root.join("ownership.sqlite3"),
                &offer.target,
                offer,
            )
            .map_err(|_| Error::Startup)?
            {
                return Err(Error::Startup);
            }
            preflight_received_native(root, offer, &prepared, permission, true).await?;
            let profile = if format == NativeHistoryFormat::ClaudeTranscriptV1 {
                prepared.native_path = match work_checkpoint::owned_claude_transcript(&prepared)
                    .map_err(|_| Error::Startup)?
                {
                    Some(path) => path,
                    None => install_claude_transcript(&prepared).map_err(|_| Error::Startup)?,
                };
                None
            } else {
                let profile = work_checkpoint::managed_native_profile(root, format)
                    .map_err(|_| Error::Startup)?;
                let owner = managed_generation(
                    &offer.work_id,
                    offer.generation.checked_add(1).ok_or(Error::Startup)?,
                )?;
                prepared.native_path =
                    work_checkpoint::install_managed_native_transfer(&prepared, &profile, owner)
                        .map_err(|_| Error::Startup)?;
                Some(profile)
            };
            let harness = native_work_harness(format).map_err(|_| Error::Startup)?;
            let mut config = base_resume_config(&prepared, permission, harness)?;
            config.agent_dir = profile.clone();
            if format == NativeHistoryFormat::ClaudeTranscriptV1 {
                config.native_subagents = Some(false);
                config.background_tasks = Some(false);
            }
            let (runtime, events) = if format == NativeHistoryFormat::AntigravityConversationV1 {
                let profile = profile.as_deref().ok_or(Error::Startup)?;
                let (launch, _) = work_antigravity_command(profile).map_err(|_| Error::Startup)?;
                NativeRuntime::spawn_acp(config, launch).await
            } else {
                NativeRuntime::spawn(config).await
            }
            .map_err(|_| Error::Startup)?;
            (runtime, events, None)
        } else {
            let (_, modes) = workspace_gate(account, settings)?;
            let mode = modes
                .iter()
                .find(|mode| mode.id.as_str() == settings.mode)
                .ok_or(Error::Workspace)?;
            let relay = model_relay
                .get_or_try_init(|| Relay::start(account.clone()))
                .await?;
            let lease = Arc::new(relay.register_session(generation)?);
            let lease_probe = Arc::downgrade(&lease);
            let agents = private_directory(&root.join("agents"))?;
            let agent_dir = private_directory(&agents.join(id.to_string()))?;
            let agent = prepare_pi_agent_dir(
                &agent_dir,
                &lease.base_url(),
                &modes,
                NANO_GUARD_EXTENSION_SOURCE,
            )
            .map_err(|_| Error::Local)?;
            prepare_pi_bundled_assets(&agent_dir, NANO_BUNDLED_ASSETS).map_err(|_| Error::Local)?;
            // Full access runs without the approval guard, as Nano Desktop does.
            let guard_extension =
                (permission != Permission::FullAccess).then_some(agent.guard_path);
            let config = resume_config(
                &prepared,
                permission,
                WorkspaceModel {
                    id: mode.id.as_str().into(),
                    provider: Some("nano".into()),
                    name: mode.name.clone(),
                    thinking_levels: None,
                },
                NanoRuntimeLaunch {
                    agent_dir,
                    bundle_cache_dir: root.to_owned(),
                    guard_extension,
                    relay_key: NanoRelayKey::new(lease.key().expose()),
                },
            )?;
            let (runtime, events) = NativeRuntime::spawn_installed_nano(
                config,
                &settings.native.node,
                &settings.native.cli,
            )
            .await
            .map_err(|_| Error::Startup)?;
            runtime.attach_lease(Box::new(lease));
            (runtime, events, Some(lease_probe))
        };
        let changes = account.subscribe();
        if !confirmed_binding(&mut events, &prepared)
            || transport_gate(account, settings).ok() != Some(generation)
            || (!native_provider
                && workspace_gate(account, settings).map(|gate| gate.0).ok() != Some(generation))
        {
            let _ = runtime.terminate().await;
            return Err(Error::Startup);
        }
        let authority = PromptAuthority {
            account: account.clone(),
            generation,
            settings: settings.clone(),
            db: root.join("ownership.sqlite3"),
            transfer: offer.clone(),
            lease: lease_probe,
            native_provider,
        };
        // A local line can wait to be dispatched, but only an idle native
        // session admits it. Busy requests never become follow-ups.
        let (input, prompts) = if settings.interactive {
            let (tx, rx) = mpsc::channel(1);
            (Some(tx), Some(rx))
        } else {
            (None, None)
        };
        let (control, requests) = mpsc::channel(1);
        let runner = tokio::spawn(run_session(
            runtime,
            events,
            changes,
            authority,
            (prompts, requests),
        ));
        let attachments_root = prepared
            .project_path
            .parent()
            .map(|stage| stage.join("attachments"))
            .ok_or(Error::Startup)?;
        let known = web_send::Known::checkpoint(
            prepared.native_id.clone(),
            prepared.project_path.clone(),
            attachments_root,
            prepared
                .attachments
                .iter()
                .map(|attachment| (attachment.id.clone(), attachment.path.clone()))
                .collect(),
        );
        self.0.insert(
            id,
            Session {
                work: offer.work_id.clone(),
                permission,
                runner,
                input,
                control,
                known,
                native_path: prepared.native_path.clone(),
                native_provider,
            },
        );
        Ok(())
    }
}

struct PromptAuthority {
    account: NanoAccount,
    generation: AccountGeneration,
    settings: Settings,
    db: PathBuf,
    transfer: Handover,
    lease: Option<Weak<RelaySession>>,
    native_provider: bool,
}

impl PromptAuthority {
    async fn allows_prompt(&self) -> bool {
        let lease_ended = || {
            self.lease
                .as_ref()
                .is_some_and(|lease| lease.strong_count() == 0)
        };
        if lease_ended()
            || self.account.access_token().await.is_err()
            || lease_ended()
            || transport_gate(&self.account, &self.settings).ok() != Some(self.generation)
            || (self.lease.is_some()
                && workspace_gate(&self.account, &self.settings)
                    .map(|gate| gate.0)
                    .ok()
                    != Some(self.generation))
        {
            return false;
        }
        owns_transferred_generation(&self.db, &self.transfer)
    }
}

pub(crate) fn owns_transferred_generation(db: &Path, transfer: &Handover) -> bool {
    // The offer carries the source generation. Durable acceptance advances it.
    let Some(generation) = transfer.generation.checked_add(1) else {
        return false;
    };
    OwnershipStore::can_execute_generation_at(db, &transfer.target, &transfer.work_id, generation)
        .unwrap_or(false)
}

async fn run_session(
    runtime: NativeRuntime,
    mut events: NativeEventReceiver,
    mut changes: tokio::sync::watch::Receiver<piui_nano::NanoAccountStatusV1>,
    authority: PromptAuthority,
    (mut prompts, mut requests): (Option<mpsc::Receiver<String>>, mpsc::Receiver<Control>),
) {
    let id = authority.transfer.id;
    let mut gate = TurnGate::new();
    gate.completed = authority.native_provider;
    loop {
        tokio::select! {
            biased;
            result = changes.changed() => {
                let status = changes.borrow_and_update();
                if result.is_err() || authority.account.generation() != authority.generation
                    || status.state != piui_nano::NanoAccountStateV1::SignedIn
                    || status.selected_workspace_id.as_deref() != Some(authority.settings.workspace.as_str())
                {
                    break;
                }
            }
            event = events.recv() => match event {
                None | Some(NativeEvent::Status { status: SessionStatus::Failed | SessionStatus::Closed }) => break,
                Some(NativeEvent::Status { status }) => gate.status(status),
                Some(NativeEvent::Approval { approval }) if authority.native_provider => {
                    // Deny authority requests when no interactive native
                    // approval channel is attached to this headless runner.
                    let decision = if approval.decisions.contains(&ApprovalDecision::Deny) {
                        ApprovalDecision::Deny
                    } else {
                        ApprovalDecision::Cancel
                    };
                    if events.buffer_while(runtime.respond(approval.id, decision, None)).await.is_err() {
                        break;
                    }
                }
                Some(NativeEvent::Block { block }) if prompts.is_some()
                    && block.kind == BlockKind::Assistant && block.status == BlockStatus::Complete => {
                    if let Some(text) = block.text { display_assistant(id, &text); }
                }
                Some(NativeEvent::TurnCompleted { outcome }) => {
                    gate.turn(outcome);
                    if outcome == TurnOutcome::Failed && prompts.is_some() {
                        eprintln!("Nano transfer {id}: the prompt did not complete.");
                    }
                }
                _ => {}
            },
            text = next_prompt(&mut prompts) => {
                let Some(text) = text else { break };
                if !gate.idle || !authority.allows_prompt().await {
                    eprintln!("Nano transfer {id} cannot accept a prompt right now.");
                    continue;
                }
                gate.prompt_sent();
                if events.buffer_while(runtime.prompt(text, PromptMode::Prompt)).await.is_err() {
                    eprintln!("Nano transfer {id}: the native session did not confirm the prompt.");
                    // The native action's result is unknown. Do not retry or
                    // unlock a further prompt until a fresh idle event arrives.
                }
            },
            request = requests.recv() => {
                let Some(request) = request else { break };
                let Control::Quiesce { native_id, native_path, reply } = request else {
                    let Control::Snapshot { native_id, native_path, reply } = request else { continue };
                    // Only this task holds the native process, so only it can
                    // say the session is idle; a busy one refuses at once.
                    let answer = if gate.idle {
                        idle_history(&runtime, &mut events, &native_id, &native_path).await
                    } else {
                        Err("the session is not idle; wait for its answer and repeat the command")
                    };
                    let _ = reply.send(answer);
                    continue;
                };
                if !gate.settled()
                    || !settled_snapshot(&runtime, &mut events, &native_id, &native_path).await
                {
                    let _ = reply.send(Err("the session is not idle after a completed turn"));
                    continue;
                }
                // A graceful native disposal, then the owned process tree.
                if events.buffer_while(runtime.dispose()).await.is_ok() {
                    let _ = reply.send(Ok(()));
                    return;
                }
                let _ = reply.send(Err(STOP_FAILED));
                break;
            }
        }
    }
    let _ = runtime.terminate().await;
}

/// The typed history of a session that is idle at exactly the expected native
/// identity and history file.
async fn idle_history(
    runtime: &NativeRuntime,
    events: &mut NativeEventReceiver,
    native_id: &str,
    native_path: &Path,
) -> Result<web_send::Idle, &'static str> {
    let snapshot = events
        .buffer_while(runtime.snapshot())
        .await
        .map_err(|_| "the session could not report its history")?;
    let bound = snapshot
        .native_path
        .as_deref()
        .and_then(|path| fs::canonicalize(path).ok())
        .as_deref()
        == Some(native_path);
    web_send::idle_from(snapshot, native_id, bound)
}

async fn settled_snapshot(
    runtime: &NativeRuntime,
    events: &mut NativeEventReceiver,
    native_id: &str,
    native_path: &Path,
) -> bool {
    let Ok(snapshot) = events.buffer_while(runtime.snapshot()).await else {
        return false;
    };
    let path = snapshot
        .native_path
        .as_deref()
        .and_then(|path| fs::canonicalize(path).ok());
    snapshot.status == SessionStatus::Idle
        && snapshot.materialized == Some(true)
        && snapshot.approvals.is_empty()
        && !snapshot
            .tasks
            .iter()
            .any(|task| task.status == NativeTaskStatus::Running)
        && snapshot.native_id == native_id
        && path.as_deref() == Some(native_path)
}

async fn next_prompt(input: &mut Option<mpsc::Receiver<String>>) -> Option<String> {
    match input {
        Some(input) => input.recv().await,
        None => std::future::pending().await,
    }
}

fn display_assistant(id: CommandId, text: &str) {
    let safe: String = text
        .chars()
        .filter(|ch| !ch.is_control() || matches!(ch, '\n' | '\t'))
        .collect();
    eprintln!("Nano {id}\n{safe}");
}

fn resume_config(
    prepared: &PreparedCheckpoint,
    permission: Permission,
    model: WorkspaceModel,
    launch: NanoRuntimeLaunch,
) -> Result<NativeRuntimeConfig, Error> {
    let mut config = base_resume_config(prepared, permission, HarnessKind::Nano)?;
    config.model = Some(model);
    config.nano = Some(launch);
    Ok(config)
}

fn base_resume_config(
    prepared: &PreparedCheckpoint,
    permission: Permission,
    harness: HarnessKind,
) -> Result<NativeRuntimeConfig, Error> {
    let sessions = prepared
        .native_path
        .parent()
        .ok_or(Error::Startup)?
        .to_owned();
    Ok(NativeRuntimeConfig {
        harness,
        cwd: prepared.project_path.clone(),
        session_dir: sessions,
        native_id: Some(prepared.native_id.clone()),
        native_path: Some(prepared.native_path.clone()),
        fork: None,
        title: None,
        model: None,
        thinking_level: None,
        instructions: None,
        base_instructions: None,
        service_tier: None,
        resource_rules: None,
        permission_mode: permission.runtime(),
        network_access: false,
        allowed_tools: None,
        native_subagents: None,
        background_tasks: None,
        daemon_socket: None,
        package_root: None,
        agent_dir: None,
        kernel_python: None,
        coordination: false,
        plugin_mcp_servers: Vec::new(),
        host_tools: Vec::new(),
        nano: None,
    })
}

fn confirmed_binding(events: &mut NativeEventReceiver, prepared: &PreparedCheckpoint) -> bool {
    let mut confirmed = false;
    while let Some(event) = events.try_recv() {
        match event {
            NativeEvent::Binding {
                native_id,
                native_path,
            } => {
                let same_path = native_path
                    .and_then(|path| fs::canonicalize(path).ok())
                    .is_some_and(|path| path == prepared.native_path);
                if native_id != prepared.native_id || !same_path {
                    return false;
                }
                confirmed = true;
            }
            NativeEvent::Status {
                status: SessionStatus::Failed | SessionStatus::Closed,
            } => {
                return false;
            }
            _ => {}
        }
    }
    confirmed
}

impl Drop for Sessions {
    fn drop(&mut self) {
        for session in self.0.values() {
            session.runner.abort();
        }
    }
}

#[cfg(test)]
pub(crate) mod tests;
