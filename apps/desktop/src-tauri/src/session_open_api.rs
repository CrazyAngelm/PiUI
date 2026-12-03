//! Discovery and in-place opening of an existing native conversation.

use crate::api::verified_project_directory;
use crate::session_placement::{WorktreeBinding, safe_mode_error, tool_error};
use crate::state::HostState;
use crate::workspace_api::{
    WorkspaceError, WorkspaceHost, catalog_probe_config, message_title, runtime_failure,
};
use piui_platform::{NativeFileIdentity, ProjectDirectory, native_file_identity};
use piui_runtime::acp::AcpLaunch;
use piui_runtime::git;
use piui_runtime::workspace_runtime::{
    AcpAgentId, BridgeFailureCode, HarnessKind, NativeRuntime, NativeRuntimeError,
    NativeSessionCandidate, NativeSessionSource,
};
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use tauri::State;
use uuid::Uuid;

const PROTOCOL: u8 = 1;

#[derive(Clone, Copy, Debug, Deserialize, PartialEq, Eq, Hash)]
#[serde(rename_all = "camelCase")]
pub(crate) enum Provider {
    ClaudeCode,
    Codex,
    Antigravity,
}

impl Provider {
    fn harness(self) -> HarnessKind {
        match self {
            Self::ClaudeCode => HarnessKind::ClaudeCode,
            Self::Codex => HarnessKind::Codex,
            Self::Antigravity => HarnessKind::parse("acp:antigravity").expect("built-in ACP agent"),
        }
    }
}

#[derive(Clone, Hash, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct NativeSessionScopeV1 {
    project_id: String,
    provider: Provider,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct BindNativeSessionV1 {
    project_id: String,
    provider: Provider,
    candidate: Uuid,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct NativeSessionChoice {
    candidate: Uuid,
    #[serde(skip_serializing_if = "Option::is_none")]
    title: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    updated_at: Option<String>,
    source: NativeSessionSource,
    #[serde(skip_serializing_if = "Option::is_none")]
    worktree: Option<String>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct NativeSessionListV1 {
    protocol: u8,
    sessions: Vec<NativeSessionChoice>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    source_issues: Vec<NativeSessionSourceIssue>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct NativeSessionSourceIssue {
    source: NativeSessionSource,
    message: &'static str,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct NativeSessionBindingV1 {
    protocol: u8,
    session_id: String,
    created: bool,
}

#[derive(Clone)]
struct Candidate {
    native: NativeSessionCandidate,
    profile: Option<String>,
    cwd: PathBuf,
    file_identity: Option<NativeFileIdentity>,
}

#[derive(Default)]
pub(crate) struct NativeSessionChoices {
    tickets: Mutex<HashMap<NativeSessionScopeV1, HashMap<Uuid, Candidate>>>,
    #[cfg(test)]
    fixtures: Mutex<Option<Vec<Candidate>>>,
    #[cfg(test)]
    fixture_store_errors: Mutex<HashMap<AntigravityStore, WorkspaceError>>,
    #[cfg(test)]
    fixture_probe_gate: tokio::sync::Mutex<()>,
    #[cfg(test)]
    fixture_probe_entered: tokio::sync::Notify,
}

fn stale() -> WorkspaceError {
    tool_error(
        "NATIVE_SESSION_STALE",
        "This saved session has changed or is no longer available. Refresh the list and try again.",
    )
}

pub(crate) fn source_busy() -> WorkspaceError {
    tool_error(
        "NATIVE_SESSION_BUSY",
        "This session may still be open in its original app. Close it there, then try again.",
    )
}

fn native_error(error: &NativeRuntimeError) -> WorkspaceError {
    if matches!(
        error,
        NativeRuntimeError::Bridge(BridgeFailureCode::CodexSignInRequired)
    ) {
        return tool_error("CODEX_SIGN_IN_REQUIRED", "Sign in to Codex and try again.");
    }
    if matches!(
        error,
        NativeRuntimeError::Bridge(BridgeFailureCode::UnsupportedMethod)
    ) {
        return tool_error(
            "NATIVE_SESSION_UNSUPPORTED",
            "This installed harness does not support opening saved sessions through Nano Desktop.",
        );
    }
    runtime_failure(error)
}

fn authorized(
    host: &HostState,
    scope: &NativeSessionScopeV1,
) -> Result<ProjectDirectory, WorkspaceError> {
    if host.safe_mode {
        return Err(safe_mode_error());
    }
    if scope.project_id.is_empty() || host.is_personal_workspace(&scope.project_id) {
        return Err(WorkspaceError::invalid());
    }
    Ok(verified_project_directory(host, &scope.project_id, true)?)
}

fn other_project_roots(
    host: &HostState,
    project_id: &str,
) -> Result<HashSet<PathBuf>, WorkspaceError> {
    let index = host.index.lock().map_err(|_| WorkspaceError::io())?;
    Ok(index
        .list_projects()
        .map_err(|_| WorkspaceError::io())?
        .into_iter()
        .filter(|entry| entry.id != project_id && !entry.missing)
        .map(|entry| index.canonical_project_path(&entry.id))
        .collect::<Result<Vec<_>, _>>()
        .map_err(|_| WorkspaceError::io())?
        .into_iter()
        .flatten()
        .collect())
}

#[derive(Clone)]
struct Placement {
    cwd: PathBuf,
    binding: Option<WorktreeBinding>,
    external: bool,
}

async fn placements(
    host: &HostState,
    project_id: &str,
    project: &ProjectDirectory,
) -> Result<Vec<Placement>, WorkspaceError> {
    let workspace = &host.workspace;
    let root = project.canonical_path();
    let mut placements = vec![Placement {
        cwd: root.to_path_buf(),
        binding: None,
        external: false,
    }];
    let Ok(git) = workspace.tools().git() else {
        return Ok(placements);
    };
    let Ok(origin) = git::locate(&git, root).await else {
        return Ok(placements);
    };
    let Ok(registered) = git::registered_worktrees(&git, root).await else {
        return Ok(placements);
    };
    let known = workspace.tools().placements()?;
    let other_roots = other_project_roots(host, project_id)?;
    for row in registered.into_iter().filter(|row| row.root != origin.top) {
        if known.iter().any(|placement| {
            placement.workspace_id != project_id
                && placement
                    .active_worktree()
                    .is_some_and(|binding| binding.root == row.root)
        }) {
            continue;
        }
        let (binding, external) = known
            .iter()
            .find_map(|placement| {
                let binding = placement.active_worktree()?;
                (placement.workspace_id == project_id
                    && binding.root == row.root
                    && binding.prefix == origin.prefix)
                    .then(|| (binding.clone(), placement.external_worktree))
            })
            .unwrap_or_else(|| {
                (
                    WorktreeBinding {
                        root: row.root,
                        prefix: origin.prefix.clone(),
                        branch: row
                            .branch
                            .unwrap_or_else(|| row.head.chars().take(12).collect()),
                        common_dir: origin.common_dir.clone(),
                        base_commit: row.head,
                        created_at: chrono::Utc::now().to_rfc3339(),
                        removed_at: None,
                    },
                    true,
                )
            });
        let cwd = binding.cwd();
        if !other_roots.contains(&cwd)
            && std::fs::canonicalize(&cwd).is_ok_and(|canonical| canonical == cwd)
            && cwd.is_dir()
        {
            placements.push(Placement {
                cwd,
                binding: Some(binding),
                external,
            });
        }
    }
    Ok(placements)
}

#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub(crate) enum AntigravityStore {
    Cli,
    Desktop,
}

impl AntigravityStore {
    fn source(self) -> NativeSessionSource {
        match self {
            Self::Cli => NativeSessionSource::Cli,
            Self::Desktop => NativeSessionSource::Desktop,
        }
    }

    fn app_data_dir(self) -> &'static str {
        match self {
            Self::Cli => "antigravity-cli",
            Self::Desktop => "antigravity",
        }
    }

    pub(crate) fn path(self, native_id: &str) -> Option<PathBuf> {
        let id = Uuid::parse_str(native_id).ok()?;
        if id.to_string() != native_id {
            return None;
        }
        antigravity_store_root(self).map(|root| root.join(format!("{id}.db")))
    }
}

fn antigravity_store_root(store: AntigravityStore) -> Option<PathBuf> {
    let home = std::env::var_os(if cfg!(windows) { "USERPROFILE" } else { "HOME" })?;
    let home = std::fs::canonicalize(home).ok()?;
    let root = home
        .join(".gemini")
        .join(store.app_data_dir())
        .join("conversations");
    std::fs::canonicalize(&root)
        .is_ok_and(|canonical| canonical == root)
        .then_some(root)
}

pub(crate) fn antigravity_binding(native_id: &str, native_path: &Path) -> Option<AntigravityStore> {
    [AntigravityStore::Cli, AntigravityStore::Desktop]
        .into_iter()
        .find(|store| {
            store.path(native_id).is_some_and(|expected| {
                let Ok(actual) = std::fs::canonicalize(native_path) else {
                    return false;
                };
                std::fs::canonicalize(&expected).is_ok_and(|path| path == actual)
                    && std::fs::symlink_metadata(expected).is_ok_and(|metadata| metadata.is_file())
            })
        })
}

pub(crate) async fn antigravity_launch(
    host: &WorkspaceHost,
    agent: AcpAgentId,
    store: AntigravityStore,
) -> Result<AcpLaunch, WorkspaceError> {
    let agents = host.acp_agents().clone();
    let mut launch = tokio::task::spawn_blocking(move || agents.launch_builtin(agent))
        .await
        .map_err(|_| WorkspaceError::io())?
        .map_err(WorkspaceError::acp_refused)?;
    if launch.command.args.last().map(String::as_str) != Some("acp") {
        return Err(tool_error(
            "NATIVE_SESSION_UNSUPPORTED",
            "Install the built-in Antigravity integration to open its saved sessions.",
        ));
    }
    launch.command.args.extend([
        "--disable-telemetry".into(),
        "--app-data-dir".into(),
        store.app_data_dir().into(),
    ]);
    Ok(launch)
}

fn agy_source(native: &mut NativeSessionCandidate, store: AntigravityStore) -> bool {
    let Some(path) = store.path(&native.native_id) else {
        return false;
    };
    if antigravity_binding(&native.native_id, &path) != Some(store) {
        return false;
    }
    native.source = store.source();
    let Ok(metadata) = std::fs::metadata(&path) else {
        return false;
    };
    native.identity = metadata
        .created()
        .ok()
        .and_then(|time| time.duration_since(std::time::UNIX_EPOCH).ok())
        .map(|time| time.as_nanos().to_string());
    native.native_path = Some(path);
    true
}

async fn probe(
    host: &HostState,
    provider: Provider,
    cwd: &Path,
    selected: Option<&Candidate>,
    store: Option<AntigravityStore>,
) -> Result<Vec<Candidate>, WorkspaceError> {
    #[cfg(test)]
    {
        host.native_session_choices
            .fixture_probe_entered
            .notify_one();
        drop(host.native_session_choices.fixture_probe_gate.lock().await);
    }
    #[cfg(test)]
    if let Some(fixtures) = host
        .native_session_choices
        .fixtures
        .lock()
        .map_err(|_| WorkspaceError::io())?
        .as_ref()
    {
        if let Some(store) = store
            && let Some(error) = host
                .native_session_choices
                .fixture_store_errors
                .lock()
                .map_err(|_| WorkspaceError::io())?
                .get(&store)
        {
            return Err(error.clone());
        }
        return Ok(fixtures
            .iter()
            .filter(|row| {
                row.cwd == cwd
                    && store.is_none_or(|store| row.native.source == store.source())
                    && selected
                        .is_none_or(|selected| row.native.native_id == selected.native.native_id)
            })
            .cloned()
            .collect());
    }
    let harness = provider.harness();
    let scratch = tempfile::Builder::new()
        .prefix("piui-native-sessions-")
        .tempdir()
        .map_err(|_| WorkspaceError::io())?;
    let config = catalog_probe_config(harness, cwd, scratch.path().to_path_buf(), None);
    let acp = match (harness.acp_agent(), store) {
        (Some(agent), Some(store)) => {
            Some(antigravity_launch(&host.workspace, agent, store).await?)
        }
        (None, None) => None,
        _ => return Err(WorkspaceError::invalid()),
    };
    let (runtime, mut events) = NativeRuntime::spawn_native_session_discovery(config, acp)
        .await
        .map_err(|error| native_error(&error))?;
    let result = events
        .buffer_while(async {
            let direct_id = selected
                .filter(|_| store.is_none())
                .map(|candidate| candidate.native.native_id.as_str());
            let mut sessions = Vec::new();
            let mut cursor = None;
            let mut pages = HashSet::new();
            loop {
                let page = runtime
                    .native_sessions(cwd, cursor.as_deref(), direct_id)
                    .await
                    .map_err(|error| native_error(&error))?;
                for mut native in page.sessions {
                    if Uuid::parse_str(&native.native_id).is_err()
                        || selected
                            .is_some_and(|candidate| candidate.native.native_id != native.native_id)
                        || store.is_some_and(|store| !agy_source(&mut native, store))
                        || !native.cwd.is_absolute()
                        || !std::fs::canonicalize(&native.cwd).is_ok_and(|folder| folder == cwd)
                    {
                        continue;
                    }
                    let Some(file_identity) = native
                        .native_path
                        .as_deref()
                        .and_then(|path| native_file_identity(path).ok())
                    else {
                        continue;
                    };
                    native.updated_at = native.updated_at.as_ref().and_then(|value| {
                        chrono::DateTime::parse_from_rfc3339(value)
                            .ok()
                            .map(|time| {
                                time.with_timezone(&chrono::Utc)
                                    .to_rfc3339_opts(chrono::SecondsFormat::Millis, true)
                            })
                    });
                    sessions.push(Candidate {
                        native,
                        profile: page.profile.clone(),
                        cwd: cwd.to_path_buf(),
                        file_identity: Some(file_identity),
                    });
                }
                let Some(next) = page.cursor.filter(|cursor| !cursor.is_empty()) else {
                    break;
                };
                if !pages.insert(next.clone()) {
                    return Err(WorkspaceError::runtime());
                }
                if selected.is_some() && !sessions.is_empty() {
                    break;
                }
                cursor = Some(next);
            }
            Ok(sessions)
        })
        .await;
    let _ = runtime.terminate().await;
    result
}

fn has_antigravity_store(store: AntigravityStore, _host: &HostState) -> bool {
    #[cfg(test)]
    if _host
        .native_session_choices
        .fixtures
        .lock()
        .is_ok_and(|fixtures| fixtures.is_some())
    {
        return true;
    }
    antigravity_store_root(store).is_some_and(|root| root.is_dir())
}

async fn discover(
    host: &HostState,
    scope: NativeSessionScopeV1,
) -> Result<NativeSessionListV1, WorkspaceError> {
    let project = authorized(host, &scope)?;
    let placements = placements(host, &scope.project_id, &project).await?;
    let stores: &[_] = if scope.provider == Provider::Antigravity {
        &[Some(AntigravityStore::Cli), Some(AntigravityStore::Desktop)]
    } else {
        &[None]
    };
    let mut sessions = Vec::new();
    let mut entries = HashMap::new();
    let mut failed_stores = Vec::new();
    let mut any_store_available = false;
    for &store in stores {
        if store.is_some_and(|store| !has_antigravity_store(store, host)) {
            continue;
        }
        let mut store_error = None;
        for placement in &placements {
            let candidates = match probe(host, scope.provider, &placement.cwd, None, store).await {
                Ok(candidates) => {
                    any_store_available = true;
                    candidates
                }
                Err(error) if store.is_some() => {
                    if store_error.is_none() || error.code == "ACP_SIGN_IN_REQUIRED" {
                        store_error = Some(error);
                    }
                    continue;
                }
                Err(error) => return Err(error),
            };
            for candidate in candidates {
                let token = Uuid::new_v4();
                sessions.push(NativeSessionChoice {
                    candidate: token,
                    title: candidate.native.title.as_deref().and_then(message_title),
                    updated_at: candidate.native.updated_at.clone(),
                    source: candidate.native.source,
                    worktree: placement
                        .binding
                        .as_ref()
                        .map(|binding| binding.branch.clone()),
                });
                entries.insert(token, candidate);
            }
        }
        if let (Some(store), Some(error)) = (store, store_error) {
            failed_stores.push((store, error));
        }
    }
    if !any_store_available
        && let Some((_, error)) = failed_stores
            .iter()
            .find(|(_, error)| error.code == "ACP_SIGN_IN_REQUIRED")
            .or_else(|| failed_stores.first())
    {
        return Err(error.clone());
    }
    let _operation = host.live_runtime_operation_gate.lock().await;
    if authorized(host, &scope)?.canonical_path() != project.canonical_path() {
        return Err(stale());
    }
    sessions.sort_by(|left, right| right.updated_at.cmp(&left.updated_at));
    let mut choices = host
        .native_session_choices
        .tickets
        .lock()
        .map_err(|_| WorkspaceError::io())?;
    choices.retain(|key, _| key.project_id == scope.project_id);
    choices.insert(scope, entries);
    Ok(NativeSessionListV1 {
        protocol: PROTOCOL,
        sessions,
        source_issues: failed_stores
            .into_iter()
            .map(|(store, error)| NativeSessionSourceIssue {
                source: store.source(),
                message: error.message,
            })
            .collect(),
    })
}

fn ticket(
    host: &HostState,
    scope: &NativeSessionScopeV1,
    id: Uuid,
) -> Result<Candidate, WorkspaceError> {
    host.native_session_choices
        .tickets
        .lock()
        .map_err(|_| WorkspaceError::io())?
        .get(scope)
        .and_then(|entries| entries.get(&id))
        .cloned()
        .ok_or_else(stale)
}

async fn bind(
    host: &HostState,
    request: BindNativeSessionV1,
) -> Result<NativeSessionBindingV1, WorkspaceError> {
    let scope = NativeSessionScopeV1 {
        project_id: request.project_id,
        provider: request.provider,
    };
    let (project, candidate) = {
        let _operation = host.live_runtime_operation_gate.lock().await;
        (
            authorized(host, &scope)?,
            ticket(host, &scope, request.candidate)?,
        )
    };
    let placement = placements(host, &scope.project_id, &project)
        .await?
        .into_iter()
        .find(|placement| placement.cwd == candidate.cwd)
        .ok_or_else(stale)?;
    let cwd = ProjectDirectory::resolve(&placement.cwd).map_err(|_| stale())?;
    let store = if scope.provider == Provider::Antigravity {
        let path = candidate.native.native_path.as_deref().ok_or_else(stale)?;
        Some(antigravity_binding(&candidate.native.native_id, path).ok_or_else(stale)?)
    } else {
        None
    };
    let mut confirmed = probe(
        host,
        scope.provider,
        &placement.cwd,
        Some(&candidate),
        store,
    )
    .await?
    .into_iter()
    .find(|row| {
        row.profile == candidate.profile
            && row.file_identity == candidate.file_identity
            && row.native.identity == candidate.native.identity
            && row.native.source == candidate.native.source
    })
    .ok_or_else(stale)?;
    if let Some(binding) = placement.binding.as_ref() {
        if placement.external {
            crate::placement_api::verify_external_worktree(
                host.workspace.tools(),
                binding,
                &project,
            )
            .await?;
        } else {
            crate::placement_api::verify_worktree(host.workspace.tools(), binding, &project)
                .await?;
        }
    }
    let _operation = host.live_runtime_operation_gate.lock().await;
    let current = authorized(host, &scope)?;
    let current_cwd = ProjectDirectory::resolve(&placement.cwd).map_err(|_| stale())?;
    ticket(host, &scope, request.candidate)?;
    if current.canonical_path() != project.canonical_path()
        || current.identity() != project.identity()
        || current_cwd.canonical_path() != placement.cwd
        || current_cwd.identity() != cwd.identity()
        || confirmed.file_identity.is_some_and(|expected| {
            confirmed
                .native
                .native_path
                .as_deref()
                .and_then(|path| native_file_identity(path).ok())
                != Some(expected)
        })
    {
        return Err(stale());
    }
    if let Some(binding) = placement.binding.as_ref() {
        let owners = host.workspace.tools().placements()?;
        let mut owners = owners.iter().filter(|placement| {
            placement
                .active_worktree()
                .is_some_and(|worktree| worktree.root == binding.root)
        });
        if other_project_roots(host, &scope.project_id)?.contains(&placement.cwd)
            || owners
                .clone()
                .any(|owner| owner.workspace_id != scope.project_id)
            || (!placement.external
                && !owners.any(|owner| {
                    !owner.external_worktree && owner.active_worktree() == Some(binding)
                }))
        {
            return Err(stale());
        }
    }
    if let Some(store) = store
        && confirmed
            .native
            .native_path
            .as_deref()
            .and_then(|path| antigravity_binding(&confirmed.native.native_id, path))
            != Some(store)
    {
        return Err(stale());
    }
    if matches!(scope.provider, Provider::ClaudeCode | Provider::Codex)
        && let Some(path) = confirmed.native.native_path.as_deref()
    {
        let modified = std::fs::metadata(path)
            .and_then(|metadata| metadata.modified())
            .ok();
        confirmed.native.busy |=
            crate::adopt_api::recently_written(modified, std::time::SystemTime::now());
    }
    let (session_id, created) = host.workspace.register_existing_native_session(
        &scope.project_id,
        scope.provider.harness(),
        confirmed.native,
        placement.binding,
        placement.external,
    )?;
    Ok(NativeSessionBindingV1 {
        protocol: PROTOCOL,
        session_id,
        created,
    })
}

#[tauri::command]
pub(crate) async fn workspace_native_sessions_v1(
    state: State<'_, HostState>,
    request: NativeSessionScopeV1,
) -> Result<NativeSessionListV1, WorkspaceError> {
    discover(state.inner(), request).await
}

#[tauri::command]
pub(crate) async fn workspace_bind_native_session_v1(
    state: State<'_, HostState>,
    request: BindNativeSessionV1,
) -> Result<NativeSessionBindingV1, WorkspaceError> {
    bind(state.inner(), request).await
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::session_tools_test_support::{Fixture, block_on, git, init_repository};
    use crate::workspace_api::{
        WorkspaceCommand, WorkspaceEventPublisher, WorkspaceResult, dispatch_workspace_command,
    };
    use piui_index::TrustState;
    use std::sync::Arc;

    fn source(cwd: &Path, path: &Path) -> Candidate {
        let cwd = std::fs::canonicalize(cwd).expect("native cwd");
        Candidate {
            native: NativeSessionCandidate {
                native_id: Uuid::new_v4().to_string(),
                cwd: cwd.clone(),
                native_path: Some(path.to_path_buf()),
                source: NativeSessionSource::Desktop,
                title: Some("Existing desktop session".into()),
                updated_at: None,
                identity: Some("original file generation".into()),
                busy: false,
            },
            profile: Some("original account".into()),
            cwd,
            file_identity: native_file_identity(path).ok(),
        }
    }

    #[test]
    fn discovered_native_worktree_reopens_through_the_ordinary_command_after_restart() {
        block_on(async {
            let fixture = Fixture::new("existing-native", false);
            let repo = fixture.root.join("project");
            let tree = fixture.root.join("vendor-worktree");
            init_repository(&repo);
            git(
                &repo,
                &[
                    "worktree",
                    "add",
                    "-q",
                    "-b",
                    "native-chat",
                    tree.to_str().expect("path"),
                ],
            );
            let project_id = fixture.project(&repo, TrustState::Trusted);
            let path = fixture.root.join("native-rollout.jsonl");
            std::fs::write(&path, b"original native history marker").expect("native fixture");
            let source_file = std::fs::File::options()
                .write(true)
                .open(&path)
                .expect("fixture file");
            let previous_turn = std::time::SystemTime::now() - std::time::Duration::from_secs(60);
            source_file
                .set_times(std::fs::FileTimes::new().set_modified(previous_turn))
                .expect("closed native history");
            drop(source_file);
            let entry = source(&tree, &path);
            *fixture
                .state
                .native_session_choices
                .fixtures
                .lock()
                .expect("fixtures") = Some(vec![entry.clone()]);
            let scope = NativeSessionScopeV1 {
                project_id: project_id.clone(),
                provider: Provider::Codex,
            };
            let result = discover(&fixture.state, scope.clone())
                .await
                .expect("discovers");
            assert_eq!(result.sessions.len(), 1);
            assert_eq!(result.sessions[0].worktree.as_deref(), Some("native-chat"));
            let candidate = result.sessions[0].candidate;
            let request = || BindNativeSessionV1 {
                project_id: project_id.clone(),
                provider: Provider::Codex,
                candidate,
            };
            let (first, second) = tokio::join!(
                bind(&fixture.state, request()),
                bind(&fixture.state, request())
            );
            let first = first.expect("binds");
            let second = second.expect("deduplicates");
            assert_eq!(first.session_id, second.session_id);
            assert_ne!(first.created, second.created);
            let preserved = fixture.root.join("original-rollout.jsonl");
            std::fs::rename(&path, &preserved).expect("move original aside");
            std::fs::write(&path, b"new file at same path").expect("replace old path");
            assert_eq!(
                bind(&fixture.state, request())
                    .await
                    .err()
                    .expect("replacement is refused")
                    .code,
                "NATIVE_SESSION_STALE"
            );
            std::fs::remove_file(&path).expect("remove replacement");
            std::fs::rename(&preserved, &path).expect("restore original");
            let updated = std::fs::File::options()
                .write(true)
                .open(&path)
                .expect("fixture file");
            updated
                .set_times(std::fs::FileTimes::new().set_modified(std::time::SystemTime::now()))
                .expect("source writes recently");
            drop(updated);
            assert_eq!(
                bind(&fixture.state, request())
                    .await
                    .err()
                    .expect("busy rebind is refused")
                    .code,
                "NATIVE_SESSION_BUSY"
            );

            let reopened = HostState::open(&fixture.root.join("data"), false)
                .expect("reads persistent binding");
            reopened.workspace.replace_native_spawner(move |config| {
                assert_eq!(config.native_id.as_deref(), Some(entry.native.native_id.as_str()));
                assert_eq!(config.cwd, entry.cwd);
                assert_eq!(config.native_path, entry.native.native_path);
                NativeRuntime::spawn_test_adapter(config, r#"
                    const native = { supported: true, enforcement: "native" };
                    return { snapshot() { return {
                        nativeId: config.nativeId, nativePath: config.nativePath, materialized: true,
                        title: "Saved history", status: "idle", models: [], approvals: [],
                        blocks: [{ id: "old", kind: "user", label: "You", status: "complete", text: "original native history marker" }],
                        capabilities: { prompt: native, resume: native, models: native, approvals: native, instructions: native, toolPolicy: native, nativeSubagents: native },
                    }; }, async dispose() {} };
                "#)
            });
            let publisher: WorkspaceEventPublisher = Arc::new(|_| {});
            let recovered = dispatch_workspace_command(
                &reopened,
                WorkspaceCommand::OpenSession {
                    session_id: first.session_id.clone(),
                },
                publisher,
            )
            .await
            .expect("opens original source");
            assert!(
                matches!(recovered, WorkspaceResult::Session { snapshot } if snapshot.blocks.iter().any(|block| block.text.as_deref() == Some("original native history marker")))
            );
            assert_eq!(
                std::fs::read(&path).expect("source still present"),
                b"original native history marker"
            );
            reopened.workspace.shutdown_all().await;
        });
    }

    #[test]
    fn binding_does_not_hold_the_workspace_gate_during_the_probe() {
        block_on(async {
            let fixture = Fixture::new("native-binding-gate", false);
            let repo = fixture.root.join("project");
            let project_id = fixture.project(&repo, TrustState::Trusted);
            let state = &fixture.state;
            let choices = &state.native_session_choices;
            *choices.fixtures.lock().expect("source records") =
                Some(vec![source(&repo, &fixture.root.join("fixture"))]);
            let scope = NativeSessionScopeV1 {
                project_id: project_id.clone(),
                provider: Provider::Codex,
            };
            let selected = discover(state, scope)
                .await
                .expect("finds candidate")
                .sessions[0]
                .candidate;
            choices.fixture_probe_entered.notified().await;
            let blocked = choices.fixture_probe_gate.lock().await;
            let (binding, ()) = tokio::join!(
                bind(
                    state,
                    BindNativeSessionV1 {
                        project_id: project_id.clone(),
                        provider: Provider::Codex,
                        candidate: selected
                    }
                ),
                async {
                    choices.fixture_probe_entered.notified().await;
                    let operation = state
                        .live_runtime_operation_gate
                        .try_lock()
                        .expect("native probe does not block workspace operations");
                    fixture.set_trust(&project_id, TrustState::Restricted);
                    drop(operation);
                    drop(blocked);
                }
            );
            assert!(
                binding.is_err(),
                "the final authorization must see the new trust decision"
            );
        });
    }

    #[test]
    fn antigravity_discovery_keeps_the_available_store_and_reports_the_failed_one() {
        block_on(async {
            let fixture = Fixture::new("agy-partial-discovery", false);
            let repo = fixture.root.join("project");
            let project_id = fixture.project(&repo, TrustState::Trusted);
            let mut cli = source(&repo, &fixture.root.join("cli.db"));
            cli.native.source = NativeSessionSource::Cli;
            let desktop = source(&repo, &fixture.root.join("desktop.db"));
            let state = &fixture.state;
            *state
                .native_session_choices
                .fixtures
                .lock()
                .expect("fixtures") = Some(vec![cli, desktop]);
            let scope = NativeSessionScopeV1 {
                project_id,
                provider: Provider::Antigravity,
            };
            let sign_in = WorkspaceError::acp_sign_in_required();

            for (working, failed) in [
                (AntigravityStore::Cli, AntigravityStore::Desktop),
                (AntigravityStore::Desktop, AntigravityStore::Cli),
            ] {
                *state
                    .native_session_choices
                    .fixture_store_errors
                    .lock()
                    .expect("error fixture") = HashMap::from([(failed, sign_in.clone())]);
                let listed = discover(state, scope.clone())
                    .await
                    .expect("one store available");
                assert_eq!(listed.sessions.len(), 1);
                assert!(listed.sessions[0].source == working.source());
                assert_eq!(listed.source_issues.len(), 1);
                assert!(listed.source_issues[0].source == failed.source());
                assert_eq!(listed.source_issues[0].message, sign_in.message);
                let scopes = state
                    .native_session_choices
                    .tickets
                    .lock()
                    .expect("issued tickets");
                assert!(scopes[&scope].contains_key(&listed.sessions[0].candidate));
            }

            *state
                .native_session_choices
                .fixture_store_errors
                .lock()
                .expect("error fixture") = HashMap::from([
                (AntigravityStore::Cli, WorkspaceError::runtime()),
                (AntigravityStore::Desktop, sign_in.clone()),
            ]);
            let denied = discover(state, scope)
                .await
                .err()
                .expect("both stores failed");
            assert_eq!(denied.code, sign_in.code);
            assert_eq!(denied.message, sign_in.message);
        });
    }

    #[test]
    fn rejects_forged_cross_scope_stale_busy_untrusted_and_safe_mode_selections() {
        block_on(async {
            let fixture = Fixture::new("existing-native-reject", false);
            let repo = fixture.root.join("project");
            let project_id = fixture.project(&repo, TrustState::Trusted);
            let other = fixture.project(&fixture.root.join("other"), TrustState::Trusted);
            let mut entry = source(&repo, &fixture.root.join("synthetic"));
            *fixture
                .state
                .native_session_choices
                .fixtures
                .lock()
                .expect("fixtures") = Some(vec![entry.clone()]);
            let scope = NativeSessionScopeV1 {
                project_id: project_id.clone(),
                provider: Provider::Codex,
            };
            let result = discover(&fixture.state, scope.clone())
                .await
                .expect("discovers");
            let candidate = result.sessions[0].candidate;
            let request = || BindNativeSessionV1 {
                project_id: project_id.clone(),
                provider: Provider::Codex,
                candidate,
            };
            for invalid in [
                BindNativeSessionV1 {
                    candidate: Uuid::new_v4(),
                    ..request()
                },
                BindNativeSessionV1 {
                    project_id: other,
                    ..request()
                },
                BindNativeSessionV1 {
                    provider: Provider::ClaudeCode,
                    ..request()
                },
            ] {
                assert_eq!(
                    bind(&fixture.state, invalid)
                        .await
                        .err()
                        .expect("refused")
                        .code,
                    "NATIVE_SESSION_STALE"
                );
            }
            entry.native.busy = true;
            *fixture
                .state
                .native_session_choices
                .fixtures
                .lock()
                .expect("fixtures") = Some(vec![entry.clone()]);
            assert_eq!(
                bind(&fixture.state, request())
                    .await
                    .err()
                    .expect("busy")
                    .code,
                "NATIVE_SESSION_BUSY"
            );
            entry.profile = Some("different account".into());
            *fixture
                .state
                .native_session_choices
                .fixtures
                .lock()
                .expect("fixtures") = Some(vec![entry.clone()]);
            assert_eq!(
                bind(&fixture.state, request())
                    .await
                    .err()
                    .expect("profile changed")
                    .code,
                "NATIVE_SESSION_STALE"
            );
            entry.profile = Some("original account".into());
            entry.native.identity = Some("replaced file".into());
            *fixture
                .state
                .native_session_choices
                .fixtures
                .lock()
                .expect("fixtures") = Some(vec![entry]);
            assert_eq!(
                bind(&fixture.state, request())
                    .await
                    .err()
                    .expect("replacement refused")
                    .code,
                "NATIVE_SESSION_STALE"
            );
            *fixture
                .state
                .native_session_choices
                .fixtures
                .lock()
                .expect("fixtures") = Some(Vec::new());
            assert_eq!(
                bind(&fixture.state, request())
                    .await
                    .err()
                    .expect("source removed")
                    .code,
                "NATIVE_SESSION_STALE"
            );
            fixture.set_trust(&project_id, TrustState::Restricted);
            assert!(bind(&fixture.state, request()).await.is_err());
            let safe = Fixture::new("existing-native-safe", true);
            assert_eq!(
                discover(&safe.state, scope)
                    .await
                    .err()
                    .expect("safe mode")
                    .code,
                "SAFE_MODE"
            );
        });
    }
}
