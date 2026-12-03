//! Local host lifecycle for transferring an ordinary Nano session.
//!
//! Each catalog row is bound to a specific ownership generation. Earlier
//! native files remain readable even when the same work later comes back.

use super::{
    FusionTransferFreeze, FusionTransferInfo, FusionTransferRefusal, HarnessKind, OpenAdmission,
    PermissionMode, PersistedSession, SessionSnapshot, SessionStatus, WorkspaceError,
    WorkspaceEventPublisher, WorkspaceHost, chat_files, lock, now_string, validate_session_id,
    verified_project_directory,
};
use crate::state::HostState;
use piui_contracts::native_work::{HistoryFormat, Permission as NativePermission, Producer, Route};
use piui_nano::execution_work::{
    verify_checkpoint, verify_checkpoint_with_fusion, verify_native_checkpoint,
};
use piui_remote_host::identity::{IdentityKey, Spki};
use piui_remote_host::work_transfer::{Handover, OutgoingRecovery, OwnershipStore, WorkId};
use piui_runtime::fusion::model::FusionDocument;
use piui_runtime::fusion::transfer::{
    MAX_TRANSFER_BYTES, Rebase, SettledDocument, derive_session_id, received_mode as pair_mode,
};
use piui_runtime::work_checkpoint::{
    self, AttachmentSource, CheckpointError, FusionCapture, FusionSidekickCapture, NativeCapture,
    PreparedAttachment, PreparedCheckpoint, PreparedFusion, PreparedFusionSidekick,
    capture_git_fusion_work, capture_git_native_work, capture_git_work_v2, preflight_git_work,
};
use piui_runtime::workspace_runtime::NativeTaskStatus;
use piui_runtime::workspace_runtime::{
    antigravity_work_home, claude_work_installation, claude_work_transcript, codex_work_home,
    codex_work_installation, native_work_harness, work_antigravity_command,
};
use rusqlite::{Connection, OpenFlags, OptionalExtension as _, params};
use serde::{Deserialize, Serialize};
use sha2::{Digest as _, Sha256};
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

/// Upper bound for the manifest read back from the private inbox. The signed
/// digest is checked over exactly these bytes before anything is parsed.
const MANIFEST_READ_LIMIT: u64 = 64 * 1024 * 1024;

pub(super) const NOT_LOCAL_OWNER: &str = "WORKSPACE_OWNERSHIP_MOVED";
/// A Git operation or file path the checkpoint cannot carry yet. The connected
/// move command turns it into its own error so the dialog can say what to fix.
pub(crate) const GIT_STATE: &str = "WORK_TRANSFER_GIT_STATE";
const OWNERSHIP_DB: &str = "ownership.sqlite3";
const BINDINGS_DB: &str = "workspace-bindings.sqlite3";
/// Additive table of the person's approvals for incoming transfers. A
/// database created before it existed gains it on its next writable open.
const INTENT_TABLE: &str = "CREATE TABLE IF NOT EXISTS incoming_intent (
    offer_id TEXT PRIMARY KEY,
    pin TEXT NOT NULL,
    data TEXT NOT NULL
);";

fn local_owner_required() -> WorkspaceError {
    WorkspaceError {
        code: NOT_LOCAL_OWNER,
        message: "This session is read-only while its work is being transferred or is owned by another device.",
        recoverable: true,
    }
}

fn unsettled() -> WorkspaceError {
    WorkspaceError {
        code: "WORK_TRANSFER_BUSY",
        message: "Wait for the current Nano turn and resolve queued messages before moving this work.",
        recoverable: true,
    }
}

fn invalid_checkpoint() -> WorkspaceError {
    WorkspaceError {
        code: "WORK_TRANSFER_INCOMPLETE",
        message: "The Nano work checkpoint could not be prepared or verified.",
        recoverable: true,
    }
}

fn unsupported_git_state() -> WorkspaceError {
    WorkspaceError {
        code: GIT_STATE,
        message: "This project has a Git operation or file path that Nano cannot move yet. Finish the operation or rename the file, then try again.",
        recoverable: true,
    }
}

/// The shared capture and preflight decide what is portable. A refused Git
/// state or path is reported as such so the person can fix it; anything else
/// is an incomplete checkpoint.
fn checkpoint_failure(error: CheckpointError) -> WorkspaceError {
    match error {
        CheckpointError::Git | CheckpointError::Invalid => unsupported_git_state(),
        _ => invalid_checkpoint(),
    }
}

/// The mode a source records for work it seals, from the current catalog
/// row. The shared layer has no `workspace-write`, and Nano never launches
/// with it, so it cannot be moved.
fn sealed_mode(mode: PermissionMode) -> Result<work_checkpoint::PermissionMode, WorkspaceError> {
    match mode {
        PermissionMode::ReadOnly => Ok(work_checkpoint::PermissionMode::ReadOnly),
        PermissionMode::Native => Ok(work_checkpoint::PermissionMode::Native),
        PermissionMode::FullAccess => Ok(work_checkpoint::PermissionMode::FullAccess),
        PermissionMode::WorkspaceWrite => Err(WorkspaceError::not_supported()),
    }
}

/// The most this device grants received work: read-only stays read-only, and
/// both native and full-access become the local approval-guarded native mode.
/// A version 1 manifest reaches this as read-only. Nothing the receiving form
/// or a peer message says takes part.
fn received_mode(mode: work_checkpoint::PermissionMode) -> PermissionMode {
    match mode {
        work_checkpoint::PermissionMode::ReadOnly => PermissionMode::ReadOnly,
        work_checkpoint::PermissionMode::WorkspaceWrite => PermissionMode::WorkspaceWrite,
        work_checkpoint::PermissionMode::Native | work_checkpoint::PermissionMode::FullAccess => {
            PermissionMode::Native
        }
    }
}

#[derive(Debug, Eq, PartialEq)]
struct Binding {
    work: WorkId,
    pin: Spki,
    native_id: String,
    generation: u64,
    files: Vec<chat_files::TransferredFile>,
}

/// Everything the person already approved for one incoming transfer, written
/// after local trust and preflight and before the peer-signed release can be
/// accepted. It is never authority by itself: finishing it still needs the
/// exact offer to be owned here, the workspace to be trusted now and the
/// prepared files to verify again.
#[derive(Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct IntentData {
    offer: Handover,
    workspace_id: String,
    permission_mode: PermissionMode,
    native_id: String,
    native_path: String,
    project_path: String,
    attachments: Vec<IntentAttachment>,
    /// The Fusion pair the offer carries (additive: an approval written
    /// before Fusion moves existed has none).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    fusion: Option<IntentFusion>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    native: Option<Producer>,
}

#[derive(Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct IntentAttachment {
    id: String,
    path: String,
}

/// What the person approved for the pair: the prepared journal with the
/// digest it had then, and the sidekick history with the signed mode.
#[derive(Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct IntentFusion {
    journal: String,
    journal_sha256: String,
    sidekick: Option<IntentSidekick>,
}

#[derive(Debug, Eq, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct IntentSidekick {
    session_id: String,
    native_id: String,
    native_path: String,
    /// The wire spelling of the mode the signed manifest names.
    permission_mode: String,
}

#[derive(Debug, Eq, PartialEq)]
struct IncomingIntent {
    pin: Spki,
    data: IntentData,
}

impl IncomingIntent {
    fn new(
        identity: &IdentityKey,
        incoming: &IncomingNanoWork<'_>,
    ) -> Result<Self, WorkspaceError> {
        let text = |path: &Path| {
            path.to_str()
                .map(str::to_owned)
                .ok_or_else(invalid_checkpoint)
        };
        let attachments = incoming
            .prepared
            .attachments
            .iter()
            .map(|item| {
                Ok(IntentAttachment {
                    id: item.id.clone(),
                    path: text(&item.path)?,
                })
            })
            .collect::<Result<Vec<_>, WorkspaceError>>()?;
        let fusion = incoming
            .prepared
            .fusion
            .as_ref()
            .map(|fusion| {
                Ok::<_, WorkspaceError>(IntentFusion {
                    journal: text(&fusion.journal)?,
                    journal_sha256: file_digest(&fusion.journal)?,
                    sidekick: fusion
                        .sidekick
                        .as_ref()
                        .map(|sidekick| {
                            Ok::<_, WorkspaceError>(IntentSidekick {
                                session_id: sidekick.session_id.clone(),
                                native_id: sidekick.native_id.clone(),
                                native_path: text(&sidekick.native_path)?,
                                permission_mode: sidekick.permission_mode.as_str().to_owned(),
                            })
                        })
                        .transpose()?,
                })
            })
            .transpose()?;
        Ok(Self {
            pin: identity.spki().clone(),
            data: IntentData {
                offer: incoming.offer.clone(),
                workspace_id: incoming.local_workspace_id.to_owned(),
                permission_mode: incoming.local_mode(),
                native_id: incoming.prepared.native_id.clone(),
                native_path: text(&incoming.prepared.native_path)?,
                project_path: text(&incoming.prepared.project_path)?,
                attachments,
                fusion,
                native: incoming.prepared.native.clone(),
            },
        })
    }

    /// The checkpoint this approval was written for. `signed` is the mode the
    /// signed manifest names now; the saved approval can only lower it.
    fn prepared(
        &self,
        signed: work_checkpoint::PermissionMode,
        producer: Option<Producer>,
    ) -> Option<PreparedCheckpoint> {
        if self.data.native != producer {
            return None;
        }
        let mode = if self.data.permission_mode == PermissionMode::ReadOnly {
            work_checkpoint::PermissionMode::ReadOnly
        } else {
            signed
        };
        let fusion = match &self.data.fusion {
            Some(fusion) => Some(PreparedFusion {
                journal: PathBuf::from(&fusion.journal),
                sidekick: match &fusion.sidekick {
                    Some(sidekick) => Some(PreparedFusionSidekick {
                        session_id: sidekick.session_id.clone(),
                        native_id: sidekick.native_id.clone(),
                        native_path: PathBuf::from(&sidekick.native_path),
                        permission_mode: work_checkpoint::PermissionMode::parse(
                            &sidekick.permission_mode,
                        )?,
                    }),
                    None => None,
                },
            }),
            None => None,
        };
        Some(PreparedCheckpoint {
            native_id: self.data.native_id.clone(),
            native_path: PathBuf::from(&self.data.native_path),
            project_path: PathBuf::from(&self.data.project_path),
            attachments: self
                .data
                .attachments
                .iter()
                .map(|item| PreparedAttachment {
                    id: item.id.clone(),
                    path: PathBuf::from(&item.path),
                })
                .collect(),
            manifest_sha256: self.data.offer.manifest_sha256,
            permission_mode: mode,
            fusion,
            native: producer,
        })
    }
}

pub(super) struct Bindings {
    root: PathBuf,
    connection: Mutex<Option<Connection>>,
}

impl Bindings {
    pub(super) fn new(app_data_dir: &Path) -> Self {
        let bindings = Self {
            root: app_data_dir.join("nano-execution-host-v1"),
            connection: Mutex::new(None),
        };
        bindings.recover_local_journals();
        bindings
    }

    /// The directory is created only through an explicit connected-host
    /// action. A junction or symbolic replacement cannot redirect it.
    fn private_root(&self) -> Result<PathBuf, WorkspaceError> {
        let parent = self.root.parent().ok_or_else(WorkspaceError::io)?;
        let parent = fs::canonicalize(parent).map_err(|_| WorkspaceError::io())?;
        let name = self.root.file_name().ok_or_else(WorkspaceError::io)?;
        private_directory(&parent, Path::new(name))
    }

    fn existing_root(&self) -> Result<PathBuf, WorkspaceError> {
        let parent = self.root.parent().ok_or_else(local_owner_required)?;
        let parent = fs::canonicalize(parent).map_err(|_| local_owner_required())?;
        let name = self.root.file_name().ok_or_else(local_owner_required)?;
        let path = parent.join(name);
        let metadata = fs::symlink_metadata(&path).map_err(|_| local_owner_required())?;
        if !metadata.is_dir() || fs::canonicalize(&path).ok().as_deref() != Some(&path) {
            return Err(local_owner_required());
        }
        Ok(path)
    }

    /// Roll back interrupted SQLite writes before any offline status read.
    /// Opening an existing journal in read-write mode lets SQLite perform
    /// its own recovery. There is no migration or credential access here.
    fn recover_local_journals(&self) {
        for database in [OWNERSHIP_DB, BINDINGS_DB] {
            let journal_name = format!("{database}-journal");
            if !self.root.join(&journal_name).is_file() {
                continue;
            }
            let Ok(root) = self.existing_root() else {
                return;
            };
            let path = root.join(database);
            if direct_file_or_missing(&root.join(journal_name)).is_err()
                || direct_file_or_missing(&path).is_err()
            {
                continue;
            }
            if let Ok(connection) =
                Connection::open_with_flags(path, OpenFlags::SQLITE_OPEN_READ_WRITE)
            {
                // A query starts recovery if SQLite finds a hot journal.
                // If it fails, later owner checks still fail closed.
                let _ = connection.query_row("SELECT count(*) FROM sqlite_schema", [], |row| {
                    row.get::<_, i64>(0)
                });
            }
        }
    }

    fn read(
        &self,
        session_id: &str,
        native_id: Option<&str>,
    ) -> Result<Option<Binding>, WorkspaceError> {
        self.read_with(|connection| {
            let binding = exact_binding(connection, session_id)?;
            if let Some(binding) = binding {
                // A supplied native identity must stay associated with this row.
                if native_id.is_some_and(|native_id| native_id != binding.native_id) {
                    return Err(local_owner_required());
                }
                return Ok(Some(binding));
            }
            if let Some(native_id) = native_id {
                let alias: bool = connection
                    .query_row(
                        "SELECT EXISTS(SELECT 1 FROM workspace_binding WHERE native_id = ?1)",
                        [native_id],
                        |row| row.get(0),
                    )
                    .map_err(|_| local_owner_required())?;
                if alias {
                    return Err(local_owner_required());
                }
            }
            Ok(None)
        })
    }

    // Old catalog rows stay fenced by their own generation. An incoming
    // transfer may supersede those rows without opening an execution alias.
    fn incoming_binding(
        &self,
        session_id: &str,
        expected: &Binding,
    ) -> Result<Option<Binding>, WorkspaceError> {
        self.read_with(|connection| {
            let exact = exact_binding(connection, session_id)?;
            if exact.as_ref().is_some_and(|binding| binding != expected) {
                return Err(local_owner_required());
            }
            let mut aliases = connection
                .prepare(
                    "SELECT work, pin, generation FROM workspace_binding
                     WHERE native_id = ?1 AND session_id != ?2",
                )
                .map_err(|_| local_owner_required())?;
            let pin = expected.pin.to_text();
            let work = serde_json::to_string(&expected.work).map_err(|_| local_owner_required())?;
            let mut rows = aliases
                .query(params![expected.native_id, session_id])
                .map_err(|_| local_owner_required())?;
            while let Some(row) = rows.next().map_err(|_| local_owner_required())? {
                let generation: String = row.get(2).map_err(|_| local_owner_required())?;
                if row
                    .get::<_, String>(0)
                    .map_err(|_| local_owner_required())?
                    != work
                    || row
                        .get::<_, String>(1)
                        .map_err(|_| local_owner_required())?
                        != pin
                    || generation
                        .parse::<u64>()
                        .map_err(|_| local_owner_required())?
                        >= expected.generation
                {
                    return Err(local_owner_required());
                }
            }
            Ok(exact)
        })
    }

    fn read_with(
        &self,
        query: impl FnOnce(&Connection) -> Result<Option<Binding>, WorkspaceError>,
    ) -> Result<Option<Binding>, WorkspaceError> {
        let cached = lock(&self.connection)?;
        let local_connection;
        let connection = if let Some(connection) = cached.as_ref() {
            connection
        } else {
            let path = self.root.join(BINDINGS_DB);
            match fs::symlink_metadata(&path) {
                Err(error) if error.kind() == io::ErrorKind::NotFound => {
                    if journal_is_absent(&self.root)? {
                        return Ok(None);
                    }
                    return Err(local_owner_required());
                }
                Ok(metadata) if metadata.is_file() => {}
                _ => return Err(local_owner_required()),
            }
            let root = self.existing_root()?;
            local_connection = open_bindings(&root, OpenFlags::SQLITE_OPEN_READ_ONLY)?;
            &local_connection
        };
        query(connection)
    }

    fn bind(&self, session_id: &str, binding: &Binding) -> Result<(), WorkspaceError> {
        self.initialize()?;
        let cached = lock(&self.connection)?;
        let connection = cached.as_ref().ok_or_else(WorkspaceError::io)?;
        if let Some(current) = exact_binding(connection, session_id)? {
            return if &current == binding {
                Ok(())
            } else {
                Err(local_owner_required())
            };
        }
        let work = serde_json::to_string(&binding.work).map_err(|_| WorkspaceError::io())?;
        let files = serde_json::to_string(&binding.files).map_err(|_| WorkspaceError::io())?;
        connection
            .execute(
                "INSERT INTO workspace_binding (session_id, native_id, work, pin, generation, files) VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
                params![
                    session_id,
                    binding.native_id,
                    work,
                    binding.pin.to_text(),
                    binding.generation.to_string(),
                    files,
                ],
            )
            .map_err(|_| WorkspaceError::io())?;
        Ok(())
    }

    /// Persist the approval before the signed release is requested. A repeat
    /// for the same offer is a no-op; a different record for it is refused.
    fn record_intent(&self, intent: &IncomingIntent) -> Result<(), WorkspaceError> {
        self.initialize()?;
        let cached = lock(&self.connection)?;
        let connection = cached.as_ref().ok_or_else(WorkspaceError::io)?;
        connection
            .execute_batch(INTENT_TABLE)
            .map_err(|_| WorkspaceError::io())?;
        let id = intent.data.offer.id.text();
        let pin = intent.pin.to_text();
        let data = serde_json::to_string(&intent.data).map_err(|_| WorkspaceError::io())?;
        let saved: Option<(String, String)> = connection
            .query_row(
                "SELECT pin, data FROM incoming_intent WHERE offer_id=?1",
                [&id],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .optional()
            .map_err(|_| WorkspaceError::io())?;
        if let Some((saved_pin, saved_data)) = saved {
            return if saved_pin == pin && saved_data == data {
                Ok(())
            } else {
                Err(local_owner_required())
            };
        }
        connection
            .execute(
                "INSERT INTO incoming_intent (offer_id, pin, data) VALUES (?1, ?2, ?3)",
                params![id, pin, data],
            )
            .map_err(|_| WorkspaceError::io())?;
        Ok(())
    }

    /// Unfinished approvals in the order they were written. Reading never
    /// creates the journal; a damaged record fails the whole read closed.
    fn intents(&self) -> Result<Vec<IncomingIntent>, WorkspaceError> {
        let cached = lock(&self.connection)?;
        let local_connection;
        let connection = if let Some(connection) = cached.as_ref() {
            connection
        } else {
            let path = self.root.join(BINDINGS_DB);
            match fs::symlink_metadata(&path) {
                Err(error) if error.kind() == io::ErrorKind::NotFound => {
                    if journal_is_absent(&self.root)? {
                        return Ok(Vec::new());
                    }
                    return Err(local_owner_required());
                }
                Ok(metadata) if metadata.is_file() => {}
                _ => return Err(local_owner_required()),
            }
            let root = self.existing_root()?;
            local_connection = open_bindings(&root, OpenFlags::SQLITE_OPEN_READ_ONLY)?;
            &local_connection
        };
        let present: bool = connection
            .query_row(
                "SELECT EXISTS(SELECT 1 FROM sqlite_schema WHERE type='table' AND name='incoming_intent')",
                [],
                |row| row.get(0),
            )
            .map_err(|_| local_owner_required())?;
        if !present {
            return Ok(Vec::new());
        }
        let mut statement = connection
            .prepare("SELECT pin, data FROM incoming_intent ORDER BY rowid")
            .map_err(|_| local_owner_required())?;
        let rows = statement
            .query_map([], |row| {
                Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
            })
            .map_err(|_| local_owner_required())?;
        let mut intents = Vec::new();
        for row in rows {
            let (pin, data) = row.map_err(|_| local_owner_required())?;
            intents.push(IncomingIntent {
                pin: Spki::from_text(&pin).map_err(|_| local_owner_required())?,
                data: serde_json::from_str(&data).map_err(|_| local_owner_required())?,
            });
        }
        Ok(intents)
    }

    /// Forget one approval once its work is bound in the catalog, or once the
    /// source cancelled the offer before it was accepted here.
    fn clear_intent(&self, offer_id: &str) -> Result<(), WorkspaceError> {
        if !matches!(
            fs::symlink_metadata(self.root.join(BINDINGS_DB)),
            Ok(metadata) if metadata.is_file()
        ) {
            return Ok(());
        }
        self.initialize()?;
        let cached = lock(&self.connection)?;
        let connection = cached.as_ref().ok_or_else(WorkspaceError::io)?;
        connection
            .execute_batch(INTENT_TABLE)
            .map_err(|_| WorkspaceError::io())?;
        connection
            .execute("DELETE FROM incoming_intent WHERE offer_id=?1", [offer_id])
            .map_err(|_| WorkspaceError::io())?;
        Ok(())
    }

    /// Initialize the catalog-side journal before ownership can be created.
    /// Existing state never gets repaired into an empty authority map.
    fn initialize(&self) -> Result<PathBuf, WorkspaceError> {
        let root = self.private_root()?;
        let mut cached = lock(&self.connection)?;
        if cached.is_none() {
            *cached = Some(open_bindings(
                &root,
                OpenFlags::SQLITE_OPEN_READ_WRITE | OpenFlags::SQLITE_OPEN_CREATE,
            )?);
        }
        Ok(root)
    }

    /// Whether `pin`'s ownership store durably holds exactly this accepted
    /// offer. It reads the journal without opening it for writing, needs no
    /// identity key or account and is false for a store of another device.
    fn owns_received(&self, pin: &Spki, offer: &Handover) -> Result<bool, WorkspaceError> {
        let path = self.existing_root()?.join(OWNERSHIP_DB);
        direct_file_or_missing(&path)?;
        OwnershipStore::owns_received_at(&path, pin, offer).map_err(|_| local_owner_required())
    }

    pub(super) fn require_owner(
        &self,
        session_id: &str,
        native_id: Option<&str>,
    ) -> Result<(), WorkspaceError> {
        let Some(binding) = self.read(session_id, native_id)? else {
            return Ok(());
        };
        // Reusing a transferred catalog row to create a fresh native runtime
        // would lose the specific native history this binding authorizes.
        if native_id.is_none() {
            return Err(local_owner_required());
        }
        let root = self.existing_root()?;
        let path = root.join(OWNERSHIP_DB);
        direct_file_or_missing(&path)?;
        if OwnershipStore::can_execute_generation_at(
            &path,
            &binding.pin,
            &binding.work,
            binding.generation,
        )
        .unwrap_or(false)
        {
            Ok(())
        } else {
            Err(local_owner_required())
        }
    }
}

/// The text the Fusion broker records for a work id (its canonical JSON).
fn work_key(work: &WorkId) -> Result<String, WorkspaceError> {
    serde_json::to_string(work).map_err(|_| invalid_checkpoint())
}

/// The SHA-256 of a regular private file, as lowercase hex.
fn file_digest(path: &Path) -> Result<String, WorkspaceError> {
    let metadata = fs::symlink_metadata(path).map_err(|_| invalid_checkpoint())?;
    if !metadata.is_file() || metadata.len() > MAX_TRANSFER_BYTES as u64 {
        return Err(invalid_checkpoint());
    }
    Ok(format!(
        "{:x}",
        Sha256::digest(fs::read(path).map_err(|_| invalid_checkpoint())?)
    ))
}

/// The catalog spelling of a mode the signed manifest names.
const fn catalog_mode(mode: work_checkpoint::PermissionMode) -> PermissionMode {
    match mode {
        work_checkpoint::PermissionMode::ReadOnly => PermissionMode::ReadOnly,
        work_checkpoint::PermissionMode::WorkspaceWrite => PermissionMode::WorkspaceWrite,
        work_checkpoint::PermissionMode::Native => PermissionMode::Native,
        work_checkpoint::PermissionMode::FullAccess => PermissionMode::FullAccess,
    }
}

/// The sidekick catalog row a received pair adds, with the journal bound to
/// the ids this device chose.
struct FusionPlan {
    document: FusionDocument,
    sidekick: Option<SidekickRow>,
}

struct SidekickRow {
    id: String,
    native_id: String,
    native_path: PathBuf,
    mode: PermissionMode,
}

/// Everything a destination can decide about a received pair without a
/// network or an account: the journal is the one the signed manifest hashed
/// (re-hashed here), it is settled and lawful, its signed identities and
/// modes are the ones the journal names, and the local modes stay within
/// the sidekick ceiling. The result is deterministic, so a recovery that
/// repeats it binds the same ids.
fn plan_fusion(
    offer: &Handover,
    prepared: &PreparedCheckpoint,
    local_workspace_id: &str,
    approved_digest: Option<&str>,
) -> Result<Option<FusionPlan>, WorkspaceError> {
    let Some(fusion) = &prepared.fusion else {
        return Ok(None);
    };
    let digest = file_digest(&fusion.journal)?;
    if approved_digest.is_some_and(|approved| approved != digest) {
        return Err(invalid_checkpoint());
    }
    let bytes = fs::read(&fusion.journal).map_err(|_| invalid_checkpoint())?;
    if format!("{:x}", Sha256::digest(&bytes)) != digest {
        return Err(invalid_checkpoint());
    }
    let settled = SettledDocument::parse(&bytes).map_err(fusion_refusal)?;
    let (lead_mode, sidekick_mode) = settled.local_modes().map_err(fusion_refusal)?;
    // The signed modes are the ones the journal claims, and become the local
    // modes through the one mapping. Nothing here widens anything.
    if catalog_mode(prepared.permission_mode) != settled.pair().lead.permission_mode
        || pair_mode(settled.pair().lead.permission_mode) != Some(lead_mode)
        || received_mode(prepared.permission_mode) != lead_mode
    {
        return Err(invalid_checkpoint());
    }
    let lead_id = offer.id.text();
    let sidekick = match (&fusion.sidekick, settled.sidekick_session_id()) {
        (Some(signed), Some(journaled)) => {
            let signed_mode = catalog_mode(signed.permission_mode);
            if signed.session_id != journaled
                || signed.native_id == prepared.native_id
                || signed_mode != settled.pair().sidekick.permission_mode
                || pair_mode(signed_mode) != Some(sidekick_mode)
            {
                return Err(invalid_checkpoint());
            }
            Some(SidekickRow {
                id: derive_session_id(&lead_id, "fusion-sidekick"),
                native_id: signed.native_id.clone(),
                native_path: signed.native_path.clone(),
                mode: sidekick_mode,
            })
        }
        (None, None) => None,
        _ => return Err(invalid_checkpoint()),
    };
    let document = settled
        .rebase(&Rebase {
            lead_session_id: lead_id,
            sidekick_session_id: sidekick.as_ref().map(|row| row.id.clone()),
            workspace_id: local_workspace_id.to_owned(),
            lead_mode,
            sidekick_mode,
        })
        .map_err(fusion_refusal)?;
    Ok(Some(FusionPlan { document, sidekick }))
}

fn journal_is_absent(root: &Path) -> Result<bool, WorkspaceError> {
    match fs::symlink_metadata(root.join(OWNERSHIP_DB)) {
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(true),
        Ok(_) => Ok(false),
        Err(_) => Err(local_owner_required()),
    }
}

fn open_bindings(root: &Path, flags: OpenFlags) -> Result<Connection, WorkspaceError> {
    let path = root.join(BINDINGS_DB);
    direct_file_or_missing(&path)?;
    let new = !path.try_exists().map_err(|_| local_owner_required())?;
    if new && (!flags.contains(OpenFlags::SQLITE_OPEN_CREATE) || !journal_is_absent(root)?) {
        return Err(local_owner_required());
    }
    let connection =
        Connection::open_with_flags(path, flags).map_err(|_| local_owner_required())?;
    if flags.contains(OpenFlags::SQLITE_OPEN_READ_WRITE) {
        connection
            .execute_batch("PRAGMA synchronous=EXTRA;")
            .map_err(|_| local_owner_required())?;
    }
    if new {
        connection
            .execute_batch(
                "CREATE TABLE workspace_binding (
                session_id TEXT PRIMARY KEY,
                native_id TEXT NOT NULL,
                work TEXT NOT NULL,
                pin TEXT NOT NULL,
                generation TEXT NOT NULL,
                files TEXT NOT NULL
             );
             CREATE INDEX workspace_binding_native ON workspace_binding(native_id);",
            )
            .map_err(|_| local_owner_required())?;
    } else {
        connection
            .prepare(
                "SELECT session_id, native_id, work, pin, generation, files FROM workspace_binding",
            )
            .map_err(|_| local_owner_required())?;
    }
    if flags.contains(OpenFlags::SQLITE_OPEN_READ_WRITE) {
        connection
            .execute_batch(INTENT_TABLE)
            .map_err(|_| local_owner_required())?;
    }
    Ok(connection)
}

fn exact_binding(
    connection: &Connection,
    session_id: &str,
) -> Result<Option<Binding>, WorkspaceError> {
    let fields: Option<(String, String, String, String, String)> = connection
        .query_row(
            "SELECT native_id, work, pin, generation, files FROM workspace_binding WHERE session_id=?1",
            [session_id],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?, row.get(4)?)),
        )
        .optional()
        .map_err(|_| local_owner_required())?;
    fields
        .map(|(native_id, work, pin, generation, files)| {
            Ok(Binding {
                native_id,
                work: serde_json::from_str(&work).map_err(|_| local_owner_required())?,
                pin: Spki::from_text(&pin).map_err(|_| local_owner_required())?,
                generation: generation.parse().map_err(|_| local_owner_required())?,
                files: serde_json::from_str(&files).map_err(|_| local_owner_required())?,
            })
        })
        .transpose()
}

fn private_directory(parent: &Path, name: &Path) -> Result<PathBuf, WorkspaceError> {
    let path = parent.join(name);
    #[cfg(unix)]
    let builder = {
        let mut builder = fs::DirBuilder::new();
        std::os::unix::fs::DirBuilderExt::mode(&mut builder, 0o700);
        builder
    };
    #[cfg(not(unix))]
    let builder = fs::DirBuilder::new();
    if let Err(error) = builder.create(&path)
        && error.kind() != io::ErrorKind::AlreadyExists
    {
        return Err(WorkspaceError::io());
    }
    let metadata = fs::symlink_metadata(&path).map_err(|_| WorkspaceError::io())?;
    if !metadata.is_dir() || fs::canonicalize(&path).ok().as_deref() != Some(&path) {
        return Err(WorkspaceError::io());
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        if metadata.permissions().mode() & 0o077 != 0 {
            return Err(WorkspaceError::io());
        }
    }
    Ok(path)
}

fn direct_file_or_missing(path: &Path) -> Result<(), WorkspaceError> {
    match fs::symlink_metadata(path) {
        Ok(metadata)
            if metadata.is_file() && fs::canonicalize(path).ok().as_deref() == Some(path) =>
        {
            Ok(())
        }
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(()),
        _ => Err(local_owner_required()),
    }
}

impl WorkspaceHost {
    pub(crate) fn native_move_route(
        &self,
        session_id: &str,
    ) -> Result<Option<Route>, WorkspaceError> {
        let record = self.record(session_id)?;
        Ok(native_history_format(record.harness).map(|format| Route {
            format,
            permission_mode: match record.permission_mode {
                PermissionMode::ReadOnly => NativePermission::ReadOnly,
                PermissionMode::Native => NativePermission::Native,
                PermissionMode::WorkspaceWrite => NativePermission::WorkspaceWrite,
                PermissionMode::FullAccess => NativePermission::FullAccess,
            },
        }))
    }

    pub(super) fn require_execution_owner(
        &self,
        record: &PersistedSession,
    ) -> Result<(), WorkspaceError> {
        if records_transfer_ownership(record) {
            self.inner
                .transfers
                .require_owner(&record.id, record.native_id.as_deref())?;
        }
        Ok(())
    }

    pub(crate) fn local_transfer_recovery(
        &self,
        session_id: &str,
    ) -> Result<Option<OutgoingRecovery>, WorkspaceError> {
        validate_session_id(session_id)?;
        let record = self.record(session_id)?;
        if !records_transfer_ownership(&record) {
            return Ok(None);
        }
        let bindings = &self.inner.transfers;
        let Some(binding) = bindings.read(session_id, record.native_id.as_deref())? else {
            return Ok(None);
        };
        if record.native_id.as_deref() != Some(binding.native_id.as_str()) {
            return Err(local_owner_required());
        }
        let path = bindings.existing_root()?.join(OWNERSHIP_DB);
        direct_file_or_missing(&path)?;
        OwnershipStore::recover_generation_at(
            &path,
            &binding.pin,
            &binding.work,
            binding.generation,
        )
        .map_err(|_| local_owner_required())
    }

    /// After a restart or a lost reply: if the ownership store shows this
    /// session's work as *released* (a durable Sent, not merely an offer that
    /// can still be cancelled), fence its Fusion pair in the broker too.
    /// Idempotent. The ownership store stays the authority; this only makes
    /// the pair's own journal say so. An unsent offer fences nothing here:
    /// the pair is still this device's until the release commits.
    pub(crate) async fn reconcile_fusion_release(&self, session_id: &str) {
        let Ok(Some(recovery)) = self.local_transfer_recovery(session_id) else {
            return;
        };
        if !recovery.released {
            return;
        }
        let Ok(Some(binding)) = self.record(session_id).and_then(|record| {
            self.inner
                .transfers
                .read(session_id, record.native_id.as_deref())
        }) else {
            return;
        };
        // `recover_generation_at` matched the offer of exactly this binding's
        // generation, so the release names the next one.
        self.fence_fusion_release(session_id, &binding.work, binding.generation)
            .await;
    }

    /// Fences the broker's pair for the exact release of `offer_generation`
    /// of `work` (the destination owns the next generation). Idempotent; a
    /// different release already recorded stays refused by the broker.
    pub(crate) async fn fence_fusion_release(
        &self,
        session_id: &str,
        work: &WorkId,
        offer_generation: u64,
    ) {
        let Some(hooks) = self.fusion_hooks() else {
            return;
        };
        if let (Some(generation), Ok(work)) = (offer_generation.checked_add(1), work_key(work)) {
            let _ = hooks
                .mark_transferred(session_id.to_owned(), work, generation)
                .await;
        }
    }

    /// A sealed pair move was cancelled durably and no handle of its freeze
    /// exists any more (a restart, or a freeze this process gave up on): the
    /// pair is usable here again but stays paused until a person resumes it.
    pub(crate) async fn recover_cancelled_fusion(&self, session_id: &str) {
        if let Some(hooks) = self.fusion_hooks() {
            let _ = hooks
                .recover_cancelled_transfer(session_id.to_owned())
                .await;
        }
    }

    pub(crate) fn execution_host_root(&self) -> Result<PathBuf, WorkspaceError> {
        self.inner.transfers.initialize()
    }

    pub(super) fn transferred_file_roots(
        &self,
        record: &PersistedSession,
    ) -> Result<Vec<PathBuf>, WorkspaceError> {
        if records_transfer_ownership(record)
            && let Some(binding) = self
                .inner
                .transfers
                .read(&record.id, record.native_id.as_deref())?
        {
            return self
                .inner
                .chat_files
                .restore_transferred(&record.id, &binding.files);
        }
        Ok(Vec::new())
    }

    pub(super) fn resumed_from_transfer(
        &self,
        record: &PersistedSession,
    ) -> Result<bool, WorkspaceError> {
        Ok(records_transfer_ownership(record)
            && self
                .inner
                .transfers
                .read(&record.id, record.native_id.as_deref())?
                .is_some_and(|binding| binding.generation != 0))
    }

    pub(crate) fn execution_owner_store<'a>(
        &self,
        identity: &'a IdentityKey,
    ) -> Result<OwnershipStore<'a>, WorkspaceError> {
        let path = self.execution_host_root()?.join(OWNERSHIP_DB);
        direct_file_or_missing(&path)?;
        OwnershipStore::open(&path, identity).map_err(|_| local_owner_required())
    }
}

fn records_transfer_ownership(record: &PersistedSession) -> bool {
    record.harness == HarnessKind::Nano || native_history_format(record.harness).is_some()
}

pub(super) fn native_history_format(harness: HarnessKind) -> Option<HistoryFormat> {
    match harness {
        HarnessKind::ClaudeCode => Some(HistoryFormat::ClaudeTranscriptV1),
        HarnessKind::Codex => Some(HistoryFormat::CodexRolloutV1),
        HarnessKind::Acp(agent) if agent.as_str() == "antigravity" => {
            Some(HistoryFormat::AntigravityConversationV1)
        }
        _ => None,
    }
}

fn managed_generation(
    work: &WorkId,
    generation: u64,
) -> Result<work_checkpoint::ManagedGeneration, WorkspaceError> {
    let bytes = serde_json::to_vec(work).map_err(|_| invalid_checkpoint())?;
    Ok(work_checkpoint::ManagedGeneration {
        work: Sha256::digest(bytes).into(),
        generation,
    })
}

pub(crate) struct SealedNanoWork {
    pub offer: Handover,
    pub source: PathBuf,
    /// The frozen Fusion pair that travels in this checkpoint, if any. The
    /// caller releases it after the signed release, cancels it with the
    /// offer, or holds it when the outcome is unknown.
    pub fusion: Option<FusionMove>,
}

/// One Fusion pair held for a move: frozen in the broker (see
/// `piui_runtime::fusion::broker::TransferFreeze`) with the sidekick session
/// it carries. Dropping it cancels the move.
pub(crate) struct FusionMove {
    freeze: FusionTransferFreeze,
    info: FusionTransferInfo,
}

impl FusionMove {
    /// The destination owns the pair: fence it here for good. Never resumes
    /// anything; a failed journal write still leaves it fenced in this process.
    pub(crate) async fn release(self, offer: &Handover) -> Result<(), WorkspaceError> {
        let generation = offer
            .generation
            .checked_add(1)
            .ok_or_else(invalid_checkpoint)?;
        self.freeze
            .release(&work_key(&offer.work_id)?, generation)
            .await
            .map_err(fusion_refusal)
    }

    /// The offer was cancelled: the pair is usable here again.
    pub(crate) async fn cancel(self) {
        let _ = self.freeze.cancel().await;
    }

    /// The outcome is unknown: keep the pair stopped and sealed.
    pub(crate) fn hold(self) {
        self.freeze.hold();
    }
}

/// What a chat is for a move: an ordinary Nano chat, a Fusion lead whose
/// pair may move, or a Fusion lead whose pair may not.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum FusionMoveKind {
    Plain,
    Pair,
    Unsupported,
}

impl WorkspaceHost {
    /// Whether this process can restore a received Fusion pair (the broker
    /// is installed). Only the visible receive dialog advertises it.
    pub(crate) fn supports_fusion_transfer(&self) -> bool {
        self.fusion_hooks().is_some()
    }

    pub(crate) async fn fusion_move_kind(&self, session_id: &str) -> FusionMoveKind {
        let Some(hooks) = self.fusion_hooks() else {
            return FusionMoveKind::Plain;
        };
        match hooks.transfer_info(session_id.to_owned()).await {
            Err(FusionTransferRefusal::NotFusionLead) => FusionMoveKind::Plain,
            Ok(_) => FusionMoveKind::Pair,
            Err(_) => FusionMoveKind::Unsupported,
        }
    }
}

/// An exact move this device already sealed and offered: the signed offer
/// and the immutable checkpoint it names. A retry sends these as they are.
/// Nothing is frozen, stopped or captured again, so it works for a source
/// whose release is already durable and never runs anything locally.
pub(crate) struct SealedRetry {
    pub offer: Handover,
    pub source: PathBuf,
    /// The sealed manifest is a version 3 Fusion pair: the destination must
    /// prove, on the very channel of the retry, that it restores one.
    pub pair: bool,
    pub native: Option<Route>,
}

impl WorkspaceHost {
    /// The sealed checkpoint of `session_id` for exactly `target`, read from
    /// the ownership store and the private source spool. It verifies the
    /// manifest and every named object again. A different target, another
    /// generation or a damaged spool is refused: the ownership store keeps
    /// the work fenced for that offer and nothing is sealed instead.
    pub(crate) async fn sealed_retry(
        &self,
        identity: &IdentityKey,
        session_id: &str,
        target: &Spki,
    ) -> Result<SealedRetry, WorkspaceError> {
        validate_session_id(session_id)?;
        let record = self.record(session_id)?;
        if !records_transfer_ownership(&record)
            || record.run_id.is_some()
            || self.is_fusion_sidekick(session_id)
            || super::external_model_id(record.model.as_ref()).is_some()
        {
            return Err(WorkspaceError::not_supported());
        }
        let native_id = record.native_id.as_deref().ok_or_else(invalid_checkpoint)?;
        let binding = self
            .inner
            .transfers
            .read(session_id, Some(native_id))?
            .ok_or_else(local_owner_required)?;
        let offer = self
            .execution_owner_store(identity)?
            .outgoing(&binding.work)
            .map_err(|_| local_owner_required())?
            .ok_or_else(local_owner_required)?;
        if &offer.target != target
            || &offer.source != identity.spki()
            || offer.work_id != binding.work
            || offer.generation != binding.generation
        {
            return Err(local_owner_required());
        }
        let source = source_parent(&self.execution_host_root()?, &binding.work)?
            .join(digest_text(offer.manifest_sha256));
        let native = if native_history_format(record.harness).is_some() {
            Some(
                verify_native_checkpoint(&source, &offer.manifest_sha256)
                    .await
                    .map_err(|_| invalid_checkpoint())?,
            )
        } else {
            None
        };
        let pair = native.is_none() && sealed_is_pair(&source, &offer.manifest_sha256).await?;
        Ok(SealedRetry {
            offer,
            source,
            pair,
            native,
        })
    }
}

/// Whether a sealed checkpoint carries a Fusion pair. A legacy manifest
/// verifies without the pair-aware check, and only a version 3 manifest needs
/// it, so the legacy check is the discriminator: it never admits a pair.
async fn sealed_is_pair(source: &Path, digest: &[u8; 32]) -> Result<bool, WorkspaceError> {
    if verify_checkpoint(source, digest).await.is_ok() {
        return Ok(false);
    }
    verify_checkpoint_with_fusion(source, digest)
        .await
        .map(|()| true)
        .map_err(|_| invalid_checkpoint())
}

/// The result of waiting for a checkpoint.
pub(crate) enum CheckpointWait {
    /// The person cancelled the wait; nothing was stopped.
    Cancelled,
    /// The work is settled. A Fusion lead carries its frozen pair.
    Ready(Option<FusionMove>),
}

/// A pair that cannot move, or a journal that cannot be adopted, as the
/// shared host error. The broker code never reaches the WebView.
fn fusion_refusal(refusal: FusionTransferRefusal) -> WorkspaceError {
    match refusal {
        FusionTransferRefusal::NotSettled
        | FusionTransferRefusal::Busy
        | FusionTransferRefusal::Changed => unsettled(),
        FusionTransferRefusal::Fenced | FusionTransferRefusal::Conflict => local_owner_required(),
        FusionTransferRefusal::Persist => WorkspaceError::io(),
        FusionTransferRefusal::NotFusionLead
        | FusionTransferRefusal::Unsupported
        | FusionTransferRefusal::Ceiling => WorkspaceError::not_supported(),
        FusionTransferRefusal::Invalid => invalid_checkpoint(),
    }
}

/// The attached workspace is separately approved under the local trust
/// rules. This structure never descends from the relay or the WebView.
pub(crate) struct IncomingNanoWork<'a> {
    pub offer: &'a Handover,
    pub prepared: &'a PreparedCheckpoint,
    pub local_workspace_id: &'a str,
}

impl IncomingNanoWork<'_> {
    /// Derived only from the prepared checkpoint, whose mode comes from the
    /// manifest the signed handover commits to. See `received_mode`.
    fn local_mode(&self) -> PermissionMode {
        match self
            .prepared
            .native
            .as_ref()
            .map(|producer| producer.format)
        {
            Some(HistoryFormat::AntigravityConversationV1) => PermissionMode::Native,
            Some(HistoryFormat::CodexRolloutV1)
                if self.prepared.permission_mode
                    == work_checkpoint::PermissionMode::WorkspaceWrite =>
            {
                PermissionMode::WorkspaceWrite
            }
            Some(_) => PermissionMode::ReadOnly,
            None => received_mode(self.prepared.permission_mode),
        }
    }

    fn native_route(&self) -> Result<Option<Route>, WorkspaceError> {
        let Some(producer) = &self.prepared.native else {
            return Ok(None);
        };
        let permission = NativePermission::parse(self.prepared.permission_mode.as_str())
            .ok_or_else(invalid_checkpoint)?;
        Ok(Some(Route::from_manifest(producer, permission)))
    }
}

impl WorkspaceHost {
    /// Waits for the active turn to leave Running without interrupting it.
    /// Sealing still rechecks the live instance, approvals and writer gate.
    pub(crate) async fn wait_for_nano_work_checkpoint(
        &self,
        session_id: &str,
        cancelled: tokio::sync::oneshot::Receiver<()>,
    ) -> Result<bool, WorkspaceError> {
        validate_session_id(session_id)?;
        let record = self.record(session_id)?;
        if !records_transfer_ownership(&record)
            || record.run_id.is_some()
            || self.is_fusion_sidekick(session_id)
            || self.person_message_epoch(session_id).is_some()
        {
            return Err(WorkspaceError::not_supported());
        }
        let Some((_, state)) = self.live_runtime(session_id)? else {
            // An existing sealed transfer can be retried without a source process.
            return Ok(true);
        };
        if !state.approvals.lock().map_err(|_| unsettled())?.is_empty() {
            return Err(unsettled());
        }
        let turns = state.turns.subscribe();
        drop(state);
        let mut cancelled = cancelled;
        wait_for_idle_turn(turns, &mut cancelled).await
    }

    /// The Fusion-aware start of a move. An ordinary Nano chat waits exactly
    /// as `wait_for_nano_work_checkpoint`. A Fusion lead is frozen in the
    /// broker first (no operation gate is held, see
    /// `FusionBroker::freeze_for_transfer`), then both the lead turn and the
    /// pair settle without anything being interrupted. The cancel of the
    /// person unfreezes the pair and keeps it local.
    pub(crate) async fn begin_nano_work_checkpoint(
        &self,
        session_id: &str,
        cancelled: tokio::sync::oneshot::Receiver<()>,
    ) -> Result<CheckpointWait, WorkspaceError> {
        validate_session_id(session_id)?;
        let info = match self.fusion_hooks() {
            Some(hooks) => match hooks.transfer_info(session_id.to_owned()).await {
                Err(FusionTransferRefusal::NotFusionLead) => None,
                Err(refusal) => return Err(fusion_refusal(refusal)),
                Ok(info) => Some((hooks, info)),
            },
            None => None,
        };
        let Some((hooks, info)) = info else {
            return Ok(
                if self
                    .wait_for_nano_work_checkpoint(session_id, cancelled)
                    .await?
                {
                    CheckpointWait::Ready(None)
                } else {
                    CheckpointWait::Cancelled
                },
            );
        };
        let record = self.record(session_id)?;
        if record.harness != HarnessKind::Nano
            || record.run_id.is_some()
            || super::external_model_id(record.model.as_ref()).is_some()
        {
            return Err(WorkspaceError::not_supported());
        }
        if let Some(sidekick) = &info.sidekick_session_id {
            self.check_move_sidekick(&record, sidekick, &info)?;
        }
        self.wait_for_pending_start(session_id).await;
        let freeze = hooks
            .freeze_for_transfer(session_id.to_owned())
            .await
            .map_err(fusion_refusal)?;
        let fusion = FusionMove { freeze, info };
        let mut cancelled = cancelled;
        loop {
            // The turn of the lead first; a live lead with an approval is not
            // settled, the same as for an ordinary chat.
            if let Some((_, state)) = self.live_runtime(session_id)? {
                if !state.approvals.lock().map_err(|_| unsettled())?.is_empty() {
                    return Err(unsettled());
                }
                let turns = state.turns.subscribe();
                drop(state);
                if !wait_for_idle_turn(turns, &mut cancelled).await? {
                    fusion.cancel().await;
                    return Ok(CheckpointWait::Cancelled);
                }
            }
            // Then the pair: the open round finishes by itself and a queued
            // report may stay queued. Nothing is aborted.
            if !fusion
                .freeze
                .wait_settled(&mut cancelled)
                .await
                .map_err(fusion_refusal)?
            {
                fusion.cancel().await;
                return Ok(CheckpointWait::Cancelled);
            }
            // The person may have sent a message to the lead meanwhile.
            let lead_idle = match self.live_runtime(session_id)? {
                Some((_, state)) => state.turns.borrow().status == SessionStatus::Idle,
                None => true,
            };
            if lead_idle {
                return Ok(CheckpointWait::Ready(Some(fusion)));
            }
        }
    }

    /// The sidekick row a move carries must be the current one of the broker
    /// and agree with the journal: Nano, the project of the lead, the modes
    /// the journal names, nothing queued, no model outside the catalog the
    /// account is entitled to.
    fn check_move_sidekick(
        &self,
        lead: &PersistedSession,
        sidekick_id: &str,
        info: &FusionTransferInfo,
    ) -> Result<PersistedSession, WorkspaceError> {
        validate_session_id(sidekick_id)?;
        let record = self.record(sidekick_id)?;
        if record.harness != HarnessKind::Nano
            || record.run_id.is_some()
            || record.member_id.is_some()
            || record.workspace_id != lead.workspace_id
            || record.permission_mode != info.sidekick_mode
            || lead.permission_mode != info.lead_mode
            || record.materialized != Some(true)
            || record.native_id.is_none()
            || super::external_model_id(record.model.as_ref()).is_some()
            || !self.is_fusion_sidekick(sidekick_id)
            || record.composer.items.iter().any(|item| {
                matches!(
                    item.status,
                    super::composer::Delivery::Queued
                        | super::composer::Delivery::Sending
                        | super::composer::Delivery::Uncertain
                )
            })
        {
            return Err(WorkspaceError::not_supported());
        }
        Ok(record)
    }

    pub(crate) async fn seal_nano_work(
        &self,
        host: &HostState,
        identity: &IdentityKey,
        session_id: &str,
        target: &Spki,
        approved_attachment_ids: &[String],
        checkpoint: (Option<FusionMove>, Option<Route>),
    ) -> Result<SealedNanoWork, WorkspaceError> {
        let (fusion, native_route) = checkpoint;
        if host.safe_mode {
            return Err(WorkspaceError::safe_mode());
        }
        validate_session_id(session_id)?;
        self.wait_for_pending_start(session_id).await;
        let _operation = host.live_runtime_operation_gate.lock().await;
        let record = self.record(session_id)?;
        // An ordinary chat is never a Fusion lead, and a Fusion lead moves
        // only together with its frozen pair.
        if !records_transfer_ownership(&record)
            || record.run_id.is_some()
            || self.is_fusion_sidekick(session_id)
            || self.person_message_epoch(session_id).is_some() != fusion.is_some()
            || super::external_model_id(record.model.as_ref()).is_some()
            || self.native_move_route(session_id)? != native_route
            || native_route.is_some_and(|_| {
                fusion.is_some()
                    || record.profile_id.is_some()
                    || record.thinking_level.is_some()
                    || record.nano_connector
            })
        {
            return Err(WorkspaceError::not_supported());
        }
        let sidekick_record = match &fusion {
            Some(FusionMove { info, .. }) => match &info.sidekick_session_id {
                Some(id) => Some(self.check_move_sidekick(&record, id, info)?),
                None => None,
            },
            None => None,
        };
        let directory = verified_project_directory(host, &record.workspace_id, true)?;
        let native_id = record.native_id.as_deref().ok_or_else(invalid_checkpoint)?;
        let root = self.execution_host_root()?;

        if let Some(binding) = self.inner.transfers.read(session_id, Some(native_id))? {
            let owner = self.execution_owner_store(identity)?;
            if let Some(offer) = owner
                .outgoing(&binding.work)
                .map_err(|_| local_owner_required())?
            {
                if &offer.target != target || offer.generation != binding.generation {
                    return Err(local_owner_required());
                }
                let source =
                    source_parent(&root, &binding.work)?.join(digest_text(offer.manifest_sha256));
                verify_sealed_route(
                    &source,
                    &offer.manifest_sha256,
                    fusion.is_some(),
                    native_route,
                )
                .await?;
                // The sealed manifest already carries the journal. The pair is
                // sealed again only so a later release can fence it.
                if let Some(fusion) = &fusion {
                    fusion.freeze.checkpoint().await.map_err(fusion_refusal)?;
                }
                return Ok(SealedNanoWork {
                    offer,
                    source,
                    fusion,
                });
            }
        }
        self.require_execution_owner(&record)?;
        self.verify_worktree_before_open(session_id, &|workspace| {
            verified_project_directory(host, workspace, true).map_err(WorkspaceError::from)
        })
        .await?;
        let cwd = self.launch_cwd(session_id, &directory)?;
        let sidekick_id = sidekick_record.as_ref().map(|record| record.id.as_str());
        if let Some(sidekick) = &sidekick_record {
            // The sidekick runs in the same folder as its lead, never in a
            // second one the single Git capture would not cover.
            self.require_execution_owner(sidekick)?;
            self.verify_worktree_before_open(&sidekick.id, &|workspace| {
                verified_project_directory(host, workspace, true).map_err(WorkspaceError::from)
            })
            .await?;
            let sidekick_cwd = self.launch_cwd(&sidekick.id, &directory)?;
            if fs::canonicalize(&sidekick_cwd).map_err(|_| invalid_checkpoint())?
                != fs::canonicalize(&cwd).map_err(|_| invalid_checkpoint())?
            {
                return Err(WorkspaceError::not_supported());
            }
        }
        let excluded = std::iter::once(session_id)
            .chain(sidekick_id)
            .collect::<Vec<_>>();
        if self.has_other_project_writer(host, &excluded, &cwd)? {
            return Err(unsettled());
        }
        let (runtime, live) = self.live_runtime(session_id)?.ok_or_else(unsettled)?;
        // Background outbox deliveries use this gate instead of the global
        // one. Holding both makes checking and retiring admission atomic.
        let _composer = live.composer_gate.lock().await;
        let snapshot = runtime.snapshot().await.map_err(|_| unsettled())?;
        if snapshot.status != SessionStatus::Idle
            || snapshot.materialized != Some(true)
            || !snapshot.approvals.is_empty()
            || snapshot
                .tasks
                .iter()
                .any(|task| task.status == NativeTaskStatus::Running)
            || self.record(session_id)?.composer.items.iter().any(|item| {
                matches!(
                    item.status,
                    super::composer::Delivery::Queued
                        | super::composer::Delivery::Sending
                        | super::composer::Delivery::Uncertain
                )
            })
        {
            return Err(unsettled());
        }
        let native_path = snapshot
            .native_path
            .as_deref()
            .or_else(|| {
                native_route
                    .filter(|route| route.format == HistoryFormat::AntigravityConversationV1)
                    .and(record.native_path.as_deref())
            })
            .map(Path::new)
            .ok_or_else(invalid_checkpoint)?;
        let path = fs::canonicalize(native_path).map_err(|_| invalid_checkpoint())?;
        if snapshot.native_id != native_id
            || !matches_native_path(record.native_path.as_deref(), &path)
        {
            return Err(invalid_checkpoint());
        }
        let original_root = fs::canonicalize(self.inner.native_root.join(session_id)).ok();
        let restored_root = root.join("work");
        let (native_producer, source_profile) = if let Some(route) = native_route {
            let profile = if route.format != HistoryFormat::ClaudeTranscriptV1
                && self.resumed_from_transfer(&record)?
            {
                Some(
                    work_checkpoint::managed_native_profile(&root, route.format)
                        .map_err(checkpoint_failure)?,
                )
            } else {
                None
            };
            let producer = match route.format {
                HistoryFormat::ClaudeTranscriptV1 => {
                    let expected = claude_work_transcript(&cwd, native_id)
                        .map_err(|_| invalid_checkpoint())?;
                    if fs::canonicalize(&expected).map_err(|_| invalid_checkpoint())? != path {
                        return Err(invalid_checkpoint());
                    }
                    work_checkpoint::verify_claude_transcript(&path, native_id)
                        .map_err(checkpoint_failure)?;
                    claude_work_installation(&root)
                        .await
                        .map_err(|_| WorkspaceError::not_supported())?
                }
                HistoryFormat::CodexRolloutV1 => {
                    let store = if let Some(profile) = &profile {
                        profile.clone()
                    } else {
                        codex_work_home().map_err(|_| invalid_checkpoint())?
                    };
                    if !path.starts_with(store.join("sessions")) {
                        return Err(invalid_checkpoint());
                    }
                    let mut producer = codex_work_installation(&root, profile.as_deref())
                        .await
                        .map_err(|_| WorkspaceError::not_supported())?;
                    producer.rollout_file_name = path
                        .file_name()
                        .and_then(|name| name.to_str())
                        .map(str::to_owned);
                    work_checkpoint::verify_codex_rollout(&path, &producer, native_id)
                        .map_err(checkpoint_failure)?;
                    producer
                }
                HistoryFormat::AntigravityConversationV1 => {
                    let home = antigravity_work_home().map_err(|_| invalid_checkpoint())?;
                    let directory = path
                        .parent()
                        .and_then(Path::parent)
                        .ok_or_else(invalid_checkpoint)?;
                    if !match &profile {
                        Some(profile) => profile == directory,
                        None => ["antigravity", "antigravity-cli"].iter().any(|name| {
                            fs::canonicalize(home.join(name)).ok().as_deref() == Some(directory)
                        }),
                    } || path
                        .parent()
                        .and_then(Path::file_name)
                        .and_then(|name| name.to_str())
                        != Some("conversations")
                    {
                        return Err(invalid_checkpoint());
                    }
                    let (stock, producer) = work_antigravity_command(directory)
                        .map_err(|_| WorkspaceError::not_supported())?;
                    let agent = record.harness.acp_agent().ok_or_else(invalid_checkpoint)?;
                    let configured = self.acp_launch(agent).await?;
                    if configured.command.program != stock.command.program {
                        return Err(WorkspaceError::not_supported());
                    }
                    work_checkpoint::verify_antigravity_database(&path, native_id)
                        .map_err(checkpoint_failure)?;
                    producer
                }
            };
            (Some(producer), profile)
        } else {
            if !original_root.is_some_and(|root| path.starts_with(root))
                && !path.starts_with(&restored_root)
            {
                return Err(invalid_checkpoint());
            }
            (None, None)
        };
        // The sidekick: settled in its own native history. A live one is
        // idle with nothing pending; a closed one is read from its row.
        let sidekick_live = match &sidekick_record {
            Some(sidekick) => self.live_runtime(&sidekick.id)?,
            None => None,
        };
        let sidekick_checkpoint = match &sidekick_record {
            Some(sidekick) => {
                let _ = &sidekick_live;
                let sidekick_native = sidekick
                    .native_id
                    .as_deref()
                    .ok_or_else(invalid_checkpoint)?;
                let observed = match &sidekick_live {
                    Some((runtime, state)) => {
                        let snapshot = runtime.snapshot().await.map_err(|_| unsettled())?;
                        if snapshot.status != SessionStatus::Idle
                            || snapshot.materialized != Some(true)
                            || !snapshot.approvals.is_empty()
                            || !state.approvals.lock().map_err(|_| unsettled())?.is_empty()
                            || snapshot
                                .tasks
                                .iter()
                                .any(|task| task.status == NativeTaskStatus::Running)
                            || snapshot.native_id != sidekick_native
                        {
                            return Err(unsettled());
                        }
                        snapshot.native_path
                    }
                    None => sidekick.native_path.clone(),
                };
                let sidekick_path = fs::canonicalize(
                    observed
                        .as_deref()
                        .map(Path::new)
                        .ok_or_else(invalid_checkpoint)?,
                )
                .map_err(|_| invalid_checkpoint())?;
                let sidekick_original =
                    fs::canonicalize(self.inner.native_root.join(&sidekick.id)).ok();
                if !matches_native_path(sidekick.native_path.as_deref(), &sidekick_path)
                    || !sidekick_path.is_file()
                    || sidekick_path == path
                    || (!sidekick_original.is_some_and(|root| sidekick_path.starts_with(root))
                        && !sidekick_path.starts_with(&restored_root))
                {
                    return Err(invalid_checkpoint());
                }
                Some((
                    sidekick.id.clone(),
                    sidekick_native.to_owned(),
                    sidekick_path,
                ))
            }
            None => None,
        };
        // The mode is bound into the signed manifest from the current catalog
        // row. A mode the shared layer cannot express is refused here, before
        // anything is stopped.
        let mode = match native_route {
            Some(route) => route.permission_mode.into(),
            None => sealed_mode(self.record(session_id)?.permission_mode)?,
        };
        let git = self.inner.tools.git()?;
        // The shared read-only look at the Git state before anything is
        // stopped. An unsupported rebase, merge or path must leave the live
        // process running. It does not replace the capture below, which stays
        // the authority after the process has stopped.
        preflight_git_work(&git, &cwd)
            .await
            .map_err(checkpoint_failure)?;
        let transferred_roots = self.transferred_file_roots(&record)?;
        if native_route.is_some() {
            self.inner
                .chat_files
                .require_all_transfer_files(session_id, approved_attachment_ids)?;
        }
        let approved = self.inner.chat_files.transfer_files(
            session_id,
            &cwd,
            &transferred_roots,
            approved_attachment_ids,
        )?;

        let binding = match self.inner.transfers.read(session_id, Some(native_id))? {
            Some(binding) => binding,
            None => {
                let store = self.execution_owner_store(identity)?;
                let work = store.create_work().map_err(|_| local_owner_required())?;
                let binding = Binding {
                    work,
                    native_id: native_id.to_owned(),
                    pin: identity.spki().clone(),
                    generation: 0,
                    files: Vec::new(),
                };
                self.inner.transfers.bind(session_id, &binding)?;
                binding
            }
        };
        // One signed work id and generation fence both catalog rows: the
        // sidekick row is bound to the same ownership as its lead.
        if let Some((sidekick_session, sidekick_native, _)) = &sidekick_checkpoint {
            self.inner.transfers.bind(
                sidekick_session,
                &Binding {
                    work: binding.work.clone(),
                    pin: binding.pin.clone(),
                    native_id: sidekick_native.clone(),
                    generation: binding.generation,
                    files: Vec::new(),
                },
            )?;
        }
        let parent = source_parent(&root, &binding.work)?;
        let staging = tempfile::tempdir_in(&parent).map_err(|_| invalid_checkpoint())?;
        let attachment_staging = tempfile::tempdir_in(&parent).map_err(|_| invalid_checkpoint())?;
        let attached = chat_files::copy_transfer_files(approved, attachment_staging.path())?;
        let attachments = attached
            .iter()
            .map(|item| AttachmentSource {
                id: &item.id,
                path: &item.portable_path,
                source: &item.source,
            })
            .collect::<Vec<_>>();
        let sidekick_mode = match &sidekick_record {
            Some(sidekick) => Some(sealed_mode(sidekick.permission_mode)?),
            None => None,
        };
        // The ordinary close waits for the actual native disposal and the
        // contained process tree. A failure never authorizes an offer. The
        // sidekick is closed first, the lead after it, each by its own proof.
        if let Some((sidekick_session, _, _)) = &sidekick_checkpoint {
            let live = self.live_runtime(sidekick_session)?;
            if live.is_some() {
                self.close_session_runtime(
                    sidekick_session,
                    live.as_ref().map(|(runtime, _)| runtime),
                )
                .await?;
            }
        }
        self.close_session_runtime(session_id, Some(&runtime))
            .await?;
        let sealed = match (
            &fusion,
            &sidekick_checkpoint,
            native_route.zip(native_producer.as_ref()),
        ) {
            (None, _, Some((route, producer))) => {
                if let Some(profile) = &source_profile {
                    work_checkpoint::retire_managed_native_history(
                        profile,
                        producer,
                        native_id,
                        &path,
                        managed_generation(&binding.work, binding.generation)?,
                    )
                    .map_err(checkpoint_failure)?;
                }
                let source = match route.format {
                    HistoryFormat::ClaudeTranscriptV1 => {
                        work_checkpoint::verify_claude_transcript(&path, native_id)
                            .map_err(checkpoint_failure)?;
                        path.clone()
                    }
                    HistoryFormat::CodexRolloutV1 => {
                        work_checkpoint::verify_codex_rollout(&path, producer, native_id)
                            .map_err(checkpoint_failure)?;
                        path.clone()
                    }
                    HistoryFormat::AntigravityConversationV1 => {
                        work_checkpoint::snapshot_antigravity_database(
                            &path,
                            native_id,
                            attachment_staging.path(),
                        )
                        .map_err(checkpoint_failure)?
                    }
                };
                capture_git_native_work(
                    &git,
                    &cwd,
                    NativeCapture {
                        producer,
                        permission_mode: route.permission_mode,
                        native_id,
                        history: &source,
                    },
                    &attachments,
                    staging.path(),
                )
                .await
                .map_err(checkpoint_failure)?
            }
            (Some(fusion), sidekick, None) => {
                // The journal is exported after both sessions are closed and
                // before Git is read: one quiescent pair, one capture.
                let export = fusion.freeze.checkpoint().await.map_err(fusion_refusal)?;
                if sidekick.as_ref().map(|(id, _, _)| id.as_str())
                    != export.sidekick_session_id.as_deref()
                    || export.lead_session_id != session_id
                {
                    return Err(unsettled());
                }
                let sidekick_capture = match (sidekick, sidekick_mode) {
                    (Some((id, sidekick_native, sidekick_path)), Some(sidekick_mode)) => {
                        Some(FusionSidekickCapture {
                            session_id: id,
                            native_id: sidekick_native,
                            history: sidekick_path,
                            permission_mode: sidekick_mode,
                        })
                    }
                    _ => None,
                };
                let capture = FusionCapture {
                    journal: &export.journal,
                    sidekick: sidekick_capture,
                };
                let sealed = capture_git_fusion_work(
                    &git,
                    &cwd,
                    native_id,
                    &path,
                    &attachments,
                    staging.path(),
                    mode,
                    &capture,
                )
                .await
                .map_err(checkpoint_failure)?;
                // Nothing in the pair changed while Git and both histories
                // were read; otherwise the move is cancelled.
                fusion
                    .freeze
                    .verify_unchanged()
                    .await
                    .map_err(fusion_refusal)?;
                sealed
            }
            (None, _, None) => capture_git_work_v2(
                &git,
                &cwd,
                native_id,
                &path,
                &attachments,
                staging.path(),
                mode,
            )
            .await
            .map_err(checkpoint_failure)?,
            _ => return Err(invalid_checkpoint()),
        };
        let source = parent.join(digest_text(sealed.manifest_sha256));
        if source.try_exists().map_err(|_| invalid_checkpoint())? {
            verify_sealed_route(
                &source,
                &sealed.manifest_sha256,
                fusion.is_some(),
                native_route,
            )
            .await?;
        } else {
            fs::rename(staging.path(), &source).map_err(|_| invalid_checkpoint())?;
            #[cfg(unix)]
            fs::File::open(&parent)
                .and_then(|file| file.sync_all())
                .map_err(|_| invalid_checkpoint())?;
        }
        let mut owner = self.execution_owner_store(identity)?;
        let offer = owner
            .offer(&binding.work, target, sealed.manifest_sha256)
            .map_err(|_| local_owner_required())?;
        Ok(SealedNanoWork {
            offer,
            source,
            fusion,
        })
    }

    /// Whether a session outside `own` (the chat being moved and, for a
    /// Fusion pair, its sidekick) may write into the same folder.
    fn has_other_project_writer(
        &self,
        host: &HostState,
        own: &[&str],
        cwd: &Path,
    ) -> Result<bool, WorkspaceError> {
        let active = lock(&self.inner.live)?.keys().cloned().collect::<Vec<_>>();
        let starting = lock(&self.inner.starting)?
            .iter()
            .map(|(id, slot)| (id.clone(), slot.workspace_id.clone()))
            .collect::<Vec<_>>();
        let mut writers = std::collections::BTreeMap::new();
        for other in active
            .into_iter()
            .filter(|other| !own.contains(&other.as_str()))
        {
            let record = self.record(&other)?;
            writers.insert(other, record.workspace_id);
        }
        writers.extend(
            starting
                .into_iter()
                .filter(|(id, _)| !own.contains(&id.as_str())),
        );
        let cwd = fs::canonicalize(cwd).map_err(|_| invalid_checkpoint())?;
        for (other, workspace) in writers {
            let directory = verified_project_directory(host, &workspace, true)?;
            let other = self.launch_cwd(&other, &directory)?;
            let other = fs::canonicalize(other).map_err(|_| invalid_checkpoint())?;
            if cwd.starts_with(&other) || other.starts_with(&cwd) {
                return Ok(true);
            }
        }
        Ok(false)
    }

    /// Bind the prepared native file to the exact accepted generation, then
    /// resume via the normal verified Desktop runtime. Repeating an activation
    /// uses the same catalog row and the existing native start reservation.
    pub(crate) async fn register_incoming_nano_work(
        &self,
        host: &HostState,
        identity: &IdentityKey,
        incoming: IncomingNanoWork<'_>,
        publisher: WorkspaceEventPublisher,
        operation: Option<tokio::sync::MutexGuard<'_, ()>>,
    ) -> Result<SessionSnapshot, WorkspaceError> {
        let id = incoming.offer.id.text();
        if let Some(route) = incoming.native_route()? {
            work_checkpoint::preflight_native_route(&self.execution_host_root()?, route, true)
                .await
                .map_err(checkpoint_failure)?;
        }
        let authorize = |workspace: &str| {
            verified_project_directory(host, workspace, true).map_err(WorkspaceError::from)
        };
        let pending = {
            let _operation = match operation {
                Some(gate) => gate,
                None => host.live_runtime_operation_gate.lock().await,
            };
            let approved = self.approved_journal_digest(&incoming)?;
            let directory = self
                .adopt_approved_nano_work(host, identity.spki(), &incoming, approved.as_deref())
                .await?;
            match self.prepare_open(&directory, &id, publisher.clone())? {
                OpenAdmission::Live => return self.snapshot(&id).await,
                pending => pending,
            }
        };
        match pending {
            OpenAdmission::Reserved(pending) => {
                self.start_outside_gate(&host.live_runtime_operation_gate, &authorize, *pending)
                    .await
            }
            OpenAdmission::Starting(finished) => {
                super::wait_for_starts(vec![finished]).await;
                self.open_session(
                    &host.live_runtime_operation_gate,
                    &authorize,
                    &id,
                    publisher,
                )
                .await
            }
            OpenAdmission::Live => Err(WorkspaceError::conflict()),
        }
    }

    /// The journal digest the person approved for this offer, while its
    /// approval still exists (it is cleared once the pair is adopted). An
    /// ordinary transfer reads nothing. A pair whose approval names no pair is
    /// refused. With no approval left, an earlier run adopted it already.
    fn approved_journal_digest(
        &self,
        incoming: &IncomingNanoWork<'_>,
    ) -> Result<Option<String>, WorkspaceError> {
        if incoming.prepared.fusion.is_none() {
            return Ok(None);
        }
        let Some(intent) = self
            .inner
            .transfers
            .intents()?
            .into_iter()
            .find(|intent| intent.data.offer == *incoming.offer)
        else {
            return Ok(None);
        };
        match intent.data.fusion {
            Some(fusion) => Ok(Some(fusion.journal_sha256)),
            None => Err(invalid_checkpoint()),
        }
    }

    /// The id of the sidekick row of a received pair that this device already
    /// adopted for exactly this offer: the same signed work and generation on
    /// both rows, and every field of the row the plan derives. A retried
    /// transfer of an adopted pair may find that sidekick live. Nothing else
    /// counts, so another writer in the folder still refuses.
    fn adopted_sidekick_id(
        &self,
        offer: &Handover,
        plan: Option<&FusionPlan>,
        workspace_id: &str,
    ) -> Option<String> {
        let row = plan?.sidekick.as_ref()?;
        let generation = offer.generation.checked_add(1)?;
        let bound = |session: &str, native_id: &str| {
            self.inner
                .transfers
                .read(session, Some(native_id))
                .ok()
                .flatten()
                .is_some_and(|binding| {
                    binding.work == offer.work_id
                        && binding.generation == generation
                        && binding.native_id == native_id
                })
        };
        let lead = self.record(&offer.id.text()).ok()?;
        let sidekick = self.record(&row.id).ok()?;
        (lead.harness == HarnessKind::Nano
            && lead.workspace_id == workspace_id
            && bound(&lead.id, lead.native_id.as_deref()?)
            && sidekick.harness == HarnessKind::Nano
            && sidekick.native_id.as_deref() == Some(row.native_id.as_str())
            && matches_native_path(sidekick.native_path.as_deref(), &row.native_path)
            && sidekick.workspace_id == workspace_id
            && sidekick.permission_mode == row.mode
            && bound(&sidekick.id, &row.native_id))
        .then(|| row.id.clone())
    }

    /// Bind the exact accepted generation to its catalog row and insert the
    /// row, without starting anything. The caller holds the operation gate.
    /// Every step is repeatable: the same binding, a matching row and an
    /// already cleared approval all count as done, so a crash between any two
    /// steps is finished by running it again. The approval is cleared last.
    ///
    /// `pin` is the device identity the ownership store belongs to. It is a
    /// public key, so this works without an account, a key or a network.
    #[cfg(test)]
    async fn adopt_incoming_nano_work(
        &self,
        host: &HostState,
        pin: &Spki,
        incoming: &IncomingNanoWork<'_>,
    ) -> Result<piui_platform::ProjectDirectory, WorkspaceError> {
        self.adopt_approved_nano_work(host, pin, incoming, None)
            .await
    }

    /// `adopt_incoming_nano_work` for a pair whose journal the person already
    /// approved: `approved_journal` is the SHA-256 recorded in the intent, and
    /// the journal file on disk must still hash to exactly it.
    async fn adopt_approved_nano_work(
        &self,
        host: &HostState,
        pin: &Spki,
        incoming: &IncomingNanoWork<'_>,
        approved_journal: Option<&str>,
    ) -> Result<piui_platform::ProjectDirectory, WorkspaceError> {
        if host.safe_mode {
            return Err(WorkspaceError::safe_mode());
        }
        let IncomingNanoWork {
            offer,
            prepared,
            local_workspace_id,
        } = *incoming;
        let permission_mode = incoming.local_mode();
        if offer.target != *pin || offer.manifest_sha256 != prepared.manifest_sha256 {
            return Err(invalid_checkpoint());
        }
        let id = offer.id.text();
        let directory = verified_project_directory(host, local_workspace_id, true)
            .map_err(WorkspaceError::from)?;
        let (native, files) =
            self.verify_prepared_nano_work(offer, prepared, directory.canonical_path())?;
        let harness = match prepared.native.as_ref().map(|producer| producer.format) {
            None => HarnessKind::Nano,
            Some(format) => native_work_harness(format).map_err(|_| invalid_checkpoint())?,
        };
        let existing = self.record(&id).ok();
        // A Fusion pair: everything it needs is decided before anything is
        // written, and its journal is adopted before either session can run.
        let plan = plan_fusion(offer, prepared, local_workspace_id, approved_journal)?;
        let sidekick = self.adopted_sidekick_id(offer, plan.as_ref(), local_workspace_id);
        let own = std::iter::once(id.as_str())
            .chain(sidekick.as_deref())
            .collect::<Vec<_>>();
        if self.live_runtime(&id)?.is_none()
            && self.has_other_project_writer(host, &own, directory.canonical_path())?
        {
            return Err(unsettled());
        }
        if !self.inner.transfers.owns_received(pin, offer)? {
            return Err(local_owner_required());
        }
        let generation = offer
            .generation
            .checked_add(1)
            .ok_or_else(invalid_checkpoint)?;
        let (native, preserve_claude) =
            self.check_incoming_native_target(incoming, native, &files)?;
        if let Some(plan) = &plan {
            let existing_sidekick = match &plan.sidekick {
                Some(row) => self.record(&row.id).ok(),
                None => None,
            };
            if let (Some(row), Some(existing)) = (&plan.sidekick, &existing_sidekick)
                && (existing.harness != HarnessKind::Nano
                    || existing.native_id.as_deref() != Some(&row.native_id)
                    || !matches_native_path(existing.native_path.as_deref(), &row.native_path)
                    || existing.workspace_id != local_workspace_id
                    || existing.permission_mode != row.mode)
            {
                return Err(local_owner_required());
            }
            let hooks = self
                .fusion_hooks()
                .ok_or_else(WorkspaceError::not_supported)?;
            hooks
                .import_transferred(plan.document.clone())
                .await
                .map_err(fusion_refusal)?;
        }
        let binding = Binding {
            work: offer.work_id.clone(),
            pin: pin.clone(),
            native_id: prepared.native_id.clone(),
            generation,
            files,
        };
        let native = if let Some(producer) = &prepared.native {
            if producer.format == HistoryFormat::ClaudeTranscriptV1 {
                if preserve_claude {
                    native
                } else {
                    work_checkpoint::install_claude_transcript(prepared)
                        .map_err(checkpoint_failure)?
                }
            } else {
                let profile = work_checkpoint::managed_native_profile(
                    &self.execution_host_root()?,
                    producer.format,
                )
                .map_err(checkpoint_failure)?;
                work_checkpoint::install_managed_native_transfer(
                    prepared,
                    &profile,
                    managed_generation(&offer.work_id, generation)?,
                )
                .map_err(checkpoint_failure)?
            }
        } else {
            native
        };
        let native_path = native.to_str().ok_or_else(invalid_checkpoint)?.to_owned();
        self.inner.transfers.bind(&id, &binding)?;
        // The sidekick row gets the same signed work and generation, so one
        // ownership fence covers both rows.
        if let Some(row) = plan.as_ref().and_then(|plan| plan.sidekick.as_ref()) {
            self.inner.transfers.bind(
                &row.id,
                &Binding {
                    work: offer.work_id.clone(),
                    pin: pin.clone(),
                    native_id: row.native_id.clone(),
                    generation,
                    files: Vec::new(),
                },
            )?;
        }
        let lead_title = existing
            .as_ref()
            .map_or_else(|| self.generated_title(harness), |row| row.title.clone());
        if existing.is_none() {
            self.insert_record(PersistedSession {
                composer: Default::default(),
                usage: Vec::new(),
                id: id.clone(),
                workspace_id: local_workspace_id.to_owned(),
                harness,
                title: lead_title.clone(),
                updated_at: now_string(),
                model: None,
                nano_connector: false,
                thinking_level: None,
                permission_mode,
                profile_id: None,
                run_id: None,
                member_id: None,
                native_id: Some(prepared.native_id.clone()),
                native_path: Some(native_path),
                revision: 0,
                materialized: Some(true),
            })?;
        }
        if let Some(plan) = &plan
            && let Some(row) = &plan.sidekick
            && self.record(&row.id).is_err()
        {
            let role = &plan.document.pair.sidekick;
            let native_path = fs::canonicalize(&row.native_path)
                .map_err(|_| invalid_checkpoint())?
                .to_str()
                .ok_or_else(invalid_checkpoint)?
                .to_owned();
            self.insert_record(PersistedSession {
                composer: Default::default(),
                usage: Vec::new(),
                id: row.id.clone(),
                workspace_id: local_workspace_id.to_owned(),
                harness: HarnessKind::Nano,
                title: format!("Sidekick · {lead_title}"),
                updated_at: now_string(),
                model: role.model.clone(),
                nano_connector: false,
                thinking_level: role.thinking_level.clone(),
                permission_mode: row.mode,
                profile_id: None,
                run_id: None,
                member_id: None,
                native_id: Some(row.native_id.clone()),
                native_path: Some(native_path),
                revision: 0,
                materialized: Some(true),
            })?;
        }
        self.inner.transfers.clear_intent(&id)?;
        Ok(directory)
    }

    /// Write what the person approved for this exact offer. Call it after
    /// local trust and `preflight_incoming_nano_work`, and before the channel
    /// asks the peer for its signed release.
    pub(crate) async fn record_incoming_nano_intent(
        &self,
        host: &HostState,
        identity: &IdentityKey,
        incoming: &IncomingNanoWork<'_>,
    ) -> Result<(), WorkspaceError> {
        let _operation = host.live_runtime_operation_gate.lock().await;
        self.record_incoming_nano_intent_locked(host, identity, incoming)
    }

    /// The caller holds the operation gate from this recheck through receipt
    /// of the signed release for a native offer.
    pub(crate) fn record_incoming_nano_intent_locked(
        &self,
        host: &HostState,
        identity: &IdentityKey,
        incoming: &IncomingNanoWork<'_>,
    ) -> Result<(), WorkspaceError> {
        if host.safe_mode {
            return Err(WorkspaceError::safe_mode());
        }
        if incoming.offer.target != *identity.spki()
            || incoming.offer.manifest_sha256 != incoming.prepared.manifest_sha256
        {
            return Err(invalid_checkpoint());
        }
        let directory = verified_project_directory(host, incoming.local_workspace_id, true)
            .map_err(WorkspaceError::from)?;
        let (native, files) = self.verify_prepared_nano_work(
            incoming.offer,
            incoming.prepared,
            directory.canonical_path(),
        )?;
        self.check_incoming_native_target(incoming, native, &files)?;
        if incoming.prepared.native.is_some()
            && self.has_other_project_writer(
                host,
                &[&incoming.offer.id.text()],
                directory.canonical_path(),
            )?
        {
            return Err(unsettled());
        }
        self.inner
            .transfers
            .record_intent(&IncomingIntent::new(identity, incoming)?)
    }

    fn check_incoming_native_target(
        &self,
        incoming: &IncomingNanoWork<'_>,
        staged: PathBuf,
        files: &[chat_files::TransferredFile],
    ) -> Result<(PathBuf, bool), WorkspaceError> {
        let IncomingNanoWork {
            offer,
            prepared,
            local_workspace_id,
        } = *incoming;
        let generation = offer
            .generation
            .checked_add(1)
            .ok_or_else(invalid_checkpoint)?;
        let id = offer.id.text();
        let binding = self.inner.transfers.incoming_binding(
            &id,
            &Binding {
                work: offer.work_id.clone(),
                pin: offer.target.clone(),
                native_id: prepared.native_id.clone(),
                generation,
                files: files.to_vec(),
            },
        )?;
        if let Some(sidekick) = prepared
            .fusion
            .as_ref()
            .and_then(|pair| pair.sidekick.as_ref())
        {
            self.inner.transfers.incoming_binding(
                &derive_session_id(&id, "fusion-sidekick"),
                &Binding {
                    work: offer.work_id.clone(),
                    pin: offer.target.clone(),
                    native_id: sidekick.native_id.clone(),
                    generation,
                    files: Vec::new(),
                },
            )?;
        }
        let (harness, target, preserve_claude) = match &prepared.native {
            None => (HarnessKind::Nano, staged, false),
            Some(provider) => {
                let harness =
                    native_work_harness(provider.format).map_err(|_| invalid_checkpoint())?;
                let target = if provider.format == HistoryFormat::ClaudeTranscriptV1 {
                    if binding.is_some()
                        && self.inner.transfers.owns_received(&offer.target, offer)?
                        && let Some(path) = work_checkpoint::owned_claude_transcript(prepared)
                            .map_err(checkpoint_failure)?
                    {
                        (path, true)
                    } else {
                        (
                            work_checkpoint::check_claude_transcript_target(prepared)
                                .map_err(checkpoint_failure)?,
                            false,
                        )
                    }
                } else {
                    let profile = work_checkpoint::managed_native_profile(
                        &self.execution_host_root()?,
                        provider.format,
                    )
                    .map_err(checkpoint_failure)?;
                    (
                        work_checkpoint::check_managed_native_transfer(
                            prepared,
                            &profile,
                            managed_generation(&offer.work_id, generation)?,
                        )
                        .map_err(checkpoint_failure)?,
                        false,
                    )
                };
                (harness, target.0, target.1)
            }
        };
        target.to_str().ok_or_else(invalid_checkpoint)?;
        if let Ok(existing) = self.record(&id)
            && (existing.harness != harness
                || existing.native_id.as_deref() != Some(&prepared.native_id)
                || !matches_native_path(existing.native_path.as_deref(), &target)
                || existing.workspace_id != local_workspace_id
                || existing.permission_mode != incoming.local_mode())
        {
            return Err(local_owner_required());
        }
        Ok((target, preserve_claude))
    }

    /// Drop the approval of an offer the source cancelled before this
    /// device accepted it. The cancellation tombstone keeps it from returning.
    pub(crate) fn discard_incoming_nano_intent(
        &self,
        offer_id: &str,
    ) -> Result<(), WorkspaceError> {
        self.inner.transfers.clear_intent(offer_id)
    }

    /// Finish transfers whose signed release was accepted by the ownership
    /// store but whose catalog row was not written, for example after a
    /// crash. It needs no sender, no account, no identity key and no network,
    /// so it can run at startup or on a catalog read, and it does nothing in
    /// safe mode. Each approval is used only when its device's ownership store
    /// durably holds that exact signed accepted offer (not a later offer of
    /// the same work), the workspace is still trusted and the prepared files
    /// verify again; otherwise it stays pending. It creates the row only:
    /// nothing is started. The mode is re-read from the signed manifest and
    /// the saved approval can only lower it. A busy operation gate leaves the
    /// approvals pending for the next call. Returns the session ids completed.
    pub(crate) async fn recover_incoming_nano_work(
        &self,
        host: &HostState,
    ) -> Result<Vec<String>, WorkspaceError> {
        if host.safe_mode {
            return Err(WorkspaceError::safe_mode());
        }
        let mut completed = Vec::new();
        for intent in self.inner.transfers.intents()? {
            let offer = &intent.data.offer;
            if !self
                .inner
                .transfers
                .owns_received(&intent.pin, offer)
                .unwrap_or(false)
            {
                continue;
            }
            let Some((signed, producer)) = self.signed_manifest_admission(offer) else {
                continue;
            };
            let Some(prepared) = intent.prepared(signed, producer) else {
                continue;
            };
            let incoming = IncomingNanoWork {
                offer,
                prepared: &prepared,
                local_workspace_id: &intent.data.workspace_id,
            };
            let Ok(_operation) = host.live_runtime_operation_gate.try_lock() else {
                continue;
            };
            // The journal on disk must be the one the person approved.
            let approved = intent
                .data
                .fusion
                .as_ref()
                .map(|fusion| fusion.journal_sha256.as_str());
            if self
                .adopt_approved_nano_work(host, &intent.pin, &incoming, approved)
                .await
                .is_ok()
            {
                completed.push(offer.id.text());
            }
        }
        Ok(completed)
    }

    /// The mode in the manifest the offer's signed digest names, read back
    /// from the private inbox. `None` when it is missing or does not hash to
    /// the digest, in which case nothing is adopted from it.
    fn signed_manifest_admission(
        &self,
        offer: &Handover,
    ) -> Option<(work_checkpoint::PermissionMode, Option<Producer>)> {
        let root = self.inner.transfers.existing_root().ok()?;
        let path = root
            .join("inbox")
            .join(offer.id.text())
            .join("manifest.json");
        let metadata = fs::symlink_metadata(&path).ok()?;
        if !metadata.is_file()
            || metadata.len() > MANIFEST_READ_LIMIT
            || fs::canonicalize(&path).ok()? != path
        {
            return None;
        }
        work_checkpoint::manifest_admission(&fs::read(&path).ok()?, &offer.manifest_sha256).ok()
    }

    /// Check the exact prepared folder under separate local trust before
    /// creating any proof of readiness.
    pub(crate) async fn preflight_incoming_nano_work(
        &self,
        host: &HostState,
        incoming: &IncomingNanoWork<'_>,
    ) -> Result<(), WorkspaceError> {
        if host.safe_mode {
            return Err(WorkspaceError::safe_mode());
        }
        if let Some(route) = incoming.native_route()? {
            let root = self.execution_host_root()?;
            work_checkpoint::preflight_native_route(&root, route, true)
                .await
                .map_err(checkpoint_failure)?;
            work_checkpoint::verify_native_history(incoming.prepared)
                .map_err(checkpoint_failure)?;
        }
        // A Fusion pair is judged before anything proves readiness: both
        // signed identities and modes, the sidekick ceiling, a settled and
        // truthful journal, and the models of both roles against the account
        // entitlements of this device. The catalog is read outside the gate.
        let plan = plan_fusion(
            incoming.offer,
            incoming.prepared,
            incoming.local_workspace_id,
            None,
        )?;
        if let Some(plan) = &plan {
            verified_project_directory(host, incoming.local_workspace_id, true)?;
            for role in [&plan.document.pair.lead, &plan.document.pair.sidekick] {
                let checked = super::fusion_catalog_role(
                    host,
                    incoming.local_workspace_id.to_owned(),
                    role.clone(),
                )
                .await?;
                if checked
                    .model
                    .as_ref()
                    .map(|model| (&model.id, &model.provider))
                    != role
                        .model
                        .as_ref()
                        .map(|model| (&model.id, &model.provider))
                {
                    return Err(WorkspaceError::not_supported());
                }
            }
        }
        let _operation = host.live_runtime_operation_gate.lock().await;
        let directory = verified_project_directory(host, incoming.local_workspace_id, true)?;
        let (native, files) = self.verify_prepared_nano_work(
            incoming.offer,
            incoming.prepared,
            directory.canonical_path(),
        )?;
        self.check_incoming_native_target(incoming, native, &files)?;
        // A retry of a pair this device already adopted finds its own
        // sidekick live. Only that exact row is exempt, never a stranger.
        let offer_id = incoming.offer.id.text();
        let sidekick =
            self.adopted_sidekick_id(incoming.offer, plan.as_ref(), incoming.local_workspace_id);
        let own = std::iter::once(offer_id.as_str())
            .chain(sidekick.as_deref())
            .collect::<Vec<_>>();
        if self.has_other_project_writer(host, &own, directory.canonical_path())? {
            return Err(unsettled());
        }
        Ok(())
    }

    /// Make the proposed target visible to the normal local trust flow.
    /// The prepared project already belongs to a specifically approved
    /// transfer; this does not grant trust or start a runtime.
    pub(crate) async fn register_prepared_nano_project(
        &self,
        host: &HostState,
        offer: &Handover,
        prepared: &PreparedCheckpoint,
    ) -> Result<String, WorkspaceError> {
        if host.safe_mode {
            return Err(WorkspaceError::safe_mode());
        }
        let _operation = host.live_runtime_operation_gate.lock().await;
        if host.is_shutting_down() {
            return Err(WorkspaceError::conflict());
        }
        let directory = piui_platform::ProjectDirectory::resolve(&prepared.project_path)
            .map_err(|_| invalid_checkpoint())?;
        self.verify_prepared_nano_work(offer, prepared, directory.canonical_path())?;
        let project = lock(&host.index)?
            .register_project_directory(&directory, None, piui_index::TrustState::Restricted)
            .map_err(|_| WorkspaceError::io())?;
        Ok(project.id)
    }

    /// Trust exactly the prepared project folder of one transfer, for a
    /// decision the person already made in a native question that named the
    /// sending device (the background receive). The folder must be the one the
    /// verified preparation produced for this offer, nothing else is touched,
    /// and nothing is started. The visible dialog trusts through its own
    /// explicit prompt instead and never calls this.
    pub(crate) async fn trust_prepared_nano_project(
        &self,
        host: &HostState,
        offer: &Handover,
        prepared: &PreparedCheckpoint,
    ) -> Result<String, WorkspaceError> {
        if host.safe_mode {
            return Err(WorkspaceError::safe_mode());
        }
        let _operation = host.live_runtime_operation_gate.lock().await;
        if host.is_shutting_down() {
            return Err(WorkspaceError::conflict());
        }
        let directory = piui_platform::ProjectDirectory::resolve(&prepared.project_path)
            .map_err(|_| invalid_checkpoint())?;
        self.verify_prepared_nano_work(offer, prepared, directory.canonical_path())?;
        let mut index = lock(&host.index)?;
        let project = index
            .register_project_directory(&directory, None, piui_index::TrustState::Restricted)
            .map_err(|_| WorkspaceError::io())?;
        index
            .update_project_trust(&project.id, piui_index::TrustState::Trusted)
            .map_err(|_| WorkspaceError::io())?
            .ok_or_else(WorkspaceError::io)?;
        Ok(project.id)
    }

    fn verify_prepared_nano_work(
        &self,
        offer: &Handover,
        prepared: &PreparedCheckpoint,
        approved_workspace: &Path,
    ) -> Result<(PathBuf, Vec<chat_files::TransferredFile>), WorkspaceError> {
        let root = self.execution_host_root()?;
        let native = fs::canonicalize(&prepared.native_path).map_err(|_| invalid_checkpoint())?;
        let project = fs::canonicalize(&prepared.project_path).map_err(|_| invalid_checkpoint())?;
        let stage = project.parent().ok_or_else(invalid_checkpoint)?;
        let work_slot = root.join("work").join(offer.id.text());
        if prepared.manifest_sha256 != offer.manifest_sha256
            || project != approved_workspace
            || stage.parent() != Some(work_slot.as_path())
            || project.file_name().and_then(|name| name.to_str()) != Some("project")
            || native.parent() != Some(stage.join("sessions").as_path())
            || !native.is_file()
            || prepared.native_id.is_empty()
        {
            return Err(invalid_checkpoint());
        }
        if let Some(fusion) = &prepared.fusion {
            // The pair lives beside the lead in the same attempt: the exact
            // journal, and the sidekick history in its own directory.
            let directory = stage.join("fusion");
            let journal = fs::canonicalize(&fusion.journal).map_err(|_| invalid_checkpoint())?;
            if journal != directory.join("journal.jsonl") || !journal.is_file() {
                return Err(invalid_checkpoint());
            }
            if let Some(sidekick) = &fusion.sidekick {
                let history =
                    fs::canonicalize(&sidekick.native_path).map_err(|_| invalid_checkpoint())?;
                if history.parent() != Some(directory.join("sidekick-sessions").as_path())
                    || !history.is_file()
                    || history == native
                    || sidekick.native_id.is_empty()
                    || sidekick.native_id == prepared.native_id
                {
                    return Err(invalid_checkpoint());
                }
            }
        }
        let files = chat_files::verified_transferred_files(prepared, &stage.join("attachments"))?;
        Ok((native, files))
    }
}

async fn wait_for_idle_turn(
    mut turns: tokio::sync::watch::Receiver<super::TurnState>,
    cancelled: &mut tokio::sync::oneshot::Receiver<()>,
) -> Result<bool, WorkspaceError> {
    loop {
        match turns.borrow_and_update().status {
            SessionStatus::Idle => return Ok(true),
            SessionStatus::Running => {}
            _ => return Err(unsettled()),
        }
        tokio::select! {
            changed = turns.changed() => changed.map_err(|_| unsettled())?,
            _ = &mut *cancelled => return Ok(false),
        }
    }
}

/// Checks a sealed source checkpoint again. Only a Fusion move admits a
/// version 3 manifest; every other caller keeps failing closed on one.
async fn verify_sealed(source: &Path, digest: &[u8; 32], pair: bool) -> Result<(), WorkspaceError> {
    let checked = if pair {
        verify_checkpoint_with_fusion(source, digest).await
    } else {
        verify_checkpoint(source, digest).await
    };
    checked.map_err(|_| invalid_checkpoint())
}

async fn verify_sealed_route(
    source: &Path,
    digest: &[u8; 32],
    pair: bool,
    native: Option<Route>,
) -> Result<(), WorkspaceError> {
    if let Some(route) = native {
        if verify_native_checkpoint(source, digest).await.ok() != Some(route) {
            return Err(invalid_checkpoint());
        }
        return Ok(());
    }
    verify_sealed(source, digest, pair).await
}

fn source_parent(root: &Path, work: &WorkId) -> Result<PathBuf, WorkspaceError> {
    let spool = private_directory(root, Path::new("source"))?;
    let work = serde_json::to_vec(work).map_err(|_| invalid_checkpoint())?;
    let key = format!("{:x}", Sha256::digest(work));
    private_directory(&spool, Path::new(&key))
}

fn digest_text(digest: [u8; 32]) -> String {
    digest.iter().map(|byte| format!("{byte:02x}")).collect()
}

fn matches_native_path(observed: Option<&str>, canonical: &Path) -> bool {
    observed
        .and_then(|path| fs::canonicalize(path).ok())
        .as_deref()
        == Some(canonical)
}

#[cfg(test)]
mod tests {
    use super::*;
    use piui_index::TrustState;
    use piui_platform::ProjectDirectory;
    use std::sync::Arc;
    use uuid::Uuid;

    #[tokio::test]
    async fn waiting_for_checkpoint_neither_ends_a_running_turn_nor_releases_on_cancel() {
        let running = super::super::TurnState {
            generation: 1,
            status: SessionStatus::Running,
            outcome: None,
        };
        let (native, turns) = tokio::sync::watch::channel(running);
        let (cancel, mut cancelled) = tokio::sync::oneshot::channel();
        let wait = tokio::spawn(async move { wait_for_idle_turn(turns, &mut cancelled).await });
        tokio::task::yield_now().await;
        assert!(!wait.is_finished());
        assert_eq!(*native.borrow(), running);
        cancel.send(()).unwrap();
        assert!(!wait.await.unwrap().unwrap());
        assert_eq!(*native.borrow(), running);

        let (_cancel, mut cancelled) = tokio::sync::oneshot::channel();
        let turns = native.subscribe();
        let wait = tokio::spawn(async move { wait_for_idle_turn(turns, &mut cancelled).await });
        native.send_replace(super::super::TurnState {
            status: SessionStatus::Idle,
            ..running
        });
        assert!(wait.await.unwrap().unwrap());
    }

    fn fixture_row(
        id: &str,
        workspace_id: &str,
        native_id: &str,
        native_path: &Path,
    ) -> PersistedSession {
        PersistedSession {
            composer: Default::default(),
            usage: Vec::new(),
            id: id.to_owned(),
            workspace_id: workspace_id.to_owned(),
            harness: HarnessKind::Nano,
            title: "Moved chat".to_owned(),
            updated_at: super::now_string(),
            model: None,
            nano_connector: false,
            thinking_level: None,
            permission_mode: PermissionMode::Native,
            profile_id: None,
            run_id: None,
            member_id: None,
            native_id: Some(native_id.to_owned()),
            native_path: Some(native_path.to_string_lossy().into_owned()),
            revision: 0,
            materialized: Some(true),
        }
    }

    fn trust(host: &HostState, directory: &ProjectDirectory) -> String {
        host.index
            .lock()
            .unwrap()
            .register_project_directory(directory, None, TrustState::Trusted)
            .unwrap()
            .id
    }

    #[tokio::test]
    async fn source_can_open_history_but_workspace_send_never_spawns_after_fencing() {
        use super::super::{WorkspaceCommand, WorkspaceResult, dispatch_workspace_command};
        let scratch = tempfile::tempdir().unwrap();
        let host = HostState::open(scratch.path(), false).unwrap();
        let project = scratch.path().join("project");
        fs::create_dir(&project).unwrap();
        let directory = ProjectDirectory::resolve(&project).unwrap();
        let workspace_id = trust(&host, &directory);
        let session_id = Uuid::new_v4().to_string();
        let native_id = "01992858-7a9b-7b51-8262-430a9956ea75";
        let path = scratch.path().join("native.jsonl");
        let header = serde_json::json!({
            "type":"session","version":3,"id":native_id,
            "timestamp":"2026-01-01T00:00:00.000Z",
            "cwd": directory.canonical_path(),
        });
        let message = serde_json::json!({
            "type":"message","id":"abababab","parentId":null,
            "timestamp":"2026-01-01T00:00:00.000Z",
            "message":{"role":"user","content":[{"type":"text","text":"Keep my native history."}],"timestamp":1767225600000_u64}
        });
        let bytes = format!("{header}\n{message}\n");
        fs::write(&path, &bytes).unwrap();
        host.workspace
            .insert_record(fixture_row(&session_id, &workspace_id, native_id, &path))
            .unwrap();
        let identity = IdentityKey::generate().unwrap();
        let target = IdentityKey::generate().unwrap();
        let mut owners = host.workspace.execution_owner_store(&identity).unwrap();
        let work = owners.create_work().unwrap();
        host.workspace
            .inner
            .transfers
            .bind(
                &session_id,
                &Binding {
                    work: work.clone(),
                    pin: identity.spki().clone(),
                    native_id: native_id.to_owned(),
                    generation: 0,
                    files: Vec::new(),
                },
            )
            .unwrap();
        owners.offer(&work, target.spki(), [25; 32]).unwrap();
        host.workspace.replace_native_spawner(|_| async {
            panic!("read-only opening must not start a native process")
        });

        let publisher = Arc::new(|_| {});
        let opened = dispatch_workspace_command(
            &host,
            WorkspaceCommand::OpenSession {
                session_id: session_id.clone(),
            },
            publisher.clone(),
        )
        .await
        .unwrap();
        let WorkspaceResult::Session { snapshot } = opened else {
            panic!("expected a historical snapshot")
        };
        assert!(!snapshot.capabilities.prompt.supported);
        assert!(
            snapshot
                .blocks
                .iter()
                .any(|block| block.text.as_deref() == Some("Keep my native history."))
        );
        let send = dispatch_workspace_command(
            &host,
            WorkspaceCommand::Send {
                session_id,
                text: "blocked".to_owned(),
                mode: super::super::PromptMode::Prompt,
            },
            publisher,
        )
        .await
        .unwrap_err();
        assert_eq!(send.code, NOT_LOCAL_OWNER);
        assert_eq!(fs::read_to_string(&path).unwrap(), bytes);
    }

    #[tokio::test]
    async fn receiving_workspace_needs_local_trust_and_signed_release_before_native_resume() {
        let scratch = tempfile::tempdir().unwrap();
        let host = HostState::open(scratch.path(), false).unwrap();
        let host_root = host.workspace.execution_host_root().unwrap();
        let identity = IdentityKey::generate().unwrap();
        let source = IdentityKey::generate().unwrap();
        let mut source_store =
            OwnershipStore::open(&scratch.path().join("source.sqlite3"), &source).unwrap();
        let work = source_store.create_work().unwrap();
        let offer = source_store
            .offer(&work, identity.spki(), [42; 32])
            .unwrap();
        let stage = host_root
            .join("work")
            .join(offer.id.text())
            .join("stage-fixture");
        fs::create_dir_all(stage.join("project")).unwrap();
        fs::create_dir(stage.join("sessions")).unwrap();
        let native = stage.join("sessions").join("resume.jsonl");
        fs::write(&native, b"test manifest-bound native history").unwrap();
        let prepared = PreparedCheckpoint {
            native_id: "manifest-native-id".to_owned(),
            native_path: native,
            project_path: stage.join("project"),
            attachments: Vec::new(),
            manifest_sha256: [42; 32],
            permission_mode: work_checkpoint::PermissionMode::Native,
            fusion: None,
            native: None,
        };
        let local_workspace_id = host
            .workspace
            .register_prepared_nano_project(&host, &offer, &prepared)
            .await
            .unwrap();
        let incoming = || IncomingNanoWork {
            offer: &offer,
            prepared: &prepared,
            local_workspace_id: &local_workspace_id,
        };
        assert!(
            host.workspace
                .preflight_incoming_nano_work(&host, &incoming())
                .await
                .is_err()
        );
        host.index
            .lock()
            .unwrap()
            .update_project_trust(&local_workspace_id, TrustState::Trusted)
            .unwrap();
        host.workspace
            .preflight_incoming_nano_work(&host, &incoming())
            .await
            .unwrap();
        let mut destination = host.workspace.execution_owner_store(&identity).unwrap();
        let ready = destination
            .prepare(&offer, source.spki(), [42; 32], &[])
            .unwrap();
        let error = host
            .workspace
            .register_incoming_nano_work(&host, &identity, incoming(), Arc::new(|_| {}), None)
            .await
            .unwrap_err();
        assert_eq!(error.code, NOT_LOCAL_OWNER);
        assert!(host.workspace.record(&offer.id.text()).is_err());

        let released = source_store.release_after_stop(&offer, &ready).unwrap();
        destination.accept(&released, source.spki()).unwrap();
        let starts = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let counter = Arc::clone(&starts);
        let native_id = prepared.native_id.clone();
        let native_path = fs::canonicalize(&prepared.native_path).unwrap();
        let project_path = fs::canonicalize(&prepared.project_path).unwrap();
        host.workspace.replace_native_spawner(move |config| {
            assert_eq!(config.native_id.as_deref(), Some(native_id.as_str()));
            assert_eq!(config.native_path.as_deref(), Some(native_path.as_path()));
            assert_eq!(config.cwd, project_path);
            assert_eq!(config.harness, HarnessKind::Nano);
            assert!(config.title.is_none(), "preserve the incoming native title");
            counter.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            async {
                super::super::NativeRuntime::spawn_test_adapter(config, r#"
                    const native = {supported:true,enforcement:'native'};
                    const unsupported = {supported:false,enforcement:'unsupported'};
                    return {
                      snapshot() {
                        return {nativeId:'manifest-native-id',materialized:true,title:'Native test',
                          status:'idle',blocks:[],approvals:[],
                          capabilities:{prompt:native,resume:native,models:native,approvals:native,instructions:unsupported,toolPolicy:native,nativeSubagents:unsupported},models:[]};
                      },
                      dispose() { return null; },
                    };
                "#)
                .await
            }
        });
        for _ in [0, 1] {
            let active = host
                .workspace
                .register_incoming_nano_work(&host, &identity, incoming(), Arc::new(|_| {}), None)
                .await
                .unwrap();
            assert_eq!(active.session.id, offer.id.text());
            assert_eq!(active.session.status, SessionStatus::Idle);
        }
        assert_eq!(starts.load(std::sync::atomic::Ordering::Relaxed), 1);
        let proved_runtime = host
            .workspace
            .live_runtime(&offer.id.text())
            .unwrap()
            .unwrap()
            .0;
        host.workspace
            .close_session(&offer.id.text())
            .await
            .unwrap();
        assert!(
            host.workspace
                .close_session_runtime(&offer.id.text(), Some(&proved_runtime))
                .await
                .is_err(),
            "a different closer cannot lend its shutdown to a transfer"
        );
    }

    #[tokio::test]
    async fn returned_claude_preflights_and_adopts_with_a_fenced_original_row() {
        // Set the provider's home only in this test subprocess, away from
        // both the real account and other tests sharing the parent's env.
        const ISOLATED: &str = "PIUI_TEST_RETURNED_CLAUDE";
        let scratch = tempfile::tempdir().unwrap();
        if std::env::var_os(ISOLATED).is_none() {
            let name = module_path!().split_once("::").unwrap().1;
            let output = std::process::Command::new(std::env::current_exe().unwrap())
                .args([
                    "--exact",
                    &format!(
                        "{name}::returned_claude_preflights_and_adopts_with_a_fenced_original_row"
                    ),
                    "--nocapture",
                ])
                .env(ISOLATED, "1")
                .env("CLAUDE_CONFIG_DIR", scratch.path().join(".claude"))
                .output()
                .unwrap();
            let stdout = String::from_utf8_lossy(&output.stdout);
            assert!(
                output.status.success() && stdout.contains("1 passed"),
                "{stdout}\n{}",
                String::from_utf8_lossy(&output.stderr)
            );
            return;
        }

        let host = HostState::open(scratch.path(), false).unwrap();
        let workspace = &host.workspace;
        let root = workspace.execution_host_root().unwrap();
        let local = IdentityKey::generate().unwrap();
        let remote = IdentityKey::generate().unwrap();
        let mut local_owner = workspace.execution_owner_store(&local).unwrap();
        let mut remote_owner =
            OwnershipStore::open(&scratch.path().join("remote.sqlite3"), &remote).unwrap();
        let work = local_owner.create_work().unwrap();
        let native_id = Uuid::new_v4().to_string();
        let origin = Uuid::new_v4().to_string();
        let original_binding = Binding {
            work: work.clone(),
            pin: local.spki().clone(),
            native_id: native_id.clone(),
            generation: 0,
            files: Vec::new(),
        };
        workspace
            .inner
            .transfers
            .bind(&origin, &original_binding)
            .unwrap();
        let outbound = local_owner.offer(&work, remote.spki(), [11; 32]).unwrap();
        let ready = remote_owner
            .prepare(&outbound, local.spki(), [11; 32], &[])
            .unwrap();
        let release = local_owner.release_after_stop(&outbound, &ready).unwrap();
        remote_owner.accept(&release, local.spki()).unwrap();

        let original = format!(
            "{}\n",
            serde_json::json!({
                "type": "user", "sessionId": native_id, "message": {"content": "first turn"},
            })
        );
        let returned = format!(
            "{original}{}\n",
            serde_json::json!({
                "type": "user", "sessionId": native_id, "message": {"content": "server turn"},
            })
        );
        let producer = Producer {
            format: HistoryFormat::ClaudeTranscriptV1,
            version: "2.1.332".into(),
            rollout_file_name: None,
        };
        let manifest = serde_json::to_vec(&serde_json::json!({
            "version": 4, "nativeId": native_id, "permissionMode": "read-only",
            "native": producer, "files": [], "attachments": [],
            "checkpoint": {"sha256": format!("{:x}", Sha256::digest(&returned)), "size": returned.len()},
            "git": {
                "head": "a".repeat(40), "branch": null, "indexPatch": null,
                "indexSha256": "a".repeat(64),
                "bundle": {"sha256": "b".repeat(64), "size": 1},
            },
        })).unwrap();
        let digest = Sha256::digest(&manifest).into();
        let offer = remote_owner.offer(&work, local.spki(), digest).unwrap();
        let inbox = root.join("inbox").join(offer.id.text());
        fs::create_dir_all(&inbox).unwrap();
        fs::write(inbox.join("manifest.json"), &manifest).unwrap();
        let stage = root
            .join("work")
            .join(offer.id.text())
            .join("stage-fixture");
        fs::create_dir_all(stage.join("project")).unwrap();
        fs::create_dir(stage.join("sessions")).unwrap();
        let staged = stage.join("sessions").join(format!("{native_id}.jsonl"));
        fs::write(&staged, &returned).unwrap();
        let prepared = PreparedCheckpoint {
            native_id: native_id.clone(),
            native_path: staged,
            project_path: stage.join("project"),
            attachments: Vec::new(),
            manifest_sha256: digest,
            permission_mode: work_checkpoint::PermissionMode::ReadOnly,
            fusion: None,
            native: Some(producer),
        };
        let workspace_id = workspace
            .register_prepared_nano_project(&host, &offer, &prepared)
            .await
            .unwrap();
        host.index
            .lock()
            .unwrap()
            .update_project_trust(&workspace_id, TrustState::Trusted)
            .unwrap();
        let target = claude_work_transcript(&prepared.project_path, &native_id).unwrap();
        fs::create_dir_all(target.parent().unwrap()).unwrap();
        fs::write(&target, &original).unwrap();
        let mut row = fixture_row(&origin, &workspace_id, &native_id, &target);
        row.harness = HarnessKind::ClaudeCode;
        workspace.insert_record(row).unwrap();
        let incoming = IncomingNanoWork {
            offer: &offer,
            prepared: &prepared,
            local_workspace_id: &workspace_id,
        };
        let operation = host.live_runtime_operation_gate.lock().await;
        // The previous generation cannot authorize retaining a longer
        // local transcript for this new offer.
        let divergent_local = format!("{returned}{original}");
        fs::write(&target, &divergent_local).unwrap();
        assert!(
            workspace
                .record_incoming_nano_intent_locked(&host, &local, &incoming)
                .is_err()
        );
        assert_eq!(fs::read_to_string(&target).unwrap(), divergent_local);
        fs::write(&target, &original).unwrap();
        // The final admission check runs under the receiver's operation gate
        // before signed Ready, with provider login checked separately.
        workspace
            .record_incoming_nano_intent_locked(&host, &local, &incoming)
            .unwrap();
        let lineage = remote_owner.ownership_history(&offer).unwrap();
        let ready = local_owner
            .prepare(&offer, remote.spki(), digest, &lineage)
            .unwrap();
        let released = remote_owner.release_after_stop(&offer, &ready).unwrap();
        local_owner.accept(&released, remote.spki()).unwrap();
        workspace
            .adopt_incoming_nano_work(&host, local.spki(), &incoming)
            .await
            .unwrap();

        let active = workspace.record(&offer.id.text()).unwrap();
        assert_eq!(active.harness, HarnessKind::ClaudeCode);
        assert_eq!(active.native_id.as_deref(), Some(native_id.as_str()));
        assert_eq!(fs::read_to_string(&target).unwrap(), returned);
        assert!(
            workspace
                .inner
                .transfers
                .require_owner(&active.id, Some(&native_id))
                .is_ok()
        );
        assert!(
            workspace
                .inner
                .transfers
                .require_owner(&origin, Some(&native_id))
                .is_err()
        );

        let advanced = format!("{returned}{original}");
        fs::write(&target, &advanced).unwrap();
        workspace
            .record_incoming_nano_intent_locked(&host, &local, &incoming)
            .unwrap();
        workspace
            .adopt_incoming_nano_work(&host, local.spki(), &incoming)
            .await
            .unwrap();
        assert_eq!(fs::read_to_string(&target).unwrap(), advanced);
        for (work, generation) in [(work, 2), (local_owner.create_work().unwrap(), 0)] {
            let conflict = Binding {
                work,
                generation,
                pin: local.spki().clone(),
                native_id: native_id.clone(),
                files: Vec::new(),
            };
            let alias = Uuid::new_v4().to_string();
            workspace.inner.transfers.bind(&alias, &conflict).unwrap();
            let error = workspace
                .record_incoming_nano_intent_locked(&host, &local, &incoming)
                .unwrap_err();
            assert_eq!(error.code, NOT_LOCAL_OWNER);
            let cache = workspace.inner.transfers.connection.lock().unwrap();
            cache
                .as_ref()
                .unwrap()
                .execute(
                    "DELETE FROM workspace_binding WHERE session_id=?1",
                    [&alias],
                )
                .unwrap();
        }
        drop(operation);
    }

    #[test]
    fn moved_origin_and_aliases_remain_read_only_after_return() {
        let source = tempfile::tempdir().unwrap();
        let target = tempfile::tempdir().unwrap();
        let restarted = Bindings::new(source.path());
        let source_key = IdentityKey::generate().unwrap();
        let target_key = IdentityKey::generate().unwrap();
        let root = restarted.initialize().unwrap();
        let owner_db = root.join(OWNERSHIP_DB);
        let mut source_owner = OwnershipStore::open(&owner_db, &source_key).unwrap();
        let mut target_owner =
            OwnershipStore::open(&target.path().join(OWNERSHIP_DB), &target_key).unwrap();
        let work = source_owner.create_work().unwrap();
        let binding = Binding {
            work: work.clone(),
            pin: source_key.spki().clone(),
            native_id: "same-native-id".to_owned(),
            generation: 0,
            files: Vec::new(),
        };
        let source_row = Uuid::new_v4().to_string();
        let alias = Uuid::new_v4().to_string();
        restarted.bind(&source_row, &binding).unwrap();
        assert!(
            restarted
                .require_owner(&source_row, Some(&binding.native_id))
                .is_ok()
        );
        assert!(restarted.require_owner(&alias, None).is_ok());
        assert_eq!(
            restarted
                .require_owner(&alias, Some(&binding.native_id))
                .unwrap_err()
                .code,
            NOT_LOCAL_OWNER
        );

        let offer = source_owner
            .offer(&work, target_key.spki(), [11; 32])
            .unwrap();
        let restart = Bindings::new(source.path());
        assert_eq!(
            restart
                .require_owner(&source_row, Some(&binding.native_id))
                .unwrap_err()
                .code,
            NOT_LOCAL_OWNER
        );
        source_owner.cancel_outgoing(&offer).unwrap();
        assert!(
            restart
                .require_owner(&source_row, Some(&binding.native_id))
                .is_ok()
        );

        let offer = source_owner
            .offer(&work, target_key.spki(), [11; 32])
            .unwrap();
        let ready = target_owner
            .prepare(&offer, source_key.spki(), [11; 32], &[])
            .unwrap();
        let release = source_owner.release_after_stop(&offer, &ready).unwrap();
        target_owner.accept(&release, source_key.spki()).unwrap();
        let backward = target_owner
            .offer(&work, source_key.spki(), [22; 32])
            .unwrap();
        let lineage = target_owner.ownership_history(&backward).unwrap();
        let ready = source_owner
            .prepare(&backward, target_key.spki(), [22; 32], &lineage)
            .unwrap();
        let release = target_owner.release_after_stop(&backward, &ready).unwrap();
        source_owner.accept(&release, target_key.spki()).unwrap();

        let returned = backward.id.text();
        restart
            .bind(
                &returned,
                &Binding {
                    generation: 2,
                    ..binding
                },
            )
            .unwrap();
        let restart = Bindings::new(source.path());
        assert_eq!(
            restart
                .require_owner(&source_row, Some("same-native-id"))
                .unwrap_err()
                .code,
            NOT_LOCAL_OWNER
        );
        assert_eq!(
            restart
                .require_owner(&alias, Some("same-native-id"))
                .unwrap_err()
                .code,
            NOT_LOCAL_OWNER
        );
        assert!(
            restart
                .require_owner(&returned, Some("same-native-id"))
                .is_ok()
        );
        assert_eq!(
            restart
                .require_owner(&returned, Some("different-native-id"))
                .unwrap_err()
                .code,
            NOT_LOCAL_OWNER
        );
    }

    #[test]
    fn ownership_journal_loss_or_identity_mismatch_never_activates_a_bound_chat() {
        let app_data = tempfile::tempdir().unwrap();
        let bindings = Bindings::new(app_data.path());
        let root = bindings.initialize().unwrap();
        let key = IdentityKey::generate().unwrap();
        let other = IdentityKey::generate().unwrap();
        let owner = OwnershipStore::open(&root.join(OWNERSHIP_DB), &key).unwrap();
        let work = owner.create_work().unwrap();
        bindings
            .bind(
                "wrong-device",
                &Binding {
                    work: work.clone(),
                    pin: other.spki().clone(),
                    native_id: "same-native-id".to_owned(),
                    generation: 0,
                    files: Vec::new(),
                },
            )
            .unwrap();
        bindings
            .bind(
                "right-device",
                &Binding {
                    work,
                    pin: key.spki().clone(),
                    native_id: "same-native-id".to_owned(),
                    generation: 0,
                    files: Vec::new(),
                },
            )
            .unwrap();
        assert_eq!(
            bindings
                .require_owner("wrong-device", Some("same-native-id"))
                .unwrap_err()
                .code,
            NOT_LOCAL_OWNER
        );
        assert!(
            bindings
                .require_owner("right-device", Some("same-native-id"))
                .is_ok()
        );
        drop(owner);
        fs::rename(root.join(OWNERSHIP_DB), root.join("removed-owner-db")).unwrap();
        assert_eq!(
            bindings
                .require_owner("right-device", Some("same-native-id"))
                .unwrap_err()
                .code,
            NOT_LOCAL_OWNER
        );
        assert!(!root.join(OWNERSHIP_DB).exists());
        assert!(
            bindings
                .require_owner("unmanaged", Some("other-native-id"))
                .is_ok()
        );
    }

    #[test]
    fn binding_journal_loss_does_not_make_transferred_work_unmanaged() {
        let app_data = tempfile::tempdir().unwrap();
        let bindings = Bindings::new(app_data.path());
        let root = bindings.initialize().unwrap();
        let key = IdentityKey::generate().unwrap();
        let owners = OwnershipStore::open(&root.join(OWNERSHIP_DB), &key).unwrap();
        let work = owners.create_work().unwrap();
        bindings
            .bind(
                "session",
                &Binding {
                    work,
                    pin: key.spki().clone(),
                    native_id: "native-id".into(),
                    generation: 0,
                    files: Vec::new(),
                },
            )
            .unwrap();
        drop(bindings);
        let path = root.join(BINDINGS_DB);
        fs::rename(&path, root.join("binding-backup")).unwrap();
        let restarted = Bindings::new(app_data.path());
        assert_eq!(
            restarted
                .require_owner("session", Some("native-id"))
                .unwrap_err()
                .code,
            NOT_LOCAL_OWNER
        );
        assert!(restarted.initialize().is_err());
        assert!(!path.exists());
        fs::File::create_new(path).unwrap();
        assert_eq!(
            restarted
                .require_owner("session", Some("native-id"))
                .unwrap_err()
                .code,
            NOT_LOCAL_OWNER
        );
    }

    #[tokio::test]
    async fn sealed_spool_replay_requires_the_named_object_bytes() {
        let scratch = tempfile::tempdir().unwrap();
        let path = scratch.path();
        let payload = b"source-native-history";
        let hash = format!("{:x}", Sha256::digest(payload));
        let object = serde_json::json!({ "sha256": hash, "size": payload.len() });
        let manifest = serde_json::to_vec(&serde_json::json!({
            "version": 1, "checkpoint": object, "files": [], "attachments": [],
        }))
        .unwrap();
        let digest = Sha256::digest(&manifest).into();
        fs::create_dir(path.join("objects")).unwrap();
        fs::write(path.join("manifest.json"), manifest).unwrap();
        assert!(verify_checkpoint(path, &digest).await.is_err());
        let object = path.join("objects").join(hash);
        fs::write(&object, payload).unwrap();
        assert!(verify_checkpoint(path, &digest).await.is_ok());
        fs::write(&object, [0; b"source-native-history".len()]).unwrap();
        assert!(verify_checkpoint(path, &digest).await.is_err());
    }

    struct Staged {
        offer: Handover,
        prepared: PreparedCheckpoint,
        workspace_id: String,
    }

    impl Staged {
        fn incoming(&self) -> IncomingNanoWork<'_> {
            IncomingNanoWork {
                offer: &self.offer,
                prepared: &self.prepared,
                local_workspace_id: &self.workspace_id,
            }
        }
    }

    const NATIVE_MANIFEST: &[u8] = br#"{"version":2,"permissionMode":"native"}"#;

    /// A verified, trusted prepared folder for an offer from `source`. The
    /// source store lives beside the application data, as another device.
    async fn staged_transfer(
        host: &HostState,
        scratch: &Path,
        source: &IdentityKey,
        identity: &IdentityKey,
    ) -> Staged {
        staged_with_manifest(
            host,
            scratch,
            source,
            identity,
            NATIVE_MANIFEST,
            work_checkpoint::PermissionMode::Native,
        )
        .await
    }

    /// Like `staged_transfer`, with the manifest the signed digest names kept
    /// in the private inbox as a real receive leaves it. `mode` is what the
    /// preparation step derived from that manifest.
    async fn staged_with_manifest(
        host: &HostState,
        scratch: &Path,
        source: &IdentityKey,
        identity: &IdentityKey,
        manifest: &[u8],
        mode: work_checkpoint::PermissionMode,
    ) -> Staged {
        staged_with(host, scratch, source, identity, manifest, mode, false).await
    }

    /// A staged Fusion pair: a settled, paused journal and the sidekick history
    /// laid out the way a receive leaves them beside the lead history.
    async fn staged_pair(
        host: &HostState,
        scratch: &Path,
        source: &IdentityKey,
        identity: &IdentityKey,
    ) -> Staged {
        staged_with(
            host,
            scratch,
            source,
            identity,
            NATIVE_MANIFEST,
            work_checkpoint::PermissionMode::Native,
            true,
        )
        .await
    }

    async fn staged_with(
        host: &HostState,
        scratch: &Path,
        source: &IdentityKey,
        identity: &IdentityKey,
        manifest: &[u8],
        mode: work_checkpoint::PermissionMode,
        pair: bool,
    ) -> Staged {
        let host_root = host.workspace.execution_host_root().unwrap();
        let digest: [u8; 32] = Sha256::digest(manifest).into();
        let mut source_store =
            OwnershipStore::open(&scratch.join("source.sqlite3"), source).unwrap();
        let work = source_store.create_work().unwrap();
        let offer = source_store.offer(&work, identity.spki(), digest).unwrap();
        let inbox = host_root.join("inbox").join(offer.id.text());
        fs::create_dir_all(&inbox).unwrap();
        fs::write(inbox.join("manifest.json"), manifest).unwrap();
        let stage = host_root
            .join("work")
            .join(offer.id.text())
            .join("stage-fixture");
        fs::create_dir_all(stage.join("project")).unwrap();
        fs::create_dir(stage.join("sessions")).unwrap();
        let native = stage.join("sessions").join("resume.jsonl");
        fs::write(&native, b"test manifest-bound native history").unwrap();
        let fusion = pair.then(|| {
            let directory = stage.join("fusion");
            fs::create_dir_all(directory.join("sidekick-sessions")).unwrap();
            let journal = directory.join("journal.jsonl");
            fs::write(&journal, pair_journal()).unwrap();
            let history = directory.join("sidekick-sessions").join("side.jsonl");
            fs::write(&history, b"test sidekick native history").unwrap();
            PreparedFusion {
                journal,
                sidekick: Some(PreparedFusionSidekick {
                    session_id: SOURCE_SIDEKICK.to_owned(),
                    native_id: "sidekick-native-id".to_owned(),
                    native_path: history,
                    permission_mode: work_checkpoint::PermissionMode::Native,
                }),
            }
        });
        let prepared = PreparedCheckpoint {
            native_id: "manifest-native-id".to_owned(),
            native_path: native,
            project_path: stage.join("project"),
            attachments: Vec::new(),
            manifest_sha256: digest,
            permission_mode: mode,
            fusion,
            native: None,
        };
        let workspace_id = host
            .workspace
            .register_prepared_nano_project(host, &offer, &prepared)
            .await
            .unwrap();
        host.index
            .lock()
            .unwrap()
            .update_project_trust(&workspace_id, TrustState::Trusted)
            .unwrap();
        Staged {
            offer,
            prepared,
            workspace_id,
        }
    }

    /// What `accept_from_peer` commits: the target's readiness, the source's
    /// signed release and the target's acceptance of it.
    fn commit_acceptance(
        host: &HostState,
        scratch: &Path,
        source: &IdentityKey,
        identity: &IdentityKey,
        offer: &Handover,
    ) {
        let mut destination = host.workspace.execution_owner_store(identity).unwrap();
        let ready = destination
            .prepare(offer, source.spki(), offer.manifest_sha256, &[])
            .unwrap();
        let mut source_store =
            OwnershipStore::open(&scratch.join("source.sqlite3"), source).unwrap();
        let released = source_store.release_after_stop(offer, &ready).unwrap();
        destination.accept(&released, source.spki()).unwrap();
    }

    const SOURCE_SIDEKICK: &str = "11111111-1111-4111-8111-111111111111";

    /// The journal the sender's broker exports for a settled Nano pair with
    /// one briefed sidekick session and nothing open.
    fn pair_journal() -> Vec<u8> {
        let document: FusionDocument = serde_json::from_value(serde_json::json!({
            "protocol": 1,
            "leadSessionId": "22222222-2222-4222-8222-222222222222",
            "workspaceId": "source-workspace",
            "pair": {
                "lead": {"harness": "nano", "permissionMode": "native"},
                "sidekick": {"harness": "nano", "permissionMode": "native"},
                "options": {"briefPolicy": "prescriptive", "pushback": false, "autoDeliver": true, "leadNativeSubagents": false}
            },
            "sessions": [{"sessionId": SOURCE_SIDEKICK, "harness": "nano", "retired": false, "createdAt": "2026-11-01T00:00:00Z"}],
            "briefs": [],
            "stats": {"briefs": 0, "accepted": 0, "rejected": 0, "takenOver": 0, "rounds": 0},
            "revision": 3,
        }))
        .unwrap();
        piui_runtime::fusion::transfer::export_document(&document, 3)
            .unwrap()
            .journal
    }

    /// A broker stand-in that records the journals it adopts, one per lead.
    #[derive(Default)]
    struct PairHooks {
        imported: std::sync::Mutex<Vec<FusionDocument>>,
    }

    impl super::super::FusionSessionHooks for PairHooks {
        fn setup(&self, _session_id: &str) -> Option<super::super::FusionSessionSetup> {
            None
        }
        fn is_sidekick(&self, _session_id: &str) -> bool {
            false
        }
        fn handle(
            &self,
            _lead_session_id: String,
            _identity: super::super::SidekickCallIdentity,
            _operation: serde_json::Map<String, serde_json::Value>,
        ) -> super::super::FusionAnswerFuture {
            Box::pin(async { (serde_json::json!({}), None) })
        }
        fn delivery_failed(
            &self,
            _lead_session_id: String,
            _round_id: String,
        ) -> std::pin::Pin<Box<dyn std::future::Future<Output = ()> + Send + 'static>> {
            Box::pin(async {})
        }
        fn import_transferred(
            &self,
            document: FusionDocument,
        ) -> super::super::FusionTransferFuture<super::super::FusionTransferImported> {
            let mut imported = self.imported.lock().unwrap();
            let again = imported
                .iter()
                .any(|known| known.lead_session_id == document.lead_session_id);
            if !again {
                imported.push(document);
            }
            Box::pin(async move {
                Ok(if again {
                    super::super::FusionTransferImported::AlreadyAdopted
                } else {
                    super::super::FusionTransferImported::Adopted
                })
            })
        }
    }

    #[tokio::test]
    async fn a_received_pair_adopts_its_journal_first_and_binds_both_rows_to_one_work() {
        let scratch = tempfile::tempdir().unwrap();
        let identity = IdentityKey::generate().unwrap();
        let source = IdentityKey::generate().unwrap();
        let host = HostState::open(scratch.path(), false).unwrap();
        start_forbidden(&host);
        let staged = staged_pair(&host, scratch.path(), &source, &identity).await;
        let lead = staged.offer.id.text();
        let sidekick = derive_session_id(&lead, "fusion-sidekick");
        commit_acceptance(&host, scratch.path(), &source, &identity, &staged.offer);

        // Without a broker a pair cannot be restored, and nothing is written.
        assert!(
            host.workspace
                .adopt_incoming_nano_work(&host, identity.spki(), &staged.incoming())
                .await
                .is_err()
        );
        assert!(host.workspace.record(&lead).is_err());
        assert!(host.workspace.record(&sidekick).is_err());

        let hooks = Arc::new(PairHooks::default());
        host.workspace.set_fusion_hooks(hooks.clone());
        for _ in 0..2 {
            // A recovery that runs again binds the same rows and ids.
            host.workspace
                .adopt_incoming_nano_work(&host, identity.spki(), &staged.incoming())
                .await
                .unwrap();
        }

        let imported = hooks.imported.lock().unwrap();
        assert_eq!(imported.len(), 1, "one journal, however often it recovers");
        let document = &imported[0];
        assert_eq!(document.lead_session_id, lead);
        assert_eq!(document.workspace_id, staged.workspace_id);
        assert!(
            document.paused,
            "the pair stays stopped until a human resumes it"
        );
        assert_eq!(
            document
                .sessions
                .iter()
                .map(|session| session.session_id.as_str())
                .collect::<Vec<_>>(),
            [sidekick.as_str()]
        );
        drop(imported);

        let lead_row = host.workspace.record(&lead).unwrap();
        let sidekick_row = host.workspace.record(&sidekick).unwrap();
        assert_eq!(lead_row.native_id.as_deref(), Some("manifest-native-id"));
        assert_eq!(
            sidekick_row.native_id.as_deref(),
            Some("sidekick-native-id")
        );
        assert_eq!(sidekick_row.workspace_id, staged.workspace_id);
        assert_eq!(sidekick_row.permission_mode, lead_row.permission_mode);
        let mut work = Vec::new();
        for row in [&lead_row, &sidekick_row] {
            host.workspace.require_execution_owner(row).unwrap();
            let binding = host
                .workspace
                .inner
                .transfers
                .read(&row.id, row.native_id.as_deref())
                .unwrap()
                .expect("both rows are bound");
            assert_eq!(binding.generation, 1);
            work.push(binding.work);
            assert!(host.workspace.live_runtime(&row.id).unwrap().is_none());
        }
        assert_eq!(work[0], work[1], "one signed work fences both rows");
        assert_eq!(pending_intents(&host), 0);
    }

    #[tokio::test]
    async fn an_accepted_pair_is_finished_after_a_restart_from_the_approved_intent() {
        let scratch = tempfile::tempdir().unwrap();
        let identity = IdentityKey::generate().unwrap();
        let source = IdentityKey::generate().unwrap();
        let host = HostState::open(scratch.path(), false).unwrap();
        let staged = staged_pair(&host, scratch.path(), &source, &identity).await;
        let lead = staged.offer.id.text();
        let sidekick = derive_session_id(&lead, "fusion-sidekick");
        host.workspace
            .record_incoming_nano_intent(&host, &identity, &staged.incoming())
            .await
            .unwrap();
        commit_acceptance(&host, scratch.path(), &source, &identity, &staged.offer);
        drop(host);

        // The process died after the acceptance and before any row existed.
        // Without the broker the pair is not restored and the intent stays.
        let host = HostState::open(scratch.path(), false).unwrap();
        start_forbidden(&host);
        assert!(
            host.workspace
                .recover_incoming_nano_work(&host)
                .await
                .unwrap()
                .is_empty()
        );
        assert!(host.workspace.record(&lead).is_err());
        assert_eq!(pending_intents(&host), 1);

        let hooks = Arc::new(PairHooks::default());
        host.workspace.set_fusion_hooks(hooks.clone());
        let done = host
            .workspace
            .recover_incoming_nano_work(&host)
            .await
            .unwrap();
        assert_eq!(done, vec![lead.clone()]);
        assert!(host.workspace.record(&sidekick).is_ok());
        assert_eq!(pending_intents(&host), 0);
        assert_eq!(hooks.imported.lock().unwrap().len(), 1);
        assert!(
            host.workspace
                .recover_incoming_nano_work(&host)
                .await
                .unwrap()
                .is_empty(),
            "a second recovery has nothing left to finish"
        );
        assert_eq!(hooks.imported.lock().unwrap().len(), 1);
        assert!(host.workspace.live_runtime(&lead).unwrap().is_none());
        assert!(host.workspace.live_runtime(&sidekick).unwrap().is_none());
    }

    fn start_forbidden(host: &HostState) {
        host.workspace.replace_native_spawner(|_| async {
            panic!("finishing a transfer must not start a native process")
        });
    }

    fn pending_intents(host: &HostState) -> usize {
        host.workspace.inner.transfers.intents().unwrap().len()
    }

    #[tokio::test]
    async fn accepted_transfer_without_catalog_rows_is_finished_after_a_restart_without_a_sender() {
        let scratch = tempfile::tempdir().unwrap();
        let identity = IdentityKey::generate().unwrap();
        let source = IdentityKey::generate().unwrap();
        let host = HostState::open(scratch.path(), false).unwrap();
        let staged = staged_transfer(&host, scratch.path(), &source, &identity).await;
        let id = staged.offer.id.text();
        host.workspace
            .preflight_incoming_nano_work(&host, &staged.incoming())
            .await
            .unwrap();
        host.workspace
            .record_incoming_nano_intent(&host, &identity, &staged.incoming())
            .await
            .unwrap();
        host.workspace
            .record_incoming_nano_intent(&host, &identity, &staged.incoming())
            .await
            .unwrap();
        assert_eq!(pending_intents(&host), 1, "a repeat must not duplicate it");
        drop(host);

        // The process died before any release. The approval alone adopts nothing.
        let host = HostState::open(scratch.path(), false).unwrap();
        start_forbidden(&host);
        assert_eq!(pending_intents(&host), 1);
        assert!(
            host.workspace
                .recover_incoming_nano_work(&host)
                .await
                .unwrap()
                .is_empty()
        );
        assert!(host.workspace.record(&id).is_err());

        // Readiness was staged but the signed release never arrived.
        let mut destination = host.workspace.execution_owner_store(&identity).unwrap();
        let ready = destination
            .prepare(
                &staged.offer,
                source.spki(),
                staged.prepared.manifest_sha256,
                &[],
            )
            .unwrap();
        drop(destination);
        assert!(
            host.workspace
                .recover_incoming_nano_work(&host)
                .await
                .unwrap()
                .is_empty()
        );
        assert!(host.workspace.record(&id).is_err());

        // The release was accepted durably, then the process died before bind.
        let mut source_store =
            OwnershipStore::open(&scratch.path().join("source.sqlite3"), &source).unwrap();
        let released = source_store
            .release_after_stop(&staged.offer, &ready)
            .unwrap();
        host.workspace
            .execution_owner_store(&identity)
            .unwrap()
            .accept(&released, source.spki())
            .unwrap();
        assert!(host.workspace.record(&id).is_err(), "the orphan exists");
        drop(host);

        // A second crash lands between the binding and the catalog row.
        let host = HostState::open(scratch.path(), false).unwrap();
        start_forbidden(&host);
        host.workspace
            .inner
            .transfers
            .bind(
                &id,
                &Binding {
                    work: staged.offer.work_id.clone(),
                    pin: identity.spki().clone(),
                    native_id: staged.prepared.native_id.clone(),
                    generation: 1,
                    files: Vec::new(),
                },
            )
            .unwrap();
        assert!(host.workspace.record(&id).is_err());
        drop(host);

        let host = HostState::open(scratch.path(), false).unwrap();
        start_forbidden(&host);
        let done = host
            .workspace
            .recover_incoming_nano_work(&host)
            .await
            .unwrap();
        assert_eq!(done, vec![id.clone()]);
        let record = host.workspace.record(&id).unwrap();
        host.workspace.require_execution_owner(&record).unwrap();
        assert_eq!(pending_intents(&host), 0);
        assert!(host.workspace.live_runtime(&id).unwrap().is_none());
        // Running it again neither duplicates the row nor starts anything.
        assert!(
            host.workspace
                .recover_incoming_nano_work(&host)
                .await
                .unwrap()
                .is_empty()
        );
        assert_eq!(host.workspace.record(&id).unwrap().id, id);
        assert!(host.workspace.live_runtime(&id).unwrap().is_none());
    }

    #[tokio::test]
    async fn recovery_never_adopts_an_offer_that_another_offer_replaced() {
        let scratch = tempfile::tempdir().unwrap();
        let identity = IdentityKey::generate().unwrap();
        let source = IdentityKey::generate().unwrap();
        let host = HostState::open(scratch.path(), false).unwrap();
        start_forbidden(&host);
        let staged = staged_transfer(&host, scratch.path(), &source, &identity).await;
        host.workspace
            .record_incoming_nano_intent(&host, &identity, &staged.incoming())
            .await
            .unwrap();
        // The source withdraws the first offer and later sends another one
        // for the same work, which this device accepts.
        let mut source_store =
            OwnershipStore::open(&scratch.path().join("source.sqlite3"), &source).unwrap();
        source_store.cancel_outgoing(&staged.offer).unwrap();
        let replacement = source_store
            .offer(&staged.offer.work_id, identity.spki(), [43; 32])
            .unwrap();
        drop(source_store);
        commit_acceptance(&host, scratch.path(), &source, &identity, &replacement);
        assert!(
            host.workspace
                .recover_incoming_nano_work(&host)
                .await
                .unwrap()
                .is_empty(),
            "an earlier approval is not proof of ownership of a later offer"
        );
        assert!(host.workspace.record(&staged.offer.id.text()).is_err());
        assert_eq!(pending_intents(&host), 1);
        host.workspace
            .discard_incoming_nano_intent(&staged.offer.id.text())
            .unwrap();
        assert_eq!(pending_intents(&host), 0);
    }

    /// A broker stand-in that records what the host fences or recovers.
    #[derive(Default)]
    struct FenceHooks {
        fenced: std::sync::Mutex<Vec<(String, String, u64)>>,
        recovered: std::sync::Mutex<Vec<String>>,
    }

    impl super::super::FusionSessionHooks for FenceHooks {
        fn setup(&self, _session_id: &str) -> Option<super::super::FusionSessionSetup> {
            None
        }
        fn is_sidekick(&self, _session_id: &str) -> bool {
            false
        }
        fn handle(
            &self,
            _lead_session_id: String,
            _identity: super::super::SidekickCallIdentity,
            _operation: serde_json::Map<String, serde_json::Value>,
        ) -> super::super::FusionAnswerFuture {
            Box::pin(async { (serde_json::json!({}), None) })
        }
        fn delivery_failed(
            &self,
            _lead_session_id: String,
            _round_id: String,
        ) -> std::pin::Pin<Box<dyn std::future::Future<Output = ()> + Send + 'static>> {
            Box::pin(async {})
        }
        fn mark_transferred(
            &self,
            lead_session_id: String,
            work: String,
            generation: u64,
        ) -> super::super::FusionTransferFuture<()> {
            self.fenced
                .lock()
                .unwrap()
                .push((lead_session_id, work, generation));
            Box::pin(async { Ok(()) })
        }
        fn recover_cancelled_transfer(
            &self,
            lead_session_id: String,
        ) -> super::super::FusionTransferFuture<()> {
            self.recovered.lock().unwrap().push(lead_session_id);
            Box::pin(async { Ok(()) })
        }
    }

    /// A source device with one bound Nano chat at generation 0.
    struct Source {
        host: HostState,
        session_id: String,
        identity: IdentityKey,
        work: WorkId,
    }

    fn source_chat(scratch: &Path) -> Source {
        let host = HostState::open(scratch, false).unwrap();
        let project = scratch.join("project");
        fs::create_dir(&project).unwrap();
        let directory = ProjectDirectory::resolve(&project).unwrap();
        let workspace_id = trust(&host, &directory);
        let session_id = Uuid::new_v4().to_string();
        let native_id = "01992858-7a9b-7b51-8262-430a9956ea75";
        let path = scratch.join("native.jsonl");
        fs::write(&path, b"{}\n").unwrap();
        host.workspace
            .insert_record(fixture_row(&session_id, &workspace_id, native_id, &path))
            .unwrap();
        let identity = IdentityKey::generate().unwrap();
        let work = host
            .workspace
            .execution_owner_store(&identity)
            .unwrap()
            .create_work()
            .unwrap();
        host.workspace
            .inner
            .transfers
            .bind(
                &session_id,
                &Binding {
                    work: work.clone(),
                    pin: identity.spki().clone(),
                    native_id: native_id.to_owned(),
                    generation: 0,
                    files: Vec::new(),
                },
            )
            .unwrap();
        Source {
            host,
            session_id,
            identity,
            work,
        }
    }

    /// The target readies the offer and the source commits its signed release.
    fn release_offer(source: &Source, scratch: &Path, target: &IdentityKey, offer: &Handover) {
        let mut destination =
            OwnershipStore::open(&scratch.join("target.sqlite3"), target).unwrap();
        let ready = destination
            .prepare(offer, source.identity.spki(), offer.manifest_sha256, &[])
            .unwrap();
        source
            .host
            .workspace
            .execution_owner_store(&source.identity)
            .unwrap()
            .release_after_stop(offer, &ready)
            .unwrap();
    }

    #[tokio::test]
    async fn an_unsent_offer_never_fences_the_broker_but_a_release_does_by_exact_generation() {
        let scratch = tempfile::tempdir().unwrap();
        let source = source_chat(scratch.path());
        let target = IdentityKey::generate().unwrap();
        let hooks = Arc::new(FenceHooks::default());
        source.host.workspace.set_fusion_hooks(hooks.clone());
        let offer = source
            .host
            .workspace
            .execution_owner_store(&source.identity)
            .unwrap()
            .offer(&source.work, target.spki(), [25; 32])
            .unwrap();

        // A restart finds the offer reserved but not released: it can still be
        // cancelled, so the pair is still this device's.
        let recovery = source
            .host
            .workspace
            .local_transfer_recovery(&source.session_id)
            .unwrap()
            .unwrap();
        assert!(!recovery.released && !recovery.activated);
        source
            .host
            .workspace
            .reconcile_fusion_release(&source.session_id)
            .await;
        assert!(hooks.fenced.lock().unwrap().is_empty());

        // The release commits and its Active acknowledgement is lost.
        release_offer(&source, scratch.path(), &target, &offer);
        let recovery = source
            .host
            .workspace
            .local_transfer_recovery(&source.session_id)
            .unwrap()
            .unwrap();
        assert!(recovery.released && !recovery.activated);
        for _ in 0..2 {
            source
                .host
                .workspace
                .reconcile_fusion_release(&source.session_id)
                .await;
        }
        let fenced = hooks.fenced.lock().unwrap();
        assert_eq!(fenced.len(), 2, "idempotent, the broker answers the same");
        for (lead, work, generation) in fenced.iter() {
            assert_eq!(lead, &source.session_id);
            assert_eq!(work, &work_key(&source.work).unwrap());
            assert_eq!(*generation, 1, "the destination owns the next generation");
        }
    }

    #[tokio::test]
    async fn a_cancelled_pair_move_is_handed_to_the_broker_to_stay_paused() {
        let scratch = tempfile::tempdir().unwrap();
        let source = source_chat(scratch.path());
        let hooks = Arc::new(FenceHooks::default());
        source.host.workspace.set_fusion_hooks(hooks.clone());
        source
            .host
            .workspace
            .recover_cancelled_fusion(&source.session_id)
            .await;
        assert_eq!(*hooks.recovered.lock().unwrap(), [source.session_id]);
    }

    /// Writes a sealed spool for `manifest` exactly where a seal leaves it and
    /// reserves the offer for `target`. Returns the offer.
    fn seal_into_spool(
        source: &Source,
        target: &IdentityKey,
        manifest: &[u8],
        objects: &[&[u8]],
    ) -> Handover {
        let digest: [u8; 32] = Sha256::digest(manifest).into();
        let root = source.host.workspace.execution_host_root().unwrap();
        let spool = source_parent(&root, &source.work)
            .unwrap()
            .join(digest_text(digest));
        fs::create_dir_all(spool.join("objects")).unwrap();
        fs::write(spool.join("manifest.json"), manifest).unwrap();
        for bytes in objects {
            fs::write(
                spool
                    .join("objects")
                    .join(format!("{:x}", Sha256::digest(bytes))),
                bytes,
            )
            .unwrap();
        }
        source
            .host
            .workspace
            .execution_owner_store(&source.identity)
            .unwrap()
            .offer(&source.work, target.spki(), digest)
            .unwrap()
    }

    fn object_json(bytes: &[u8]) -> serde_json::Value {
        serde_json::json!({ "sha256": format!("{:x}", Sha256::digest(bytes)), "size": bytes.len() })
    }

    #[tokio::test]
    async fn a_sealed_retry_uses_the_exact_signed_checkpoint_and_tells_a_pair_from_a_plain_chat() {
        for pair in [false, true] {
            let scratch = tempfile::tempdir().unwrap();
            let source = source_chat(scratch.path());
            let target = IdentityKey::generate().unwrap();
            let (manifest, objects): (serde_json::Value, Vec<&[u8]>) = if pair {
                (
                    serde_json::json!({
                        "version": 3, "permissionMode": "native", "nativeId": "lead-native",
                        "checkpoint": object_json(b"lead"), "files": [], "attachments": [],
                        "git": null,
                        "fusion": {
                            "protocol": 1, "journal": object_json(b"journal"), "sidekick": null,
                        },
                    }),
                    vec![b"lead".as_slice(), b"journal".as_slice()],
                )
            } else {
                (
                    serde_json::json!({
                        "version": 2, "permissionMode": "native",
                        "checkpoint": object_json(b"lead"), "files": [], "attachments": [],
                    }),
                    vec![b"lead".as_slice()],
                )
            };
            let offer =
                seal_into_spool(&source, &target, manifest.to_string().as_bytes(), &objects);

            let retry = source
                .host
                .workspace
                .sealed_retry(&source.identity, &source.session_id, target.spki())
                .await
                .unwrap();
            assert_eq!(retry.offer, offer, "the same signed offer, not a new one");
            assert_eq!(retry.pair, pair);
            assert_eq!(
                retry.source.file_name().and_then(|name| name.to_str()),
                Some(digest_text(offer.manifest_sha256).as_str())
            );

            // Another device never gets this checkpoint, and a damaged spool
            // is refused instead of being sealed again.
            let stranger = IdentityKey::generate().unwrap();
            assert!(
                source
                    .host
                    .workspace
                    .sealed_retry(&source.identity, &source.session_id, stranger.spki())
                    .await
                    .is_err()
            );
            let object = retry
                .source
                .join("objects")
                .join(format!("{:x}", Sha256::digest(b"lead")));
            fs::write(&object, b"LEAD").unwrap();
            assert!(
                source
                    .host
                    .workspace
                    .sealed_retry(&source.identity, &source.session_id, target.spki())
                    .await
                    .is_err()
            );
        }
    }

    #[tokio::test]
    async fn a_sealed_retry_needs_a_pending_offer_and_leaves_a_cancelled_one_alone() {
        let scratch = tempfile::tempdir().unwrap();
        let source = source_chat(scratch.path());
        let target = IdentityKey::generate().unwrap();
        // No offer exists: nothing is sealed and nothing is invented.
        assert!(
            source
                .host
                .workspace
                .sealed_retry(&source.identity, &source.session_id, target.spki())
                .await
                .is_err()
        );
        let manifest = serde_json::json!({
            "version": 2, "permissionMode": "native",
            "checkpoint": object_json(b"lead"), "files": [], "attachments": [],
        })
        .to_string();
        let offer = seal_into_spool(&source, &target, manifest.as_bytes(), &[b"lead"]);
        source
            .host
            .workspace
            .execution_owner_store(&source.identity)
            .unwrap()
            .cancel_outgoing(&offer)
            .unwrap();
        assert!(
            source
                .host
                .workspace
                .sealed_retry(&source.identity, &source.session_id, target.spki())
                .await
                .is_err(),
            "a cancelled offer is not retried"
        );
        assert!(
            source
                .host
                .workspace
                .local_transfer_recovery(&source.session_id)
                .unwrap()
                .is_none()
        );
    }

    /// The journal of the staged pair rewritten to another revision: valid,
    /// settled, and different from what the person approved.
    fn rewrite_journal(staged: &Staged, revision: u64) {
        let journal = &staged.prepared.fusion.as_ref().unwrap().journal;
        let document: FusionDocument = serde_json::from_value(serde_json::json!({
            "protocol": 1,
            "leadSessionId": "22222222-2222-4222-8222-222222222222",
            "workspaceId": "source-workspace",
            "pair": {
                "lead": {"harness": "nano", "permissionMode": "native"},
                "sidekick": {"harness": "nano", "permissionMode": "native"},
                "options": {"briefPolicy": "prescriptive", "pushback": false, "autoDeliver": true, "leadNativeSubagents": false}
            },
            "sessions": [{"sessionId": SOURCE_SIDEKICK, "harness": "nano", "retired": false, "createdAt": "2026-11-01T00:00:00Z"}],
            "briefs": [],
            "stats": {"briefs": 0, "accepted": 0, "rejected": 0, "takenOver": 0, "rounds": 0},
            "revision": revision,
        }))
        .unwrap();
        fs::write(
            journal,
            piui_runtime::fusion::transfer::export_document(&document, revision)
                .unwrap()
                .journal,
        )
        .unwrap();
    }

    #[tokio::test]
    async fn recovery_adopts_a_pair_only_with_the_journal_the_person_approved() {
        let scratch = tempfile::tempdir().unwrap();
        let identity = IdentityKey::generate().unwrap();
        let source = IdentityKey::generate().unwrap();
        let host = HostState::open(scratch.path(), false).unwrap();
        start_forbidden(&host);
        let hooks = Arc::new(PairHooks::default());
        host.workspace.set_fusion_hooks(hooks.clone());
        let staged = staged_pair(&host, scratch.path(), &source, &identity).await;
        let lead = staged.offer.id.text();
        host.workspace
            .record_incoming_nano_intent(&host, &identity, &staged.incoming())
            .await
            .unwrap();
        let journal = staged.prepared.fusion.as_ref().unwrap().journal.clone();
        let approved = fs::read(&journal).unwrap();
        commit_acceptance(&host, scratch.path(), &source, &identity, &staged.offer);

        // The same journal path now holds another, perfectly valid document.
        rewrite_journal(&staged, 9);
        assert_ne!(fs::read(&journal).unwrap(), approved);
        assert!(
            host.workspace
                .recover_incoming_nano_work(&host)
                .await
                .unwrap()
                .is_empty(),
            "a journal other than the approved one is never adopted"
        );
        assert!(host.workspace.record(&lead).is_err());
        assert!(hooks.imported.lock().unwrap().is_empty());
        assert_eq!(pending_intents(&host), 1, "the approval stays");

        // The approved bytes are back: the same recovery now finishes.
        fs::write(&journal, &approved).unwrap();
        assert_eq!(
            host.workspace
                .recover_incoming_nano_work(&host)
                .await
                .unwrap(),
            vec![lead.clone()]
        );
        assert_eq!(hooks.imported.lock().unwrap().len(), 1);
        assert_eq!(pending_intents(&host), 0);
    }

    #[tokio::test]
    async fn a_retried_pair_may_find_only_its_own_adopted_sidekick_live() {
        let scratch = tempfile::tempdir().unwrap();
        let identity = IdentityKey::generate().unwrap();
        let source = IdentityKey::generate().unwrap();
        let host = HostState::open(scratch.path(), false).unwrap();
        host.workspace
            .set_fusion_hooks(Arc::new(PairHooks::default()));
        let staged = staged_pair(&host, scratch.path(), &source, &identity).await;
        let lead = staged.offer.id.text();
        let sidekick = derive_session_id(&lead, "fusion-sidekick");
        commit_acceptance(&host, scratch.path(), &source, &identity, &staged.offer);
        let directory = host
            .workspace
            .adopt_incoming_nano_work(&host, identity.spki(), &staged.incoming())
            .await
            .unwrap();
        let plan =
            plan_fusion(&staged.offer, &staged.prepared, &staged.workspace_id, None).unwrap();
        let adopted = |offer: &Handover, workspace: &str| {
            host.workspace
                .adopted_sidekick_id(offer, plan.as_ref(), workspace)
        };
        assert_eq!(
            adopted(&staged.offer, &staged.workspace_id),
            Some(sidekick.clone())
        );
        // Not exact: another generation, another folder, nothing adopted.
        let mut later = staged.offer.clone();
        later.generation = 5;
        assert_eq!(adopted(&later, &staged.workspace_id), None);
        assert_eq!(adopted(&staged.offer, "another-folder"), None);
        assert_eq!(
            host.workspace
                .adopted_sidekick_id(&staged.offer, None, &staged.workspace_id),
            None
        );

        // The adopted sidekick runs in the folder of its lead.
        let native_id = "sidekick-native-id";
        host.workspace.replace_native_spawner(move |config| async move {
            super::super::NativeRuntime::spawn_test_adapter(
                config,
                &format!(
                    r#"
                    const native = {{supported:true,enforcement:'native'}};
                    const unsupported = {{supported:false,enforcement:'unsupported'}};
                    return {{
                      snapshot() {{
                        return {{nativeId:'{native_id}',materialized:true,title:'Sidekick',
                          status:'idle',blocks:[],approvals:[],
                          capabilities:{{prompt:native,resume:native,models:native,approvals:native,instructions:unsupported,toolPolicy:native,nativeSubagents:unsupported}},models:[]}};
                      }},
                      dispose() {{ return null; }},
                    }};
                "#
                ),
            )
            .await
        });
        let authorize = |workspace: &str| {
            verified_project_directory(&host, workspace, true).map_err(WorkspaceError::from)
        };
        host.workspace
            .open_session(
                &host.live_runtime_operation_gate,
                &authorize,
                &sidekick,
                Arc::new(|_| {}),
            )
            .await
            .unwrap();
        assert!(host.workspace.live_runtime(&sidekick).unwrap().is_some());

        let writer = |own: &[&str]| {
            host.workspace
                .has_other_project_writer(&host, own, directory.canonical_path())
                .unwrap()
        };
        assert!(
            writer(&[lead.as_str()]),
            "an unknown live sidekick still refuses"
        );
        assert!(!writer(&[lead.as_str(), sidekick.as_str()]));
    }

    fn run_git(path: &Path, args: &[&str]) {
        let result = std::process::Command::new("git")
            .arg("-C")
            .arg(path)
            .args([
                "-c",
                "user.email=fixture@example.test",
                "-c",
                "user.name=Nano Fixture",
                "-c",
                "commit.gpgsign=false",
            ])
            .args(args)
            .output()
            .unwrap();
        assert!(
            result.status.success(),
            "{}",
            String::from_utf8_lossy(&result.stderr)
        );
    }

    #[tokio::test]
    async fn shared_git_preflight_refusal_is_shown_as_the_git_state_error() {
        let scratch = tempfile::tempdir().unwrap();
        let host = HostState::open(scratch.path(), false).unwrap();
        let git = host.workspace.inner.tools.git().unwrap();
        let repo = scratch.path().join("repo");
        fs::create_dir(&repo).unwrap();
        run_git(&repo, &["init"]);
        fs::write(repo.join("a.txt"), "a").unwrap();
        run_git(&repo, &["add", "a.txt"]);
        run_git(&repo, &["commit", "-m", "base"]);
        let repo = fs::canonicalize(&repo).unwrap();
        preflight_git_work(&git, &repo).await.unwrap();

        let merge = repo.join(".git").join("MERGE_HEAD");
        fs::write(&merge, "0".repeat(40)).unwrap();
        let refused = checkpoint_failure(preflight_git_work(&git, &repo).await.unwrap_err());
        assert_eq!(refused.code, GIT_STATE);
        assert!(refused.recoverable);
        fs::remove_file(merge).unwrap();
        preflight_git_work(&git, &repo).await.unwrap();
        // Only a refused Git state or path gets that message.
        assert_eq!(
            checkpoint_failure(CheckpointError::Preparation).code,
            "WORK_TRANSFER_INCOMPLETE"
        );
    }

    #[test]
    fn permission_modes_never_escalate_in_either_direction() {
        use work_checkpoint::PermissionMode as Signed;
        // The receiver grants at most the local approval-guarded mode.
        assert_eq!(received_mode(Signed::ReadOnly), PermissionMode::ReadOnly);
        assert_eq!(received_mode(Signed::Native), PermissionMode::Native);
        assert_eq!(received_mode(Signed::FullAccess), PermissionMode::Native);
        // A source seals what its current row says; workspace-write has no
        // shared-layer form and is refused rather than widened or narrowed.
        assert_eq!(
            sealed_mode(PermissionMode::ReadOnly).unwrap(),
            Signed::ReadOnly
        );
        assert_eq!(sealed_mode(PermissionMode::Native).unwrap(), Signed::Native);
        assert_eq!(
            sealed_mode(PermissionMode::FullAccess).unwrap(),
            Signed::FullAccess
        );
        assert!(sealed_mode(PermissionMode::WorkspaceWrite).is_err());
    }

    #[tokio::test]
    async fn received_row_takes_the_signed_mode_and_recovery_can_only_lower_it() {
        use work_checkpoint::PermissionMode as Signed;
        let scratch = tempfile::tempdir().unwrap();
        let identity = IdentityKey::generate().unwrap();
        let source = IdentityKey::generate().unwrap();
        let host = HostState::open(scratch.path(), false).unwrap();
        start_forbidden(&host);
        let mut seen = Vec::new();
        for (manifest, derived, expected) in [
            (
                &br#"{"version":1}"#[..],
                Signed::ReadOnly,
                PermissionMode::ReadOnly,
            ),
            (
                &br#"{"version":2,"permissionMode":"full-access"}"#[..],
                Signed::FullAccess,
                PermissionMode::Native,
            ),
        ] {
            let mut staged =
                staged_with_manifest(&host, scratch.path(), &source, &identity, manifest, derived)
                    .await;
            staged.prepared.native_id = Uuid::new_v4().to_string();
            // An approval saved as Native by an older build cannot raise a
            // read-only manifest: the row follows the signed manifest.
            let mut intent = IncomingIntent::new(&identity, &staged.incoming()).unwrap();
            intent.data.permission_mode = PermissionMode::Native;
            host.workspace
                .inner
                .transfers
                .record_intent(&intent)
                .unwrap();
            commit_acceptance(&host, scratch.path(), &source, &identity, &staged.offer);
            let id = staged.offer.id.text();
            assert_eq!(
                host.workspace
                    .recover_incoming_nano_work(&host)
                    .await
                    .unwrap(),
                vec![id.clone()]
            );
            assert_eq!(
                host.workspace.record(&id).unwrap().permission_mode,
                expected
            );
            seen.push(id);
        }
        assert_eq!(seen.len(), 2);

        // An approval of ReadOnly stays ReadOnly even under a native manifest.
        let mut staged = staged_transfer(&host, scratch.path(), &source, &identity).await;
        staged.prepared.native_id = Uuid::new_v4().to_string();
        let mut intent = IncomingIntent::new(&identity, &staged.incoming()).unwrap();
        intent.data.permission_mode = PermissionMode::ReadOnly;
        host.workspace
            .inner
            .transfers
            .record_intent(&intent)
            .unwrap();
        commit_acceptance(&host, scratch.path(), &source, &identity, &staged.offer);
        host.workspace
            .recover_incoming_nano_work(&host)
            .await
            .unwrap();
        assert_eq!(
            host.workspace
                .record(&staged.offer.id.text())
                .unwrap()
                .permission_mode,
            PermissionMode::ReadOnly
        );
    }

    #[tokio::test]
    async fn conflicting_native_catalog_row_refuses_readiness_and_publication() {
        let scratch = tempfile::tempdir().unwrap();
        let identity = IdentityKey::generate().unwrap();
        let source = IdentityKey::generate().unwrap();
        let host = HostState::open(scratch.path(), false).unwrap();
        let id = "01992858-7a9b-7b51-8262-430a9956ea75";
        let name = format!("rollout-2026-01-01T00-00-00-{id}.jsonl");
        let producer = Producer {
            format: HistoryFormat::CodexRolloutV1,
            version: "0.169.0".to_owned(),
            rollout_file_name: Some(name.clone()),
        };
        let history = format!("{{\"type\":\"session_meta\",\"payload\":{{\"id\":\"{id}\"}}}}\n");
        let object = serde_json::json!({
            "sha256": format!("{:x}", Sha256::digest(history.as_bytes())),
            "size": history.len()
        });
        let manifest = serde_json::to_vec(&serde_json::json!({
            "version": 4, "nativeId": id, "native": &producer, "permissionMode": "read-only",
            "checkpoint": &object, "files": [], "attachments": [],
            "git": { "head": "0".repeat(40), "branch": null, "indexSha256": "0".repeat(64),
                "bundle": &object, "indexPatch": null }
        }))
        .unwrap();
        let mut staged = staged_with(
            &host,
            scratch.path(),
            &source,
            &identity,
            &manifest,
            work_checkpoint::PermissionMode::ReadOnly,
            false,
        )
        .await;
        staged.prepared.native_id = id.to_owned();
        staged.prepared.native_path.set_file_name(name);
        fs::write(&staged.prepared.native_path, &history).unwrap();
        staged.prepared.native = Some(producer);
        let profile = work_checkpoint::managed_native_profile(
            &host.workspace.execution_host_root().unwrap(),
            HistoryFormat::CodexRolloutV1,
        )
        .unwrap();
        let target = work_checkpoint::check_managed_native_transfer(
            &staged.prepared,
            &profile,
            managed_generation(&staged.offer.work_id, 1).unwrap(),
        )
        .unwrap();
        let mut existing = fixture_row(
            &staged.offer.id.text(),
            &staged.workspace_id,
            id,
            &staged.prepared.native_path,
        );
        existing.harness = HarnessKind::Codex;
        existing.permission_mode = PermissionMode::FullAccess;
        host.workspace.insert_record(existing).unwrap();
        let error = host
            .workspace
            .record_incoming_nano_intent(&host, &identity, &staged.incoming())
            .await
            .unwrap_err();
        assert_eq!(error.code, NOT_LOCAL_OWNER);
        assert!(!target.exists());
        commit_acceptance(&host, scratch.path(), &source, &identity, &staged.offer);
        assert!(
            host.workspace
                .adopt_incoming_nano_work(&host, identity.spki(), &staged.incoming())
                .await
                .is_err()
        );
        assert!(!target.exists());
    }

    #[tokio::test]
    async fn native_decision_trusts_only_the_exact_prepared_folder() {
        let scratch = tempfile::tempdir().unwrap();
        let identity = IdentityKey::generate().unwrap();
        let source = IdentityKey::generate().unwrap();
        let host = HostState::open(scratch.path(), false).unwrap();
        let staged = staged_transfer(&host, scratch.path(), &source, &identity).await;
        let trust_of = |id: &str| {
            host.index
                .lock()
                .unwrap()
                .list_projects()
                .unwrap()
                .into_iter()
                .find(|project| project.id == id)
                .unwrap()
                .trust_state
        };
        host.index
            .lock()
            .unwrap()
            .update_project_trust(&staged.workspace_id, TrustState::Restricted)
            .unwrap();

        // A checkpoint that is not the one this offer committed to is refused.
        let other = PreparedCheckpoint {
            native_id: staged.prepared.native_id.clone(),
            native_path: staged.prepared.native_path.clone(),
            project_path: staged.prepared.project_path.clone(),
            attachments: Vec::new(),
            manifest_sha256: [1; 32],
            permission_mode: work_checkpoint::PermissionMode::Native,
            fusion: None,
            native: None,
        };
        assert!(
            host.workspace
                .trust_prepared_nano_project(&host, &staged.offer, &other)
                .await
                .is_err()
        );
        assert_eq!(trust_of(&staged.workspace_id), TrustState::Restricted);

        let trusted = host
            .workspace
            .trust_prepared_nano_project(&host, &staged.offer, &staged.prepared)
            .await
            .unwrap();
        assert_eq!(trusted, staged.workspace_id);
        assert_eq!(trust_of(&trusted), TrustState::Trusted);
        host.workspace
            .preflight_incoming_nano_work(&host, &staged.incoming())
            .await
            .unwrap();

        drop(host);
        let safe = HostState::open(scratch.path(), true).unwrap();
        assert!(
            safe.workspace
                .trust_prepared_nano_project(&safe, &staged.offer, &staged.prepared)
                .await
                .is_err()
        );
    }

    #[tokio::test]
    async fn recovery_needs_no_account_and_is_skipped_in_safe_mode() {
        let scratch = tempfile::tempdir().unwrap();
        let identity = IdentityKey::generate().unwrap();
        let source = IdentityKey::generate().unwrap();
        let host = HostState::open(scratch.path(), false).unwrap();
        let staged = staged_transfer(&host, scratch.path(), &source, &identity).await;
        host.workspace
            .record_incoming_nano_intent(&host, &identity, &staged.incoming())
            .await
            .unwrap();
        commit_acceptance(&host, scratch.path(), &source, &identity, &staged.offer);
        drop(host);

        // A restart in safe mode changes nothing and opens no network path.
        let safe = HostState::open(scratch.path(), true).unwrap();
        assert!(
            safe.workspace
                .recover_incoming_nano_work(&safe)
                .await
                .is_err()
        );
        assert!(safe.workspace.record(&staged.offer.id.text()).is_err());
        assert_eq!(pending_intents(&safe), 1);
        drop(safe);

        // The normal restart has no identity key and no sender, only the
        // device's public key saved with the approval.
        let host = HostState::open(scratch.path(), false).unwrap();
        start_forbidden(&host);
        let done = host.workspace.recover_incoming_nano_work(&host).await;
        assert_eq!(done.unwrap(), vec![staged.offer.id.text()]);
        assert_eq!(pending_intents(&host), 0);
    }

    #[tokio::test]
    async fn unsupported_git_state_is_found_before_the_running_process_is_stopped() {
        let scratch = tempfile::tempdir().unwrap();
        let identity = IdentityKey::generate().unwrap();
        let source = IdentityKey::generate().unwrap();
        let target = IdentityKey::generate().unwrap();
        let host = HostState::open(scratch.path(), false).unwrap();
        let staged = staged_transfer(&host, scratch.path(), &source, &identity).await;
        let id = staged.offer.id.text();
        commit_acceptance(&host, scratch.path(), &source, &identity, &staged.offer);
        let starts = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let counter = Arc::clone(&starts);
        host.workspace.replace_native_spawner(move |config| {
            counter.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            async {
                super::super::NativeRuntime::spawn_test_adapter(config, r#"
                    const native = {supported:true,enforcement:'native'};
                    const unsupported = {supported:false,enforcement:'unsupported'};
                    return {
                      snapshot() {
                        return {nativeId:'manifest-native-id',nativePath:config.nativePath,materialized:true,title:'Native test',
                          status:'idle',blocks:[],approvals:[],
                          capabilities:{prompt:native,resume:native,models:native,approvals:native,instructions:unsupported,toolPolicy:native,nativeSubagents:unsupported},models:[]};
                      },
                      dispose() { return null; },
                    };
                "#)
                .await
            }
        });
        host.workspace
            .register_incoming_nano_work(
                &host,
                &identity,
                staged.incoming(),
                Arc::new(|_| {}),
                None,
            )
            .await
            .unwrap();
        assert_eq!(starts.load(std::sync::atomic::Ordering::Relaxed), 1);
        let project = fs::canonicalize(&staged.prepared.project_path).unwrap();
        run_git(&project, &["init"]);
        run_git(&project, &["commit", "--allow-empty", "-m", "base"]);
        fs::write(project.join(".git").join("MERGE_HEAD"), "0".repeat(40)).unwrap();

        let refused = host
            .workspace
            .seal_nano_work(&host, &identity, &id, target.spki(), &[], (None, None))
            .await
            .err()
            .expect("a merge in progress cannot be sealed");
        assert_eq!(refused.code, GIT_STATE);
        assert!(
            host.workspace.live_runtime(&id).unwrap().is_some(),
            "the running process must not be stopped by a refused seal"
        );
        assert_eq!(starts.load(std::sync::atomic::Ordering::Relaxed), 1);
        assert!(
            host.workspace
                .execution_owner_store(&identity)
                .unwrap()
                .outgoing(&staged.offer.work_id)
                .unwrap()
                .is_none()
        );
    }
}
