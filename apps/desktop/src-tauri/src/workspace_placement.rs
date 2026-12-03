//! Placement-aware workspace host operations (workspace placement v1 and
//! adoption v1). A child module of `workspace_api`, so it shares the host's
//! private registry and lifecycle without widening them to the crate.

use super::{
    HarnessKind, PermissionMode, PersistedSession, SessionSnapshot, SessionStatus,
    WorkspaceAuthorization, WorkspaceError, WorkspaceEventPublisher, WorkspaceHost,
    WorkspaceLaunchRequest, WorkspaceModel, lock, message_title, now_string,
};
use crate::session_placement::{SessionPlacement, SessionTools, WorktreeBinding};
use piui_platform::{ProjectDirectory, native_file_identity};
use piui_runtime::workspace_runtime::NativeSessionCandidate;
use std::path::{Path, PathBuf};
use uuid::Uuid;

pub(crate) struct BranchSourceSettings {
    pub harness: HarnessKind,
    pub permission_mode: PermissionMode,
    pub model: Option<WorkspaceModel>,
    pub thinking_level: Option<String>,
}

pub(crate) fn worktree_removed() -> WorkspaceError {
    WorkspaceError {
        code: "WORKTREE_REMOVED",
        message: "This chat's worktree was removed. Its history stays readable; start a new chat to keep working.",
        recoverable: true,
    }
}

pub(crate) fn worktree_missing() -> WorkspaceError {
    WorkspaceError {
        code: "WORKTREE_UNAVAILABLE",
        message: "This chat's worktree folder is missing or no longer belongs to the project's repository.",
        recoverable: true,
    }
}

/// Whether two native paths name the same existing file.
fn same_file(left: &Path, right: &Path) -> bool {
    left == right
        || matches!((std::fs::canonicalize(left), std::fs::canonicalize(right)),
        (Ok(left), Ok(right)) if left == right)
        || matches!((native_file_identity(left), native_file_identity(right)),
        (Ok(left), Ok(right)) if left == right)
}

fn checked_worktree_cwd(binding: &WorktreeBinding, external: bool) -> Option<PathBuf> {
    let cwd = binding.cwd();
    (cwd.is_dir()
        && (!external || std::fs::canonicalize(&cwd).is_ok_and(|canonical| canonical == cwd)))
    .then_some(cwd)
}

fn bound_pi(
    sessions: &[PersistedSession],
    workspace_id: &str,
    native_path: &Path,
) -> Option<String> {
    sessions
        .iter()
        .find(|record| {
            record.harness == HarnessKind::Pi
                && record.workspace_id == workspace_id
                && record
                    .native_path
                    .as_deref()
                    .is_some_and(|bound| same_file(Path::new(bound), native_path))
        })
        .map(|record| record.id.clone())
}

impl WorkspaceHost {
    pub(crate) fn branch_source_settings(
        &self,
        source: &str,
    ) -> Result<BranchSourceSettings, WorkspaceError> {
        let record = self.record(source)?;
        Ok(BranchSourceSettings {
            harness: record.harness,
            permission_mode: record.permission_mode,
            model: record.model,
            thinking_level: record.thinking_level,
        })
    }

    #[cfg(test)]
    pub(crate) fn configure_branch_settings_for_test(
        &self,
        source: &str,
        permission_mode: PermissionMode,
        model: Option<WorkspaceModel>,
        thinking_level: Option<String>,
    ) -> Result<(), WorkspaceError> {
        self.update_record(source, |record| {
            record.permission_mode = permission_mode;
            record.model = model;
            record.thinking_level = thinking_level;
        })
    }

    #[cfg(test)]
    pub(crate) fn configure_branch_source_for_test(
        &self,
        source: &str,
        harness: HarnessKind,
        native_id: Option<String>,
        run_id: Option<String>,
        nano_connector: bool,
    ) -> Result<(), WorkspaceError> {
        self.update_record(source, |record| {
            record.harness = harness;
            record.native_id = native_id;
            record.native_path = None;
            record.materialized = Some(true);
            record.run_id = run_id;
            record.nano_connector = nano_connector;
        })
    }

    /// Native history stays on the same harness and model source as its parent.
    pub(crate) fn validate_native_branch(
        &self,
        source: &str,
        harness: HarnessKind,
        model: Option<&super::WorkspaceModel>,
    ) -> Result<(), WorkspaceError> {
        let record = self.record(source)?;
        let binding = super::resume_binding(&record)?;
        if record.harness != harness
            || !harness.supports_native_branch()
            || record.run_id.is_some()
            || binding.0.is_none()
            // Pi copies a session file, so the source must name it.
            || (harness == HarnessKind::Pi && binding.1.is_none())
            || (super::supports_nano_connector(harness) && super::is_nano_model(harness, model))
                != record.nano_connector
        {
            return Err(crate::session_placement::tool_error(
                "BRANCH_UNSUPPORTED",
                "This chat cannot be branched natively.",
            ));
        }
        Ok(())
    }

    #[cfg(test)]
    pub(crate) fn configure_native_path_for_test(
        &self,
        source: &str,
        path: &std::path::Path,
    ) -> Result<(), WorkspaceError> {
        self.update_record(source, |record| {
            record.native_path = Some(path.to_string_lossy().into_owned());
        })
    }

    /// Only a newly generated branch id reaches this cleanup. Native history
    /// is never removed; an empty PiUI runtime folder can be discarded.
    pub(crate) fn discard_failed_branch(&self, session_id: &str) -> Result<(), WorkspaceError> {
        Uuid::parse_str(session_id).map_err(|_| WorkspaceError::invalid())?;
        lock(&self.inner.registry)?
            .transact(|sessions| {
                sessions.retain(|record| record.id != session_id);
                Ok(())
            })
            .map_err(|_| WorkspaceError::io())?;
        self.inner.tools.discard(session_id);
        let _ = std::fs::remove_dir(self.inner.native_root.join(session_id));
        Ok(())
    }

    pub(crate) fn tools(&self) -> &SessionTools {
        &self.inner.tools
    }

    /// The folder a start uses: a worktree chat runs in its worktree, every
    /// other chat in its project folder.
    pub(super) fn launch_cwd(
        &self,
        session_id: &str,
        directory: &ProjectDirectory,
    ) -> Result<PathBuf, WorkspaceError> {
        let project = directory.canonical_path().to_path_buf();
        let Some(placement) = self.inner.tools.placement(session_id)? else {
            return Ok(project);
        };
        match &placement.worktree {
            Some(binding) if binding.removed() => Err(worktree_removed()),
            Some(binding) => checked_worktree_cwd(binding, placement.external_worktree)
                .ok_or_else(worktree_missing),
            None => Ok(project),
        }
    }

    /// The folder a chat's agent really works in, for chat files (ADR-074):
    /// its own worktree, else the project folder. `None` when its worktree was
    /// removed or is gone, so nothing is then served from "the working folder".
    pub(crate) fn session_cwd(&self, session_id: &str, project: &Path) -> Option<PathBuf> {
        match self.inner.tools.placement(session_id) {
            Ok(Some(SessionPlacement {
                worktree: Some(binding),
                external_worktree,
                ..
            })) if !binding.removed() => checked_worktree_cwd(&binding, external_worktree),
            Ok(Some(SessionPlacement {
                worktree: Some(_), ..
            })) => None,
            Ok(_) => Some(project.to_path_buf()),
            Err(_) => None,
        }
    }

    /// Adopted terminal sessions keep their own name: PiUI never passes a
    /// title that Pi would write into the session file.
    pub(super) fn adopted(&self, session_id: &str) -> bool {
        matches!(self.inner.tools.placement(session_id), Ok(Some(placement)) if placement.adopted)
    }

    /// The folder a chat's native history belongs to: its worktree (kept as
    /// an empty folder after removal) or the project folder.
    pub(crate) fn history_directory(
        &self,
        session_id: &str,
        project: ProjectDirectory,
    ) -> Result<ProjectDirectory, WorkspaceError> {
        match self.inner.tools.placement(session_id)? {
            Some(SessionPlacement {
                worktree: Some(binding),
                external_worktree,
                ..
            }) => {
                let cwd = checked_worktree_cwd(&binding, external_worktree)
                    .ok_or_else(worktree_missing)?;
                ProjectDirectory::resolve(&cwd).map_err(|_| worktree_missing())
            }
            _ => Ok(project),
        }
    }

    /// Before a worktree chat starts, git confirms that the worktree still
    /// belongs to the project's repository. Trust is the project's trust.
    pub(super) async fn verify_worktree_before_open(
        &self,
        session_id: &str,
        authorize: WorkspaceAuthorization<'_>,
    ) -> Result<(), WorkspaceError> {
        let Some(placement) = self.inner.tools.placement(session_id)? else {
            return Ok(());
        };
        let Some(binding) = placement.worktree else {
            return Ok(());
        };
        if binding.removed() {
            return Err(worktree_removed());
        }
        let project = authorize(&placement.workspace_id)?;
        if placement.external_worktree {
            return crate::placement_api::verify_external_worktree(
                &self.inner.tools,
                &binding,
                &project,
            )
            .await;
        }
        crate::placement_api::verify_worktree(&self.inner.tools, &binding, &project).await
    }

    /// Creates a chat whose placement is recorded before its runtime starts,
    /// so the start already runs in the right folder. A failed start leaves
    /// neither a catalog row nor a placement.
    pub(crate) async fn create_placed_session(
        &self,
        gate: &tokio::sync::Mutex<()>,
        authorize: WorkspaceAuthorization<'_>,
        mut request: WorkspaceLaunchRequest,
        placement: SessionPlacement,
        publisher: WorkspaceEventPublisher,
    ) -> Result<SessionSnapshot, WorkspaceError> {
        let session_id = placement.session_id.clone();
        request.session_id = Some(session_id.clone());
        self.inner.tools.save(&placement)?;
        let result = self
            .create_session(gate, authorize, request, publisher)
            .await;
        if result.is_err() && self.record(&session_id).is_err() {
            self.inner.tools.discard(&session_id);
        }
        result
    }

    /// The Pi chat of `workspace_id` already bound to `native_path`, if any.
    pub(crate) fn bound_pi_session(
        &self,
        workspace_id: &str,
        native_path: &Path,
    ) -> Result<Option<String>, WorkspaceError> {
        Ok(bound_pi(
            lock(&self.inner.registry)?.sessions(),
            workspace_id,
            native_path,
        ))
    }

    /// Registers a Pi session file (already admitted by the caller) as a
    /// closed workspace chat, or returns the chat already bound to it. The
    /// session file is never written here.
    pub(crate) fn register_adopted_pi_session(
        &self,
        workspace_id: &str,
        native_id: String,
        native_path: &Path,
        title: String,
    ) -> Result<(String, bool), WorkspaceError> {
        let path = native_path
            .to_str()
            .ok_or_else(WorkspaceError::invalid)?
            .to_owned();
        let existing =
            |sessions: &[PersistedSession]| bound_pi(sessions, workspace_id, native_path);
        if let Some(id) = existing(lock(&self.inner.registry)?.sessions()) {
            return Ok((id, false));
        }
        let id = Uuid::new_v4().to_string();
        let mut placement = SessionPlacement::new(&id, workspace_id);
        placement.adopted = true;
        self.inner.tools.save(&placement)?;
        let record = PersistedSession {
            composer: Default::default(),
            usage: Vec::new(),
            id: id.clone(),
            workspace_id: workspace_id.to_owned(),
            harness: HarnessKind::Pi,
            title,
            updated_at: now_string(),
            model: None,
            nano_connector: false,
            thinking_level: None,
            permission_mode: PermissionMode::Native,
            profile_id: None,
            run_id: None,
            member_id: None,
            native_id: Some(native_id),
            native_path: Some(path),
            revision: 0,
            materialized: Some(true),
        };
        let inserted = lock(&self.inner.registry)?
            .transact(|sessions| {
                if let Some(bound) = existing(sessions) {
                    return Ok(Some(bound));
                }
                sessions.push(record);
                Ok(None)
            })
            .map_err(|_| WorkspaceError::io());
        match inserted {
            Ok(None) => Ok((id, true)),
            Ok(Some(bound)) => {
                self.inner.tools.discard(&id);
                Ok((bound, false))
            }
            Err(error) => {
                self.inner.tools.discard(&id);
                Err(error)
            }
        }
    }

    /// Registers an existing native session once, without writing to its store.
    pub(crate) fn register_existing_native_session(
        &self,
        workspace_id: &str,
        harness: HarnessKind,
        candidate: NativeSessionCandidate,
        worktree: Option<WorktreeBinding>,
        external_worktree: bool,
    ) -> Result<(String, bool), WorkspaceError> {
        let path = candidate
            .native_path
            .as_deref()
            .map(|path| {
                path.to_str()
                    .ok_or_else(WorkspaceError::invalid)
                    .map(str::to_owned)
            })
            .transpose()?;
        let mut registry = lock(&self.inner.registry)?;
        let mut bound = None;
        for existing in registry.sessions() {
            if existing.harness != harness
                || existing.native_id.as_deref() != Some(candidate.native_id.as_str())
            {
                continue;
            }
            if let Some(path) = candidate.native_path.as_deref() {
                if let Some(existing_path) = existing.native_path.as_deref() {
                    if !same_file(Path::new(existing_path), path) {
                        continue;
                    }
                } else if harness
                    .acp_agent()
                    .is_some_and(|agent| agent.as_str() == "antigravity")
                    && crate::session_open_api::antigravity_binding(&candidate.native_id, path)
                        == Some(crate::session_open_api::AntigravityStore::Desktop)
                {
                    // Older Antigravity bindings without a file used the built-in CLI store.
                    continue;
                }
            }
            let existing_placement = self.inner.tools.placement(&existing.id)?;
            if existing.nano_connector
                || existing.workspace_id != workspace_id
                || existing.profile_id.is_some()
                || existing.run_id.is_some()
                || existing_placement.as_ref().is_some_and(|placement| {
                    placement
                        .worktree
                        .as_ref()
                        .is_some_and(WorktreeBinding::removed)
                })
                || existing_placement
                    .as_ref()
                    .and_then(SessionPlacement::active_worktree)
                    .map(WorktreeBinding::cwd)
                    != worktree.as_ref().map(WorktreeBinding::cwd)
            {
                return Err(WorkspaceError::conflict());
            }
            self.require_execution_owner(existing)?;
            if bound.replace(existing).is_some() {
                return Err(WorkspaceError::conflict());
            }
        }
        if let Some(existing) = bound {
            if candidate.busy
                && self.pending_start(&existing.id).is_none()
                && self.live_runtime(&existing.id)?.is_none()
            {
                return Err(crate::session_open_api::source_busy());
            }
            return Ok((existing.id.clone(), false));
        }
        if candidate.busy {
            return Err(crate::session_open_api::source_busy());
        }
        let id = Uuid::new_v4().to_string();
        let mut placement = SessionPlacement::new(&id, workspace_id);
        placement.adopted = true;
        placement.worktree = worktree;
        placement.external_worktree = external_worktree;
        self.inner.tools.save(&placement)?;
        let title = candidate
            .title
            .as_deref()
            .and_then(message_title)
            .unwrap_or_else(|| self.generated_title(harness));
        let record = PersistedSession {
            composer: Default::default(),
            usage: Vec::new(),
            id: id.clone(),
            workspace_id: workspace_id.to_owned(),
            harness,
            title,
            updated_at: candidate.updated_at.unwrap_or_else(now_string),
            model: None,
            nano_connector: false,
            thinking_level: None,
            permission_mode: PermissionMode::Native,
            profile_id: None,
            run_id: None,
            member_id: None,
            native_id: Some(candidate.native_id),
            native_path: path,
            revision: 0,
            materialized: Some(true),
        };
        if registry
            .transact(|sessions| {
                sessions.push(record);
                Ok(())
            })
            .is_err()
        {
            self.inner.tools.discard(&id);
            return Err(WorkspaceError::io());
        }
        Ok((id, true))
    }

    /// The project a chat belongs to.
    pub(crate) fn session_workspace_id(&self, session_id: &str) -> Result<String, WorkspaceError> {
        Ok(self.record(session_id)?.workspace_id)
    }

    /// Whether a chat was started by an orchestration run.
    pub(crate) fn session_is_run(&self, session_id: &str) -> Result<bool, WorkspaceError> {
        Ok(self.record(session_id)?.run_id.is_some())
    }

    /// Whether a chat exists in the registry.
    pub(crate) fn session_exists(&self, session_id: &str) -> bool {
        self.record(session_id).is_ok()
    }

    /// The live status of a chat; `Starting` while a start is reserved.
    pub(crate) fn live_status(&self, session_id: &str) -> Result<SessionStatus, WorkspaceError> {
        if self.pending_start(session_id).is_some() {
            return Ok(SessionStatus::Starting);
        }
        match self.live_runtime(session_id)? {
            Some((_, state)) => Ok(*lock(&state.status)?),
            None => Ok(SessionStatus::Closed),
        }
    }

    /// Stops an idle or failed chat's runtime; a working chat is a conflict.
    pub(crate) async fn stop_idle_session(&self, session_id: &str) -> Result<(), WorkspaceError> {
        match self.live_status(session_id)? {
            SessionStatus::Closed => Ok(()),
            SessionStatus::Idle | SessionStatus::Failed => self.close_session(session_id).await,
            SessionStatus::Starting | SessionStatus::Running | SessionStatus::Stopping => {
                Err(WorkspaceError::conflict())
            }
        }
    }

    /// Chats (still in the registry) that run in the worktree at `root`.
    pub(crate) fn sessions_in_worktree(&self, root: &Path) -> Result<Vec<String>, WorkspaceError> {
        let placements = self.inner.tools.placements()?;
        Ok(placements
            .into_iter()
            .filter(|placement| {
                placement
                    .active_worktree()
                    .is_some_and(|binding| binding.root == root)
            })
            .map(|placement| placement.session_id)
            .filter(|session_id| self.record(session_id).is_ok())
            .collect())
    }

    /// Marks every placement bound to the worktree at `root` removed, or
    /// back as present when git could not remove it.
    pub(crate) fn mark_worktree_removed(
        &self,
        root: &Path,
        removed: bool,
    ) -> Result<(), WorkspaceError> {
        let removed_at = now_string();
        for mut placement in self.inner.tools.placements()? {
            let Some(binding) = placement.worktree.as_mut() else {
                continue;
            };
            if binding.root == root && binding.removed_at.is_some() != removed {
                binding.removed_at = removed.then(|| removed_at.clone());
                self.inner.tools.save(&placement)?;
            }
        }
        Ok(())
    }

    /// Drops a chat from the registry the way deleting it does (tests).
    #[cfg(test)]
    pub(crate) fn forget_session_for_test(&self, session_id: &str) -> Result<(), WorkspaceError> {
        lock(&self.inner.registry)?
            .transact(|sessions| {
                sessions.retain(|record| record.id != session_id);
                Ok(())
            })
            .map_err(|_| WorkspaceError::io())
    }

    /// The current binding of a chat's worktree, if any.
    pub(crate) fn worktree_binding(
        &self,
        session_id: &str,
    ) -> Result<Option<WorktreeBinding>, WorkspaceError> {
        Ok(self
            .inner
            .tools
            .placement(session_id)?
            .and_then(|placement| placement.worktree))
    }
}

#[cfg(test)]
mod native_bind_tests {
    use super::*;
    use crate::session_tools_test_support::Fixture;
    use piui_runtime::workspace_runtime::NativeSessionSource;

    #[test]
    fn matching_plain_binding_does_not_hide_a_competing_connector() {
        let fixture = Fixture::new("native-binding-conflict", false);
        let workspace = &fixture.state.workspace;
        let path = fixture.root.join("original.jsonl");
        std::fs::write(&path, b"native test history").expect("source");
        let candidate = NativeSessionCandidate {
            native_id: Uuid::new_v4().to_string(),
            cwd: fixture.root.clone(),
            native_path: Some(path),
            source: NativeSessionSource::Cli,
            title: None,
            updated_at: None,
            identity: None,
            busy: false,
        };
        let (session_id, _) = workspace
            .register_existing_native_session(
                "project",
                HarnessKind::Codex,
                candidate.clone(),
                None,
                false,
            )
            .expect("original binding");
        let mut competing = workspace.record(&session_id).expect("durable binding");
        competing.id = Uuid::new_v4().to_string();
        competing.nano_connector = true;
        lock(&workspace.inner.registry)
            .expect("registry")
            .transact(|sessions| {
                sessions.push(competing);
                Ok(())
            })
            .expect("pre-existing connector points at the same file");
        assert_eq!(
            workspace
                .register_existing_native_session(
                    "project",
                    HarnessKind::Codex,
                    candidate,
                    None,
                    false,
                )
                .expect_err("competing connector is a conflict")
                .code,
            "CONFLICT"
        );
    }
}
