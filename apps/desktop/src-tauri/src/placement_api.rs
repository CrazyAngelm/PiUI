//! Workspace placement v1 (`workspace_placement_v1`): chats that run in a
//! PiUI-managed git worktree of their project, chats that continue another
//! chat, and where each chat came from.
//!
//! A worktree is created with `git worktree add -b <new branch>` from the
//! project's current commit into `<app data>/worktrees/<project>/<folder>`,
//! only after the person confirmed the exact branch, folder and commit (a
//! change in between is refused as `STALE`). Its chats inherit the project's
//! trust once git confirms the worktree shares the project's common git
//! directory. Removing a worktree refuses uncommitted changes unless the
//! person confirmed losing exactly those changes; the branch is never
//! deleted. Nothing is copied from the project folder.
//!
//! `worktrees` lists every PiUI-managed worktree that was not removed, with
//! the chats still bound to it; a worktree whose chats were all deleted is
//! an orphan that `removeOrphanWorktree` removes under the same dirty check
//! (it lists the changes that would be lost).

use crate::api::verified_project_directory;
use crate::session_links::model::{BranchMode, BranchOrigin};
use crate::session_placement::{
    SessionPlacement, SessionTools, WorktreeBinding, display_path, folder_slug, git_error,
    project_folder, safe_mode_error, stale_error, tool_error,
};
use crate::state::HostState;
use crate::workspace_api::placement::{worktree_missing, worktree_removed};
use crate::workspace_api::{
    HarnessKind, PermissionMode, SessionSnapshot, WorkspaceError, WorkspaceEventPublisher,
    WorkspaceLaunchRequest, WorkspaceModel, event_publisher,
};
use piui_platform::ProjectDirectory;
use piui_runtime::git::{self, GitRunner, StatusReport};
use serde::{Deserialize, Serialize};
use std::path::PathBuf;
use tauri::{AppHandle, State};
use uuid::Uuid;

pub const WORKSPACE_PLACEMENT_PROTOCOL: u8 = 1;
/// A folder name PiUI tries before giving up (`name`, `name-2`, …).
const FOLDER_ATTEMPTS: usize = 50;

#[derive(Debug, Deserialize)]
#[serde(
    tag = "type",
    rename_all = "camelCase",
    rename_all_fields = "camelCase",
    deny_unknown_fields
)]
pub enum WorktreeRequestV1 {
    /// A new worktree on a new branch, exactly as previewed.
    New {
        branch: String,
        folder: String,
        expected_base: String,
    },
    /// The worktree another chat of the same project runs in.
    Shared { session_id: String },
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct RawChatBranchV1 {
    mode: String,
    #[serde(default, deserialize_with = "branch_field")]
    at: Option<String>,
    #[serde(default, deserialize_with = "branch_field")]
    block_id: Option<String>,
}

fn branch_field<'de, D: serde::Deserializer<'de>, T: Deserialize<'de>>(
    deserializer: D,
) -> Result<Option<T>, D::Error> {
    T::deserialize(deserializer).map(Some)
}

#[derive(Clone, Debug, Deserialize, PartialEq, Eq)]
#[serde(try_from = "RawChatBranchV1")]
pub enum ChatBranchV1 {
    Native { before_block_id: Option<String> },
    Linked,
}

impl TryFrom<RawChatBranchV1> for ChatBranchV1 {
    type Error = &'static str;

    fn try_from(value: RawChatBranchV1) -> Result<Self, Self::Error> {
        match (value.mode.as_str(), value.at.as_deref(), value.block_id) {
            ("native", Some("end"), None) => Ok(Self::Native {
                before_block_id: None,
            }),
            ("native", Some("before"), Some(block_id)) => Ok(Self::Native {
                before_block_id: Some(block_id),
            }),
            ("linked", None, None) => Ok(Self::Linked),
            _ => Err("Check the branch mode and cut."),
        }
    }
}

// A decoded command lives for one request; boxing its largest variant would
// only complicate the serde grammar.
#[allow(clippy::large_enum_variant)]
#[derive(Debug, Deserialize)]
#[serde(
    tag = "type",
    rename_all = "camelCase",
    rename_all_fields = "camelCase",
    deny_unknown_fields
)]
pub enum PlacementCommandV1 {
    List {},
    PreviewWorktree {
        workspace_id: String,
        #[serde(default)]
        branch: Option<String>,
    },
    CreateChat {
        workspace_id: String,
        harness: HarnessKind,
        permission_mode: PermissionMode,
        #[serde(default)]
        title: Option<String>,
        #[serde(default)]
        model: Option<WorkspaceModel>,
        #[serde(default)]
        worktree: Option<WorktreeRequestV1>,
        #[serde(default)]
        continued_from: Option<String>,
        #[serde(default)]
        branch: Option<ChatBranchV1>,
    },
    RemoveWorktree {
        session_id: String,
        discard_changes: bool,
        #[serde(default)]
        expected_changes: Option<String>,
    },
    /// Every PiUI-managed worktree that was not removed (additive in v1).
    Worktrees {},
    /// Removes a worktree no chat uses any more (additive in v1).
    RemoveOrphanWorktree {
        worktree_id: String,
        discard_changes: bool,
        #[serde(default)]
        expected_changes: Option<String>,
    },
}

#[derive(Clone, Copy, Debug, Serialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum WorktreeState {
    Ready,
    Missing,
    Removed,
}

#[derive(Clone, Debug, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct ChatWorktreeV1 {
    pub branch: String,
    pub path: String,
    pub state: WorktreeState,
    pub base: String,
}

#[derive(Clone, Debug, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct ChatPlacementV1 {
    pub session_id: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub worktree: Option<ChatWorktreeV1>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub continued_from: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(crate) branch: Option<BranchMode>,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub adopted: bool,
}

/// A PiUI-managed worktree and the chats (still in PiUI) that run in it.
#[derive(Clone, Debug, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct ManagedWorktreeV1 {
    /// Opaque id of the worktree (a hash of its folder).
    pub id: String,
    pub workspace_id: String,
    pub branch: String,
    pub path: String,
    /// `ready` or `missing` (removed worktrees are not listed).
    pub state: WorktreeState,
    pub base: String,
    /// Chats that run in it; empty for an orphan.
    pub sessions: Vec<String>,
}

/// One uncommitted change that removing a worktree would lose.
#[derive(Clone, Debug, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct WorktreeChangeV1 {
    pub path: String,
    pub area: WorktreeChangeArea,
}

#[derive(Clone, Copy, Debug, Serialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum WorktreeChangeArea {
    Staged,
    Unstaged,
    Untracked,
    Conflict,
}

#[derive(Clone, Debug, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct WorktreeBaseV1 {
    pub commit: String,
    pub short: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub branch: Option<String>,
}

#[derive(Clone, Debug, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct WorktreePreviewV1 {
    pub workspace_id: String,
    pub branch: String,
    pub folder: String,
    pub path: String,
    pub base: WorktreeBaseV1,
    pub project_changes: bool,
}

#[derive(Debug, Serialize)]
#[serde(
    tag = "type",
    rename_all = "camelCase",
    rename_all_fields = "camelCase"
)]
pub enum PlacementResultV1 {
    Placements {
        protocol: u8,
        placements: Vec<ChatPlacementV1>,
    },
    Preview {
        protocol: u8,
        preview: WorktreePreviewV1,
    },
    Created {
        protocol: u8,
        snapshot: Box<SessionSnapshot>,
        placement: ChatPlacementV1,
    },
    Removed {
        protocol: u8,
        session_id: String,
        placement: ChatPlacementV1,
    },
    /// Not removed: the worktree has uncommitted changes or untracked files.
    Dirty {
        protocol: u8,
        session_id: String,
        changes: usize,
        fingerprint: String,
    },
    Worktrees {
        protocol: u8,
        worktrees: Vec<ManagedWorktreeV1>,
    },
    /// An orphan worktree was not removed: these changes would be lost.
    WorktreeDirty {
        protocol: u8,
        worktree_id: String,
        changes: usize,
        fingerprint: String,
        files: Vec<WorktreeChangeV1>,
        truncated: bool,
    },
    WorktreeRemoved {
        protocol: u8,
        worktree_id: String,
    },
}

fn short(commit: &str) -> String {
    commit.chars().take(12).collect()
}

/// The UI view of a stored placement.
pub(crate) fn placement_view(placement: &SessionPlacement) -> ChatPlacementV1 {
    ChatPlacementV1 {
        session_id: placement.session_id.clone(),
        worktree: placement.worktree.as_ref().map(|binding| ChatWorktreeV1 {
            branch: binding.branch.clone(),
            path: display_path(&binding.root),
            state: if binding.removed() {
                WorktreeState::Removed
            } else if binding.cwd().is_dir() {
                WorktreeState::Ready
            } else {
                WorktreeState::Missing
            },
            base: short(&binding.base_commit),
        }),
        continued_from: placement.continued_from.clone(),
        branch: None,
        adopted: placement.adopted,
    }
}

fn placement_wire_view(host: &HostState, placement: &SessionPlacement) -> ChatPlacementV1 {
    let mut view = placement_view(placement);
    view.branch = host
        .workspace
        .session_links_hooks()
        .and_then(|hooks| hooks.branch_origin(&placement.session_id))
        .map(|origin| origin.mode);
    view
}

/// Git confirms that `binding` is a PiUI-managed worktree of the project's
/// repository: same common git directory, recorded top folder.
pub(crate) async fn verify_worktree(
    tools: &SessionTools,
    binding: &WorktreeBinding,
    project: &ProjectDirectory,
) -> Result<(), WorkspaceError> {
    let managed = std::fs::canonicalize(tools.worktree_root()).map_err(|_| worktree_missing())?;
    let root = std::fs::canonicalize(&binding.root).map_err(|_| worktree_missing())?;
    if !root.starts_with(&managed) || root != binding.root {
        return Err(worktree_missing());
    }
    let git = tools.git()?;
    let inside = git::locate(&git, &binding.cwd())
        .await
        .map_err(|_| worktree_missing())?;
    let project_location = git::locate(&git, project.canonical_path())
        .await
        .map_err(|_| worktree_missing())?;
    if inside.top != root
        || inside.common_dir != binding.common_dir
        || project_location.common_dir != binding.common_dir
    {
        return Err(worktree_missing());
    }
    Ok(())
}

/// Vendor worktrees may be outside app data. Git must still register the exact
/// root and the working folder must occupy the same project prefix.
pub(crate) async fn verify_external_worktree(
    tools: &SessionTools,
    binding: &WorktreeBinding,
    project: &ProjectDirectory,
) -> Result<(), WorkspaceError> {
    let git = tools.git()?;
    let inside = git::locate(&git, &binding.cwd())
        .await
        .map_err(|_| worktree_missing())?;
    let owner = git::locate(&git, project.canonical_path())
        .await
        .map_err(|_| worktree_missing())?;
    if inside.top != binding.root
        || inside.common_dir != binding.common_dir
        || owner.common_dir != binding.common_dir
        || owner.prefix != binding.prefix
        || inside.prefix != binding.prefix
        || !git::registered_worktrees(&git, project.canonical_path())
            .await
            .map_err(|_| worktree_missing())?
            .iter()
            .any(|worktree| worktree.root == binding.root)
    {
        return Err(worktree_missing());
    }
    Ok(())
}

/// Most changes an orphan's removal dialog lists by name.
const MAX_LISTED_CHANGES: usize = 200;

/// The opaque id of a worktree folder.
pub(crate) fn managed_worktree_id(binding: &WorktreeBinding) -> String {
    git::sha256_hex(git::plain_path(&binding.root).to_string_lossy().as_bytes())[..32].to_owned()
}

/// Changes of a status report by area, the way the review lists them.
fn listed_changes(report: &StatusReport) -> Vec<WorktreeChangeV1> {
    let mut files = Vec::new();
    for entry in &report.entries {
        let mut push = |area| {
            files.push(WorktreeChangeV1 {
                path: entry.path().to_owned(),
                area,
            });
        };
        match entry {
            git::StatusEntry::Changed {
                index, worktree, ..
            } => {
                if *index != git::StatusCode::Unmodified {
                    push(WorktreeChangeArea::Staged);
                }
                if *worktree != git::StatusCode::Unmodified {
                    push(WorktreeChangeArea::Unstaged);
                }
            }
            git::StatusEntry::Unmerged { .. } => push(WorktreeChangeArea::Conflict),
            git::StatusEntry::Untracked { .. } => push(WorktreeChangeArea::Untracked),
        }
    }
    files
}

/// A stable fingerprint of what removing a worktree would lose.
fn changes_fingerprint(report: &StatusReport) -> String {
    let mut listing: Vec<String> = report
        .entries
        .iter()
        .map(|entry| format!("{entry:?}"))
        .collect();
    listing.sort();
    git::sha256_hex(listing.join("\n").as_bytes())
}

fn workspace_name(host: &HostState, workspace_id: &str) -> Result<String, WorkspaceError> {
    let index = host
        .index
        .lock()
        .map_err(|_| tool_error("IO_ERROR", "Nano Desktop could not read its project list."))?;
    index
        .list_projects()
        .map_err(|_| tool_error("IO_ERROR", "Nano Desktop could not read its project list."))?
        .into_iter()
        .find(|project| project.id == workspace_id)
        .map(|project| project.name)
        .ok_or_else(|| tool_error("NOT_FOUND", "This project is no longer in Nano Desktop."))
}

/// A trusted project folder that can hold worktrees (not personal chats).
fn project_for_worktrees(
    host: &HostState,
    workspace_id: &str,
) -> Result<ProjectDirectory, WorkspaceError> {
    if workspace_id.trim().is_empty() || workspace_id.chars().any(char::is_control) {
        return Err(tool_error(
            "INVALID_ARGUMENT",
            "Check the required fields and try again.",
        ));
    }
    if host.is_personal_workspace(workspace_id) {
        return Err(tool_error(
            "NOT_SUPPORTED",
            "Worktrees are for project folders. Personal chats have no repository.",
        ));
    }
    Ok(verified_project_directory(host, workspace_id, true)?)
}

fn suggested_branch() -> String {
    let id = Uuid::new_v4().simple().to_string();
    format!("piui/chat-{}", &id[..6])
}

fn valid_folder(folder: &str) -> bool {
    !folder.is_empty()
        && folder.len() <= 64
        && folder
            .bytes()
            .all(|byte| byte.is_ascii_lowercase() || byte.is_ascii_digit() || byte == b'-')
        && !folder.starts_with('-')
        && !folder.ends_with('-')
}

struct Planned {
    git: GitRunner,
    top: PathBuf,
    prefix: String,
    common_dir: PathBuf,
    head: String,
    branch: String,
    folder: String,
    path: PathBuf,
    current_branch: Option<String>,
    project_changes: bool,
}

/// Everything a worktree needs, checked without changing anything.
async fn plan_worktree(
    host: &HostState,
    workspace_id: &str,
    branch: Option<String>,
    folder: Option<String>,
) -> Result<Planned, WorkspaceError> {
    let project = project_for_worktrees(host, workspace_id)?;
    let tools = host.workspace.tools();
    let git = tools.git()?;
    let location = git::locate(&git, project.canonical_path())
        .await
        .map_err(git_error)?;
    let head = git::head_commit(&git, &location.top)
        .await
        .map_err(git_error)?;
    let branch = branch.unwrap_or_else(suggested_branch);
    if git::check_branch_name(&git, &location.top, &branch)
        .await
        .is_err()
    {
        return Err(tool_error(
            "INVALID_BRANCH",
            "Choose a branch name with letters, digits, '.', '_', '-' and '/'.",
        ));
    }
    if git::branch_exists(&git, &location.top, &branch)
        .await
        .map_err(git_error)?
    {
        return Err(tool_error(
            "BRANCH_EXISTS",
            "A branch with this name already exists. Choose another name.",
        ));
    }
    let parent = tools.worktree_root().join(project_folder(
        &workspace_name(host, workspace_id)?,
        workspace_id,
    ));
    let folder = match folder {
        Some(folder) => {
            if !valid_folder(&folder) || parent.join(&folder).exists() {
                return Err(stale_error());
            }
            folder
        }
        None => {
            let base = folder_slug(&branch);
            (0..FOLDER_ATTEMPTS)
                .map(|attempt| {
                    if attempt == 0 {
                        base.clone()
                    } else {
                        format!("{base}-{}", attempt + 1)
                    }
                })
                .find(|candidate| !parent.join(candidate).exists())
                .ok_or_else(|| {
                    tool_error(
                        "GIT_FAILED",
                        "Nano Desktop could not choose a free worktree folder.",
                    )
                })?
        }
    };
    let report = git::status(&git, &location.top, &location.prefix)
        .await
        .map_err(git_error)?;
    Ok(Planned {
        path: parent.join(&folder),
        git,
        top: location.top,
        prefix: location.prefix,
        common_dir: location.common_dir,
        head,
        branch,
        folder,
        current_branch: report.branch,
        project_changes: !report.entries.is_empty(),
    })
}

async fn preview(
    host: &HostState,
    workspace_id: String,
    branch: Option<String>,
) -> Result<PlacementResultV1, WorkspaceError> {
    if host.safe_mode {
        return Err(safe_mode_error());
    }
    let planned = plan_worktree(host, &workspace_id, branch, None).await?;
    Ok(PlacementResultV1::Preview {
        protocol: WORKSPACE_PLACEMENT_PROTOCOL,
        preview: WorktreePreviewV1 {
            workspace_id,
            path: display_path(&planned.path),
            branch: planned.branch,
            folder: planned.folder,
            base: WorktreeBaseV1 {
                short: short(&planned.head),
                commit: planned.head,
                branch: planned.current_branch,
            },
            project_changes: planned.project_changes,
        },
    })
}

/// Creates the worktree exactly as previewed and verifies it.
async fn create_worktree(
    host: &HostState,
    workspace_id: &str,
    branch: String,
    folder: String,
    expected_base: &str,
) -> Result<(WorktreeBinding, GitRunner, PathBuf), WorkspaceError> {
    let planned = plan_worktree(host, workspace_id, Some(branch), Some(folder)).await?;
    if planned.head != expected_base {
        return Err(stale_error());
    }
    if let Some(parent) = planned.path.parent() {
        std::fs::create_dir_all(parent).map_err(|_| {
            tool_error(
                "IO_ERROR",
                "Nano Desktop could not create the worktree folder.",
            )
        })?;
    }
    git::worktree_add(
        &planned.git,
        &planned.top,
        &planned.path,
        &planned.branch,
        &planned.head,
    )
    .await
    .map_err(git_error)?;
    let verified = async {
        let root = std::fs::canonicalize(&planned.path).map_err(|_| worktree_missing())?;
        let inside = git::locate(&planned.git, &root)
            .await
            .map_err(|_| worktree_missing())?;
        if inside.top != root || inside.common_dir != planned.common_dir {
            return Err(worktree_missing());
        }
        let binding = WorktreeBinding {
            root,
            prefix: planned.prefix.clone(),
            branch: planned.branch.clone(),
            common_dir: planned.common_dir.clone(),
            base_commit: planned.head.clone(),
            created_at: now_millis(),
            removed_at: None,
        };
        if !binding.cwd().is_dir() {
            return Err(worktree_missing());
        }
        Ok(binding)
    }
    .await;
    match verified {
        Ok(binding) => Ok((binding, planned.git, planned.top)),
        Err(error) => {
            // A fresh, unchanged worktree; git itself refuses if it is not.
            let _ = git::worktree_remove(&planned.git, &planned.top, &planned.path, false).await;
            Err(error)
        }
    }
}

fn now_millis() -> String {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|duration| duration.as_millis().to_string())
        .unwrap_or_else(|_| "0".into())
}

#[allow(clippy::too_many_arguments)]
async fn create_chat(
    host: &HostState,
    publisher: WorkspaceEventPublisher,
    workspace_id: String,
    harness: HarnessKind,
    mut permission_mode: PermissionMode,
    title: Option<String>,
    mut model: Option<WorkspaceModel>,
    worktree: Option<WorktreeRequestV1>,
    continued_from: Option<String>,
    branch: Option<ChatBranchV1>,
) -> Result<PlacementResultV1, WorkspaceError> {
    if host.safe_mode {
        return Err(safe_mode_error());
    }
    if worktree.is_none() && continued_from.is_none() {
        return Err(tool_error(
            "INVALID_ARGUMENT",
            "Check the required fields and try again.",
        ));
    }
    if branch.is_some() && continued_from.is_none() {
        return Err(WorkspaceError::invalid());
    }
    if let Some(ChatBranchV1::Native { before_block_id }) = &branch
        && (worktree.is_some()
            || before_block_id.as_ref().is_some_and(|id| {
                id.is_empty() || id.chars().count() > 256 || id.chars().any(char::is_control)
            }))
    {
        return Err(WorkspaceError::invalid());
    }
    if let Some(source) = &continued_from
        && (Uuid::parse_str(source).is_err()
            || host.workspace.session_workspace_id(source)? != workspace_id)
    {
        return Err(tool_error(
            "NOT_FOUND",
            "The chat this one continues is no longer available.",
        ));
    }
    let mut thinking_level = None;
    if branch.is_some() {
        let source = continued_from
            .as_deref()
            .ok_or_else(WorkspaceError::invalid)?;
        let settings = host.workspace.branch_source_settings(source)?;
        if settings.harness == harness {
            permission_mode = settings.permission_mode;
            if matches!(branch, Some(ChatBranchV1::Native { .. })) {
                model = settings.model;
                thinking_level = settings.thinking_level;
            } else {
                model = model.or(settings.model);
            }
        }
    }
    let mut inherited_worktree = None;
    if matches!(branch, Some(ChatBranchV1::Native { .. })) {
        let source = continued_from
            .as_deref()
            .ok_or_else(WorkspaceError::invalid)?;
        host.workspace
            .validate_native_branch(source, harness, model.as_ref())?;
        inherited_worktree = host.workspace.worktree_binding(source)?;
        if let Some(binding) = &inherited_worktree {
            if binding.removed() {
                return Err(worktree_removed());
            }
            let project = project_for_worktrees(host, &workspace_id)?;
            verify_worktree(host.workspace.tools(), binding, &project).await?;
        }
    }
    let session_id = Uuid::new_v4().to_string();
    let mut placement = SessionPlacement::new(&session_id, &workspace_id);
    placement.continued_from = continued_from.clone();
    placement.worktree = inherited_worktree;
    let hooks = host.workspace.session_links_hooks();
    if let Some(branch) = &branch {
        let origin = BranchOrigin {
            source_session_id: continued_from.clone().ok_or_else(WorkspaceError::invalid)?,
            mode: match branch {
                ChatBranchV1::Native { .. } => BranchMode::Native,
                ChatBranchV1::Linked => BranchMode::Linked,
            },
            before_block_id: match branch {
                ChatBranchV1::Native { before_block_id } => before_block_id.clone(),
                ChatBranchV1::Linked => None,
            },
        };
        let recorded = hooks
            .as_ref()
            .is_some_and(|hooks| hooks.record_branch(&session_id, origin));
        if matches!(branch, ChatBranchV1::Native { .. }) && !recorded {
            return Err(tool_error(
                "BRANCH_UNSUPPORTED",
                "This chat cannot be branched natively.",
            ));
        }
    }
    let mut created_worktree: Option<(GitRunner, PathBuf, PathBuf)> = None;
    let prepared: Result<(), WorkspaceError> = async {
        match worktree {
            None => {}
            Some(WorktreeRequestV1::New {
                branch,
                folder,
                expected_base,
            }) => {
                let (binding, git, top) =
                    create_worktree(host, &workspace_id, branch, folder, &expected_base).await?;
                created_worktree = Some((git, top, binding.root.clone()));
                placement.worktree = Some(binding);
            }
            Some(WorktreeRequestV1::Shared { session_id: source }) => {
                if Uuid::parse_str(&source).is_err()
                    || host.workspace.session_workspace_id(&source)? != workspace_id
                {
                    return Err(tool_error("NOT_FOUND", "That chat is no longer available."));
                }
                let binding = host.workspace.worktree_binding(&source)?.ok_or_else(|| {
                    tool_error("NOT_FOUND", "That chat does not run in a worktree.")
                })?;
                if binding.removed() {
                    return Err(worktree_removed());
                }
                let project = project_for_worktrees(host, &workspace_id)?;
                verify_worktree(host.workspace.tools(), &binding, &project).await?;
                placement.worktree = Some(binding);
            }
        };
        Ok(())
    }
    .await;
    if let Err(error) = prepared {
        if branch.is_some()
            && let Some(hooks) = &hooks
        {
            hooks.forget_branch(&session_id);
        }
        return Err(error);
    }
    let authorize =
        |id: &str| verified_project_directory(host, id, true).map_err(WorkspaceError::from);
    let request = WorkspaceLaunchRequest {
        session_id: Some(session_id.clone()),
        workspace_id: workspace_id.clone(),
        harness,
        title,
        profile_id: None,
        run_id: None,
        member_id: None,
        task_id: None,
        model,
        thinking_level,
        instructions: None,
        base_instructions: None,
        service_tier: None,
        resource_rules: None,
        permission_mode,
        network_access: false,
        allowed_tools: None,
        native_subagents: None,
        dependency_history_references: Vec::new(),
        dependency_outputs: Vec::new(),
        coordinator: None,
    };
    let view = placement_wire_view(host, &placement);
    match host
        .workspace
        .create_placed_session(
            &host.live_runtime_operation_gate,
            &authorize,
            request,
            placement,
            publisher,
        )
        .await
    {
        Ok(snapshot) => {
            if branch.is_some()
                && let (Some(hooks), Some(source)) = (&hooks, continued_from)
            {
                hooks.adopt_branch(source, session_id).await;
            }
            Ok(PlacementResultV1::Created {
                protocol: WORKSPACE_PLACEMENT_PROTOCOL,
                snapshot: Box::new(snapshot),
                placement: view,
            })
        }
        Err(error) => {
            if branch.is_some() {
                if let Some(hooks) = &hooks {
                    hooks.forget_branch(&session_id);
                }
                let _ = host.workspace.discard_failed_branch(&session_id);
            }
            // The worktree was created for this chat and is still pristine;
            // git refuses to remove it otherwise. The branch stays.
            if let Some((git, top, root)) = created_worktree {
                let _ = git::worktree_remove(&git, &top, &root, false).await;
            }
            Err(error)
        }
    }
}

async fn remove_worktree(
    host: &HostState,
    session_id: String,
    discard_changes: bool,
    expected_changes: Option<String>,
) -> Result<PlacementResultV1, WorkspaceError> {
    if host.safe_mode {
        return Err(safe_mode_error());
    }
    if Uuid::parse_str(&session_id).is_err() {
        return Err(tool_error(
            "INVALID_ARGUMENT",
            "Check the required fields and try again.",
        ));
    }
    let workspace_id = host.workspace.session_workspace_id(&session_id)?;
    if host
        .workspace
        .tools()
        .placement(&session_id)?
        .is_some_and(|placement| placement.external_worktree)
    {
        return Err(tool_error(
            "WORKTREE_UNAVAILABLE",
            "This worktree is no longer managed by Nano Desktop.",
        ));
    }
    let binding = host
        .workspace
        .worktree_binding(&session_id)?
        .ok_or_else(|| tool_error("NOT_FOUND", "This chat does not run in a worktree."))?;
    if binding.removed() {
        return Err(worktree_removed());
    }
    let project = project_for_worktrees(host, &workspace_id)?;
    let tools = host.workspace.tools();
    let git = tools.git()?;
    let project_location = git::locate(&git, project.canonical_path())
        .await
        .map_err(git_error)?;
    let present = binding.root.is_dir();
    let mut force = false;
    if present {
        verify_worktree(tools, &binding, &project).await?;
        let report = git::status(&git, &binding.root, "")
            .await
            .map_err(git_error)?;
        if !report.entries.is_empty() {
            let fingerprint = changes_fingerprint(&report);
            if !discard_changes {
                return Ok(PlacementResultV1::Dirty {
                    protocol: WORKSPACE_PLACEMENT_PROTOCOL,
                    session_id,
                    changes: report.entries.len() + report.unrepresentable,
                    fingerprint,
                });
            }
            if expected_changes.as_deref() != Some(fingerprint.as_str()) {
                return Err(stale_error());
            }
            force = true;
        }
    }
    {
        // Under the operation gate: stop the worktree's chats and mark it
        // removed, so no chat starts in it while git deletes it.
        let _gate = host.live_runtime_operation_gate.lock().await;
        for bound in host.workspace.sessions_in_worktree(&binding.root)? {
            host.workspace.stop_idle_session(&bound).await?;
        }
        host.workspace.mark_worktree_removed(&binding.root, true)?;
    }
    if present
        && let Err(error) =
            git::worktree_remove(&git, &project_location.top, &binding.root, force).await
    {
        host.workspace.mark_worktree_removed(&binding.root, false)?;
        return Err(git_error(error));
    }
    // An empty folder keeps the chats' native history readable: harness
    // histories name the folder they ran in.
    let _ = std::fs::create_dir_all(binding.cwd());
    let placement = host
        .workspace
        .tools()
        .placement(&session_id)?
        .ok_or_else(|| tool_error("NOT_FOUND", "This chat is no longer available."))?;
    Ok(PlacementResultV1::Removed {
        protocol: WORKSPACE_PLACEMENT_PROTOCOL,
        session_id,
        placement: placement_wire_view(host, &placement),
    })
}

/// Every managed worktree that was not removed, with its existing chats.
fn worktrees(host: &HostState) -> Result<PlacementResultV1, WorkspaceError> {
    let mut by_root: std::collections::BTreeMap<PathBuf, (SessionPlacement, Vec<String>)> =
        std::collections::BTreeMap::new();
    for placement in host.workspace.tools().placements()? {
        if placement.external_worktree {
            continue;
        }
        let Some(binding) = placement.active_worktree() else {
            continue;
        };
        let exists = host.workspace.session_exists(&placement.session_id);
        let session_id = placement.session_id.clone();
        let slot = by_root
            .entry(binding.root.clone())
            .or_insert_with(|| (placement.clone(), Vec::new()));
        if exists {
            slot.1.push(session_id);
        }
    }
    let mut worktrees: Vec<ManagedWorktreeV1> = by_root
        .into_values()
        .filter_map(|(placement, mut sessions)| {
            let binding = placement.worktree?;
            sessions.sort();
            Some(ManagedWorktreeV1 {
                id: managed_worktree_id(&binding),
                workspace_id: placement.workspace_id,
                path: display_path(&binding.root),
                state: if binding.cwd().is_dir() {
                    WorktreeState::Ready
                } else {
                    WorktreeState::Missing
                },
                base: short(&binding.base_commit),
                branch: binding.branch,
                sessions,
            })
        })
        .collect();
    worktrees.sort_by(|left, right| {
        (&left.workspace_id, &left.branch, &left.id).cmp(&(
            &right.workspace_id,
            &right.branch,
            &right.id,
        ))
    });
    Ok(PlacementResultV1::Worktrees {
        protocol: WORKSPACE_PLACEMENT_PROTOCOL,
        worktrees,
    })
}

/// Removes a worktree whose chats are all gone, after the same checks as
/// `remove_worktree`: managed folder of the project's repository, and an
/// explicit confirmation of exactly the changes it would lose. Its placement
/// records are marked removed; the branch stays.
async fn remove_orphan_worktree(
    host: &HostState,
    worktree_id: String,
    discard_changes: bool,
    expected_changes: Option<String>,
) -> Result<PlacementResultV1, WorkspaceError> {
    if host.safe_mode {
        return Err(safe_mode_error());
    }
    if worktree_id.len() != 32 || !worktree_id.bytes().all(|byte| byte.is_ascii_hexdigit()) {
        return Err(tool_error(
            "INVALID_ARGUMENT",
            "Check the required fields and try again.",
        ));
    }
    let tools = host.workspace.tools();
    let placements = tools.placements()?;
    let bound: Vec<&SessionPlacement> = placements
        .iter()
        .filter(|placement| {
            placement
                .active_worktree()
                .is_some_and(|binding| managed_worktree_id(binding) == worktree_id)
        })
        .collect();
    let (Some(first), Some(binding)) = (
        bound.first(),
        bound
            .first()
            .and_then(|placement| placement.active_worktree()),
    ) else {
        return Err(tool_error(
            "NOT_FOUND",
            "This worktree is no longer managed by Nano Desktop.",
        ));
    };
    let binding = binding.clone();
    if bound
        .iter()
        .any(|placement| host.workspace.session_exists(&placement.session_id))
    {
        return Err(tool_error(
            "CONFLICT",
            "A chat still works in this worktree. Remove it from that chat's details.",
        ));
    }
    let project = project_for_worktrees(host, &first.workspace_id)?;
    let git = tools.git()?;
    let present = binding.root.is_dir();
    let mut force = false;
    let mut project_top = None;
    if present {
        verify_worktree(tools, &binding, &project).await?;
        let report = git::status(&git, &binding.root, "")
            .await
            .map_err(git_error)?;
        if !report.entries.is_empty() || report.unrepresentable > 0 {
            let fingerprint = changes_fingerprint(&report);
            if !discard_changes {
                let mut files = listed_changes(&report);
                let truncated = files.len() > MAX_LISTED_CHANGES;
                files.truncate(MAX_LISTED_CHANGES);
                return Ok(PlacementResultV1::WorktreeDirty {
                    protocol: WORKSPACE_PLACEMENT_PROTOCOL,
                    worktree_id,
                    changes: report.entries.len() + report.unrepresentable,
                    fingerprint,
                    files,
                    truncated,
                });
            }
            if expected_changes.as_deref() != Some(fingerprint.as_str()) {
                return Err(stale_error());
            }
            force = true;
        }
        project_top = Some(
            git::locate(&git, project.canonical_path())
                .await
                .map_err(git_error)?
                .top,
        );
    }
    {
        // Under the operation gate, so no chat can start in it meanwhile.
        let _gate = host.live_runtime_operation_gate.lock().await;
        if !host
            .workspace
            .sessions_in_worktree(&binding.root)?
            .is_empty()
        {
            return Err(tool_error(
                "CONFLICT",
                "A chat still works in this worktree. Remove it from that chat's details.",
            ));
        }
        host.workspace.mark_worktree_removed(&binding.root, true)?;
    }
    if let Some(top) = project_top
        && let Err(error) = git::worktree_remove(&git, &top, &binding.root, force).await
    {
        host.workspace.mark_worktree_removed(&binding.root, false)?;
        return Err(git_error(error));
    }
    Ok(PlacementResultV1::WorktreeRemoved {
        protocol: WORKSPACE_PLACEMENT_PROTOCOL,
        worktree_id,
    })
}

fn list(host: &HostState) -> Result<PlacementResultV1, WorkspaceError> {
    let mut placements: Vec<ChatPlacementV1> = host
        .workspace
        .tools()
        .placements()?
        .iter()
        .filter(|placement| host.workspace.session_exists(&placement.session_id))
        .map(|placement| placement_wire_view(host, placement))
        .collect();
    placements.sort_by(|left, right| left.session_id.cmp(&right.session_id));
    Ok(PlacementResultV1::Placements {
        protocol: WORKSPACE_PLACEMENT_PROTOCOL,
        placements,
    })
}

/// Body of `workspace_placement_v1`, independent of the Tauri app handle.
pub(crate) async fn dispatch_placement(
    host: &HostState,
    command: PlacementCommandV1,
    publisher: WorkspaceEventPublisher,
) -> Result<PlacementResultV1, WorkspaceError> {
    match command {
        PlacementCommandV1::List {} => list(host),
        PlacementCommandV1::PreviewWorktree {
            workspace_id,
            branch,
        } => preview(host, workspace_id, branch).await,
        PlacementCommandV1::CreateChat {
            workspace_id,
            harness,
            permission_mode,
            title,
            model,
            worktree,
            continued_from,
            branch,
        } => {
            create_chat(
                host,
                publisher,
                workspace_id,
                harness,
                permission_mode,
                title,
                model,
                worktree,
                continued_from,
                branch,
            )
            .await
        }
        PlacementCommandV1::RemoveWorktree {
            session_id,
            discard_changes,
            expected_changes,
        } => remove_worktree(host, session_id, discard_changes, expected_changes).await,
        PlacementCommandV1::Worktrees {} => worktrees(host),
        PlacementCommandV1::RemoveOrphanWorktree {
            worktree_id,
            discard_changes,
            expected_changes,
        } => remove_orphan_worktree(host, worktree_id, discard_changes, expected_changes).await,
    }
}

#[tauri::command]
pub async fn workspace_placement_v1(
    app: AppHandle,
    state: State<'_, HostState>,
    command: PlacementCommandV1,
) -> Result<PlacementResultV1, WorkspaceError> {
    dispatch_placement(state.inner(), command, event_publisher(app)).await
}

#[cfg(test)]
#[path = "placement_api_tests.rs"]
mod tests;
