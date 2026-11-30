//! The Nano session that continues one restored Web dialog (`web-prompt`).
//!
//! `web-accept` only restores and verifies the copy; it never starts a model.
//! This module starts one, and only on the person's explicit
//! `web-prompt <ctr_id> <text>`:
//!
//! - a **new** native Nano session (the same verified installed runtime as
//!   transferred work and Fusion) whose working directory is the verified copy,
//!   with its own private agent directory and history below the transfer's
//!   folder, outside the copy;
//! - the first request is the person's own text after the reference block built
//!   from the verified copy, as in Nano Desktop. The block is plain message
//!   text that says it is historical data, not an instruction. Whether the
//!   block is still needed is decided by what the native history **holds**, not
//!   by the size of its file: Pi may leave a header, model or thinking-level
//!   entries and no message at all, and such a history is still a new dialog.
//!   The bridge's typed snapshot lists the history's user messages; the dialog
//!   is already there only when one of them is the request that carried the
//!   block. A history with real earlier prompts is reopened as it is (never
//!   rewritten), so a later prompt after a restart sends the text alone. A copy
//!   that a session with write access has since changed is reopened only when
//!   that history holds the block; otherwise nothing is sent;
//! - the block stays with the session until a prompt carrying it was accepted.
//!   A prompt that was not sent keeps it for the next one, and a prompt whose
//!   outcome is unknown is checked against the history before the next one;
//! - the model relay is the existing per-session scoped lease: its key goes
//!   only to this session's own bridge environment, never to stdout, a file or
//!   a new process variable;
//! - it runs with the local `--permission` ceiling and never above it. `native`
//!   is unavailable here (no answering terminal), so it runs read-only. A
//!   Web dialog carries no signed mode and its content comes from outside this
//!   host, so a mode above read-only needs its own local decision at the
//!   terminal on every start (`terminal::approve_web_permission`): the flag
//!   alone never grants it, and a refusal starts nothing.
//!
//! There is no handback of this session: it is local work on a copy.
//!
//! `web-send` asks the same task for a typed idle snapshot of its history
//! (`WebSessions::idle_snapshot`): the task alone holds the native process, so
//! it alone can say the session is idle and bound to its own history. Nothing
//! reads or writes the history file for it.

#[cfg(test)]
mod native_test;

use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use piui_nano::agent_dir::prepare_pi_bundled_assets;
use piui_nano::{
    AccountGeneration, NanoAccount, NanoAccountStateV1, NanoAccountStatusV1, Relay, RelaySession,
    TransferId, prepare_pi_agent_dir,
};
use piui_runtime::nano::{NANO_BUNDLED_ASSETS, NANO_GUARD_EXTENSION_SOURCE};
use piui_runtime::workspace_runtime::{
    BlockKind, BlockStatus, HarnessKind, NanoRelayKey, NanoRuntimeLaunch, NativeBlock, NativeEvent,
    NativeEventReceiver, NativeRuntime, NativeRuntimeConfig, NativeSnapshot, PromptMode,
    SessionStatus, TurnOutcome, WorkspaceModel,
};
use tokio::sync::{OnceCell, mpsc, watch};
use tokio::task::JoinHandle;

use crate::permission::{self, Permission};
use crate::terminal::{self, Console};
use crate::web_import::{Local, WebError, carries_reference_block};
use crate::web_send;
use crate::{Settings, native, private_directory};

/// The one history file of a dialog's session.
const HISTORY: &str = "session.jsonl";

#[derive(Default)]
pub(crate) struct WebSessions(BTreeMap<String, Live>);

struct Live {
    input: mpsc::Sender<String>,
    runner: JoinHandle<()>,
    /// The identity the session confirmed at its start.
    native_id: String,
    /// Typed idle-snapshot requests for `web-send`.
    ask: mpsc::Sender<web_send::Reply>,
}

/// What a session needs from the running host.
pub(crate) struct Environment<'a> {
    pub account: &'a NanoAccount,
    pub settings: &'a Settings,
    pub root: &'a Path,
    pub model_relay: &'a OnceCell<Relay>,
}

impl WebSessions {
    /// Hands the next prompt to a live session of `id`. `Err` returns the text
    /// when there is none, so the caller can start one.
    pub(crate) fn send(&mut self, id: &TransferId, text: String) -> Result<(), String> {
        self.0.retain(|_, live| !live.runner.is_finished());
        let Some(live) = self.0.get(id.as_str()) else {
            return Err(text);
        };
        if live.input.try_send(text).is_err() {
            eprintln!(
                "Nano Web transfer {} cannot accept a prompt right now; this one was not sent.",
                id.as_str()
            );
        }
        Ok(())
    }

    /// The native identity of the live session of `id`, if there is one.
    pub(crate) fn native_id(&self, id: &TransferId) -> Option<String> {
        self.0
            .get(id.as_str())
            .filter(|live| !live.runner.is_finished())
            .map(|live| live.native_id.clone())
    }

    /// A typed snapshot of the live session of `id`, taken by its own task
    /// while it is idle and bound to its own history.
    pub(crate) async fn idle_snapshot(
        &self,
        id: &TransferId,
    ) -> Result<web_send::Idle, &'static str> {
        const GONE: &str = "the session of this dialog ended before it could answer";
        let ask = self
            .0
            .get(id.as_str())
            .filter(|live| !live.runner.is_finished())
            .map(|live| live.ask.clone())
            .ok_or("this dialog has no live session here")?;
        let (reply, answer) = tokio::sync::oneshot::channel();
        ask.send(reply).await.map_err(|_| GONE)?;
        answer.await.map_err(|_| GONE)?
    }

    /// Starts the session of a verified copy and queues the first prompt. A
    /// mode above read-only is asked at `console` first; no answer, no start.
    pub(crate) async fn start(
        &mut self,
        environment: &Environment<'_>,
        id: &TransferId,
        local: Local,
        text: String,
        console: Option<&mut Console>,
    ) -> Result<(), WebError> {
        let (account, settings, root, model_relay) = (
            environment.account,
            environment.settings,
            environment.root,
            environment.model_relay,
        );
        let (generation, modes) =
            native::workspace_gate(account, settings).map_err(|_| WebError::Unauthorized)?;
        let mode = modes
            .iter()
            .find(|mode| mode.id.as_str() == settings.mode)
            .ok_or(WebError::Unauthorized)?;
        let decision = run_mode(settings.permission);
        if let Some(reason) = decision.reduced {
            eprintln!(
                "Nano Web transfer {} runs {} here: {reason}.",
                id.as_str(),
                decision.mode.as_str()
            );
        }
        // The ceiling only says what this installation may allow. A Web dialog
        // has no signed mode, so a mode above read-only is the person's own
        // answer here, naming the mode and the dialog, every time it starts.
        if decision.mode != Permission::ReadOnly
            && !terminal::approve_web_permission(id, decision.mode, console).await
        {
            return Err(WebError::Session(
                "a permission above read-only was not approved at this terminal; no session was started",
            ));
        }
        let session =
            private_directory(&local.folder.join("session")).map_err(|_| WebError::Local)?;
        let agent_dir = private_directory(&session.join("agent")).map_err(|_| WebError::Local)?;
        let sessions = private_directory(&session.join("sessions")).map_err(|_| WebError::Local)?;
        let history = sessions.join(HISTORY);

        let relay = model_relay
            .get_or_try_init(|| Relay::start(account.clone()))
            .await
            .map_err(|_| WebError::Session("the Nano model relay did not start"))?;
        let lease = Arc::new(
            relay
                .register_session(generation)
                .map_err(|_| WebError::Unauthorized)?,
        );
        let lease_probe = Arc::downgrade(&lease);
        let agent = prepare_pi_agent_dir(
            &agent_dir,
            &lease.base_url(),
            &modes,
            NANO_GUARD_EXTENSION_SOURCE,
        )
        .map_err(|_| WebError::Local)?;
        prepare_pi_bundled_assets(&agent_dir, NANO_BUNDLED_ASSETS).map_err(|_| WebError::Local)?;
        // Full access runs without the approval guard, as everywhere else.
        let guard_extension = (decision.mode != Permission::FullAccess).then_some(agent.guard_path);
        let config = session_config(
            &local.directory,
            (&sessions, &history),
            WorkspaceModel {
                id: mode.id.as_str().into(),
                provider: Some("nano".into()),
                name: mode.name.clone(),
                thinking_levels: None,
            },
            decision.mode,
            NanoRuntimeLaunch {
                agent_dir,
                bundle_cache_dir: root.to_owned(),
                guard_extension,
                relay_key: NanoRelayKey::new(lease.key().expose()),
            },
        );
        let (runtime, mut events) = NativeRuntime::spawn_installed_nano(
            config,
            &settings.native.node,
            &settings.native.cli,
        )
        .await
        .map_err(|_| WebError::Session("the Nano session did not start"))?;
        runtime.attach_lease(Box::new(lease));
        let changes = account.subscribe();
        let snapshot = events.buffer_while(runtime.snapshot()).await.ok();
        let still = native::workspace_gate(account, settings)
            .map(|gate| gate.0)
            .ok();
        let confirmed = snapshot
            .as_ref()
            .filter(|snapshot| bound(snapshot, &sessions))
            .filter(|_| still == Some(generation));
        let Some(confirmed) = confirmed else {
            // No prompt was sent to this session.
            let _ = runtime.terminate().await;
            return Err(WebError::Session(
                "the Nano session did not confirm its own history",
            ));
        };
        let holds = holds_reference_block(&confirmed.blocks);
        if local.reopen_only && !holds {
            // The copy was changed after the block went in, and this history
            // does not hold it: nothing may be quoted from a changed copy and
            // no prompt is sent.
            let _ = runtime.terminate().await;
            return Err(WebError::Damaged);
        }
        // The history decides, not the size of its file: a header or a model
        // entry is no earlier request, so such a history still needs the block.
        let context = (!holds).then_some(local.context);
        let carried = context.is_some();
        let native_id = confirmed.native_id.clone();
        let (input, prompts) = mpsc::channel(1);
        let (ask, asks) = mpsc::channel(1);
        // The queue is empty: the first prompt always fits.
        let _ = input.try_send(text);
        let authority = Authority {
            account: account.clone(),
            generation,
            settings: settings.clone(),
            lease: lease_probe,
        };
        let runner = tokio::spawn(run_session(
            runtime,
            events,
            changes,
            authority,
            (prompts, asks),
            (id.as_str().to_owned(), sessions, native_id.clone()),
            context,
        ));
        self.0.insert(
            id.as_str().to_owned(),
            Live {
                input,
                runner,
                native_id,
                ask,
            },
        );
        println!(
            "Nano started a session for Web transfer {}. {} Answers print here; type web-prompt {} <text> to continue.",
            id.as_str(),
            if carried {
                "The saved dialog goes ahead of your first prompt."
            } else {
                "Its history already holds the saved dialog."
            },
            id.as_str()
        );
        Ok(())
    }
}

impl Drop for WebSessions {
    fn drop(&mut self) {
        for live in self.0.values() {
            live.runner.abort();
        }
    }
}

/// The permission this host runs a dialog with: exactly the local ceiling,
/// except that `native` needs a terminal that can answer approvals, which this
/// host does not have.
fn run_mode(ceiling: Permission) -> permission::Decision {
    permission::decide(ceiling, ceiling, permission::approval_chain())
}

/// The reference block precedes a request only while the native history is not
/// known to hold it.
fn with_reference(block: Option<&str>, text: &str) -> String {
    match block {
        Some(block) => format!("{block}\n\n{text}"),
        None => text.to_owned(),
    }
}

/// The history already holds the dialog when one of its user messages is the
/// request that carried the reference block. Pi metadata (a header, a model or
/// thinking-level entry) and unrelated prompts are not that.
fn holds_reference_block(blocks: &[NativeBlock]) -> bool {
    blocks.iter().any(|block| {
        block.kind == BlockKind::User && block.text.as_deref().is_some_and(carries_reference_block)
    })
}

/// The binding the bridge reported must be exactly this dialog's own history
/// file: never another history, never a missing identity.
fn bound(snapshot: &NativeSnapshot, sessions: &Path) -> bool {
    let Some(path) = snapshot.native_path.as_deref().map(Path::new) else {
        return false;
    };
    let (Some(parent), Some(name)) = (path.parent(), path.file_name()) else {
        return false;
    };
    let (Ok(parent), Ok(expected)) = (fs::canonicalize(parent), fs::canonicalize(sessions)) else {
        return false;
    };
    !snapshot.native_id.is_empty() && parent == expected && name == HISTORY
}

fn session_config(
    project: &Path,
    (sessions, history): (&Path, &Path),
    model: WorkspaceModel,
    permission: Permission,
    launch: NanoRuntimeLaunch,
) -> NativeRuntimeConfig {
    NativeRuntimeConfig {
        harness: HarnessKind::Nano,
        cwd: project.to_owned(),
        session_dir: sessions.to_owned(),
        native_id: None,
        native_path: Some(history.to_owned()),
        fork: None,
        title: None,
        model: Some(model),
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
        nano: Some(launch),
    }
}

struct Authority {
    account: NanoAccount,
    generation: AccountGeneration,
    settings: Settings,
    lease: std::sync::Weak<RelaySession>,
}

impl Authority {
    /// The signed-in generation, the workspace and the model lease of the start
    /// are all still current.
    async fn allows_prompt(&self) -> bool {
        self.lease.strong_count() > 0
            && self.account.access_token().await.is_ok()
            && self.lease.strong_count() > 0
            && native::workspace_gate(&self.account, &self.settings)
                .map(|gate| gate.0)
                .ok()
                == Some(self.generation)
    }

    fn ended(&self, status: &NanoAccountStatusV1) -> bool {
        self.account.generation() != self.generation
            || status.state != NanoAccountStateV1::SignedIn
            || status.selected_workspace_id.as_deref() != Some(self.settings.workspace.as_str())
    }
}

async fn run_session(
    runtime: NativeRuntime,
    mut events: NativeEventReceiver,
    mut changes: watch::Receiver<NanoAccountStatusV1>,
    authority: Authority,
    (mut prompts, mut asks): (mpsc::Receiver<String>, mpsc::Receiver<web_send::Reply>),
    (label, sessions, native_id): (String, PathBuf, String),
    mut context: Option<String>,
) {
    let mut idle = true;
    // A prompt that carried the block got no answer from the native session,
    // so its history may or may not hold the block now.
    let mut unsure = false;
    loop {
        tokio::select! {
            biased;
            result = changes.changed() => {
                let status = changes.borrow_and_update();
                if result.is_err() || authority.ended(&status) {
                    break;
                }
            }
            event = events.recv() => match event {
                None | Some(NativeEvent::Status { status: SessionStatus::Failed | SessionStatus::Closed }) => break,
                Some(NativeEvent::Status { status }) => idle = status == SessionStatus::Idle,
                Some(NativeEvent::Block { block })
                    if block.kind == BlockKind::Assistant && block.status == BlockStatus::Complete =>
                {
                    if let Some(text) = block.text {
                        display_assistant(&label, &text);
                    }
                }
                Some(NativeEvent::TurnCompleted { outcome }) => {
                    if outcome == TurnOutcome::Failed {
                        eprintln!("Nano Web transfer {label}: the turn ended with a failure. The model may already have read, run or changed things in the project before it failed; check it before repeating the prompt.");
                    }
                }
                _ => {}
            },
            reply = asks.recv() => {
                let Some(reply) = reply else { break };
                // Only this task holds the native process, so only it can say
                // the session is idle; a busy one refuses and nothing waits.
                let answer = if idle {
                    match events.buffer_while(runtime.snapshot()).await {
                        Ok(snapshot) => {
                            let own = bound(&snapshot, &sessions);
                            web_send::idle_from(snapshot, &native_id, own)
                        }
                        Err(_) => Err("the session could not report its history"),
                    }
                } else {
                    Err("the session is not idle; wait for its answer and repeat the command")
                };
                let _ = reply.send(answer);
            }
            text = prompts.recv() => {
                let Some(text) = text else { break };
                if !idle || !authority.allows_prompt().await {
                    // Nothing was sent, so the block, if still owed, stays owed.
                    eprintln!("Nano Web transfer {label} cannot accept a prompt right now; this one was not sent.");
                    continue;
                }
                if unsure {
                    // Ask the history itself instead of guessing.
                    let Ok(snapshot) = events.buffer_while(runtime.snapshot()).await else {
                        eprintln!("Nano Web transfer {label} could not read its history to check the earlier prompt; this one was not sent.");
                        continue;
                    };
                    if holds_reference_block(&snapshot.blocks) {
                        context = None;
                    }
                    unsure = false;
                }
                let request = with_reference(context.as_deref(), &text);
                idle = false;
                if events.buffer_while(runtime.prompt(request, PromptMode::Prompt)).await.is_ok() {
                    context = None;
                } else {
                    eprintln!("Nano Web transfer {label}: the native session did not confirm the prompt. It may still have reached the model; wait for its answer before repeating it.");
                    // The native action's result is unknown. Do not retry or
                    // unlock a further prompt until a fresh idle event arrives,
                    // and then check the history before the block is sent again.
                    unsure = context.is_some();
                }
            }
        }
    }
    let _ = runtime.terminate().await;
}

fn display_assistant(label: &str, text: &str) {
    let safe: String = text
        .chars()
        .filter(|ch| !ch.is_control() || matches!(ch, '\n' | '\t'))
        .collect();
    eprintln!("Nano {label}\n{safe}");
}

#[cfg(test)]
mod tests {
    use super::*;

    use serde_json::json;

    use crate::web_import::{CLOSING, OPENING};

    fn block(kind: &str, text: &str) -> NativeBlock {
        serde_json::from_value(json!({
            "id": format!("{kind}-1"), "kind": kind, "label": "x",
            "status": "complete", "text": text,
        }))
        .expect("synthetic block")
    }

    /// The request this host sends first: the reference block, then the text.
    fn first_request() -> String {
        with_reference(Some(&format!("{OPENING}\nsaved\n{CLOSING}")), "continue")
    }

    fn snapshot(id: &str, path: Option<&Path>, blocks: &[NativeBlock]) -> NativeSnapshot {
        let support = json!({"supported": true, "enforcement": "native"});
        serde_json::from_value(json!({
            "nativeId": id,
            "nativePath": path.map(|path| path.to_string_lossy().into_owned()),
            "materialized": false, "title": "Web", "status": "idle",
            "blocks": blocks, "approvals": [], "models": [],
            "capabilities": {
                "prompt": support, "resume": support, "models": support,
                "approvals": support, "instructions": support, "toolPolicy": support,
                "nativeSubagents": {"supported": false, "enforcement": "unsupported"},
            },
        }))
        .expect("synthetic snapshot")
    }

    #[test]
    fn the_reference_block_precedes_a_request_only_while_it_is_owed() {
        assert_eq!(
            with_reference(Some("[block]"), "continue"),
            "[block]\n\ncontinue"
        );
        assert_eq!(with_reference(None, "continue"), "continue");
    }

    #[test]
    fn a_history_of_only_pi_metadata_still_owes_the_dialog() {
        // Pi may keep a header, a model change and a thinking-level change and
        // no message: the bridge then lists no user block, whatever the file size.
        assert!(!holds_reference_block(&[]));
        // A compaction or an assistant answer is not the request that carried it.
        assert!(!holds_reference_block(&[
            block("compaction", ""),
            block("assistant", &first_request()),
        ]));
    }

    #[test]
    fn real_earlier_prompts_are_kept_and_only_the_carrying_request_counts() {
        // An unrelated earlier prompt does not hold the dialog: it is owed.
        assert!(!holds_reference_block(&[block("user", "hello there")]));
        // The first request itself does, even after more prompts.
        assert!(holds_reference_block(&[
            block("user", &first_request()),
            block("assistant", "done"),
            block("user", "and then?"),
        ]));
        // The block quoted inside a later text, or only its opening line, is not it.
        assert!(!holds_reference_block(&[block(
            "user",
            &format!("see {OPENING}\nsaved\n{CLOSING}")
        )]));
        assert!(!holds_reference_block(&[block("user", OPENING)]));
        // A byte-order mark or leading blanks do not hide it.
        assert!(holds_reference_block(&[block(
            "user",
            &format!("\u{feff} {}", first_request())
        )]));
    }

    #[test]
    fn the_binding_is_exactly_this_dialogs_own_history_file() {
        let directory = tempfile::tempdir().expect("directory");
        let sessions = directory.path().join("sessions");
        fs::create_dir(&sessions).expect("sessions");
        let own = sessions.join(HISTORY);
        assert!(bound(&snapshot("native-1", Some(&own), &[]), &sessions));
        // The history file need not exist yet: Pi writes it with its first answer.
        assert!(!own.exists());
        assert!(!bound(
            &snapshot("native-1", Some(&sessions.join("other.jsonl")), &[]),
            &sessions
        ));
        let elsewhere = directory.path().join("elsewhere");
        fs::create_dir(&elsewhere).expect("elsewhere");
        assert!(!bound(
            &snapshot("native-1", Some(&elsewhere.join(HISTORY)), &[]),
            &sessions
        ));
        assert!(!bound(&snapshot("native-1", None, &[]), &sessions));
        assert!(!bound(&snapshot("", Some(&own), &[]), &sessions));
    }

    #[test]
    fn the_local_ceiling_is_the_mode_and_native_runs_read_only() {
        let read_only = run_mode(Permission::ReadOnly);
        assert_eq!(
            (read_only.mode, read_only.reduced),
            (Permission::ReadOnly, None)
        );
        let full = run_mode(Permission::FullAccess);
        assert_eq!((full.mode, full.reduced), (Permission::FullAccess, None));
        // No terminal here answers a native approval: never `native`.
        let native = run_mode(Permission::Native);
        assert_eq!(native.mode, Permission::ReadOnly);
        assert!(native.reduced.is_some());
    }
}
