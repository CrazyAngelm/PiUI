//! Creates the source half of a Nano work transfer in private staging.
//! The caller owns the workspace admission and has a quiescent native
//! checkpoint. The manifest is written last, after all checked objects.

use std::collections::BTreeMap;
use std::ffi::OsString;
use std::fs::{self, File};
use std::io::{self, Read, Write as _};
use std::path::{Path, PathBuf};

use piui_contracts::native_work::{self, Producer};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use thiserror::Error;

use crate::git::{GitAccess, GitRequest, GitRunner, READ_TIMEOUT, STATUS_OUTPUT_LIMIT, plain_path};

#[derive(Debug, Error)]
pub enum CheckpointError {
    #[error("a work file is unavailable or changed while it was read")]
    Io(#[from] io::Error),
    #[error("the selected project has unsupported Git state")]
    Git,
    #[error("the work checkpoint contains a non-portable file or identity")]
    Invalid,
    #[error("could not encode the work checkpoint manifest")]
    Json(#[from] serde_json::Error),
    #[error("the bundled Nano Harness could not prepare this checkpoint")]
    Preparation,
}

pub struct AttachmentSource<'a> {
    pub id: &'a str,
    pub path: &'a str,
    /// A path already resolved and approved by the local attachment owner.
    pub source: &'a Path,
}

#[derive(Debug, PartialEq, Eq)]
pub struct CapturedCheckpoint {
    pub manifest_sha256: [u8; 32],
}

#[derive(Debug, PartialEq, Eq)]
pub struct PreparedCheckpoint {
    pub native_id: String,
    pub native_path: PathBuf,
    pub project_path: PathBuf,
    pub attachments: Vec<PreparedAttachment>,
    pub manifest_sha256: [u8; 32],
    /// Derived from the manifest the signed handover commits to (version 1 is
    /// read-only). It never comes from the receiving form.
    pub permission_mode: PermissionMode,
    /// The active Fusion pair of a version 3 manifest; `None` for version 1
    /// and 2. Preparing never launches either session.
    pub fusion: Option<PreparedFusion>,
    /// Present only for an ordinary native provider checkpoint.
    pub native: Option<Producer>,
}

/// The pair payload restored beside the lead session, bound by the signed
/// manifest. Both native histories live in separate private directories.
#[derive(Debug, PartialEq, Eq)]
pub struct PreparedFusion {
    /// The exact journal bytes the source hashed, byte for byte.
    pub journal: PathBuf,
    pub sidekick: Option<PreparedFusionSidekick>,
}

#[derive(Debug, PartialEq, Eq)]
pub struct PreparedFusionSidekick {
    pub session_id: String,
    pub native_id: String,
    pub native_path: PathBuf,
    /// Signed by the manifest, never taken from the receiving form.
    pub permission_mode: PermissionMode,
}

/// The pair state a quiescent source hands to `capture_git_fusion_work`.
pub struct FusionCapture<'a> {
    /// The exact journal bytes, emitted and hashed without interpretation.
    pub journal: &'a [u8],
    pub sidekick: Option<FusionSidekickCapture<'a>>,
}

pub struct FusionSidekickCapture<'a> {
    pub session_id: &'a str,
    pub native_id: &'a str,
    /// The quiescent native history of the sidekick, distinct from the lead's.
    pub history: &'a Path,
    pub permission_mode: PermissionMode,
}

#[derive(Debug, PartialEq, Eq)]
pub struct PreparedAttachment {
    pub id: String,
    pub path: PathBuf,
}

/// The shipped Nano Harness prepares native work without launching it.
pub async fn prepare_bundled_checkpoint(
    cache: &Path,
    private_root: &Path,
    transfer_id: &str,
    digest: [u8; 32],
) -> Result<PreparedCheckpoint, CheckpointError> {
    #[cfg(bundled_nano_runtime)]
    {
        let cache = cache.to_owned();
        let bundle = tokio::task::spawn_blocking(move || crate::bundled_nano::prepare(&cache))
            .await
            .map_err(|_| CheckpointError::Preparation)??;
        prepare_installed_checkpoint(
            &bundle.join(crate::bundled_nano::NODE),
            &bundle.join(crate::bundled_nano::NANO_CLI),
            private_root,
            transfer_id,
            digest,
        )
        .await
    }
    #[cfg(not(bundled_nano_runtime))]
    {
        let _ = (cache, private_root, transfer_id, digest);
        Err(CheckpointError::Preparation)
    }
}

/// Prepares received work with an explicitly selected local installation.
/// The host supplies trusted Node and the package-owned Nano entry, never a
/// peer-supplied executable, directory or argument vector.
pub async fn prepare_installed_checkpoint(
    node: &Path,
    cli: &Path,
    private_root: &Path,
    transfer_id: &str,
    digest: [u8; 32],
) -> Result<PreparedCheckpoint, CheckpointError> {
    let (node, cli) = installed_nano_paths(node, cli)?;
    prepare::run(&node, &cli, private_root, transfer_id, digest).await
}

/// Native manifests use the checked Git restore shared with Nano, then keep
/// the provider's backing bytes in private staging until native admission.
pub async fn prepare_native_checkpoint(
    node: &Path,
    private_root: &Path,
    transfer_id: &str,
    digest: [u8; 32],
) -> Result<PreparedCheckpoint, CheckpointError> {
    let node = prepare::regular_path(node, false)?;
    native::prepare(&node, private_root, transfer_id, digest).await
}

pub async fn prepare_desktop_native_checkpoint(
    cache: &Path,
    private_root: &Path,
    transfer_id: &str,
    digest: [u8; 32],
) -> Result<PreparedCheckpoint, CheckpointError> {
    #[cfg(bundled_nano_runtime)]
    let node = {
        let cache = cache.to_owned();
        let bundle = tokio::task::spawn_blocking(move || crate::bundled_nano::prepare(&cache))
            .await
            .map_err(|_| CheckpointError::Preparation)??;
        bundle.join(crate::bundled_nano::NODE)
    };
    #[cfg(not(bundled_nano_runtime))]
    let node = {
        let _ = cache;
        crate::workspace_runtime::resolve_node().map_err(|_| CheckpointError::Preparation)?
    };
    prepare_native_checkpoint(&node, private_root, transfer_id, digest).await
}

pub(crate) fn installed_nano_paths(
    node: &Path,
    cli: &Path,
) -> Result<(PathBuf, PathBuf), CheckpointError> {
    Ok((
        prepare::regular_path(node, false)?,
        prepare::regular_path(cli, false)?,
    ))
}

mod managed;
mod mode;
mod native;
mod prepare;

pub use mode::{
    FUSION_MANIFEST_VERSION, FUSION_PROTOCOL, LEGACY_MANIFEST_VERSION, MANIFEST_VERSION,
    PermissionMode, manifest_admission, manifest_permission_mode,
};
pub use native::{
    check_claude_transcript_target, install_claude_transcript, owned_claude_transcript,
    snapshot_antigravity_database, verify_antigravity_database, verify_claude_transcript,
    verify_codex_rollout,
};

pub async fn preflight_native_route(
    root: &Path,
    route: NativeWorkRoute,
    antigravity_native_approval: bool,
) -> Result<(), CheckpointError> {
    use crate::workspace_runtime::{
        antigravity_work_installation, claude_work_installation, codex_work_installation,
    };
    match route.format {
        NativeHistoryFormat::ClaudeTranscriptV1 => {
            native::check_claude_home()?;
            claude_work_installation(root).await
        }
        NativeHistoryFormat::CodexRolloutV1 => {
            let profile = managed_native_profile(root, route.format)?;
            codex_work_installation(root, Some(&profile)).await
        }
        NativeHistoryFormat::AntigravityConversationV1
            if antigravity_native_approval
                && route.permission_mode == NativeWorkPermission::Native =>
        {
            let profile = managed_native_profile(root, route.format)?;
            antigravity_work_installation(&profile).await
        }
        NativeHistoryFormat::AntigravityConversationV1 => return Err(CheckpointError::Invalid),
    }
    .map(|_| ())
    .map_err(|_| CheckpointError::Preparation)
}

pub fn verify_native_history(prepared: &PreparedCheckpoint) -> Result<(), CheckpointError> {
    let producer = prepared.native.as_ref().ok_or(CheckpointError::Invalid)?;
    native::verify_artifact_hash(prepared)?;
    match producer.format {
        NativeHistoryFormat::ClaudeTranscriptV1 => {
            verify_claude_transcript(&prepared.native_path, &prepared.native_id)
        }
        NativeHistoryFormat::CodexRolloutV1 => {
            verify_codex_rollout(&prepared.native_path, producer, &prepared.native_id)
        }
        NativeHistoryFormat::AntigravityConversationV1 => {
            verify_antigravity_database(&prepared.native_path, &prepared.native_id)
        }
    }
}
pub use managed::{
    ManagedGeneration, check_managed_native_transfer, install_managed_native_transfer,
    managed_native_profile, retire_managed_native_history,
};
pub use piui_contracts::native_work::{
    HistoryFormat as NativeHistoryFormat, Permission as NativeWorkPermission,
    Route as NativeWorkRoute,
};

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct Manifest<'a> {
    version: u8,
    #[serde(skip_serializing_if = "Option::is_none")]
    permission_mode: Option<&'static str>,
    native_id: &'a str,
    checkpoint: Object,
    files: Vec<ProjectFile>,
    attachments: Vec<Attachment<'a>>,
    git: GitSnapshot,
    #[serde(skip_serializing_if = "Option::is_none")]
    fusion: Option<FusionManifest<'a>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    native: Option<&'a Producer>,
}

#[derive(Serialize)]
struct FusionManifest<'a> {
    protocol: u8,
    journal: Object,
    sidekick: Option<FusionSidekickManifest<'a>>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct FusionSidekickManifest<'a> {
    session_id: &'a str,
    native_id: &'a str,
    checkpoint: Object,
    permission_mode: PermissionMode,
}

#[derive(Deserialize, Serialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
struct Object {
    sha256: String,
    size: u64,
}

#[derive(Serialize, PartialEq, Eq)]
struct ProjectFile {
    path: String,
    #[serde(flatten)]
    object: Object,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    executable: bool,
}

#[derive(Serialize)]
struct Attachment<'a> {
    id: &'a str,
    path: &'a str,
    #[serde(flatten)]
    object: Object,
}

#[derive(Deserialize, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct GitSnapshot {
    head: String,
    branch: Option<String>,
    bundle: Object,
    index_patch: Option<Object>,
    index_sha256: String,
}

#[derive(PartialEq, Eq)]
struct WorktreePaths {
    files: Vec<String>,
    index: Vec<u8>,
    tracked_executable: BTreeMap<String, bool>,
}

/// Captures one ordinary Git worktree and its native Nano history as a legacy
/// version 1 manifest, which receivers admit as read-only. A failed capture
/// leaves an unpublished staging directory for the caller to retire.
pub async fn capture_git_work(
    git: &GitRunner,
    project: &Path,
    native_id: &str,
    history: &Path,
    attachments: &[AttachmentSource<'_>],
    staging: &Path,
) -> Result<CapturedCheckpoint, CheckpointError> {
    capture(
        git,
        project,
        native_id,
        history,
        attachments,
        staging,
        None,
        None,
        None,
    )
    .await
}

/// Same capture as `capture_git_work`, but writes a version 2 manifest whose
/// signed SHA-256 also binds `mode`, the permission mode the receiver gets.
pub async fn capture_git_work_v2(
    git: &GitRunner,
    project: &Path,
    native_id: &str,
    history: &Path,
    attachments: &[AttachmentSource<'_>],
    staging: &Path,
    mode: PermissionMode,
) -> Result<CapturedCheckpoint, CheckpointError> {
    if mode == PermissionMode::WorkspaceWrite {
        return Err(CheckpointError::Invalid);
    }
    capture(
        git,
        project,
        native_id,
        history,
        attachments,
        staging,
        Some(mode.as_str()),
        None,
        None,
    )
    .await
}

/// Same capture as `capture_git_work_v2`, but writes a version 3 manifest that
/// also binds one active Nano Fusion pair: the exact `fusion.journal` bytes
/// and, if present, the sidekick's own native history. It is still exactly one
/// worktree, one WorkId and one handover; the sidekick is never a second
/// transfer. Pass the quiescent histories and journal of the paused pair.
#[allow(clippy::too_many_arguments)]
pub async fn capture_git_fusion_work(
    git: &GitRunner,
    project: &Path,
    native_id: &str,
    history: &Path,
    attachments: &[AttachmentSource<'_>],
    staging: &Path,
    mode: PermissionMode,
    fusion: &FusionCapture<'_>,
) -> Result<CapturedCheckpoint, CheckpointError> {
    if mode == PermissionMode::WorkspaceWrite
        || fusion
            .sidekick
            .as_ref()
            .is_some_and(|side| side.permission_mode == PermissionMode::WorkspaceWrite)
    {
        return Err(CheckpointError::Invalid);
    }
    capture(
        git,
        project,
        native_id,
        history,
        attachments,
        staging,
        Some(mode.as_str()),
        Some(fusion),
        None,
    )
    .await
}

/// Captures a quiescent native provider history without altering its bytes.
/// The host must verify that the history is complete for this format before
/// calling this function and verify the receiving route before quiescing it.
pub struct NativeCapture<'a> {
    pub producer: &'a Producer,
    pub permission_mode: native_work::Permission,
    pub native_id: &'a str,
    pub history: &'a Path,
}

pub async fn capture_git_native_work(
    git: &GitRunner,
    project: &Path,
    native: NativeCapture<'_>,
    attachments: &[AttachmentSource<'_>],
    staging: &Path,
) -> Result<CapturedCheckpoint, CheckpointError> {
    if !native.producer.supports_layout()
        || native
            .producer
            .checkpoint_filename(native.native_id)
            .is_none()
    {
        return Err(CheckpointError::Invalid);
    }
    capture(
        git,
        project,
        native.native_id,
        native.history,
        attachments,
        staging,
        Some(native.permission_mode.as_str()),
        None,
        Some(native.producer),
    )
    .await
}

/// Read-only check that `project` is an ordinary worktree root that capture
/// can accept: no Git operation in progress, no intent-to-add or flagged
/// index entries, only portable and non-conflicting paths. It writes nothing,
/// and capture repeats the same checks, so calling it first only fails early.
pub async fn preflight_git_work(git: &GitRunner, project: &Path) -> Result<(), CheckpointError> {
    if !project.is_absolute() {
        return Err(CheckpointError::Invalid);
    }
    locate_worktree(git, project).await?;
    let candidates = inspect_paths(git, project).await?;
    validate_paths(candidates.files.iter().map(String::as_str))
}

async fn locate_worktree(
    git: &GitRunner,
    project: &Path,
) -> Result<crate::git::RepositoryLocation, CheckpointError> {
    let location = crate::git::locate(git, project)
        .await
        .map_err(|_| CheckpointError::Git)?;
    if !location.prefix.is_empty() {
        return Err(CheckpointError::Git);
    }
    refuse_ongoing_git_operation(git, project).await?;
    Ok(location)
}

#[allow(clippy::too_many_arguments)]
async fn capture(
    git: &GitRunner,
    project: &Path,
    native_id: &str,
    history: &Path,
    attachments: &[AttachmentSource<'_>],
    staging: &Path,
    mode: Option<&'static str>,
    fusion: Option<&FusionCapture<'_>>,
    native: Option<&Producer>,
) -> Result<CapturedCheckpoint, CheckpointError> {
    if !valid_opaque(native_id)
        || !project.is_absolute()
        || !staging.is_absolute()
        || fs::canonicalize(staging)?.starts_with(fs::canonicalize(project)?)
    {
        return Err(CheckpointError::Invalid);
    }
    if let Some(sidekick) = fusion.and_then(|fusion| fusion.sidekick.as_ref())
        && (!valid_opaque(sidekick.session_id)
            || !valid_opaque(sidekick.native_id)
            || sidekick.native_id == native_id
            || fs::canonicalize(sidekick.history)? == fs::canonicalize(history)?)
    {
        return Err(CheckpointError::Invalid);
    }
    let location = locate_worktree(git, project).await?;
    let objects = staging.join("objects");
    fs::create_dir(&objects)?;
    let text = |bytes| String::from_utf8(bytes).map_err(|_| CheckpointError::Git);
    let head = text(read_git(git, project, ["rev-parse", "--verify", "HEAD"]).await?)?
        .trim()
        .to_owned();
    let branch = branch(git, project).await?;
    let candidates = inspect_paths(git, project).await?;
    let bundle = staging.join("work.bundle");
    let mut command = vec![
        "bundle".into(),
        "create".into(),
        plain_path(&bundle).as_os_str().to_owned(),
    ];
    command.push(branch.as_deref().unwrap_or("HEAD").into());
    git_command(git, project, command).await?;
    let bundle_object = add_file(&bundle, &objects)?.0;
    fs::remove_file(&bundle)?;
    let patch = index_patch(git, project).await?;
    let index_patch = if patch.is_empty() {
        None
    } else {
        Some(add_object(patch.as_slice(), &objects)?)
    };

    let files = project_files(&location.top, &candidates, Some(&objects))?;
    validate_paths(files.iter().map(|file| file.path.as_str()))?;
    let checkpoint = add_file(history, &objects)?.0;
    let fusion_objects = match fusion {
        Some(fusion) => Some((
            add_object(fusion.journal, &objects)?,
            match &fusion.sidekick {
                Some(sidekick) => Some(add_file(sidekick.history, &objects)?.0),
                None => None,
            },
        )),
        None => None,
    };
    let mut attachment_records = Vec::with_capacity(attachments.len());
    validate_paths(attachments.iter().map(|attachment| attachment.path))?;
    let mut attachment_ids = std::collections::BTreeSet::new();
    for attachment in attachments {
        if !valid_opaque(attachment.id)
            || !portable_path(attachment.path)
            || !attachment_ids.insert(attachment.id)
        {
            return Err(CheckpointError::Invalid);
        }
        attachment_records.push(Attachment {
            id: attachment.id,
            path: attachment.path,
            object: add_file(attachment.source, &objects)?.0,
        });
    }
    refuse_ongoing_git_operation(git, project).await?;
    if text(read_git(git, project, ["rev-parse", "--verify", "HEAD"]).await?)?.trim() != head
        || self::branch(git, project).await? != branch
        || self::index_patch(git, project).await? != patch
        || inspect_paths(git, project).await? != candidates
    {
        return Err(CheckpointError::Git);
    }
    if project_files(&location.top, &candidates, None)? != files
        || describe_file(history, &mut io::sink())?.0 != checkpoint
    {
        return Err(CheckpointError::Invalid);
    }
    for (attachment, captured) in attachments.iter().zip(&attachment_records) {
        if describe_file(attachment.source, &mut io::sink())?.0 != captured.object {
            return Err(CheckpointError::Invalid);
        }
    }
    // A sidekick history that moved while it was read is not a checkpoint.
    if let (Some(fusion), Some((_, Some(captured)))) = (fusion, &fusion_objects)
        && let Some(sidekick) = &fusion.sidekick
        && describe_file(sidekick.history, &mut io::sink())?.0 != *captured
    {
        return Err(CheckpointError::Invalid);
    }
    let fusion = match (fusion, fusion_objects) {
        (Some(fusion), Some((journal, checkpoint))) => Some(FusionManifest {
            protocol: FUSION_PROTOCOL,
            journal,
            sidekick: match (&fusion.sidekick, checkpoint) {
                (Some(sidekick), Some(checkpoint)) => Some(FusionSidekickManifest {
                    session_id: sidekick.session_id,
                    native_id: sidekick.native_id,
                    checkpoint,
                    permission_mode: sidekick.permission_mode,
                }),
                _ => None,
            },
        }),
        _ => None,
    };
    let manifest = Manifest {
        version: match (mode, fusion.is_some(), native.is_some()) {
            (Some(_), false, true) => native_work::MANIFEST_VERSION,
            (Some(_), true, false) => FUSION_MANIFEST_VERSION,
            (Some(_), false, false) => MANIFEST_VERSION,
            (None, false, false) => LEGACY_MANIFEST_VERSION,
            _ => return Err(CheckpointError::Invalid),
        },
        permission_mode: mode,
        native_id,
        checkpoint,
        files,
        attachments: attachment_records,
        git: GitSnapshot {
            head,
            branch,
            bundle: bundle_object,
            index_patch,
            index_sha256: format!("{:x}", Sha256::digest(&candidates.index)),
        },
        fusion,
        native,
    };
    let manifest = serde_json::to_vec(&manifest)?;
    let mut file = File::create_new(staging.join("manifest.json"))?;
    file.write_all(&manifest)?;
    file.sync_all()?;
    #[cfg(unix)]
    {
        File::open(&objects)?.sync_all()?;
        File::open(staging)?.sync_all()?;
        if let Some(parent) = staging.parent() {
            File::open(parent)?.sync_all()?;
        }
    }
    Ok(CapturedCheckpoint {
        manifest_sha256: Sha256::digest(manifest).into(),
    })
}

fn project_files(
    root: &Path,
    paths: &WorktreePaths,
    objects: Option<&Path>,
) -> Result<Vec<ProjectFile>, CheckpointError> {
    let mut files = Vec::new();
    for path in &paths.files {
        let source = root.join(path);
        match fs::symlink_metadata(&source) {
            Err(error)
                if matches!(
                    error.kind(),
                    io::ErrorKind::NotFound | io::ErrorKind::NotADirectory
                ) =>
            {
                continue;
            }
            Ok(metadata) if metadata.is_dir() && !reparse(&metadata) => continue,
            Ok(_) => {}
            Err(error) => return Err(error.into()),
        }
        if fs::canonicalize(&source)? != source {
            return Err(CheckpointError::Invalid);
        }
        let (object, executable) = match objects {
            Some(objects) => add_file(&source, objects)?,
            None => describe_file(&source, &mut io::sink())?,
        };
        #[cfg(windows)]
        let executable = executable || paths.tracked_executable.get(path) == Some(&true);
        files.push(ProjectFile {
            path: path.clone(),
            object,
            executable,
        });
    }
    Ok(files)
}

async fn refuse_ongoing_git_operation(
    git: &GitRunner,
    project: &Path,
) -> Result<(), CheckpointError> {
    // These Git-owned, per-worktree files change the meaning of a future
    // commit or name objects not represented by HEAD and the staged diff.
    let paths = read_git(
        git,
        project,
        [
            "rev-parse",
            "--path-format=absolute",
            "--git-path",
            "MERGE_HEAD",
            "--git-path",
            "CHERRY_PICK_HEAD",
            "--git-path",
            "REVERT_HEAD",
            "--git-path",
            "rebase-merge",
            "--git-path",
            "rebase-apply",
            "--git-path",
            "sequencer",
            "--git-path",
            "BISECT_START",
        ],
    )
    .await?;
    let paths = String::from_utf8(paths).map_err(|_| CheckpointError::Git)?;
    for path in paths.lines() {
        if !Path::new(path).is_absolute() {
            return Err(CheckpointError::Git);
        }
        match fs::symlink_metadata(path) {
            Err(error) if error.kind() == io::ErrorKind::NotFound => {}
            Ok(_) => return Err(CheckpointError::Git),
            Err(error) => return Err(error.into()),
        }
    }
    Ok(())
}

async fn branch(git: &GitRunner, project: &Path) -> Result<Option<String>, CheckpointError> {
    let output = git
        .run(GitRequest {
            cwd: project,
            args: vec!["symbolic-ref".into(), "--quiet".into(), "HEAD".into()],
            stdin: &[],
            stdout_limit: STATUS_OUTPUT_LIMIT,
            timeout: READ_TIMEOUT,
            access: GitAccess::Read,
        })
        .await
        .map_err(|_| CheckpointError::Git)?;
    match output.code {
        Some(0) => {
            let value = String::from_utf8(output.stdout).map_err(|_| CheckpointError::Git)?;
            let name = value.trim_end();
            if !name.starts_with("refs/heads/") || name.chars().any(char::is_control) {
                return Err(CheckpointError::Git);
            }
            Ok(Some(name.to_owned()))
        }
        Some(1) => Ok(None), // Git's symbolic-ref contract for a detached HEAD.
        _ => Err(CheckpointError::Git),
    }
}

async fn index_patch(git: &GitRunner, project: &Path) -> Result<Vec<u8>, CheckpointError> {
    let read = |visibility| {
        read_git(
            git,
            project,
            [
                "diff",
                "--cached",
                "--binary",
                "--full-index",
                "--no-ext-diff",
                "--no-textconv",
                "--no-renames",
                visibility,
                "HEAD",
                "--",
            ],
        )
    };
    let patch = read("--ita-invisible-in-index").await?;
    if patch != read("--ita-visible-in-index").await? {
        return Err(CheckpointError::Git);
    }
    Ok(patch)
}

async fn inspect_paths(git: &GitRunner, project: &Path) -> Result<WorktreePaths, CheckpointError> {
    let index = read_git(git, project, ["ls-files", "-z", "--stage"]).await?;
    let flags = read_git(git, project, ["ls-files", "-z", "-v"]).await?;
    if flags
        .split(|byte| *byte == 0)
        .any(|entry| entry.first().is_some_and(|&tag| tag != b'H'))
    {
        return Err(CheckpointError::Git);
    }
    let mut tracked_executable = BTreeMap::new();
    for entry in index
        .split(|byte| *byte == 0)
        .filter(|entry| !entry.is_empty())
    {
        let (fields, path) = std::str::from_utf8(entry)
            .ok()
            .and_then(|line| line.split_once('\t'))
            .ok_or(CheckpointError::Git)?;
        let mut fields = fields.split(' ');
        let mode = fields.next();
        if !matches!(mode, Some("100644" | "100755")) || fields.nth(1) != Some("0") {
            return Err(CheckpointError::Git);
        }
        tracked_executable.insert(path.to_owned(), mode == Some("100755"));
    }
    let paths = read_git(
        git,
        project,
        [
            "ls-files",
            "-z",
            "--cached",
            "--others",
            "--exclude-standard",
        ],
    )
    .await?;
    let mut paths = paths
        .split(|byte| *byte == 0)
        .filter(|entry| !entry.is_empty())
        .map(|entry| {
            let path = std::str::from_utf8(entry).map_err(|_| CheckpointError::Invalid)?;
            if !portable_path(path) {
                return Err(CheckpointError::Invalid);
            }
            Ok(path.to_owned())
        })
        .collect::<Result<Vec<_>, _>>()?;
    paths.sort();
    paths.dedup();
    Ok(WorktreePaths {
        files: paths,
        index,
        tracked_executable,
    })
}

fn validate_paths<'a>(paths: impl Iterator<Item = &'a str>) -> Result<(), CheckpointError> {
    let mut seen = BTreeMap::new();
    for path in paths {
        let mut parent = path;
        let mut file = true;
        loop {
            if let Some((earlier, earlier_file)) =
                seen.insert(parent.to_lowercase(), (parent, file))
                && (file || earlier_file || earlier != parent)
            {
                return Err(CheckpointError::Invalid);
            }
            let Some((next, _)) = parent.rsplit_once('/') else {
                break;
            };
            parent = next;
            file = false;
        }
    }
    Ok(())
}

async fn read_git<const N: usize>(
    git: &GitRunner,
    project: &Path,
    args: [&str; N],
) -> Result<Vec<u8>, CheckpointError> {
    git_command(git, project, args.into_iter().map(OsString::from).collect()).await
}

async fn git_command(
    git: &GitRunner,
    project: &Path,
    args: Vec<OsString>,
) -> Result<Vec<u8>, CheckpointError> {
    let output = git
        .run(GitRequest {
            cwd: project,
            args,
            stdin: &[],
            stdout_limit: STATUS_OUTPUT_LIMIT,
            timeout: READ_TIMEOUT,
            access: GitAccess::Read,
        })
        .await
        .map_err(|_| CheckpointError::Git)?;
    if !output.success() {
        return Err(CheckpointError::Git);
    }
    Ok(output.stdout)
}

fn add_file(source: &Path, objects: &Path) -> Result<(Object, bool), CheckpointError> {
    let mut temporary = tempfile::NamedTempFile::new_in(objects)?;
    let (object, executable) = describe_file(source, &mut temporary)?;
    publish_object(temporary, objects, &object)?;
    Ok((object, executable))
}

fn describe_file(
    source: &Path,
    output: &mut impl io::Write,
) -> Result<(Object, bool), CheckpointError> {
    let before = fs::symlink_metadata(source)?;
    if !before.is_file() || reparse(&before) {
        return Err(CheckpointError::Invalid);
    }
    let file = File::open(source)?;
    let opened = file.metadata()?;
    let object = describe_object(file, output)?;
    let after = fs::symlink_metadata(source)?;
    if !after.is_file()
        || reparse(&after)
        || opened.len() != object.size
        || before.len() != after.len()
        || before.modified()? != opened.modified()?
        || opened.modified()? != after.modified()?
    {
        return Err(CheckpointError::Invalid);
    }
    #[cfg(unix)]
    let executable = {
        use std::os::unix::fs::PermissionsExt;
        opened.permissions().mode() & 0o111 != 0
    };
    #[cfg(not(unix))]
    let executable = false;
    Ok((object, executable))
}

#[cfg(windows)]
fn reparse(metadata: &fs::Metadata) -> bool {
    use std::os::windows::fs::MetadataExt;
    const FILE_ATTRIBUTE_REPARSE_POINT: u32 = 0x0400;
    metadata.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0
}

#[cfg(not(windows))]
fn reparse(metadata: &fs::Metadata) -> bool {
    metadata.file_type().is_symlink()
}

fn add_object(input: impl Read, objects: &Path) -> Result<Object, CheckpointError> {
    let mut file = tempfile::NamedTempFile::new_in(objects)?;
    let object = describe_object(input, &mut file)?;
    publish_object(file, objects, &object)?;
    Ok(object)
}

fn describe_object(
    mut input: impl Read,
    output: &mut impl io::Write,
) -> Result<Object, CheckpointError> {
    let mut hash = Sha256::new();
    // Use Rust's default buffered reader chunk size for file streaming.
    let mut buffer = [0u8; 8 * 1024];
    let mut size = 0u64;
    loop {
        let read = input.read(&mut buffer)?;
        if read == 0 {
            break;
        }
        size = size
            .checked_add(read as u64)
            .filter(|size| *size <= 9_007_199_254_740_991)
            .ok_or(CheckpointError::Invalid)?;
        hash.update(&buffer[..read]);
        output.write_all(&buffer[..read])?;
    }
    Ok(Object {
        sha256: format!("{:x}", hash.finalize()),
        size,
    })
}

fn publish_object(
    file: tempfile::NamedTempFile,
    objects: &Path,
    object: &Object,
) -> Result<(), CheckpointError> {
    file.as_file().sync_all()?;
    if let Err(error) = file.persist_noclobber(objects.join(&object.sha256))
        && error.error.kind() != io::ErrorKind::AlreadyExists
    {
        return Err(error.error.into());
    }
    Ok(())
}

fn valid_opaque(text: &str) -> bool {
    text.as_bytes()
        .first()
        .is_some_and(u8::is_ascii_alphanumeric)
        && text
            .as_bytes()
            .last()
            .is_some_and(u8::is_ascii_alphanumeric)
        && text
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'.' | b'_' | b'-'))
}

fn portable_path(path: &str) -> bool {
    path.split('/').all(|component| {
        let head = component
            .split(['.', ' '])
            .next()
            .unwrap_or("")
            .to_ascii_lowercase();
        let reserved = matches!(
            head.as_str(),
            "con" | "conin$" | "conout$" | "prn" | "aux" | "nul"
        ) || ["com", "lpt"].iter().any(|prefix| {
            head.strip_prefix(prefix).is_some_and(|number| {
                matches!(
                    number,
                    "1" | "2" | "3" | "4" | "5" | "6" | "7" | "8" | "9" | "¹" | "²" | "³"
                )
            })
        });
        !component.is_empty()
            && !component.eq_ignore_ascii_case(".git")
            && !reserved
            && !head.strip_prefix("git~").is_some_and(|suffix| {
                !suffix.is_empty() && suffix.bytes().all(|byte| byte.is_ascii_digit())
            })
            && !component.ends_with(['.', ' '])
            && !component
                .chars()
                .any(|ch| ch.is_control() || "\\:<>\"|?*".contains(ch))
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::Value;

    fn git(path: &Path, args: &[&str]) -> Vec<u8> {
        let result = std::process::Command::new("git")
            .arg("-C")
            .arg(path)
            .args([
                "-c",
                "user.email=fixture@example.test",
                "-c",
                "user.name=Nano Fixture",
            ])
            .args(args)
            .output()
            .unwrap();
        assert!(
            result.status.success(),
            "{}",
            String::from_utf8_lossy(&result.stderr)
        );
        result.stdout
    }

    #[tokio::test]
    async fn captures_native_git_work_with_separate_index_and_attachment() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path();
        let project = root.join("work");
        let stage = root.join("stage");
        let hooks = root.join("hooks");
        for path in [&project, &stage, &hooks] {
            fs::create_dir(path).unwrap();
        }
        git(&project, &["init", "-b", "local-feature"]);
        git(&project, &["config", "core.autocrlf", "false"]);
        fs::write(project.join("note"), b"base").unwrap();
        fs::write(project.join("deleted"), b"old").unwrap();
        fs::write(project.join(".gitignore"), b"local-env\n").unwrap();
        git(&project, &["add", "--all"]);
        git(&project, &["commit", "-m", "Private work"]);
        fs::write(project.join("note"), b"staged").unwrap();
        git(&project, &["add", "--", "note"]);
        fs::write(project.join("note"), b"unstaged").unwrap();
        fs::write(project.join("binary"), [0, 254, 1]).unwrap();
        fs::write(project.join("local-env"), b"fixture secret").unwrap();
        fs::remove_file(project.join("deleted")).unwrap();
        let native_id = "01992858-7a9b-7b51-8262-430a9956ea75";
        let history = root.join("native.jsonl");
        let session = format!(
            "{{\"type\":\"session\",\"version\":3,\"id\":\"{native_id}\",\"timestamp\":\"2026-01-01T00:00:00.000Z\",\"cwd\":{}}}\n",
            serde_json::to_string(&project.display().to_string()).unwrap()
        );
        fs::write(&history, &session).unwrap();
        let attachment = root.join("report.dat");
        fs::write(&attachment, [93, 0, 191]).unwrap();
        let attachments = [AttachmentSource {
            id: "part-1",
            path: "files/report.dat",
            source: &attachment,
        }];
        let runner = GitRunner::resolve(hooks).unwrap();
        let checkpoint =
            capture_git_work(&runner, &project, native_id, &history, &attachments, &stage)
                .await
                .unwrap();
        let manifest = fs::read(stage.join("manifest.json")).unwrap();
        assert_eq!(
            checkpoint.manifest_sha256,
            <[u8; 32]>::from(Sha256::digest(&manifest))
        );
        let manifest: Value = serde_json::from_slice(&manifest).unwrap();
        let object = |value: &Value| {
            fs::read(
                stage
                    .join("objects")
                    .join(value["sha256"].as_str().unwrap()),
            )
            .unwrap()
        };
        assert_eq!(manifest["nativeId"], native_id);
        assert_eq!(object(&manifest["checkpoint"]), session.as_bytes());
        assert_eq!(object(&manifest["attachments"][0]), [93, 0, 191]);
        assert_eq!(manifest["git"]["branch"], "refs/heads/local-feature");
        assert_eq!(
            manifest["git"]["indexSha256"],
            format!(
                "{:x}",
                Sha256::digest(git(&project, &["ls-files", "--stage", "-z"]))
            )
        );
        assert!(
            object(&manifest["git"]["indexPatch"])
                .ends_with(b"+staged\n\\ No newline at end of file\n")
        );
        let files = manifest["files"]
            .as_array()
            .unwrap()
            .iter()
            .map(|entry| (entry["path"].as_str().unwrap(), object(entry)))
            .collect::<BTreeMap<_, _>>();
        assert_eq!(
            files.keys().copied().collect::<Vec<_>>(),
            [".gitignore", "binary", "note"]
        );
        assert_eq!(files["note"], b"unstaged");
        assert_eq!(files["binary"], [0, 254, 1]);
        assert_eq!(git(&project, &["show", ":note"]), b"staged");

        let refused = root.join("refused");
        fs::create_dir(&refused).unwrap();
        git(&project, &["add", "-N", "--", "binary"]);
        assert!(matches!(
            capture_git_work(
                &runner,
                &project,
                native_id,
                &history,
                &attachments,
                &refused
            )
            .await,
            Err(CheckpointError::Git)
        ));
        assert!(!refused.join("manifest.json").exists());
    }

    async fn capture_minimal(mode: Option<PermissionMode>) -> (Vec<u8>, CapturedCheckpoint) {
        let root = tempfile::tempdir().unwrap();
        let project = root.path().join("project");
        let stage = root.path().join("stage");
        let hooks = root.path().join("hooks");
        for directory in [&project, &stage, &hooks] {
            fs::create_dir(directory).unwrap();
        }
        git(&project, &["init", "-b", "main"]);
        fs::write(project.join("note"), b"base").unwrap();
        git(&project, &["add", "--all"]);
        git(&project, &["commit", "-m", "base"]);
        let native_id = "01992858-7a9b-7b51-8262-430a9956ea75";
        let history = root.path().join("native.jsonl");
        fs::write(&history, b"{\"type\":\"session\"}\n").unwrap();
        let runner = GitRunner::resolve(hooks).unwrap();
        preflight_git_work(&runner, &project).await.unwrap();
        let captured = match mode {
            None => capture_git_work(&runner, &project, native_id, &history, &[], &stage).await,
            Some(mode) => {
                capture_git_work_v2(&runner, &project, native_id, &history, &[], &stage, mode).await
            }
        }
        .unwrap();
        (fs::read(stage.join("manifest.json")).unwrap(), captured)
    }

    #[tokio::test]
    async fn legacy_capture_stays_version_one_without_a_mode() {
        let (manifest, captured) = capture_minimal(None).await;
        let value: Value = serde_json::from_slice(&manifest).unwrap();
        assert_eq!(value["version"], 1);
        assert!(value.get("permissionMode").is_none());
        assert_eq!(
            manifest_permission_mode(&manifest, &captured.manifest_sha256).unwrap(),
            PermissionMode::ReadOnly
        );
    }

    #[tokio::test]
    async fn native_capture_prepares_exact_bytes_without_pi_import() {
        let root = tempfile::tempdir().unwrap();
        let root = fs::canonicalize(root.path()).unwrap();
        let project = root.join("source");
        let hooks = root.join("hooks");
        let id = uuid::Uuid::new_v4().hyphenated().to_string();
        let inbox = root.join("inbox").join(&id);
        for directory in [&project, &hooks, &inbox] {
            fs::create_dir_all(directory).unwrap();
        }
        git(&project, &["init", "-b", "main"]);
        fs::write(project.join("note"), b"base").unwrap();
        git(&project, &["add", "--all"]);
        git(&project, &["commit", "-m", "base"]);
        fs::write(project.join("note"), b"index").unwrap();
        git(&project, &["add", "--", "note"]);
        fs::write(project.join("note"), b"worktree").unwrap();

        let history = root.join("rollout.jsonl");
        let artifact = format!("{{\"type\":\"session_meta\",\"payload\":{{\"id\":\"{id}\"}}}}\n");
        fs::write(&history, &artifact).unwrap();
        let runner = GitRunner::resolve(hooks).unwrap();
        let producer = Producer {
            format: native_work::HistoryFormat::CodexRolloutV1,
            version: "0.169.0".into(),
            rollout_file_name: Some(format!("rollout-2026-01-01T12-34-56-{id}.jsonl")),
        };
        let checkpoint = capture_git_native_work(
            &runner,
            &project,
            NativeCapture {
                producer: &producer,
                permission_mode: native_work::Permission::WorkspaceWrite,
                native_id: &id,
                history: &history,
            },
            &[],
            &inbox,
        )
        .await
        .unwrap();
        let node = if cfg!(windows) { "node.exe" } else { "node" };
        let node = std::env::split_paths(&std::env::var_os("PATH").unwrap())
            .map(|path| path.join(node))
            .find(|path| path.is_file())
            .expect("Node used for native work preparation");
        let node = fs::canonicalize(node).unwrap();
        assert!(matches!(
            prepare_native_checkpoint(&node, &root, &id, [0; 32]).await,
            Err(CheckpointError::Invalid)
        ));
        let prepared = prepare_native_checkpoint(&node, &root, &id, checkpoint.manifest_sha256)
            .await
            .unwrap();
        assert_eq!(prepared.native_id, id);
        assert_eq!(prepared.native, Some(producer));
        assert_eq!(prepared.permission_mode, PermissionMode::WorkspaceWrite);
        assert_eq!(fs::read_to_string(&prepared.native_path).unwrap(), artifact);
        assert_eq!(
            fs::read(prepared.project_path.join("note")).unwrap(),
            b"worktree"
        );
        assert_eq!(git(&prepared.project_path, &["show", ":note"]), b"index");
        assert_eq!(
            prepare_native_checkpoint(&node, &root, &id, checkpoint.manifest_sha256)
                .await
                .unwrap(),
            prepared
        );

        let profile = managed_native_profile(&root, NativeHistoryFormat::CodexRolloutV1).unwrap();
        let owner = ManagedGeneration {
            work: [1; 32],
            generation: 1,
        };
        let installed = install_managed_native_transfer(&prepared, &profile, owner).unwrap();
        assert!(installed.starts_with(profile.join("sessions").join("2026").join("01").join("01")));
        assert_eq!(fs::read(&installed).unwrap(), artifact.as_bytes());
        let other_owner = ManagedGeneration {
            work: [2; 32],
            generation: 2,
        };
        assert!(check_managed_native_transfer(&prepared, &profile, other_owner).is_err());
        let later = ManagedGeneration {
            work: [1; 32],
            generation: 3,
        };
        assert!(check_managed_native_transfer(&prepared, &profile, later).is_err());

        let produced = prepared.native.as_ref().unwrap();
        let retired = format!("{artifact}{{\"type\":\"event_msg\"}}\n");
        fs::write(&installed, &retired).unwrap();
        retire_managed_native_history(&profile, produced, &id, &installed, owner).unwrap();
        fs::write(&installed, b"diverged").unwrap();
        assert!(check_managed_native_transfer(&prepared, &profile, later).is_err());
        assert_eq!(fs::read(&installed).unwrap(), b"diverged");
        fs::write(&installed, &retired).unwrap();
        assert!(install_managed_native_transfer(&prepared, &profile, later).is_err());
        let return_id = uuid::Uuid::new_v4().hyphenated().to_string();
        let returned_root = root.join("inbox").join(&return_id);
        fs::create_dir(&returned_root).unwrap();
        let extended = format!("{retired}{{\"type\":\"event_msg\",\"payload\":\"return\"}}\n");
        fs::write(&history, &extended).unwrap();
        let returned = capture_git_native_work(
            &runner,
            &project,
            NativeCapture {
                producer: produced,
                permission_mode: native_work::Permission::WorkspaceWrite,
                native_id: &id,
                history: &history,
            },
            &[],
            &returned_root,
        )
        .await
        .unwrap();
        let returned =
            prepare_native_checkpoint(&node, &root, &return_id, returned.manifest_sha256)
                .await
                .unwrap();
        assert_eq!(
            install_managed_native_transfer(&returned, &profile, later).unwrap(),
            installed
        );
        let backup = returned
            .project_path
            .parent()
            .unwrap()
            .join("previous-native-checkpoint");
        assert_eq!(fs::read_to_string(backup).unwrap(), retired);
        assert_eq!(fs::read_to_string(&installed).unwrap(), extended);

        fs::write(&returned.native_path, b"changed after staging").unwrap();
        assert!(check_managed_native_transfer(&returned, &profile, later).is_err());
    }

    #[tokio::test]
    async fn v2_capture_binds_each_mode_into_the_signed_digest() {
        for mode in [
            PermissionMode::ReadOnly,
            PermissionMode::Native,
            PermissionMode::FullAccess,
        ] {
            let (manifest, captured) = capture_minimal(Some(mode)).await;
            let value: Value = serde_json::from_slice(&manifest).unwrap();
            assert_eq!(value["version"], 2);
            assert_eq!(value["permissionMode"], mode.as_str());
            assert_eq!(
                manifest_permission_mode(&manifest, &captured.manifest_sha256).unwrap(),
                mode
            );
            // Editing the mode after signing changes the SHA-256 and is refused.
            let edited = String::from_utf8(manifest).unwrap().replace(
                &format!("\"permissionMode\":\"{}\"", mode.as_str()),
                "\"permissionMode\":\"full-access\"",
            );
            if mode != PermissionMode::FullAccess {
                assert!(
                    manifest_permission_mode(edited.as_bytes(), &captured.manifest_sha256).is_err()
                );
            }
        }
    }

    #[tokio::test]
    async fn preflight_refuses_an_unfinished_merge_and_writes_nothing() {
        let root = tempfile::tempdir().unwrap();
        let project = root.path().join("project");
        let hooks = root.path().join("hooks");
        for directory in [&project, &hooks] {
            fs::create_dir(directory).unwrap();
        }
        git(&project, &["init", "-b", "main"]);
        git(&project, &["commit", "--allow-empty", "-m", "base"]);
        git(&project, &["checkout", "-b", "topic"]);
        fs::write(project.join("tracked"), b"topic").unwrap();
        git(&project, &["add", "tracked"]);
        git(&project, &["commit", "-m", "topic"]);
        git(&project, &["checkout", "main"]);
        git(&project, &["merge", "--no-ff", "--no-commit", "topic"]);
        let runner = GitRunner::resolve(hooks).unwrap();
        assert!(matches!(
            preflight_git_work(&runner, &project).await,
            Err(CheckpointError::Git)
        ));
        assert!(matches!(
            preflight_git_work(&runner, Path::new("relative")).await,
            Err(CheckpointError::Invalid)
        ));
    }

    #[tokio::test]
    async fn resolved_merge_is_refused_even_with_an_ordinary_index() {
        let root = tempfile::tempdir().unwrap();
        let project = root.path().join("project");
        let stage = root.path().join("stage");
        let hooks = root.path().join("hooks");
        for directory in [&project, &stage, &hooks] {
            fs::create_dir(directory).unwrap();
        }
        git(&project, &["init", "-b", "main"]);
        git(&project, &["commit", "--allow-empty", "-m", "base"]);
        git(&project, &["checkout", "-b", "topic"]);
        fs::write(project.join("tracked"), b"topic").unwrap();
        git(&project, &["add", "tracked"]);
        git(&project, &["commit", "-m", "topic"]);
        git(&project, &["checkout", "main"]);
        git(&project, &["merge", "--no-ff", "--no-commit", "topic"]);
        assert!(git(&project, &["ls-files", "--unmerged"]).is_empty());
        let runner = GitRunner::resolve(hooks).unwrap();
        assert!(matches!(
            refuse_ongoing_git_operation(&runner, &project).await,
            Err(CheckpointError::Git)
        ));
        assert!(!stage.join("manifest.json").exists());
    }

    struct Pair {
        _root: tempfile::TempDir,
        manifest: Vec<u8>,
        captured: CapturedCheckpoint,
        stage: PathBuf,
        lead: Vec<u8>,
        sidekick: Vec<u8>,
    }

    const LEAD_ID: &str = "01992858-7a9b-7b51-8262-430a9956ea75";
    const SIDEKICK_ID: &str = "01992858-7a9b-7b51-8262-430a9956ea76";
    const JOURNAL: &[u8] = b"{\"type\":\"pair\",\"seq\":1}\n{\"type\":\"turn\",\"seq\":2}\n";

    async fn capture_pair(
        mode: PermissionMode,
        sidekick: Option<PermissionMode>,
        // 1: the lead's native id, 2: the lead's history, 3 and 4: bad ids.
        tweak: u8,
    ) -> Result<Pair, CheckpointError> {
        let root = tempfile::tempdir().unwrap();
        let project = root.path().join("project");
        let stage = root.path().join("stage");
        let hooks = root.path().join("hooks");
        for directory in [&project, &stage, &hooks] {
            fs::create_dir(directory).unwrap();
        }
        git(&project, &["init", "-b", "main"]);
        fs::write(project.join("note"), b"base").unwrap();
        git(&project, &["add", "--all"]);
        git(&project, &["commit", "-m", "base"]);
        let lead =
            format!("{{\"type\":\"session\",\"id\":\"{LEAD_ID}\"}}\nlead history\n").into_bytes();
        let side = format!("{{\"type\":\"session\",\"id\":\"{SIDEKICK_ID}\"}}\nsidekick history\n")
            .into_bytes();
        let lead_path = root.path().join("lead.jsonl");
        let side_path = root.path().join("sidekick.jsonl");
        fs::write(&lead_path, &lead).unwrap();
        fs::write(&side_path, &side).unwrap();
        let runner = GitRunner::resolve(hooks).unwrap();
        let mut sidekick_capture = sidekick.map(|permission_mode| FusionSidekickCapture {
            session_id: "sidekick-session-1",
            native_id: SIDEKICK_ID,
            history: &side_path,
            permission_mode,
        });
        if let Some(capture) = sidekick_capture.as_mut() {
            match tweak {
                1 => capture.native_id = LEAD_ID,
                2 => capture.history = &lead_path,
                3 => capture.session_id = "bad/id",
                4 => capture.native_id = "-bad",
                _ => {}
            }
        }
        let fusion = FusionCapture {
            journal: JOURNAL,
            sidekick: sidekick_capture,
        };
        let captured = capture_git_fusion_work(
            &runner,
            &project,
            LEAD_ID,
            &lead_path,
            &[],
            &stage,
            mode,
            &fusion,
        )
        .await?;
        Ok(Pair {
            manifest: fs::read(stage.join("manifest.json")).unwrap(),
            captured,
            stage,
            lead,
            sidekick: side,
            _root: root,
        })
    }

    fn stored(pair: &Pair, object: &Value) -> Vec<u8> {
        fs::read(
            pair.stage
                .join("objects")
                .join(object["sha256"].as_str().unwrap()),
        )
        .unwrap()
    }

    #[tokio::test]
    async fn v3_capture_emits_the_exact_journal_and_both_histories_under_one_handover() {
        for mode in [
            PermissionMode::ReadOnly,
            PermissionMode::Native,
            PermissionMode::FullAccess,
        ] {
            let pair = capture_pair(mode, Some(PermissionMode::ReadOnly), 0)
                .await
                .unwrap();
            let value: Value = serde_json::from_slice(&pair.manifest).unwrap();
            assert_eq!(value["version"], 3);
            assert_eq!(value["permissionMode"], mode.as_str());
            assert_eq!(value["nativeId"], LEAD_ID);
            assert_eq!(value["fusion"]["protocol"], 1);
            // One manifest, one worktree: the sidekick adds objects, not a transfer.
            assert!(value["git"]["bundle"]["sha256"].is_string());
            assert_eq!(stored(&pair, &value["checkpoint"]), pair.lead);
            let journal = &value["fusion"]["journal"];
            assert_eq!(stored(&pair, journal), JOURNAL);
            assert_eq!(journal["size"], JOURNAL.len());
            assert_eq!(journal["sha256"], format!("{:x}", Sha256::digest(JOURNAL)));
            let sidekick = &value["fusion"]["sidekick"];
            assert_eq!(sidekick["sessionId"], "sidekick-session-1");
            assert_eq!(sidekick["nativeId"], SIDEKICK_ID);
            assert_eq!(sidekick["permissionMode"], "read-only");
            assert_eq!(stored(&pair, &sidekick["checkpoint"]), pair.sidekick);
            assert_ne!(
                sidekick["checkpoint"]["sha256"],
                value["checkpoint"]["sha256"]
            );
            assert_eq!(
                pair.captured.manifest_sha256,
                <[u8; 32]>::from(Sha256::digest(&pair.manifest))
            );
            // The signed digest binds the mode of a version 3 manifest too.
            assert_eq!(
                manifest_permission_mode(&pair.manifest, &pair.captured.manifest_sha256).unwrap(),
                mode
            );
            let edited = String::from_utf8(pair.manifest.clone()).unwrap().replace(
                "\"permissionMode\":\"read-only\"}",
                "\"permissionMode\":\"full-access\"}",
            );
            assert!(
                manifest_permission_mode(edited.as_bytes(), &pair.captured.manifest_sha256)
                    .is_err()
            );
        }
    }

    #[tokio::test]
    async fn v3_capture_without_a_sidekick_signs_an_explicit_null() {
        let pair = capture_pair(PermissionMode::Native, None, 0).await.unwrap();
        let text = String::from_utf8(pair.manifest.clone()).unwrap();
        assert!(text.contains("\"sidekick\":null}"));
        let value: Value = serde_json::from_str(&text).unwrap();
        assert!(value["fusion"]["sidekick"].is_null());
        assert_eq!(stored(&pair, &value["fusion"]["journal"]), JOURNAL);
    }

    #[tokio::test]
    async fn v3_capture_refuses_an_ambiguous_pair_before_publishing_a_manifest() {
        for case in 1..=4 {
            let result =
                capture_pair(PermissionMode::Native, Some(PermissionMode::ReadOnly), case).await;
            assert!(matches!(result, Err(CheckpointError::Invalid)), "{case}");
        }
    }

    #[tokio::test]
    async fn legacy_manifests_keep_their_exact_shape_and_have_no_fusion_key() {
        let (v1, _) = capture_minimal(None).await;
        let (v2, _) = capture_minimal(Some(PermissionMode::Native)).await;
        let v1 = String::from_utf8(v1).unwrap();
        let v2 = String::from_utf8(v2).unwrap();
        assert!(v1.starts_with("{\"version\":1,\"nativeId\":\""));
        assert!(v2.starts_with("{\"version\":2,\"permissionMode\":\"native\",\"nativeId\":\""));
        for text in [&v1, &v2] {
            assert!(!text.contains("fusion"));
            // The git snapshot stays the last key, exactly as before version 3.
            assert!(text.contains("\"git\":{\"head\":\"") && text.ends_with("\"}}"));
        }
    }

    #[test]
    fn refuses_nonportable_names_and_case_conflicts() {
        for path in [
            "../x",
            "a/COM¹.txt",
            ".git/config",
            "a/GIT~1",
            "a/one.",
            "a/one\\two",
        ] {
            assert!(!portable_path(path), "{path}");
        }
        for paths in [["A/one", "a/two"], ["files", "files/report"], ["a", "a"]] {
            assert!(validate_paths(paths.into_iter()).is_err());
        }
        assert!(validate_paths(["files/one", "files/two"].into_iter()).is_ok());
    }
}
