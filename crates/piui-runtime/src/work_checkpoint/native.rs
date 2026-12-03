//! Restores signed native work without going through Pi's history importer.

use std::ffi::OsStr;
use std::io::{BufRead as _, BufReader};

use piui_contracts::native_work::{HistoryFormat, Producer};
use rusqlite::{Connection, DatabaseName, OpenFlags};
use serde::Deserialize;
use uuid::Uuid;

use super::prepare::regular_path;
use super::*;
use crate::git::WORKTREE_ADD_TIMEOUT;
use crate::git::runner::run_contained;

/// Only a self-contained transcript is currently portable. Refuse native
/// sidecars the adapter cannot restore at their target locations.
pub fn verify_claude_transcript(path: &Path, native_id: &str) -> Result<(), CheckpointError> {
    let path = regular_path(path, false)?;
    let sidecar = path.with_extension("");
    match fs::symlink_metadata(&sidecar) {
        Ok(metadata) if metadata.is_dir() && !reparse(&metadata) => {
            if fs::read_dir(&sidecar)?.next().is_some() {
                return Err(CheckpointError::Invalid);
            }
        }
        Ok(_) => return Err(CheckpointError::Invalid),
        Err(error) if error.kind() == io::ErrorKind::NotFound => {}
        Err(error) => return Err(error.into()),
    }
    let mut found = false;
    for line in BufReader::new(File::open(path)?).lines() {
        let line = line?;
        if line.is_empty() {
            continue;
        }
        let record: serde_json::Value = serde_json::from_str(&line)?;
        if !record.is_object()
            || record["isSidechain"].as_bool() == Some(true)
            || record["toolUseResult"].get("persistedOutputPath").is_some()
            || record["message"]["content"]
                .as_array()
                .is_some_and(|items| {
                    items.iter().any(|item| {
                        item["type"].as_str() == Some("tool_use")
                            && item["name"].as_str().is_some_and(|name| {
                                name.starts_with("mcp__") || matches!(name, "Task" | "Agent")
                            })
                    })
                })
        {
            return Err(CheckpointError::Invalid);
        }
        if let Some(id) = record.get("sessionId") {
            if id.as_str() != Some(native_id) {
                return Err(CheckpointError::Invalid);
            }
            found = true;
        }
    }
    if !found {
        return Err(CheckpointError::Invalid);
    }
    Ok(())
}

pub fn verify_codex_rollout(
    path: &Path,
    producer: &Producer,
    native_id: &str,
) -> Result<(), CheckpointError> {
    let path = regular_path(path, false)?;
    let name = path.file_name().and_then(OsStr::to_str);
    if producer.checkpoint_filename(native_id).as_deref() != name {
        return Err(CheckpointError::Invalid);
    }
    let mut rows = BufReader::new(File::open(path)?).lines();
    let Some(first) = rows.next().transpose()? else {
        return Err(CheckpointError::Invalid);
    };
    let metadata: serde_json::Value = serde_json::from_str(&first)?;
    let meta = &metadata["payload"];
    if metadata["type"].as_str() != Some("session_meta")
        || meta["id"].as_str() != Some(native_id)
        || meta["model_provider"]
            .as_str()
            .is_some_and(|name| name != "openai")
        || meta["source"].is_object()
        || meta["dynamic_tools"]
            .as_array()
            .is_some_and(|tools| !tools.is_empty())
    {
        return Err(CheckpointError::Invalid);
    }
    for row in rows {
        let row = row?;
        let event: serde_json::Value = serde_json::from_str(&row)?;
        let data = &event["payload"];
        let kind = data["type"].as_str().unwrap_or_default();
        let tool = data["name"].as_str().unwrap_or_default();
        if kind.starts_with("collab_")
            || (kind == "function_call"
                && (matches!(
                    tool,
                    "spawn_agent" | "resume_agent" | "send_input" | "wait_agent"
                ) || tool.starts_with("mcp__")))
        {
            return Err(CheckpointError::Invalid);
        }
    }
    Ok(())
}

fn antigravity_database(path: &Path, native_id: &str) -> Result<Connection, CheckpointError> {
    let path = regular_path(path, false)?;
    antigravity_sidecars(&path)?;
    if path.file_name().and_then(OsStr::to_str) != Some(format!("{native_id}.db").as_str()) {
        return Err(CheckpointError::Invalid);
    }
    let sqlite = |_: rusqlite::Error| CheckpointError::Invalid;
    let db = Connection::open_with_flags(
        &path,
        OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NOFOLLOW,
    )
    .map_err(sqlite)?;
    db.execute_batch("PRAGMA trusted_schema=OFF; PRAGMA query_only=ON; BEGIN")
        .map_err(sqlite)?;
    {
        let mut query = db
            .prepare("SELECT name FROM sqlite_schema WHERE type='table'")
            .map_err(sqlite)?;
        let names = query
            .query_map([], |row| row.get::<_, String>(0))
            .map_err(sqlite)?
            .collect::<Result<std::collections::BTreeSet<_>, _>>()
            .map_err(sqlite)?;
        let ordinary = [
            "battle_mode_infos",
            "executor_metadata",
            "gen_metadata",
            "parent_references",
            "sqlite_sequence",
            "steps",
            "trajectory_meta",
            "trajectory_metadata_blob",
        ];
        if !names.contains("steps")
            || !names.contains("trajectory_meta")
            || names.iter().any(|name| !ordinary.contains(&name.as_str()))
        {
            return Err(CheckpointError::Invalid);
        }
        let mut meta = db
            .prepare("SELECT cascade_id FROM trajectory_meta")
            .map_err(sqlite)?;
        let mut trajectories = meta.query([]).map_err(sqlite)?;
        let stored_id = trajectories
            .next()
            .map_err(sqlite)?
            .ok_or(CheckpointError::Invalid)?
            .get::<_, String>(0)
            .map_err(sqlite)?;
        if stored_id != native_id || trajectories.next().map_err(sqlite)?.is_some() {
            return Err(CheckpointError::Invalid);
        }
        let agent_children = db
            .query_row(
                "SELECT EXISTS(SELECT 1 FROM steps WHERE has_subtrajectory)",
                [],
                |row| row.get::<_, bool>(0),
            )
            .map_err(sqlite)?;
        if agent_children {
            return Err(CheckpointError::Invalid);
        }
        for (table, sql) in [
            (
                "parent_references",
                "SELECT EXISTS(SELECT 1 FROM parent_references)",
            ),
            (
                "battle_mode_infos",
                "SELECT EXISTS(SELECT 1 FROM battle_mode_infos)",
            ),
        ] {
            if names.contains(table)
                && db
                    .query_row(sql, [], |row| row.get::<_, bool>(0))
                    .map_err(sqlite)?
            {
                return Err(CheckpointError::Invalid);
            }
        }
        let check: String = db
            .query_row("PRAGMA quick_check", [], |row| row.get(0))
            .map_err(sqlite)?;
        if check != "ok" {
            return Err(CheckpointError::Invalid);
        }
    }
    Ok(db)
}

pub fn verify_antigravity_database(path: &Path, native_id: &str) -> Result<(), CheckpointError> {
    verify_antigravity_dependencies(path, native_id)?;
    antigravity_database(path, native_id).map(drop)
}

fn verify_antigravity_dependencies(source: &Path, native_id: &str) -> Result<(), CheckpointError> {
    let conversations = source.parent().ok_or(CheckpointError::Invalid)?;
    let profile = conversations.parent().ok_or(CheckpointError::Invalid)?;
    for candidate in [
        conversations.join(native_id),
        profile.join("artifacts").join(native_id),
        profile.join("brain").join(native_id),
    ] {
        match fs::symlink_metadata(candidate) {
            Err(error) if error.kind() == io::ErrorKind::NotFound => {}
            Ok(_) => return Err(CheckpointError::Invalid),
            Err(error) => return Err(error.into()),
        }
    }
    Ok(())
}

pub(super) fn antigravity_sidecars(
    path: &Path,
) -> Result<[Option<fs::Metadata>; 2], CheckpointError> {
    let inspect = |extension| -> Result<Option<fs::Metadata>, CheckpointError> {
        match fs::symlink_metadata(path.with_extension(extension)) {
            Ok(meta) if meta.is_file() && !reparse(&meta) => Ok(Some(meta)),
            Ok(_) => Err(CheckpointError::Invalid),
            Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
            Err(error) => Err(error.into()),
        }
    };
    // This provider uses SQLite WAL. An unexpected rollback journal must
    // never be replayed against a newly published checkpoint.
    match fs::symlink_metadata(path.with_extension("db-journal")) {
        Err(error) if error.kind() == io::ErrorKind::NotFound => {}
        Err(error) => return Err(error.into()),
        Ok(_) => return Err(CheckpointError::Invalid),
    }
    Ok([inspect("db-wal")?, inspect("db-shm")?])
}

pub(super) fn checkpoint_antigravity_wal(path: &Path) -> Result<(), CheckpointError> {
    antigravity_sidecars(path)?;
    let db = Connection::open_with_flags(
        path,
        OpenFlags::SQLITE_OPEN_READ_WRITE | OpenFlags::SQLITE_OPEN_NOFOLLOW,
    )
    .map_err(|_| CheckpointError::Invalid)?;
    let (busy, log, checkpointed): (u32, i64, i64) = db
        .query_row("PRAGMA wal_checkpoint(TRUNCATE)", [], |row| {
            Ok((row.get(0)?, row.get(1)?, row.get(2)?))
        })
        .map_err(|_| CheckpointError::Invalid)?;
    if busy != 0 || log != checkpointed {
        return Err(CheckpointError::Invalid);
    }
    drop(db);
    fs::OpenOptions::new().write(true).open(path)?.sync_all()?;
    Ok(())
}

/// Capture the SQLite view rather than copying a live database and WAL
/// independently. Unknown collaboration/artifact layouts fail closed.
pub fn snapshot_antigravity_database(
    source: &Path,
    native_id: &str,
    directory: &Path,
) -> Result<PathBuf, CheckpointError> {
    verify_antigravity_dependencies(source, native_id)?;
    let source = antigravity_database(source, native_id)?;
    let target = regular_path(directory, true)?.join(format!("{native_id}.db"));
    File::create_new(&target)?;
    source
        .backup(DatabaseName::Main, &target, None)
        .map_err(|_| CheckpointError::Invalid)?;
    let snapshot = antigravity_database(&target, native_id)?;
    drop(snapshot);
    fs::OpenOptions::new()
        .write(true)
        .open(&target)?
        .sync_all()?;
    Ok(target)
}

/// Publishes the transferred bytes at the destination's native Claude path.
/// Call only after accepting the signed release with the writer stopped.
/// Only an exact extension of a local transcript may replace it.
pub fn install_claude_transcript(
    prepared: &PreparedCheckpoint,
) -> Result<PathBuf, CheckpointError> {
    let target = check_claude_transcript_target(prepared)?;
    let key = target.parent().ok_or(CheckpointError::Invalid)?;
    let projects = key.parent().ok_or(CheckpointError::Invalid)?;
    let home = projects.parent().ok_or(CheckpointError::Invalid)?;
    let home = private_directory(home)?;
    let projects = private_directory(&home.join("projects"))?;
    let key = private_directory(&projects.join(key.file_name().ok_or(CheckpointError::Invalid)?))?;
    let target = key.join(target.file_name().ok_or(CheckpointError::Invalid)?);
    let signed_hash = verify_artifact_hash(prepared)?;
    if publish_claude_transcript(&prepared.native_path, &target, &signed_hash)? {
        sync_directories([home.as_path(), projects.as_path(), key.as_path()])?;
    }
    regular_path(&target, false)
}

fn publish_claude_transcript(
    staged: &Path,
    target: &Path,
    signed_hash: &str,
) -> Result<bool, CheckpointError> {
    if claude_target_state(target, staged)? == Some(false) {
        return Ok(false);
    }
    let parent = target.parent().ok_or(CheckpointError::Invalid)?;
    let mut temporary = tempfile::NamedTempFile::new_in(parent)?;
    if describe_file(staged, &mut temporary)?.0.sha256 != signed_hash {
        return Err(CheckpointError::Invalid);
    }
    temporary.as_file().sync_all()?;
    // Recheck against the immutable publication copy immediately before
    // changing the target. An identical replay does not replace the file.
    match claude_target_state(target, temporary.path())? {
        Some(false) => Ok(false),
        Some(true) => {
            temporary.persist(target).map_err(|error| error.error)?;
            Ok(true)
        }
        None => {
            temporary
                .persist_noclobber(target)
                .map_err(|error| error.error)?;
            Ok(true)
        }
    }
}

// None means absent; Some(false) means identical; Some(true) means an extension.
fn claude_target_state(target: &Path, staged: &Path) -> Result<Option<bool>, CheckpointError> {
    let Some(existing) = optional_direct(target, false)? else {
        return Ok(None);
    };
    let existing = File::open(existing)?;
    let staged = File::open(staged)?;
    let longer = existing.metadata()?.len() < staged.metadata()?.len();
    if !has_exact_prefix(existing, staged)? {
        return Err(CheckpointError::Invalid);
    }
    Ok(Some(longer))
}

pub(super) fn check_claude_home() -> Result<PathBuf, CheckpointError> {
    let home =
        crate::workspace_runtime::claude_work_home().map_err(|_| CheckpointError::Invalid)?;
    optional_direct(&home, true)?;
    optional_direct(&home.join("projects"), true)?;
    Ok(home)
}

fn optional_direct(path: &Path, directory: bool) -> Result<Option<PathBuf>, CheckpointError> {
    match regular_path(path, directory) {
        Ok(path) => Ok(Some(path)),
        Err(CheckpointError::Io(error)) if error.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(error),
    }
}

/// Checks the full eventual provider path without creating directories or files.
pub fn check_claude_transcript_target(
    prepared: &PreparedCheckpoint,
) -> Result<PathBuf, CheckpointError> {
    let target = verified_claude_target(prepared)?;
    check_claude_target_path(&check_claude_home()?, &target, &prepared.native_path)?;
    Ok(target)
}

/// Reconciles an already accepted, exact signed generation. Call only with
/// that ownership proof. A locally extended transcript stays untouched.
pub fn owned_claude_transcript(
    prepared: &PreparedCheckpoint,
) -> Result<Option<PathBuf>, CheckpointError> {
    let target = verified_claude_target(prepared)?;
    owned_claude_target(&target, &prepared.native_path)
}

fn owned_claude_target(target: &Path, staged: &Path) -> Result<Option<PathBuf>, CheckpointError> {
    let Some(existing) = optional_direct(target, false)? else {
        return Ok(None);
    };
    if has_exact_prefix(File::open(staged)?, File::open(&existing)?)? {
        return Ok(Some(existing));
    }
    // An accepted transfer may still need to install its original extension.
    claude_target_state(target, staged)?;
    Ok(None)
}

fn verified_claude_target(prepared: &PreparedCheckpoint) -> Result<PathBuf, CheckpointError> {
    if prepared.native.as_ref().map(|provider| provider.format)
        != Some(HistoryFormat::ClaudeTranscriptV1)
    {
        return Err(CheckpointError::Invalid);
    }
    verify_artifact_hash(prepared)?;
    verify_claude_transcript(&prepared.native_path, &prepared.native_id)?;
    check_claude_home()?;
    let target = crate::workspace_runtime::claude_work_transcript(
        &prepared.project_path,
        &prepared.native_id,
    )
    .map_err(|_| CheckpointError::Invalid)?;
    optional_direct(target.parent().ok_or(CheckpointError::Invalid)?, true)?;
    Ok(target)
}

fn check_claude_target_path(
    home: &Path,
    target: &Path,
    staged: &Path,
) -> Result<(), CheckpointError> {
    optional_direct(home, true)?;
    optional_direct(&home.join("projects"), true)?;
    optional_direct(target.parent().ok_or(CheckpointError::Invalid)?, true)?;
    claude_target_state(target, staged).map(|_| ())
}

pub(super) fn has_exact_prefix(source: File, target: File) -> io::Result<bool> {
    let mut source = BufReader::new(source);
    let mut target = BufReader::new(target);
    loop {
        let left = source.fill_buf()?;
        if left.is_empty() {
            return Ok(true);
        }
        let right = target.fill_buf()?;
        let count = left.len().min(right.len());
        if count == 0 || left[..count] != right[..count] {
            return Ok(false);
        }
        source.consume(count);
        target.consume(count);
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct NativeManifest {
    version: u8,
    native_id: String,
    permission_mode: native_work::Permission,
    native: Producer,
    checkpoint: Object,
    files: Vec<ExecutableObject>,
    attachments: Vec<AttachmentObject>,
    git: GitSnapshot,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ExecutableObject {
    path: String,
    sha256: String,
    size: u64,
    #[serde(default)]
    executable: bool,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct AttachmentObject {
    id: String,
    path: String,
    sha256: String,
    size: u64,
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct Receipt {
    manifest_sha256: String,
    stage: String,
}

impl NativeManifest {
    fn validate(&self) -> Result<(), CheckpointError> {
        if self.version != native_work::MANIFEST_VERSION
            || !self.native.supports_layout()
            || self.native.checkpoint_filename(&self.native_id).is_none()
            || !matches!(self.git.head.len(), 40 | 64)
            || !hex(&self.git.head)
            || !is_digest(&self.git.index_sha256)
            || self
                .git
                .branch
                .as_ref()
                .is_some_and(|branch| !branch.starts_with("refs/heads/"))
        {
            return Err(CheckpointError::Invalid);
        }
        validate_paths(self.files.iter().map(|file| file.path.as_str()))?;
        validate_paths(self.attachments.iter().map(|file| file.path.as_str()))?;
        let mut ids = std::collections::BTreeSet::new();
        if self
            .attachments
            .iter()
            .any(|attachment| !valid_opaque(&attachment.id) || !ids.insert(&attachment.id))
        {
            return Err(CheckpointError::Invalid);
        }
        Ok(())
    }

    fn history_name(&self) -> Result<String, CheckpointError> {
        self.native
            .checkpoint_filename(&self.native_id)
            .ok_or(CheckpointError::Invalid)
    }

    fn prepared(
        self,
        handover: &Path,
        record: Receipt,
        digest: [u8; 32],
    ) -> Result<PreparedCheckpoint, CheckpointError> {
        let expected = format!("{:x}", sha2::digest::Output::<Sha256>::from(digest));
        if record.manifest_sha256 != expected
            || !record.stage.starts_with("native-")
            || !portable_path(&record.stage)
            || record.stage.contains('/')
        {
            return Err(CheckpointError::Invalid);
        }
        let stage = regular_path(&handover.join(&record.stage), true)?;
        let native_path = regular_path(&stage.join("sessions").join(self.history_name()?), false)?;
        let project_path = regular_path(&stage.join("project"), true)?;
        let attachments = self
            .attachments
            .into_iter()
            .map(|file| {
                Ok(PreparedAttachment {
                    id: file.id,
                    path: regular_path(&stage.join("attachments").join(file.path), false)?,
                })
            })
            .collect::<Result<Vec<_>, CheckpointError>>()?;
        Ok(PreparedCheckpoint {
            native_id: self.native_id,
            native_path,
            project_path,
            attachments,
            manifest_sha256: digest,
            permission_mode: self.permission_mode.into(),
            fusion: None,
            native: Some(self.native),
        })
    }
}

/// Re-checks the staged provider bytes against the exact remotely signed
/// manifest before readiness or publication. The live provider file is never
/// used as the staged artifact on retry.
pub(super) fn verify_artifact_hash(
    prepared: &PreparedCheckpoint,
) -> Result<String, CheckpointError> {
    let stage = prepared
        .project_path
        .parent()
        .ok_or(CheckpointError::Invalid)?;
    let slot = stage.parent().ok_or(CheckpointError::Invalid)?;
    let work = slot.parent().ok_or(CheckpointError::Invalid)?;
    let root = work.parent().ok_or(CheckpointError::Invalid)?;
    if work.file_name() != Some(OsStr::new("work"))
        || prepared.project_path.file_name() != Some(OsStr::new("project"))
    {
        return Err(CheckpointError::Invalid);
    }
    let transfer = slot.file_name().ok_or(CheckpointError::Invalid)?;
    let manifest = regular_path(
        &root.join("inbox").join(transfer).join("manifest.json"),
        false,
    )?;
    let bytes = fs::read(manifest)?;
    super::prepare::parse_header_checked(&bytes, &prepared.manifest_sha256)?;
    let signed: NativeManifest = serde_json::from_slice(&bytes)?;
    if signed.native_id != prepared.native_id
        || Some(&signed.native) != prepared.native.as_ref()
        || regular_path(&stage.join("sessions").join(signed.history_name()?), false)?
            != prepared.native_path
        || describe_file(&prepared.native_path, &mut io::sink())?.0 != signed.checkpoint
    {
        return Err(CheckpointError::Invalid);
    }
    Ok(signed.checkpoint.sha256)
}

pub(super) async fn prepare(
    node: &Path,
    root: &Path,
    transfer_id: &str,
    digest: [u8; 32],
) -> Result<PreparedCheckpoint, CheckpointError> {
    let id = Uuid::parse_str(transfer_id).map_err(|_| CheckpointError::Invalid)?;
    if id.hyphenated().to_string() != transfer_id
        || id.get_version() != Some(uuid::Version::Random)
        || id.get_variant() != uuid::Variant::RFC4122
    {
        return Err(CheckpointError::Invalid);
    }
    let root = fs::canonicalize(root)?;
    let source = root.join("inbox").join(transfer_id);
    let manifest_path = regular_path(&source.join("manifest.json"), false)?;
    let bytes = fs::read(&manifest_path)?;
    super::prepare::parse_header_checked(&bytes, &digest)?;
    let manifest: NativeManifest = serde_json::from_slice(&bytes)?;
    manifest.validate()?;
    let work = private_directory(&root.join("work"))?;
    let handover = private_directory(&work.join(transfer_id))?;
    sync_directories([&root, &work, &handover].map(PathBuf::as_path))?;
    let ready = handover.join("ready-native.json");
    if let Some(receipt) = read_receipt(&ready)? {
        return manifest.prepared(&handover, receipt, digest);
    }
    let objects = regular_path(&source.join("objects"), true)?;
    let stage = tempfile::Builder::new()
        .prefix("native-")
        .tempdir_in(&handover)?;
    let stage_path = regular_path(stage.path(), true)?;
    let project = private_directory(&stage_path.join("project"))?;
    let attachments = private_directory(&stage_path.join("attachments"))?;
    let sessions = private_directory(&stage_path.join("sessions"))?;
    let history = sessions.join(manifest.history_name()?);
    copy_checked(&objects, &manifest.checkpoint, &history, false)?;
    restore_git(node, &objects, &stage_path, &project, &manifest.git).await?;
    let mut directories = std::collections::BTreeSet::new();
    for item in &manifest.files {
        let file = file_target(&project, &item.path, &mut directories)?;
        copy_checked(
            &objects,
            &Object {
                sha256: item.sha256.clone(),
                size: item.size,
            },
            &file,
            item.executable,
        )?;
    }
    for item in &manifest.attachments {
        let file = file_target(&attachments, &item.path, &mut directories)?;
        copy_checked(
            &objects,
            &Object {
                sha256: item.sha256.clone(),
                size: item.size,
            },
            &file,
            false,
        )?;
    }
    sync_directories(directories.iter().rev().map(PathBuf::as_path))?;
    #[cfg(unix)]
    sync_git_directory_tree(&project.join(".git"))?;
    sync_directories([&project, &attachments, &sessions, &stage_path].map(PathBuf::as_path))?;
    let receipt = Receipt {
        manifest_sha256: format!("{:x}", sha2::digest::Output::<Sha256>::from(digest)),
        stage: stage_path
            .file_name()
            .and_then(OsStr::to_str)
            .ok_or(CheckpointError::Invalid)?
            .to_owned(),
    };
    let mut pending = tempfile::NamedTempFile::new_in(&handover)?;
    serde_json::to_writer(&mut pending, &receipt)?;
    pending.as_file().sync_all()?;
    match pending.persist_noclobber(&ready) {
        Ok(_) => {
            let _ = stage.keep();
            sync_directories([handover.as_path()])?;
            manifest.prepared(&handover, receipt, digest)
        }
        Err(error) if error.error.kind() == io::ErrorKind::AlreadyExists => manifest.prepared(
            &handover,
            read_receipt(&ready)?.ok_or(CheckpointError::Invalid)?,
            digest,
        ),
        Err(error) => Err(error.error.into()),
    }
}

pub(super) fn private_directory(path: &Path) -> Result<PathBuf, CheckpointError> {
    let builder = fs::DirBuilder::new();
    #[cfg(unix)]
    let builder = {
        use std::os::unix::fs::DirBuilderExt as _;
        let mut builder = builder;
        builder.mode(0o700);
        builder
    };
    match builder.create(path) {
        Ok(()) => {}
        Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {}
        Err(error) => return Err(error.into()),
    }
    regular_path(path, true)
}

fn file_target(
    base: &Path,
    path: &str,
    directories: &mut std::collections::BTreeSet<PathBuf>,
) -> Result<PathBuf, CheckpointError> {
    let mut target = base.to_owned();
    if let Some((parents, file)) = path.rsplit_once('/') {
        for parent in parents.split('/') {
            target = private_directory(&target.join(parent))?;
            directories.insert(target.clone());
        }
        Ok(target.join(file))
    } else {
        Ok(target.join(path))
    }
}

fn hex(text: &str) -> bool {
    text.bytes()
        .all(|byte| matches!(byte, b'0'..=b'9' | b'a'..=b'f'))
}

fn is_digest(text: &str) -> bool {
    text.len() == 64 && hex(text)
}

fn copy_checked(
    objects: &Path,
    expected: &Object,
    target: &Path,
    executable: bool,
) -> Result<(), CheckpointError> {
    if !is_digest(&expected.sha256) {
        return Err(CheckpointError::Invalid);
    }
    let source = regular_path(&objects.join(&expected.sha256), false)?;
    let mut options = fs::OpenOptions::new();
    options.create_new(true).write(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt as _;
        options.mode(if executable { 0o700 } else { 0o600 });
    }
    #[cfg(not(unix))]
    let _ = executable;
    let mut file = options.open(target)?;
    if describe_file(&source, &mut file)?.0 != *expected {
        return Err(CheckpointError::Invalid);
    }
    file.sync_all()?;
    Ok(())
}

fn read_receipt(path: &Path) -> Result<Option<Receipt>, CheckpointError> {
    match regular_path(path, false) {
        Ok(path) => Ok(Some(serde_json::from_reader(File::open(path)?)?)),
        Err(CheckpointError::Io(error)) if error.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(error),
    }
}

pub(super) fn sync_directories<'a>(
    directories: impl IntoIterator<Item = &'a Path>,
) -> Result<(), CheckpointError> {
    #[cfg(unix)]
    for directory in directories {
        File::open(directory)?.sync_all()?;
    }
    #[cfg(not(unix))]
    let _ = directories;
    Ok(())
}

#[cfg(unix)]
fn sync_git_directory_tree(path: &Path) -> Result<(), CheckpointError> {
    for entry in fs::read_dir(path)? {
        let entry = entry?;
        if entry.file_type()?.is_dir() {
            sync_git_directory_tree(&entry.path())?;
        }
    }
    File::open(path)?.sync_all()?;
    Ok(())
}

async fn restore_git(
    node: &Path,
    objects: &Path,
    stage: &Path,
    project: &Path,
    git: &GitSnapshot,
) -> Result<(), CheckpointError> {
    let bundle = stage.join("branch.bundle");
    copy_checked(objects, &git.bundle, &bundle, false)?;
    let patch = git
        .index_patch
        .as_ref()
        .map(|descriptor| {
            let patch = stage.join("index.patch");
            copy_checked(objects, descriptor, &patch, false)?;
            Ok::<_, CheckpointError>(patch)
        })
        .transpose()?;

    // Use the exact Git restore used by Nano v1-v3 without letting its Pi
    // importer touch the provider's backing file.
    const SCRIPT: &str = concat!(
        include_str!("../../../../scripts/nano-runtime/nano-harness/transfer-git.js"),
        "\nconst [project, stage, git, bundle, patch] = process.argv.slice(2);\n",
        "await restoreGit(project, stage, JSON.parse(git), bundle, patch || undefined);\n",
    );
    let environment =
        crate::script_runner::script_environment(&crate::search_path::host_environment());
    let result = run_contained(
        &plain_path(node),
        GitRequest {
            cwd: stage,
            args: vec![
                "--input-type=module".into(),
                "-".into(),
                plain_path(project).into_os_string(),
                plain_path(stage).into_os_string(),
                serde_json::to_string(git)?.into(),
                plain_path(&bundle).into_os_string(),
                patch
                    .as_deref()
                    .map(plain_path)
                    .unwrap_or_default()
                    .into_os_string(),
            ],
            stdin: SCRIPT.as_bytes(),
            stdout_limit: STATUS_OUTPUT_LIMIT,
            timeout: WORKTREE_ADD_TIMEOUT,
            access: GitAccess::Read,
        },
        &environment,
    )
    .await
    .map_err(|_| CheckpointError::Preparation)?;
    if !result.success() {
        return Err(CheckpointError::Git);
    }
    // Neither scratch object remains needed once the Git index exists.
    fs::remove_file(bundle)?;
    if let Some(patch) = patch {
        fs::remove_file(patch)?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn claude_target_preflight_accepts_a_fresh_home_and_rejects_a_conflicting_file() {
        let base = tempfile::tempdir().unwrap();
        let base = fs::canonicalize(base.path()).unwrap();
        let home = base.join(".claude");
        let target = home
            .join("projects")
            .join("project-key")
            .join("session.jsonl");
        let staged = base.join("native.jsonl");
        fs::write(&staged, b"original\n").unwrap();
        check_claude_target_path(&home, &target, &staged).unwrap();
        assert!(!home.exists());
        fs::create_dir_all(target.parent().unwrap()).unwrap();
        fs::write(&target, b"original\n").unwrap();
        fs::write(&staged, b"original\nnext\n").unwrap();
        check_claude_target_path(&home, &target, &staged).unwrap();
        let hash = format!("{:x}", Sha256::digest(b"original\nnext\n"));
        assert!(publish_claude_transcript(&staged, &target, &hash).unwrap());
        assert_eq!(fs::read(&target).unwrap(), b"original\nnext\n");
        assert!(!publish_claude_transcript(&staged, &target, &hash).unwrap());
        assert_eq!(fs::read(&staged).unwrap(), b"original\nnext\n");
        fs::write(&staged, b"original\n").unwrap();
        let hash = format!("{:x}", Sha256::digest(b"original\n"));
        assert!(check_claude_target_path(&home, &target, &staged).is_err());
        assert!(publish_claude_transcript(&staged, &target, &hash).is_err());
        // Only the caller with exact accepted ownership can use this path.
        assert_eq!(
            owned_claude_target(&target, &staged).unwrap(),
            Some(target.clone())
        );
        assert_eq!(fs::read(&target).unwrap(), b"original\nnext\n");
        fs::write(&target, b"unrelated\n").unwrap();
        assert!(check_claude_target_path(&home, &target, &staged).is_err());
        assert!(publish_claude_transcript(&staged, &target, &hash).is_err());
        assert!(owned_claude_target(&target, &staged).is_err());
        assert_eq!(fs::read(&target).unwrap(), b"unrelated\n");
    }

    #[cfg(unix)]
    #[test]
    fn antigravity_sidecars_reject_links_without_touching_their_targets() {
        let root = tempfile::tempdir().unwrap();
        let db = root.path().join("chat.db");
        let unrelated = root.path().join("unrelated");
        fs::write(&unrelated, b"preserve").unwrap();
        std::os::unix::fs::symlink(&unrelated, db.with_extension("db-shm")).unwrap();
        assert!(antigravity_sidecars(&db).is_err());
        assert_eq!(fs::read(unrelated).unwrap(), b"preserve");
    }

    #[test]
    fn antigravity_backup_relates_the_vendored_uuid_and_sees_wal_records() {
        let base = tempfile::tempdir().unwrap();
        let base = fs::canonicalize(base.path()).unwrap();
        let source = private_directory(&base.join("conversations")).unwrap();
        let receiver = private_directory(&base.join("snapshot")).unwrap();
        let id = "01992858-7a9b-7b51-8262-430a9956ea75";
        let history = source.join(format!("{id}.db"));
        let db = Connection::open(&history).unwrap();
        db.execute_batch(
            "PRAGMA journal_mode=WAL;
             CREATE TABLE trajectory_meta (trajectory_id TEXT, cascade_id TEXT, trajectory_type INTEGER, source INTEGER);
             CREATE TABLE steps (id INTEGER, value TEXT, has_subtrajectory INTEGER DEFAULT 0);
             CREATE TABLE parent_references (id INTEGER);
             CREATE TABLE battle_mode_infos (id INTEGER);",
        )
        .unwrap();
        db.execute(
            "INSERT INTO trajectory_meta VALUES ('other-key', ?1, 1, 1)",
            [id],
        )
        .unwrap();
        db.execute(
            "INSERT INTO steps (id, value) VALUES (1, 'transfer-marker')",
            [],
        )
        .unwrap();
        let staged = snapshot_antigravity_database(&history, id, &receiver).unwrap();
        let restored = Connection::open(staged).unwrap();
        let marker: String = restored
            .query_row("SELECT value FROM steps WHERE id=1", [], |row| row.get(0))
            .unwrap();
        assert_eq!(marker, "transfer-marker");
        db.execute("INSERT INTO parent_references VALUES (1)", [])
            .unwrap();
        assert!(verify_antigravity_database(&history, id).is_err());
        db.execute("DELETE FROM parent_references", []).unwrap();
        verify_antigravity_database(&history, id).unwrap();
        fs::create_dir_all(base.join("brain").join(id)).unwrap();
        assert!(verify_antigravity_database(&history, id).is_err());
    }
}
