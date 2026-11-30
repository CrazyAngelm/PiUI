//! Opt-in local Fusion (ADR-043) for the headless host: one lead and one
//! sidekick, both on the verified installed Nano runtime, brokered by the
//! shared [`FusionBroker`] of `piui_runtime::fusion`. This module is only the
//! `FusionHost` adapter over [`NativeRuntime`] and the console; it has no
//! second broker, no new authentication and no provider client.
//!
//! * The operator opts in twice: by running `host fusion` (or `host serve
//!   --fusion`) with an explicit `--project`, and by typing
//!   `fusion <mode>` at the local terminal. Nothing starts on its own.
//! * Each role runs a separate Nano process with its own agent directory and
//!   its own native history, under a private directory below the application
//!   directory. Both models are reached through the signed Nano relay of the
//!   current account; no key is read or stored here.
//! * The lead alone receives the `sidekick` host tool. The bridge's
//!   `SidekickRequest` is answered through [`FusionBroker::handle`] and the
//!   answer is written back with `sidekick_response`; the delivery of a
//!   claimed report is then reported as sent, failed or uncertain exactly as
//!   Nano Desktop does. The sidekick gets no host tool, no coordinator, no
//!   native subagents and no background work.
//! * No role runs above the explicitly agreed mode (`--permission`, default
//!   read-only, confirmed at the terminal). `native` is refused: this host
//!   cannot carry its approval dialogs to a person.
//! * A pair started here with `host fusion` is never transferred, resumed or
//!   handed back: transfer flags and the `return` family are refused, and an
//!   earlier pair is not reopened by a later process (its journal keeps any
//!   `uncertain` round).
//! * A pair that arrives from another device as one transfer is a different
//!   role of the same [`Inner`]: see [`handoff`]. It runs on the exact native
//!   histories the checkpoint supplied, and every mutable operation (both
//!   model prompts, the lead's `sidekick` tool calls, queued deliveries and the
//!   person's decisions) is tied to the durable ownership of that exact
//!   generation through [`handoff::Owner`].

use std::collections::{BTreeSet, HashMap, HashSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard, OnceLock, PoisonError, Weak};

use piui_nano::agent_dir::prepare_pi_bundled_assets;
use piui_nano::{
    AccountGeneration, NanoAccount, NanoAccountStateV1, NanoAccountStatusV1, Relay,
    prepare_pi_agent_dir,
};
use piui_remote_host::ids::CommandId;
use piui_runtime::fusion::broker::{
    FusionBroker, FusionHost, HostFailure, HostFuture, SessionActivity, SidekickLaunch, TurnState,
};
use piui_runtime::fusion::model::{
    FactCommand, FusionCommandV1, FusionOptions, FusionPair, FusionResultV1, FusionRole,
    FusionRoleName, FusionStateV1,
};
use piui_runtime::fusion::review::{ReviewArea, ReviewContentV1, ReviewFileV1};
use piui_runtime::fusion::{FileFusionStore, FusionError, logic, ops};
use piui_runtime::nano::{NANO_BUNDLED_ASSETS, NANO_GUARD_EXTENSION_SOURCE};
use piui_runtime::workspace_runtime::{
    ApprovalDecision, BlockKind, BlockStatus, BridgeFailureCode, HarnessKind, HostTool,
    NanoRelayKey, NanoRuntimeLaunch, NativeEvent, NativeEventReceiver, NativeRuntime,
    NativeRuntimeConfig, NativeRuntimeError, NativeSnapshot, PermissionMode, PromptMode,
    SessionStatus, SidekickCallIdentity, TurnOutcome, WorkspaceModel,
};
use serde_json::{Map, Value, json};
use sha2::{Digest as _, Sha256};
use tokio::sync::watch;
use tokio::task::JoinHandle;

use crate::permission::Permission;
use crate::{Error, Settings, expect_account, native, private_directory, terminal};

/// Receiving and handing back a whole pair (one WorkId, one journal, two
/// histories). A child of this module so it shares [`Inner`] and the pump.
#[path = "fusion_handoff.rs"]
pub(crate) mod handoff;
use handoff::Owner;

/// The parsed local Fusion request: the common host settings (account,
/// workspace, Nano mode, permission ceiling, installed runtime) and the one
/// project folder both roles work in.
pub(crate) struct Local {
    pub settings: Settings,
    pub project: PathBuf,
}

/// Accepts only an absolute, existing directory that is not a link and has no
/// link in its path: Fusion never starts in an unverified folder.
pub(crate) fn local(settings: Settings, project: &str) -> Result<Local, Error> {
    let project = native::direct(Path::new(project), true).map_err(|_| {
        Error::Fusion("--project must be an absolute existing directory without links")
    })?;
    Ok(Local { settings, project })
}

fn locked<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

// ---------------------------------------------------------------------------
// Session policy (the hooks Desktop keeps in `FusionSessions`)
// ---------------------------------------------------------------------------

/// What the shared policy decides for one Fusion member at start.
#[derive(Debug, PartialEq, Eq)]
struct Setup {
    role: FusionRoleName,
    host_tools: Vec<HostTool>,
    instructions: String,
    /// A sidekick never runs work past the end of its turn (ADR-076).
    background_free: bool,
}

/// `None`: the session is not a member of any Fusion pair.
fn setup(broker: &FusionBroker, session_id: &str) -> Option<Setup> {
    let (role, _, harness, options) = broker.membership(session_id)?;
    Some(policy(role, harness, options))
}

fn policy(role: FusionRoleName, harness: HarnessKind, options: FusionOptions) -> Setup {
    match role {
        FusionRoleName::Lead => Setup {
            role,
            host_tools: harness
                .supports_sidekick_tool()
                .then_some(HostTool::Sidekick)
                .into_iter()
                .collect(),
            instructions: logic::LEAD_INSTRUCTIONS.to_owned(),
            background_free: false,
        },
        FusionRoleName::Sidekick => Setup {
            role,
            host_tools: Vec::new(),
            instructions: logic::sidekick_instructions(options.pushback),
            background_free: true,
        },
    }
}

/// The runtime configuration of one role. Fresh sessions name a new history
/// file below the role's own private session directory; a reopened sidekick
/// names the same file, so its history continues. Nothing is shared between
/// roles: not the history, not the agent directory.
fn session_config(
    spec: &Spec,
    project: &Path,
    setup: &Setup,
    launch: NanoRuntimeLaunch,
) -> NativeRuntimeConfig {
    NativeRuntimeConfig {
        harness: HarnessKind::Nano,
        cwd: project.to_owned(),
        session_dir: spec.sessions.clone(),
        // A received role reopens its exact history; a fresh one names a new
        // file and the bridge assigns the identity.
        native_id: spec.native_id.clone(),
        native_path: Some(spec.native_path.clone()),
        fork: None,
        title: None,
        model: Some(spec.model.clone()),
        thinking_level: None,
        instructions: Some(setup.instructions.clone()),
        base_instructions: None,
        service_tier: None,
        resource_rules: None,
        permission_mode: spec.permission.runtime(),
        network_access: false,
        allowed_tools: None,
        // Nano has no native subagents to enable or disable.
        native_subagents: None,
        background_tasks: setup.background_free.then_some(false),
        daemon_socket: None,
        package_root: None,
        agent_dir: None,
        kernel_python: None,
        coordination: false,
        plugin_mcp_servers: Vec::new(),
        host_tools: setup.host_tools.clone(),
        nano: Some(launch),
    }
}

/// A role runs only in a mode this host can honour and the owner agreed to:
/// never `native` (no approval terminal) or `workspace-write` (not a Nano
/// preset), and never above the local ceiling.
fn role_permission(mode: PermissionMode, ceiling: Permission) -> Option<Permission> {
    let permission = match mode {
        PermissionMode::ReadOnly => Permission::ReadOnly,
        PermissionMode::FullAccess => Permission::FullAccess,
        PermissionMode::Native | PermissionMode::WorkspaceWrite => return None,
    };
    (permission <= ceiling).then_some(permission)
}

// ---------------------------------------------------------------------------
// Sidekick tool answers and their delivery (the callbacks of Desktop)
// ---------------------------------------------------------------------------

/// Whether a failed `sidekick_response` proves the bridge did not consume the
/// answer. The same rule as Desktop's `sidekick_response_unconsumed`
/// (`workspace_api.rs`): a typed bridge refusal, or the host's own refusal,
/// proves nothing was taken; `native-outcome-unknown`, a timeout, a closed
/// channel or a dead runtime may follow a consumed answer and stay ambiguous.
fn response_unconsumed(error: &NativeRuntimeError) -> bool {
    match error {
        NativeRuntimeError::Bridge(BridgeFailureCode::OutcomeUnknown) => false,
        NativeRuntimeError::Bridge(_) | NativeRuntimeError::InvalidConfiguration => true,
        _ => false,
    }
}

#[derive(Debug, PartialEq, Eq)]
enum Delivery {
    Sent,
    /// Provably not taken: the report goes back to the queue.
    Failed,
    /// May have been taken: never sent again until the person decides.
    Uncertain,
}

/// What a `sidekick_response` outcome means for the report it carried.
fn classify(sent: Result<(), NativeRuntimeError>) -> Delivery {
    match sent {
        Ok(()) => Delivery::Sent,
        Err(error) if response_unconsumed(&error) => Delivery::Failed,
        Err(_) => Delivery::Uncertain,
    }
}

fn unavailable_result() -> Value {
    json!({
        "ok": false,
        "code": "sidekick-unavailable",
        "message": "Fusion is not available for this session.",
        "text": "[Nano sidekick refused: sidekick-unavailable] Fusion is not available for this session.",
    })
}

/// One `sidekick` call of the lead: the broker answers, the answer is written
/// back, and a claimed report is marked sent, failed or uncertain. The
/// handoff runs to its end even when closing the lead aborts the caller.
async fn answer_call(
    runtime: Arc<NativeRuntime>,
    broker: FusionBroker,
    lead: String,
    request_id: String,
    call: (SidekickCallIdentity, Map<String, Value>),
) {
    let (identity, operation) = call;
    let (result, claimed) = broker.handle(&lead, &identity, operation).await;
    let task = tokio::spawn(async move {
        let delivery = classify(runtime.sidekick_response(request_id, result).await);
        if let Some(round_id) = claimed {
            match delivery {
                Delivery::Sent => broker.delivery_sent(&lead, &round_id).await,
                Delivery::Failed => broker.delivery_failed(&lead, &round_id).await,
                Delivery::Uncertain => broker.delivery_uncertain(&lead, &round_id).await,
            }
        }
    });
    let _ = task.await;
}

// ---------------------------------------------------------------------------
// The host
// ---------------------------------------------------------------------------

#[derive(Clone)]
struct Spec {
    role: FusionRoleName,
    model: WorkspaceModel,
    permission: Permission,
    agent: PathBuf,
    sessions: PathBuf,
    native_path: PathBuf,
    /// Set exactly for a received role: the identity its history must bind to.
    native_id: Option<String>,
}

/// The private directories of one session: its Nano agent directory and its
/// own native history directory, below the pair's directory. A session id is
/// a validated `[A-Za-z0-9_-]` name, so it is safe as a path component.
fn role_spec(
    state: &Path,
    lead: &str,
    session_id: &str,
    role: FusionRoleName,
    model: WorkspaceModel,
    permission: Permission,
) -> Result<Spec, Error> {
    ops::validate_id(lead).map_err(|_| Error::Local)?;
    ops::validate_id(session_id).map_err(|_| Error::Local)?;
    let pairs = private_directory(&state.join("pairs"))?;
    let pair = private_directory(&pairs.join(lead))?;
    let own = private_directory(&pair.join(session_id))?;
    let agent = private_directory(&own.join("agent"))?;
    let sessions = private_directory(&own.join("sessions"))?;
    Ok(Spec {
        role,
        model,
        permission,
        agent,
        native_path: sessions.join("session.jsonl"),
        sessions,
        native_id: None,
    })
}

/// A received role: its history is the exact file the verified checkpoint
/// supplied (never a copy and never a path from the peer), its agent
/// directory is private to this role below the pair's directory.
fn received_spec(
    state: &Path,
    lead: &str,
    session_id: &str,
    (native_id, native_path): (&str, &Path),
    role: (FusionRoleName, WorkspaceModel, Permission),
) -> Result<Spec, Error> {
    ops::validate_id(lead).map_err(|_| Error::Local)?;
    ops::validate_id(session_id).map_err(|_| Error::Local)?;
    let sessions = native_path.parent().ok_or(Error::Local)?.to_owned();
    let pairs = private_directory(&state.join("pairs"))?;
    let pair = private_directory(&pairs.join(lead))?;
    let own = private_directory(&pair.join(session_id))?;
    let (role, model, permission) = role;
    Ok(Spec {
        role,
        model,
        permission,
        agent: private_directory(&own.join("agent"))?,
        native_path: native_path.to_owned(),
        sessions,
        native_id: Some(native_id.to_owned()),
    })
}

/// The binding the bridge reported must be exactly this role's own file:
/// never another history, never a missing identity.
fn bound(snapshot: &NativeSnapshot, spec: &Spec) -> bool {
    let Some(path) = snapshot.native_path.as_deref().map(Path::new) else {
        return false;
    };
    let (Some(parent), Some(name)) = (path.parent(), path.file_name()) else {
        return false;
    };
    let (Ok(parent), Ok(expected)) = (fs::canonicalize(parent), fs::canonicalize(&spec.sessions))
    else {
        return false;
    };
    !snapshot.native_id.is_empty()
        && spec
            .native_id
            .as_deref()
            .is_none_or(|identity| identity == snapshot.native_id)
        && parent == expected
        && Some(name) == spec.native_path.file_name()
}

struct Live {
    runtime: Arc<NativeRuntime>,
    turns: watch::Sender<TurnState>,
    generation: AccountGeneration,
    approvals: Mutex<BTreeSet<String>>,
    tasks: Mutex<Vec<JoinHandle<()>>>,
    pump: Mutex<Option<JoinHandle<()>>>,
}

impl Live {
    fn track(&self, task: JoinHandle<()>) {
        let mut tasks = locked(&self.tasks);
        tasks.retain(|task| !task.is_finished());
        tasks.push(task);
    }

    fn abort_tasks(&self) {
        for task in locked(&self.tasks).drain(..) {
            task.abort();
        }
    }

    fn ended(&self) -> bool {
        locked(&self.pump)
            .as_ref()
            .is_none_or(JoinHandle::is_finished)
    }

    fn abort(&self) {
        self.abort_tasks();
        if let Some(pump) = locked(&self.pump).take() {
            pump.abort();
        }
    }

    /// Graceful disposal, then the owned process tree.
    async fn stop(&self) {
        self.runtime.begin_retirement();
        if self.runtime.dispose().await.is_err() {
            let _ = self.runtime.terminate().await;
        }
        self.abort();
    }
}

struct Inner {
    account: NanoAccount,
    settings: Settings,
    project: PathBuf,
    state: PathBuf,
    relay: Relay,
    broker: OnceLock<FusionBroker>,
    specs: Mutex<HashMap<String, Spec>>,
    live: Mutex<HashMap<String, Arc<Live>>>,
    /// Serializes starts and closes of sessions, as Desktop's operation gate.
    gate: tokio::sync::Mutex<()>,
    /// Set exactly for a received pair: the durable proof that this device
    /// still owns that exact generation of the work. Nothing mutable runs
    /// without it.
    owner: Option<Owner>,
    /// Names the transfer in terminal output (`None`: the local pair).
    tag: Option<String>,
}

fn host_error(failure: HostFailure) -> FusionError {
    match failure {
        HostFailure::SignInRequired => {
            FusionError::new("NANO_SIGN_IN_REQUIRED", "Sign in to your Nano account.")
        }
        HostFailure::Unavailable | HostFailure::AcceptanceUnknown => FusionError::new(
            "RUNTIME_FAILED",
            "The native harness could not complete the request.",
        ),
    }
}

impl Inner {
    fn live_of(&self, id: &str) -> Result<Arc<Live>, HostFailure> {
        locked(&self.live)
            .get(id)
            .filter(|live| !live.ended())
            .cloned()
            .ok_or(HostFailure::Unavailable)
    }

    /// The project must still be the verified directory and the account still
    /// the one that started the session, in the same entitled workspace.
    fn authorized(&self, generation: AccountGeneration) -> Result<(), HostFailure> {
        if native::direct(&self.project, true).ok().as_deref() != Some(self.project.as_path()) {
            return Err(HostFailure::Unavailable);
        }
        if !self.holds_work() {
            return Err(HostFailure::Unavailable);
        }
        match native::workspace_gate(&self.account, &self.settings) {
            Ok((current, _)) if current == generation => Ok(()),
            _ => Err(HostFailure::SignInRequired),
        }
    }

    /// A received pair runs only while the durable ownership record still
    /// names this device as the owner of the exact accepted generation. The
    /// local pair has no transferred owner to check.
    fn holds_work(&self) -> bool {
        self.owner.as_ref().is_none_or(Owner::holds)
    }

    /// Whether `model` may run a role here. The local pair runs only the mode
    /// the operator named; a received pair keeps the models its owner chose
    /// as long as the workspace still offers each of them.
    fn model_allowed(&self, model: &WorkspaceModel) -> bool {
        if self.owner.is_none() {
            return model.id == self.settings.mode;
        }
        native::workspace_gate(&self.account, &self.settings).is_ok_and(|(_, modes)| {
            modes
                .iter()
                .any(|mode| mode.available && mode.id.as_str() == model.id)
        })
    }

    fn register_sidekick(&self, launch: &SidekickLaunch) -> Result<(), HostFailure> {
        ops::validate_id(&launch.session_id).map_err(|_| HostFailure::Unavailable)?;
        let broker = self.broker.get().ok_or(HostFailure::Unavailable)?;
        match broker.membership(&launch.session_id) {
            Some((FusionRoleName::Sidekick, lead, HarnessKind::Nano, _))
                if lead == launch.lead_session_id => {}
            _ => return Err(HostFailure::Unavailable),
        }
        let role = &launch.role;
        if role.harness != HarnessKind::Nano
            || role.thinking_level.is_some()
            || role.service_tier.is_some()
        {
            return Err(HostFailure::Unavailable);
        }
        let permission = role_permission(role.permission_mode, self.settings.permission)
            .ok_or(HostFailure::Unavailable)?;
        let model = role
            .model
            .clone()
            .filter(|model| self.model_allowed(model))
            .ok_or(HostFailure::Unavailable)?;
        let spec = role_spec(
            &self.state,
            &launch.lead_session_id,
            &launch.session_id,
            FusionRoleName::Sidekick,
            model,
            permission,
        )
        .map_err(|_| HostFailure::Unavailable)?;
        locked(&self.specs)
            .entry(launch.session_id.clone())
            .or_insert(spec);
        Ok(())
    }

    async fn start_lead(
        self: &Arc<Self>,
        lead: &str,
        role: &FusionRole,
    ) -> Result<(), FusionError> {
        let permission = role_permission(role.permission_mode, self.settings.permission)
            .ok_or_else(FusionError::not_supported)?;
        let model = role
            .model
            .clone()
            .filter(|model| self.model_allowed(model))
            .ok_or_else(FusionError::not_supported)?;
        let spec = role_spec(
            &self.state,
            lead,
            lead,
            FusionRoleName::Lead,
            model,
            permission,
        )
        .map_err(|_| FusionError::io())?;
        let _gate = self.gate.lock().await;
        locked(&self.specs).insert(lead.to_owned(), spec);
        let opened = self.open(lead).await;
        if opened.is_err() {
            locked(&self.specs).remove(lead);
        }
        opened.map_err(host_error)
    }

    /// The spec of a session. A received pair that started a later sidekick
    /// here (after a reset) lost that spec with the process: the pair's own
    /// role names the model and mode again, and the same private directories
    /// name the same history, which continues.
    async fn spec_of(&self, id: &str) -> Option<Spec> {
        if let Some(spec) = locked(&self.specs).get(id).cloned() {
            return Some(spec);
        }
        self.owner.as_ref()?;
        let broker = self.broker.get()?;
        let (role, lead, harness, _) = broker.membership(id)?;
        if role != FusionRoleName::Sidekick || harness != HarnessKind::Nano {
            return None;
        }
        let pair = broker.state(&lead).await?.pair;
        if pair.sidekick.thinking_level.is_some() || pair.sidekick.service_tier.is_some() {
            return None;
        }
        let permission = role_permission(pair.sidekick.permission_mode, self.settings.permission)?;
        let model = pair
            .sidekick
            .model
            .filter(|model| self.model_allowed(model))?;
        let spec = role_spec(
            &self.state,
            &lead,
            id,
            FusionRoleName::Sidekick,
            model,
            permission,
        )
        .ok()?;
        Some(
            locked(&self.specs)
                .entry(id.to_owned())
                .or_insert(spec)
                .clone(),
        )
    }

    /// Starts the session `id` from its spec unless it is already live. The
    /// caller holds the gate. The one place a Nano process starts.
    async fn open(self: &Arc<Self>, id: &str) -> Result<(), HostFailure> {
        let spec = self.spec_of(id).await.ok_or(HostFailure::Unavailable)?;
        if self.live_of(id).is_ok() {
            return Ok(());
        }
        // No process starts for work this device no longer owns.
        if !self.holds_work() {
            return Err(HostFailure::Unavailable);
        }
        let broker = self.broker.get().ok_or(HostFailure::Unavailable)?;
        let setup = setup(broker, id).ok_or(HostFailure::Unavailable)?;
        if setup.role != spec.role || spec.permission > self.settings.permission {
            return Err(HostFailure::Unavailable);
        }
        if native::direct(&self.project, true).ok().as_deref() != Some(self.project.as_path()) {
            return Err(HostFailure::Unavailable);
        }
        let (generation, modes) = native::workspace_gate(&self.account, &self.settings)
            .map_err(|_| HostFailure::SignInRequired)?;
        let lease = Arc::new(
            self.relay
                .register_session(generation)
                .map_err(|_| HostFailure::SignInRequired)?,
        );
        let agent = prepare_pi_agent_dir(
            &spec.agent,
            &lease.base_url(),
            &modes,
            NANO_GUARD_EXTENSION_SOURCE,
        )
        .map_err(|_| HostFailure::Unavailable)?;
        prepare_pi_bundled_assets(&spec.agent, NANO_BUNDLED_ASSETS)
            .map_err(|_| HostFailure::Unavailable)?;
        // Full access runs without the approval guard, as everywhere else.
        let guard_extension =
            (spec.permission != Permission::FullAccess).then_some(agent.guard_path);
        let launch = NanoRuntimeLaunch {
            agent_dir: spec.agent.clone(),
            bundle_cache_dir: self.state.clone(),
            guard_extension,
            relay_key: NanoRelayKey::new(lease.key().expose()),
        };
        let config = session_config(&spec, &self.project, &setup, launch);
        let (runtime, mut events) = NativeRuntime::spawn_installed_nano(
            config,
            &self.settings.native.node,
            &self.settings.native.cli,
        )
        .await
        .map_err(|_| HostFailure::Unavailable)?;
        runtime.attach_lease(Box::new(lease));
        let changes = self.account.subscribe();
        let snapshot = events.buffer_while(runtime.snapshot()).await;
        let Ok(snapshot) = snapshot else {
            let _ = runtime.terminate().await;
            return Err(HostFailure::Unavailable);
        };
        let still = native::workspace_gate(&self.account, &self.settings)
            .map(|gate| gate.0)
            .ok();
        if !bound(&snapshot, &spec) || still != Some(generation) {
            let _ = runtime.terminate().await;
            return Err(HostFailure::Unavailable);
        }
        let live = Arc::new(Live {
            runtime: Arc::new(runtime),
            turns: watch::channel(TurnState {
                generation: 0,
                status: snapshot.status,
                outcome: None,
            })
            .0,
            generation,
            approvals: Mutex::new(BTreeSet::new()),
            tasks: Mutex::new(Vec::new()),
            pump: Mutex::new(None),
        });
        let task = tokio::spawn(pump(Pump {
            inner: Arc::downgrade(self),
            id: id.to_owned(),
            role: spec.role,
            live: Arc::clone(&live),
            events,
            changes,
            generation,
            broker: broker.clone(),
            account: self.account.clone(),
            workspace: self.settings.workspace.clone(),
            owner: self.owner.clone(),
            tag: self.tag.clone(),
        }));
        *locked(&live.pump) = Some(task);
        locked(&self.live).insert(id.to_owned(), live);
        Ok(())
    }

    async fn send(&self, id: &str, text: String, mode: PromptMode) -> Result<(), HostFailure> {
        let live = self.live_of(id)?;
        if text.trim().is_empty() {
            return Err(HostFailure::Unavailable);
        }
        self.authorized(live.generation)?;
        // A refusal before the write fails the send. A failure after it is
        // never a refusal: the harness may already be running the prompt
        // (ADR-076).
        match live.runtime.prompt(text, mode).await {
            Ok(()) => Ok(()),
            Err(error) if response_unconsumed(&error) => Err(HostFailure::Unavailable),
            Err(_) => Err(HostFailure::AcceptanceUnknown),
        }
    }

    /// The lead's running turn, interrupted for a pair stop.
    async fn interrupt_lead(&self, lead: &str) -> Result<(), FusionError> {
        let Ok(live) = self.live_of(lead) else {
            return Ok(());
        };
        let running = matches!(
            live.turns.borrow().status,
            SessionStatus::Starting | SessionStatus::Running
        );
        if !running {
            return Ok(());
        }
        live.runtime
            .interrupt()
            .await
            .map_err(|_| host_error(HostFailure::Unavailable))
    }

    async fn snapshot(&self, id: &str) -> Result<NativeSnapshot, HostFailure> {
        let live = self.live_of(id)?;
        live.runtime
            .snapshot()
            .await
            .map_err(|_| HostFailure::Unavailable)
    }

    /// Stops every live session. Used by `quit` and by the teardown guard.
    async fn close_all(&self) {
        let _gate = self.gate.lock().await;
        let all: Vec<Arc<Live>> = locked(&self.live).drain().map(|(_, live)| live).collect();
        for live in all {
            live.stop().await;
        }
    }

    fn abort_all(&self) {
        let all: Vec<Arc<Live>> = locked(&self.live).drain().map(|(_, live)| live).collect();
        for live in all {
            live.abort();
        }
    }
}

/// Dropping it (the command ended or was interrupted) aborts every session
/// task and drops its runtime, which terminates the owned process tree.
struct Teardown(Arc<Inner>);

impl Drop for Teardown {
    fn drop(&mut self) {
        self.0.abort_all();
    }
}

struct Host(Arc<Inner>);

impl FusionHost for Host {
    fn launch_sidekick(&self, launch: SidekickLaunch) -> HostFuture<Result<(), HostFailure>> {
        let inner = Arc::clone(&self.0);
        Box::pin(async move {
            let _gate = inner.gate.lock().await;
            inner.register_sidekick(&launch)?;
            inner.open(&launch.session_id).await
        })
    }

    fn ensure_live(&self, session_id: String) -> HostFuture<Result<(), HostFailure>> {
        let inner = Arc::clone(&self.0);
        Box::pin(async move {
            let _gate = inner.gate.lock().await;
            inner.open(&session_id).await
        })
    }

    fn sidekick_model(&self, session_id: &str) -> Option<WorkspaceModel> {
        locked(&self.0.specs)
            .get(session_id)
            .map(|spec| spec.model.clone())
    }

    // This host offers no way to change a running pair's models: fail closed.
    fn validate_sidekick_role(
        &self,
        _workspace_id: String,
        _role: FusionRole,
    ) -> HostFuture<Result<FusionRole, FusionError>> {
        Box::pin(async { Err(FusionError::not_supported()) })
    }

    fn set_sidekick_model(
        &self,
        _session_id: String,
        _role: FusionRole,
    ) -> HostFuture<Result<FusionRole, FusionError>> {
        Box::pin(async { Err(FusionError::not_supported()) })
    }

    fn discard_sidekick_draft(&self, _session_id: String) -> HostFuture<()> {
        Box::pin(async {})
    }

    fn turns(&self, session_id: &str) -> Result<watch::Receiver<TurnState>, HostFailure> {
        self.0
            .live_of(session_id)
            .map(|live| live.turns.subscribe())
    }

    fn send(
        &self,
        session_id: String,
        text: String,
        mode: PromptMode,
    ) -> HostFuture<Result<(), HostFailure>> {
        let inner = Arc::clone(&self.0);
        Box::pin(async move { inner.send(&session_id, text, mode).await })
    }

    fn interrupt(&self, session_id: String) -> HostFuture<Result<(), HostFailure>> {
        let inner = Arc::clone(&self.0);
        Box::pin(async move {
            let live = inner.live_of(&session_id)?;
            live.runtime
                .interrupt()
                .await
                .map_err(|_| HostFailure::Unavailable)
        })
    }

    fn close(&self, session_id: String) -> HostFuture<()> {
        let inner = Arc::clone(&self.0);
        Box::pin(async move {
            let _gate = inner.gate.lock().await;
            let live = locked(&inner.live).remove(&session_id);
            if let Some(live) = live {
                live.stop().await;
            }
        })
    }

    fn last_answer(
        &self,
        session_id: String,
    ) -> HostFuture<Result<Option<(String, String)>, HostFailure>> {
        let inner = Arc::clone(&self.0);
        Box::pin(async move {
            let snapshot = inner.snapshot(&session_id).await?;
            Ok(snapshot
                .blocks
                .into_iter()
                .rev()
                .find(|block| block.kind == BlockKind::Assistant && block.text.is_some())
                .and_then(|block| block.text.map(|text| (block.id, text))))
        })
    }

    fn answer(
        &self,
        session_id: String,
        block_id: String,
    ) -> HostFuture<Result<Option<String>, HostFailure>> {
        let inner = Arc::clone(&self.0);
        Box::pin(async move {
            let snapshot = inner.snapshot(&session_id).await?;
            Ok(snapshot
                .blocks
                .into_iter()
                .find(|block| block.id == block_id && block.kind == BlockKind::Assistant)
                .and_then(|block| block.text))
        })
    }

    fn answer_with_hash(
        &self,
        session_id: String,
        hash: String,
    ) -> HostFuture<Result<Option<String>, HostFailure>> {
        let inner = Arc::clone(&self.0);
        Box::pin(async move {
            let snapshot = inner.snapshot(&session_id).await?;
            Ok(snapshot
                .blocks
                .into_iter()
                .rev()
                .filter(|block| block.kind == BlockKind::Assistant)
                .filter_map(|block| block.text)
                .find(|text| piui_runtime::git::sha256_hex(text.as_bytes()) == hash))
        })
    }

    fn activity(&self, session_id: String) -> HostFuture<SessionActivity> {
        let inner = Arc::clone(&self.0);
        Box::pin(async move {
            let mut approval_ids: Vec<String> = Vec::new();
            if let Ok(live) = inner.live_of(&session_id) {
                approval_ids.extend(locked(&live.approvals).iter().cloned());
            }
            SessionActivity {
                approval_ids,
                latest: None,
            }
        })
    }

    // `history_contains` and `round_commands` keep the shared defaults: this
    // host does not read the persisted history, so those facts stay unknown
    // (a report that may not have reached the lead stays `uncertain`).

    // The working-tree view is not wired in this host yet: no diff and no
    // file facts, which the broker reports as unavailable, never as "clean".
    fn changes(&self, _lead_session_id: String) -> HostFuture<Option<(Vec<ReviewFileV1>, bool)>> {
        Box::pin(async { None })
    }

    fn file_view(
        &self,
        _lead_session_id: String,
        _path: String,
        _area: ReviewArea,
    ) -> HostFuture<Result<(ReviewContentV1, String), HostFailure>> {
        Box::pin(async { Err(HostFailure::Unavailable) })
    }

    fn round_commands(
        &self,
        _session_id: String,
        _brief_id: String,
        _round_id: String,
    ) -> HostFuture<Option<Vec<FactCommand>>> {
        Box::pin(async { None })
    }
}

// ---------------------------------------------------------------------------
// One session's event pump
// ---------------------------------------------------------------------------

struct Pump {
    inner: Weak<Inner>,
    id: String,
    role: FusionRoleName,
    live: Arc<Live>,
    events: NativeEventReceiver,
    changes: watch::Receiver<NanoAccountStatusV1>,
    generation: AccountGeneration,
    broker: FusionBroker,
    account: NanoAccount,
    workspace: String,
    owner: Option<Owner>,
    tag: Option<String>,
}

fn show(label: &str, text: &str) {
    let safe: String = text
        .chars()
        .filter(|ch| !ch.is_control() || matches!(ch, '\n' | '\t'))
        .collect();
    eprintln!("Nano {label}\n{safe}");
}

async fn pump(pump: Pump) {
    let Pump {
        inner,
        id,
        role,
        live,
        mut events,
        mut changes,
        generation,
        broker,
        account,
        workspace,
        owner,
        tag,
    } = pump;
    let role_label = match role {
        FusionRoleName::Lead => "lead",
        FusionRoleName::Sidekick => "sidekick",
    };
    let label = &match &tag {
        Some(tag) => format!("{role_label} {tag}"),
        None => role_label.to_owned(),
    };
    let mut shown: HashSet<String> = HashSet::new();
    let end = loop {
        tokio::select! {
            biased;
            result = changes.changed() => {
                let status = changes.borrow_and_update();
                if result.is_err()
                    || account.generation() != generation
                    || status.state != NanoAccountStateV1::SignedIn
                    || status.selected_workspace_id.as_deref() != Some(workspace.as_str())
                {
                    break SessionStatus::Failed;
                }
            }
            event = events.recv() => match event {
                None => break SessionStatus::Failed,
                Some(NativeEvent::Status { status }) => {
                    let previous = *live.turns.borrow();
                    live.turns.send_replace(TurnState { status, ..previous });
                    if matches!(status, SessionStatus::Failed | SessionStatus::Closed) {
                        break status;
                    }
                }
                Some(NativeEvent::TurnCompleted { outcome }) => {
                    let previous = *live.turns.borrow();
                    live.turns.send_replace(TurnState {
                        generation: previous.generation.saturating_add(1),
                        status: previous.status,
                        outcome: Some(outcome),
                    });
                    if outcome == TurnOutcome::Failed {
                        eprintln!("Nano {label}: the turn did not complete.");
                    }
                }
                Some(NativeEvent::Approval { approval }) => {
                    // Nothing here can answer an approval: refuse it, never wait.
                    locked(&live.approvals).insert(approval.id.clone());
                    eprintln!("Nano {label}: an approval request was refused; this host runs without approvals.");
                    let _ = events
                        .buffer_while(live.runtime.respond(approval.id, ApprovalDecision::Deny, None))
                        .await;
                }
                Some(NativeEvent::ApprovalResolved { request_id }) => {
                    locked(&live.approvals).remove(&request_id);
                }
                Some(NativeEvent::Block { block })
                    if block.kind == BlockKind::Assistant && block.status == BlockStatus::Complete =>
                {
                    if shown.insert(block.id.clone())
                        && let Some(text) = block.text
                    {
                        show(label, &text);
                    }
                }
                Some(NativeEvent::SidekickRequest { request_id, operation, identity }) => {
                    let runtime = Arc::clone(&live.runtime);
                    let broker = broker.clone();
                    let lead = id.clone();
                    // Only the lead calls the broker, and only while this
                    // device still owns the exact generation of the work.
                    let allowed = role == FusionRoleName::Lead
                        && owner.as_ref().is_none_or(Owner::holds);
                    live.track(tokio::spawn(async move {
                        if allowed {
                            answer_call(runtime, broker, lead, request_id, (identity, operation)).await;
                        } else {
                            let _ = runtime
                                .sidekick_response(request_id, unavailable_result())
                                .await;
                        }
                    }));
                }
                Some(_) => {}
            },
        }
    };
    let previous = *live.turns.borrow();
    live.turns.send_replace(TurnState {
        status: end,
        ..previous
    });
    live.abort_tasks();
    if let Some(inner) = inner.upgrade() {
        locked(&inner.live).retain(|_, current| !Arc::ptr_eq(current, &live));
    }
    let _ = live.runtime.terminate().await;
}

// ---------------------------------------------------------------------------
// The console
// ---------------------------------------------------------------------------

#[derive(Debug, PartialEq, Eq)]
enum Line<'a> {
    Prompt(&'a str),
    State,
    Stop,
    Resume,
    Reconcile(&'a str),
    Abandon(&'a str),
    CheckDelivery(&'a str),
    DeliverAgain(&'a str),
    DismissReport(&'a str),
    Quit,
    /// `return` and the other transfer commands: a Fusion pair cannot be
    /// handed back.
    Transfer,
    Help,
}

fn parse(line: &str) -> Line<'_> {
    let line = line.trim();
    if line.chars().any(char::is_control) {
        return Line::Help;
    }
    let (word, rest) = line
        .split_once(char::is_whitespace)
        .map_or((line, ""), |(word, rest)| (word, rest.trim()));
    let id = ops::validate_id(rest).is_ok();
    match word {
        // `/` and `!` would reach Pi's extension commands and shell escape.
        "prompt" if !rest.is_empty() && !rest.starts_with(['/', '!']) => Line::Prompt(rest),
        "state" if rest.is_empty() => Line::State,
        "stop" if rest.is_empty() => Line::Stop,
        "resume" if rest.is_empty() => Line::Resume,
        "reconcile" if id => Line::Reconcile(rest),
        "abandon" if id => Line::Abandon(rest),
        "check-delivery" if id => Line::CheckDelivery(rest),
        "deliver-again" if id => Line::DeliverAgain(rest),
        "dismiss-report" if id => Line::DismissReport(rest),
        "quit" if rest.is_empty() => Line::Quit,
        "return" | "pair-return" | "cancel-return" | "accept" => Line::Transfer,
        _ => Line::Help,
    }
}

const HELP: &str = "Type: prompt <text> | state | stop | resume | reconcile <round> | abandon <round> | check-delivery <round> | deliver-again <round> | dismiss-report <round> | quit";

fn clean(text: &str) -> String {
    text.chars().filter(|ch| !ch.is_control()).collect()
}

fn describe(state: &FusionStateV1) -> String {
    let mut out = format!(
        "Fusion pair {}: sidekick {:?}{}",
        clean(&state.lead_session_id),
        state.sidekick,
        if state.paused { ", paused" } else { "" }
    );
    for brief in &state.briefs {
        out.push_str(&format!(
            "\n  brief {} ({:?}): {}",
            clean(&brief.brief_id),
            brief.state,
            clean(&brief.title)
        ));
        for round in &brief.rounds {
            out.push_str(&format!(
                "\n    round {}: {:?}",
                clean(&round.round_id),
                round.state
            ));
            if let Some(delivery) = &round.delivery {
                out.push_str(&format!(
                    ", report {:?} via {:?}",
                    delivery.state, delivery.via
                ));
            }
            let id = clean(&round.round_id);
            if round.state == piui_runtime::fusion::model::RoundState::Uncertain {
                out.push_str(&format!(
                    "\n      The sidekick may still be running or its outcome is unknown. Nothing is retried. Type reconcile {id} to check it, or abandon {id} to give it up."
                ));
            }
            if round.delivery.as_ref().is_some_and(|delivery| {
                delivery.state == piui_runtime::fusion::model::DeliveryState::Uncertain
            }) {
                out.push_str(&format!(
                    "\n      The report may not have reached the lead. Type check-delivery {id}, deliver-again {id} or dismiss-report {id}."
                ));
            }
        }
    }
    out
}

fn print_result(result: Result<FusionResultV1, FusionError>) {
    match result {
        Ok(FusionResultV1::State { state }) => println!("{}", describe(&state)),
        Ok(_) => println!("Done."),
        Err(error) => eprintln!("Fusion refused: {} ({})", error.message, error.code),
    }
}

async fn say(inner: &Inner, broker: &FusionBroker, lead: &str, text: &str) {
    let Ok(live) = inner.live_of(lead) else {
        eprintln!("Fusion: the lead session is not running.");
        return;
    };
    // Busy requests never become follow-ups here: only an idle lead takes one.
    if live.turns.borrow().status != SessionStatus::Idle {
        eprintln!("Fusion: the lead is busy. Wait for its answer, or type stop.");
        return;
    }
    let epoch = broker.person_message_epoch(lead);
    match inner.send(lead, text.to_owned(), PromptMode::Prompt).await {
        Ok(()) => {
            if let Some(epoch) = epoch {
                broker.person_message_admitted(lead, epoch).await;
            }
        }
        Err(HostFailure::AcceptanceUnknown) => eprintln!(
            "Fusion: the lead may have received that message. Check with state before sending it again."
        ),
        Err(_) => eprintln!("Fusion: the message was not sent."),
    }
}

async fn command(inner: &Arc<Inner>, broker: &FusionBroker, lead: &str, line: Line<'_>) {
    // Every decision changes the journal or a session: none runs for a pair
    // whose work this device no longer owns. Reading the state stays allowed.
    if !matches!(line, Line::State | Line::Help | Line::Quit | Line::Transfer)
        && !inner.holds_work()
    {
        eprintln!("Fusion: this device no longer owns this work; nothing was changed.");
        return;
    }
    let round = |round: &str| (lead.to_owned(), round.to_owned());
    let result = match line {
        Line::Prompt(text) => {
            say(inner, broker, lead, text).await;
            return;
        }
        Line::State => ops::state_of(broker, lead).await,
        Line::Stop => {
            match ops::stop_pair(broker, lead, async || inner.interrupt_lead(lead).await).await {
                Ok(_) => {
                    println!("Fusion pair stopped. Type prompt <text> to continue, or resume.");
                    return;
                }
                Err(error) => Err(error),
            }
        }
        Line::Resume => {
            ops::broker_command(
                broker,
                FusionCommandV1::ResumePair {
                    lead_session_id: lead.to_owned(),
                },
            )
            .await
        }
        Line::Reconcile(id) => {
            let (lead_session_id, round_id) = round(id);
            ops::broker_command(
                broker,
                FusionCommandV1::ReconcileRound {
                    lead_session_id,
                    round_id,
                },
            )
            .await
        }
        Line::Abandon(id) => {
            let (lead_session_id, round_id) = round(id);
            ops::broker_command(
                broker,
                FusionCommandV1::AbandonRound {
                    lead_session_id,
                    round_id,
                },
            )
            .await
        }
        Line::CheckDelivery(id) => {
            let (lead_session_id, round_id) = round(id);
            ops::broker_command(
                broker,
                FusionCommandV1::CheckDelivery {
                    lead_session_id,
                    round_id,
                },
            )
            .await
        }
        Line::DeliverAgain(id) => {
            let (lead_session_id, round_id) = round(id);
            ops::broker_command(
                broker,
                FusionCommandV1::DeliverAgain {
                    lead_session_id,
                    round_id,
                },
            )
            .await
        }
        Line::DismissReport(id) => {
            let (lead_session_id, round_id) = round(id);
            ops::broker_command(
                broker,
                FusionCommandV1::DismissReport {
                    lead_session_id,
                    round_id,
                },
            )
            .await
        }
        Line::Transfer => {
            eprintln!("{}", Error::FusionTransfer);
            return;
        }
        Line::Quit => return,
        Line::Help => {
            eprintln!("{HELP}");
            return;
        }
    };
    print_result(result);
}

/// The agents' state and the folder they work in must be separate trees.
fn separate(root: &Path, project: &Path) -> bool {
    !root.starts_with(project) && !project.starts_with(root)
}

/// A stable, alphabet-safe id of the local pair's workspace: the Nano
/// workspace and the verified project folder, never the folder's path.
fn workspace_key(workspace: &str, project: &Path) -> String {
    let mut digest = Sha256::new();
    digest.update(workspace.as_bytes());
    digest.update([0]);
    digest.update(project.to_string_lossy().as_bytes());
    let hex: String = digest
        .finalize()
        .iter()
        .take(16)
        .map(|byte| format!("{byte:02x}"))
        .collect();
    format!("nano-{hex}")
}

pub(crate) async fn run(account: &NanoAccount, root: &Path, local: Local) -> Result<(), Error> {
    let Local { settings, project } = local;
    expect_account(account, &settings.email)?;
    if !separate(root, &project) {
        return Err(Error::Fusion(
            "--project must not contain or be inside the application directory",
        ));
    }
    native::select_workspace(account, &settings).await?;
    let (_, modes) = native::workspace_gate(account, &settings)?;
    let mode = modes
        .iter()
        .find(|mode| mode.id.as_str() == settings.mode)
        .ok_or(Error::Workspace)?;
    let mut console = terminal::Console::open()?;
    if !terminal::approve_fusion(&project, settings.permission, Some(&mut console)).await {
        return Err(Error::Refused);
    }
    let state = private_directory(&root.join("fusion"))?;
    let store = FileFusionStore::open(&state).map_err(|_| Error::Local)?;
    let relay = Relay::start(account.clone()).await?;
    let role = FusionRole {
        harness: HarnessKind::Nano,
        model: Some(WorkspaceModel {
            id: mode.id.as_str().into(),
            provider: Some("nano".into()),
            name: mode.name.clone(),
            thinking_levels: None,
        }),
        thinking_level: None,
        service_tier: None,
        permission_mode: settings.permission.runtime(),
    };
    let pair = FusionPair {
        lead: role.clone(),
        sidekick: role,
        options: FusionOptions::default(),
    };
    let workspace_id = workspace_key(&settings.workspace, &project);
    let create = FusionCommandV1::CreateChat {
        workspace_id: workspace_id.clone(),
        pair: pair.clone(),
        title: None,
    };
    // The shared refusals first: a Nano lead never takes native subagents.
    ops::guard(&create, false).map_err(|_| Error::Fusion("the pair is not supported"))?;
    let inner = Arc::new(Inner {
        account: account.clone(),
        settings,
        project,
        state,
        relay,
        broker: OnceLock::new(),
        specs: Mutex::new(HashMap::new()),
        live: Mutex::new(HashMap::new()),
        gate: tokio::sync::Mutex::new(()),
        owner: None,
        tag: None,
    });
    let _teardown = Teardown(Arc::clone(&inner));
    // False: no Codex role exists in this host, so no Codex sandbox is claimed.
    let broker = FusionBroker::new(Arc::new(Host(Arc::clone(&inner))), Arc::new(store), false);
    // A pair of an earlier process is not reopened here, so its in-flight
    // deliveries are not resumed either: broker start already made them
    // `uncertain`, and they stay that way in the journal.
    inner
        .broker
        .set(broker.clone())
        .map_err(|_| Error::Fusion("the Fusion broker was already set"))?;
    let created = ops::create_chat(
        &broker,
        workspace_id,
        pair,
        || CommandId::generate().to_string(),
        async |lead, pair| inner.start_lead(&lead, &pair.lead).await,
    )
    .await;
    let lead = match created {
        Ok(FusionResultV1::Created {
            lead_session_id, ..
        }) => lead_session_id,
        Ok(_) => {
            return Err(Error::Fusion(
                "the pair was refused as unsupported; use read-only or full-access on both roles",
            ));
        }
        Err(error) => {
            eprintln!("Fusion could not start: {} ({})", error.message, error.code);
            return Err(Error::Fusion("the lead session did not start"));
        }
    };
    println!(
        "Nano Fusion is running ({}) with both roles {}.\n{HELP}",
        lead,
        inner.settings.permission.as_str()
    );
    while let Some(line) = terminal::console_line(Some(&mut console)).await {
        let line = parse(line.as_str());
        if line == Line::Quit {
            break;
        }
        command(&inner, &broker, &lead, line).await;
    }
    // Best effort: the broker's own barrier for a running round, then the
    // processes. An unproven stop leaves the round `uncertain` in the journal.
    let _ = broker.stop_sidekick(&lead).await;
    inner.close_all().await;
    Ok(())
}

#[cfg(test)]
mod tests {
    use std::ffi::OsString;
    use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

    use piui_runtime::fusion::MemoryFusionStore;
    use piui_runtime::fusion::model::FusionRefusal;

    use super::*;

    fn model() -> WorkspaceModel {
        WorkspaceModel {
            id: "auto".into(),
            provider: Some("nano".into()),
            name: "Auto".into(),
            thinking_levels: None,
        }
    }

    fn role(harness: HarnessKind, mode: PermissionMode) -> FusionRole {
        FusionRole {
            harness,
            model: Some(model()),
            thinking_level: None,
            service_tier: None,
            permission_mode: mode,
        }
    }

    fn pair(mode: PermissionMode) -> FusionPair {
        FusionPair {
            lead: role(HarnessKind::Nano, mode),
            sidekick: role(HarnessKind::Nano, mode),
            options: FusionOptions::default(),
        }
    }

    // ----- CLI --------------------------------------------------------------

    struct Fixture {
        _temp: tempfile::TempDir,
        node: PathBuf,
        package: PathBuf,
        project: PathBuf,
    }

    fn fixture() -> Fixture {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().canonicalize().unwrap();
        let package = root.join("package");
        fs::create_dir(&package).unwrap();
        let node = package.join("node-test-fixture");
        fs::write(&node, "").unwrap();
        fs::write(package.join("cli.js"), "").unwrap();
        fs::write(
            package.join("package.json"),
            r#"{"name":"@nanoagents/nano-harness"}"#,
        )
        .unwrap();
        let project = root.join("project");
        fs::create_dir(&project).unwrap();
        Fixture {
            _temp: temp,
            node,
            package,
            project,
        }
    }

    /// `head` names the operation; `extra` are further options before the
    /// installation paths the launcher always supplies.
    fn args(fixture: &Fixture, head: &[&str], extra: &[&str]) -> Vec<OsString> {
        let mut all: Vec<OsString> = head.iter().map(OsString::from).collect();
        all.extend(
            [
                "--email",
                "owner@example.test",
                "--workspace",
                "workspace",
                "--mode",
                "auto",
            ]
            .iter()
            .map(OsString::from),
        );
        all.extend(extra.iter().map(OsString::from));
        all.extend([
            OsString::from("--node"),
            fixture.node.as_os_str().into(),
            OsString::from("--package"),
            fixture.package.as_os_str().into(),
        ]);
        all
    }

    fn with_project(fixture: &Fixture, head: &[&str], extra: &[&str]) -> Vec<OsString> {
        let mut all = args(fixture, head, extra);
        all.extend([
            OsString::from("--project"),
            fixture.project.as_os_str().into(),
        ]);
        all
    }

    fn fusion(args: Vec<OsString>, terminal: bool) -> Result<Box<Local>, Error> {
        match crate::command(args, terminal)? {
            crate::Command::Fusion(local) => Ok(local),
            _ => panic!("not a Fusion command"),
        }
    }

    #[test]
    fn fusion_is_an_explicit_command_with_an_explicit_project_and_read_only_by_default() {
        let fixture = fixture();
        for head in [&["fusion"][..], &["serve", "--fusion"][..]] {
            let local = fusion(with_project(&fixture, head, &[]), true).expect("fusion command");
            assert_eq!(local.settings.permission, Permission::ReadOnly);
            assert_eq!(local.project, fixture.project);
            assert!(local.settings.resume.is_empty());
            assert!(local.settings.pair.is_none() && local.settings.transfer.is_none());
            // Local opt-in needs a terminal, and a project is never implied.
            assert!(matches!(
                crate::command(with_project(&fixture, head, &[]), false),
                Err(Error::TerminalRequired)
            ));
            assert!(matches!(
                crate::command(args(&fixture, head, &[]), true),
                Err(Error::Usage)
            ));
        }
        // `--project` belongs to Fusion only, and the flag has one place.
        assert!(matches!(
            crate::command(with_project(&fixture, &["serve"], &[]), true),
            Err(Error::Usage)
        ));
        assert!(matches!(
            crate::command(with_project(&fixture, &["fusion", "--fusion"], &[]), true),
            Err(Error::Usage)
        ));
        assert!(matches!(
            crate::command(
                with_project(&fixture, &["fusion", "--interactive"], &[]),
                true
            ),
            Err(Error::Usage)
        ));
        assert!(matches!(
            crate::command(with_project(&fixture, &["login", "--fusion"], &[]), true),
            Err(Error::Usage)
        ));
        // Serving transfers still parses exactly as before.
        assert!(matches!(
            crate::command(args(&fixture, &["serve"], &[]), false),
            Ok(crate::Command::Serve(_))
        ));
    }

    #[test]
    fn fusion_never_runs_above_the_agreed_mode_and_never_asks_for_native_approvals() {
        let fixture = fixture();
        let permission = |mode: &str| {
            fusion(
                with_project(&fixture, &["fusion"], &["--permission", mode]),
                true,
            )
            .map(|local| local.settings.permission)
        };
        assert_eq!(permission("read-only").unwrap(), Permission::ReadOnly);
        assert_eq!(permission("full-access").unwrap(), Permission::FullAccess);
        assert!(matches!(permission("native"), Err(Error::Permission(_))));
        assert!(matches!(permission("workspace-write"), Err(Error::Usage)));
    }

    #[test]
    fn a_fusion_pair_cannot_be_transferred_resumed_or_handed_back() {
        let fixture = fixture();
        let id = CommandId::generate().to_string();
        let controller = "dev_EBESExQVFhcYGRobHB0eHw";
        for head in [&["fusion"][..], &["serve", "--fusion"][..]] {
            for extra in [
                ["--resume", id.as_str()],
                ["--accept-transfer", id.as_str()],
                ["--pair", controller],
                ["--accept-controller", controller],
            ] {
                let result = crate::command(with_project(&fixture, head, &extra), true);
                assert!(
                    matches!(result, Err(Error::FusionTransfer)),
                    "{head:?} {extra:?}"
                );
            }
        }
        // The console refuses the transfer family too, whatever the target.
        for line in [
            format!("return {id}"),
            format!("pair-return {id}"),
            format!("cancel-return {id}"),
            format!("accept {id}"),
        ] {
            assert_eq!(parse(&line), Line::Transfer, "{line}");
        }
    }

    #[test]
    fn the_project_must_be_a_verified_directory_apart_from_the_application_state() {
        let fixture = fixture();
        let settings = || {
            let Ok(crate::Command::Serve(settings)) =
                crate::command(args(&fixture, &["serve"], &[]), false)
            else {
                panic!("settings fixture")
            };
            *settings
        };
        let file = fixture.project.join("file");
        fs::write(&file, "").unwrap();
        let missing = fixture.project.join("missing");
        for bad in [
            "relative/project",
            missing.to_str().unwrap(),
            file.to_str().unwrap(),
        ] {
            assert!(
                matches!(local(settings(), bad), Err(Error::Fusion(_))),
                "{bad}"
            );
        }
        assert!(local(settings(), fixture.project.to_str().unwrap()).is_ok());
        let root = Path::new("/state/root");
        assert!(separate(root, Path::new("/work/project")));
        assert!(!separate(root, Path::new("/state")));
        assert!(!separate(root, root));
        assert!(!separate(root, Path::new("/state/root/inner")));
    }

    // ----- roles -------------------------------------------------------------

    #[test]
    fn only_the_lead_gets_the_sidekick_tool_and_the_sidekick_runs_without_background_work() {
        let options = FusionOptions::default();
        let lead = policy(FusionRoleName::Lead, HarnessKind::Nano, options);
        assert_eq!(lead.host_tools, vec![HostTool::Sidekick]);
        assert_eq!(lead.instructions, logic::LEAD_INSTRUCTIONS);
        assert!(!lead.background_free);
        for pushback in [false, true] {
            let sidekick = policy(
                FusionRoleName::Sidekick,
                HarnessKind::Nano,
                FusionOptions {
                    pushback,
                    ..options
                },
            );
            assert!(sidekick.host_tools.is_empty());
            assert_eq!(
                sidekick.instructions,
                logic::sidekick_instructions(pushback)
            );
            assert!(sidekick.background_free);
        }
    }

    #[test]
    fn each_role_gets_its_own_history_and_agent_directory_and_no_extra_authority() {
        let temp = tempfile::tempdir().unwrap();
        let state = temp.path().canonicalize().unwrap();
        let project = state.join("project");
        fs::create_dir(&project).unwrap();
        let spec = |session: &str, role, permission| {
            role_spec(&state, "lead-1", session, role, model(), permission).expect("role spec")
        };
        let lead = spec("lead-1", FusionRoleName::Lead, Permission::ReadOnly);
        let sidekick = spec("side-1", FusionRoleName::Sidekick, Permission::ReadOnly);
        assert_ne!(lead.native_path, sidekick.native_path);
        assert_ne!(lead.sessions, sidekick.sessions);
        assert_ne!(lead.agent, sidekick.agent);
        for (own, other) in [(&lead, &sidekick), (&sidekick, &lead)] {
            assert!(!own.sessions.starts_with(&other.sessions));
            assert!(!own.agent.starts_with(&other.sessions));
            assert!(own.native_path.starts_with(&own.sessions));
            assert!(!own.native_path.exists(), "a fresh history, never copied");
        }
        assert!(
            role_spec(
                &state,
                "lead-1",
                "../escape",
                FusionRoleName::Sidekick,
                model(),
                Permission::ReadOnly
            )
            .is_err()
        );
        let launch = |spec: &Spec| NanoRuntimeLaunch {
            agent_dir: spec.agent.clone(),
            bundle_cache_dir: state.clone(),
            guard_extension: None,
            relay_key: NanoRelayKey::new("synthetic-nano-credential"),
        };
        let options = FusionOptions::default();
        for (spec, role) in [
            (&lead, FusionRoleName::Lead),
            (&sidekick, FusionRoleName::Sidekick),
        ] {
            let setup = policy(role, HarnessKind::Nano, options);
            let config = session_config(spec, &project, &setup, launch(spec));
            assert_eq!(config.harness, HarnessKind::Nano);
            assert_eq!(config.cwd, project);
            assert_eq!(config.session_dir, spec.sessions);
            assert_eq!(
                config.native_path.as_deref(),
                Some(spec.native_path.as_path())
            );
            assert!(config.native_id.is_none() && config.fork.is_none());
            assert_eq!(config.permission_mode, PermissionMode::ReadOnly);
            assert!(!config.coordination);
            assert!(config.native_subagents.is_none());
            assert!(config.plugin_mcp_servers.is_empty());
            assert!(config.allowed_tools.is_none() && config.resource_rules.is_none());
            assert!(!config.network_access);
            assert_eq!(
                config.host_tools,
                if role == FusionRoleName::Lead {
                    vec![HostTool::Sidekick]
                } else {
                    Vec::new()
                }
            );
            assert_eq!(
                config.background_tasks,
                (role == FusionRoleName::Sidekick).then_some(false)
            );
            assert!(config.instructions.is_some());
        }
    }

    #[test]
    fn a_role_never_runs_above_the_ceiling_or_in_a_mode_this_host_cannot_honour() {
        use PermissionMode::{FullAccess, Native, ReadOnly, WorkspaceWrite};
        assert_eq!(
            role_permission(ReadOnly, Permission::ReadOnly),
            Some(Permission::ReadOnly)
        );
        assert_eq!(role_permission(FullAccess, Permission::ReadOnly), None);
        assert_eq!(
            role_permission(FullAccess, Permission::FullAccess),
            Some(Permission::FullAccess)
        );
        assert_eq!(
            role_permission(ReadOnly, Permission::FullAccess),
            Some(Permission::ReadOnly)
        );
        for ceiling in [
            Permission::ReadOnly,
            Permission::Native,
            Permission::FullAccess,
        ] {
            assert_eq!(role_permission(Native, ceiling), None);
            assert_eq!(role_permission(WorkspaceWrite, ceiling), None);
        }
    }

    #[test]
    fn the_bridge_binding_must_be_exactly_the_roles_own_history_file() {
        let temp = tempfile::tempdir().unwrap();
        let state = temp.path().canonicalize().unwrap();
        let spec = |session: &str, role| {
            role_spec(
                &state,
                "lead-1",
                session,
                role,
                model(),
                Permission::ReadOnly,
            )
            .expect("role spec")
        };
        let own = spec("lead-1", FusionRoleName::Lead);
        let other = spec("side-1", FusionRoleName::Sidekick);
        let snapshot = |id: &str, path: Option<&Path>| -> NativeSnapshot {
            let support = json!({"supported": true, "enforcement": "native"});
            serde_json::from_value(json!({
                "nativeId": id,
                "nativePath": path.map(|path| path.to_string_lossy().into_owned()),
                "materialized": false, "title": "Fusion", "status": "idle",
                "blocks": [], "approvals": [], "models": [],
                "capabilities": {
                    "prompt": support, "resume": support, "models": support,
                    "approvals": support, "instructions": support, "toolPolicy": support,
                    "nativeSubagents": {"supported": false, "enforcement": "unsupported"},
                },
            }))
            .expect("synthetic snapshot")
        };
        assert!(bound(&snapshot("native-1", Some(&own.native_path)), &own));
        assert!(!bound(
            &snapshot("native-1", Some(&other.native_path)),
            &own
        ));
        let renamed = own.sessions.join("another.jsonl");
        assert!(!bound(&snapshot("native-1", Some(&renamed)), &own));
        assert!(!bound(&snapshot("native-1", None), &own));
        assert!(!bound(&snapshot("", Some(&own.native_path)), &own));
    }

    #[test]
    fn a_received_role_reopens_exactly_the_supplied_history_and_identity() {
        let temp = tempfile::tempdir().unwrap();
        let state = temp.path().canonicalize().unwrap();
        let project = state.join("project");
        fs::create_dir(&project).unwrap();
        // The checkpoint's own histories, in two different private directories.
        let lead_history = state.join("stage").join("sessions").join("lead.jsonl");
        let side_history = state
            .join("stage")
            .join("fusion")
            .join("sidekick-sessions")
            .join("side.jsonl");
        for path in [&lead_history, &side_history] {
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(path, "{}\n").unwrap();
        }
        let received = |session: &str, (id, path): (&str, &Path), role| {
            received_spec(
                &state,
                "lead-1",
                session,
                (id, path),
                (role, model(), Permission::ReadOnly),
            )
            .expect("received spec")
        };
        let lead = received(
            "lead-1",
            ("native-lead", &lead_history),
            FusionRoleName::Lead,
        );
        let side = received(
            "side-1",
            ("native-side", &side_history),
            FusionRoleName::Sidekick,
        );
        // Never a copy: the supplied files themselves, one history per role.
        assert_eq!(lead.native_path, lead_history);
        assert_eq!(side.native_path, side_history);
        assert_ne!(lead.sessions, side.sessions);
        assert_ne!(lead.agent, side.agent);
        assert!(!lead.agent.starts_with(&side.sessions));
        assert!(!side.agent.starts_with(&lead.sessions));
        // A role id is a validated name, never a path.
        assert!(
            received_spec(
                &state,
                "lead-1",
                "../escape",
                ("native-side", &side_history),
                (FusionRoleName::Sidekick, model(), Permission::ReadOnly),
            )
            .is_err()
        );

        let launch = |spec: &Spec| NanoRuntimeLaunch {
            agent_dir: spec.agent.clone(),
            bundle_cache_dir: state.clone(),
            guard_extension: None,
            relay_key: NanoRelayKey::new("synthetic-nano-credential"),
        };
        for (spec, role) in [
            (&lead, FusionRoleName::Lead),
            (&side, FusionRoleName::Sidekick),
        ] {
            let setup = policy(role, HarnessKind::Nano, FusionOptions::default());
            let config = session_config(spec, &project, &setup, launch(spec));
            // Reopens at the history and identity it was handed, and nothing
            // else: no fork, no fresh file, read-only.
            assert_eq!(config.native_id, spec.native_id);
            assert!(config.native_id.is_some() && config.fork.is_none());
            assert_eq!(
                config.native_path.as_deref(),
                Some(spec.native_path.as_path())
            );
            assert_eq!(config.session_dir, spec.sessions);
            assert_eq!(config.permission_mode, PermissionMode::ReadOnly);
        }

        // The bridge's binding must carry the supplied identity as well.
        let snapshot = |id: &str, path: &Path| -> NativeSnapshot {
            let support = json!({"supported": true, "enforcement": "native"});
            serde_json::from_value(json!({
                "nativeId": id,
                "nativePath": path.to_string_lossy(),
                "materialized": true, "title": "Fusion", "status": "idle",
                "blocks": [], "approvals": [], "models": [],
                "capabilities": {
                    "prompt": support, "resume": support, "models": support,
                    "approvals": support, "instructions": support, "toolPolicy": support,
                    "nativeSubagents": {"supported": false, "enforcement": "unsupported"},
                },
            }))
            .expect("synthetic snapshot")
        };
        assert!(bound(&snapshot("native-lead", &lead_history), &lead));
        // The right file under another identity, or another role's file under
        // this identity, is not this role's session.
        assert!(!bound(&snapshot("native-other", &lead_history), &lead));
        assert!(!bound(&snapshot("native-lead", &side_history), &lead));
        assert!(!bound(&snapshot("native-lead", &lead_history), &side));
    }

    // ----- tool delivery -----------------------------------------------------

    #[test]
    fn a_tool_answer_is_sent_failed_or_uncertain_by_what_is_proven() {
        assert_eq!(classify(Ok(())), Delivery::Sent);
        // The bridge or this host refused the answer: nothing was taken.
        for proven in [
            NativeRuntimeError::Bridge(BridgeFailureCode::InvalidResponse),
            NativeRuntimeError::Bridge(BridgeFailureCode::StaleApproval),
            NativeRuntimeError::InvalidConfiguration,
        ] {
            assert_eq!(
                classify(Err(proven.clone())),
                Delivery::Failed,
                "{proven:?}"
            );
        }
        // Anything that may follow a consumed answer is never retried.
        for unknown in [
            NativeRuntimeError::Bridge(BridgeFailureCode::OutcomeUnknown),
            NativeRuntimeError::Timeout,
            NativeRuntimeError::Channel,
            NativeRuntimeError::UnexpectedExit,
            NativeRuntimeError::Protocol,
            NativeRuntimeError::NotRunning,
        ] {
            assert_eq!(
                classify(Err(unknown.clone())),
                Delivery::Uncertain,
                "{unknown:?}"
            );
        }
        assert_eq!(unavailable_result().get("ok"), Some(&json!(false)));
    }

    #[test]
    fn console_lines_are_exact_and_never_reach_extension_or_shell_escapes() {
        assert_eq!(
            parse("prompt Read the report."),
            Line::Prompt("Read the report.")
        );
        assert_eq!(parse("  stop  "), Line::Stop);
        assert_eq!(parse("state"), Line::State);
        assert_eq!(parse("resume"), Line::Resume);
        assert_eq!(parse("quit"), Line::Quit);
        assert_eq!(parse("reconcile round-1"), Line::Reconcile("round-1"));
        assert_eq!(parse("abandon round_2"), Line::Abandon("round_2"));
        assert_eq!(parse("check-delivery r1"), Line::CheckDelivery("r1"));
        assert_eq!(parse("deliver-again r1"), Line::DeliverAgain("r1"));
        assert_eq!(parse("dismiss-report r1"), Line::DismissReport("r1"));
        for bad in [
            "prompt",
            "prompt !pwd",
            "prompt /quit",
            "prompt a\u{1b}[31m",
            "stop now",
            "reconcile",
            "reconcile ../x",
            "reconcile a b",
            "STOP",
            "",
        ] {
            assert_eq!(parse(bad), Line::Help, "{bad:?}");
        }
    }

    // ----- the shared broker over a fake host -------------------------------

    struct Fake;

    fn ready<T: Send + 'static>(value: T) -> HostFuture<T> {
        Box::pin(async move { value })
    }

    impl FusionHost for Fake {
        fn launch_sidekick(&self, _: SidekickLaunch) -> HostFuture<Result<(), HostFailure>> {
            ready(Err(HostFailure::Unavailable))
        }
        fn ensure_live(&self, _: String) -> HostFuture<Result<(), HostFailure>> {
            ready(Err(HostFailure::Unavailable))
        }
        fn sidekick_model(&self, _: &str) -> Option<WorkspaceModel> {
            None
        }
        fn validate_sidekick_role(
            &self,
            _: String,
            role: FusionRole,
        ) -> HostFuture<Result<FusionRole, FusionError>> {
            ready(Ok(role))
        }
        fn set_sidekick_model(
            &self,
            _: String,
            _: FusionRole,
        ) -> HostFuture<Result<FusionRole, FusionError>> {
            ready(Err(FusionError::not_supported()))
        }
        fn discard_sidekick_draft(&self, _: String) -> HostFuture<()> {
            ready(())
        }
        fn turns(&self, _: &str) -> Result<watch::Receiver<TurnState>, HostFailure> {
            Err(HostFailure::Unavailable)
        }
        fn send(&self, _: String, _: String, _: PromptMode) -> HostFuture<Result<(), HostFailure>> {
            ready(Err(HostFailure::Unavailable))
        }
        fn interrupt(&self, _: String) -> HostFuture<Result<(), HostFailure>> {
            ready(Err(HostFailure::Unavailable))
        }
        fn close(&self, _: String) -> HostFuture<()> {
            ready(())
        }
        fn last_answer(
            &self,
            _: String,
        ) -> HostFuture<Result<Option<(String, String)>, HostFailure>> {
            ready(Ok(None))
        }
        fn answer(&self, _: String, _: String) -> HostFuture<Result<Option<String>, HostFailure>> {
            ready(Ok(None))
        }
        fn activity(&self, _: String) -> HostFuture<SessionActivity> {
            ready(SessionActivity::default())
        }
        fn changes(&self, _: String) -> HostFuture<Option<(Vec<ReviewFileV1>, bool)>> {
            ready(None)
        }
        fn file_view(
            &self,
            _: String,
            _: String,
            _: ReviewArea,
        ) -> HostFuture<Result<(ReviewContentV1, String), HostFailure>> {
            ready(Err(HostFailure::Unavailable))
        }
    }

    fn broker() -> FusionBroker {
        FusionBroker::new(
            Arc::new(Fake),
            Arc::new(MemoryFusionStore::default()),
            false,
        )
    }

    #[tokio::test]
    async fn the_shared_broker_admits_a_nano_pair_and_the_lead_gets_the_tool_policy() {
        let broker = broker();
        let started = AtomicBool::new(false);
        let created = ops::create_chat(
            &broker,
            "nano-workspace".into(),
            pair(PermissionMode::ReadOnly),
            || "lead-1".into(),
            async |lead, pair| {
                assert_eq!(lead, "lead-1");
                assert_eq!(pair.sidekick.permission_mode, PermissionMode::ReadOnly);
                started.store(true, Ordering::Release);
                Ok(())
            },
        )
        .await
        .expect("create chat");
        assert!(started.load(Ordering::Acquire));
        let FusionResultV1::Created {
            lead_session_id,
            state,
        } = created
        else {
            panic!("the pair was not created");
        };
        assert_eq!(lead_session_id, "lead-1");
        assert!(describe(&state).contains("Fusion pair lead-1"));
        // The membership the lead's start consults is exactly the lead policy.
        let lead = setup(&broker, "lead-1").expect("lead membership");
        assert_eq!(lead.role, FusionRoleName::Lead);
        assert_eq!(lead.host_tools, vec![HostTool::Sidekick]);
        assert!(setup(&broker, "someone-else").is_none());
        // A call from the lead reaches the broker and always gets an answer
        // object the bridge can return; nothing is claimed for delivery.
        let identity = SidekickCallIdentity {
            epoch: "e1".into(),
            seq: 1,
            call_ref: Some("call-1".into()),
            op_hash: "hash".into(),
        };
        let mut operation = Map::new();
        operation.insert("op".into(), json!("status"));
        let (answer, claimed) = broker.handle("lead-1", &identity, operation).await;
        assert!(answer.get("ok").is_some_and(Value::is_boolean));
        assert!(claimed.is_none());
        // A call of a session that is not a lead is refused, not served.
        let (refused, none) = broker.handle("not-a-lead", &identity, Map::new()).await;
        assert_eq!(refused.get("ok"), Some(&json!(false)));
        assert!(none.is_none());
    }

    #[tokio::test]
    async fn stopping_the_pair_interrupts_the_lead_and_pauses_the_pair() {
        let broker = broker();
        ops::create_chat(
            &broker,
            "nano-workspace".into(),
            pair(PermissionMode::ReadOnly),
            || "lead-1".into(),
            async |_, _| Ok(()),
        )
        .await
        .expect("create chat");
        let interrupts = AtomicUsize::new(0);
        let stopped = ops::stop_pair(&broker, "lead-1", async || {
            interrupts.fetch_add(1, Ordering::AcqRel);
            Ok(())
        })
        .await;
        assert!(matches!(stopped, Ok(FusionResultV1::Accepted {})));
        assert_eq!(interrupts.load(Ordering::Acquire), 1);
        let state = broker.state("lead-1").await.expect("state");
        assert!(state.paused);
        assert!(describe(&state).contains("paused"));
        // Nothing but a Fusion lead is ever stopped, and nothing is interrupted.
        let other = ops::stop_pair(&broker, "side-1", async || {
            interrupts.fetch_add(1, Ordering::AcqRel);
            Ok(())
        })
        .await;
        assert_eq!(other.err(), Some(FusionError::not_found()));
        assert_eq!(interrupts.load(Ordering::Acquire), 1);
    }

    #[tokio::test]
    async fn an_unsupported_pair_is_refused_before_any_session_starts() {
        let broker = broker();
        let started = AtomicBool::new(false);
        // Pi is not a Fusion lead; the shared gate refuses and nothing starts.
        let mut unsupported = pair(PermissionMode::ReadOnly);
        unsupported.lead = role(HarnessKind::Pi, PermissionMode::FullAccess);
        let result = ops::create_chat(
            &broker,
            "nano-workspace".into(),
            unsupported,
            || "lead-2".into(),
            async |_, _| {
                started.store(true, Ordering::Release);
                Ok(())
            },
        )
        .await
        .expect("a refused pair is a result, not an error");
        assert!(!started.load(Ordering::Acquire));
        assert!(matches!(
            result,
            FusionResultV1::PairCheck {
                ok: false,
                refusal: Some(FusionRefusal::LeadHarnessUnsupported),
                ..
            }
        ));
        assert!(setup(&broker, "lead-2").is_none());
        // Native subagents on a Nano lead are refused by the shared guard.
        let mut subagents = pair(PermissionMode::ReadOnly);
        subagents.options.lead_native_subagents = true;
        let command = FusionCommandV1::CreateChat {
            workspace_id: "nano-workspace".into(),
            pair: subagents,
            title: None,
        };
        assert_eq!(
            ops::guard(&command, false),
            Err(FusionError::not_supported())
        );
        // `native` is never a mode of this host, whatever a pair asks for.
        assert!(role_permission(PermissionMode::Native, Permission::FullAccess).is_none());
    }

    #[test]
    fn the_workspace_key_is_stable_alphabet_safe_and_hides_the_folder() {
        let key = workspace_key("workspace", Path::new("/work/project"));
        assert!(ops::validate_id(&key).is_ok());
        assert!(!key.contains("project"));
        assert_eq!(key, workspace_key("workspace", Path::new("/work/project")));
        assert_ne!(key, workspace_key("workspace", Path::new("/work/other")));
        assert_ne!(key, workspace_key("another", Path::new("/work/project")));
    }
}
