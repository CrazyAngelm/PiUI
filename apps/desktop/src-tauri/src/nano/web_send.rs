//! "Continue in Nano Web": sends the transcript of one local chat, with the
//! attachments the person approved, to the person's Nano account as a **new
//! Web dialog**. The Web side then opens it for Hermes with that context. This
//! is the outgoing counterpart of [`super::web_dialog_transfer`] and uses the
//! same archive format, `nano-web-dialog-transfer-v1`
//! (`continuation-copy`).
//!
//! What it is and is not:
//!
//! - It is a **copy**. The local chat, its native history, its runtime and
//!   its files are only read; nothing is stopped, moved, renamed or deleted,
//!   whatever the outcome. Any refusal (a failed read, validation, access, a
//!   server that cannot take attachments yet, a rate limit, a lost
//!   connection) leaves the original exactly as it was.
//! - It is not a Git or project transfer and starts no agent. Only chat text
//!   (user and assistant turns, complete ones) and the files the person
//!   approved leave the computer. Tool steps and reasoning do not.
//! - It is not the work transfer between devices
//!   ([`super::connected_work`]); it shares no state with it.
//!
//! The pipeline, in order, every step failing closed:
//!
//! 1. the person's explicit consent (`consent: true`) for **this** chat, **these**
//!    files and **this** workspace is required before anything else;
//! 2. safe mode and a signed-out application make no account or network call;
//! 3. the target workspace must be one of the account's own workspaces
//!    (`status.workspaces`) and is chosen by the person: there is no implicit
//!    first or selected workspace;
//! 4. the transcript is the existing process-free history read of a locally
//!    verified session id, and each attachment is an id the person approved,
//!    re-resolved and copied by the canonical chat-file registry
//!    ([`crate::workspace_api::web_send`]); an unknown, repeated, unavailable
//!    or changed file fails the whole send, it is never skipped;
//! 5. the ZIP is built into a private spool file next to the Nano data by the
//!    writer shared with the headless host
//!    ([`piui_runtime::web_dialog_export`], named in `archive.rs`), and the
//!    spool is deleted on **every** outcome. Nano Web takes files only from
//!    user rows, so a file of an assistant turn or of no exported turn travels
//!    in an extra empty-text user row (at most ten files and no repeated name
//!    per row);
//! 6. the `Idempotency-Key` is derived from the target workspace and the
//!    SHA-256 of the exact archive bytes: sending the same snapshot again
//!    (a lost answer, a retry) repeats the key and the server answers
//!    `replayed`; a changed chat is a different snapshot and a new dialog.
//!    Nothing is stored locally;
//! 7. the account is re-checked and the archive is streamed by the Rust account
//!    client; the WebView never receives a token, an address, a path or the
//!    archive.
//!
//! Sizes come from the existing contract only: the account's plan limit
//! `maxRequestBytes` (checked in `piui_nano::context_transfers` for the
//! selected workspace) and the server's `413`; the Web message limit of 20 000
//! UTF-16 units, the name rule of the importer and the plain-ZIP offsets are
//! the only others. No size constant is invented here.

mod archive;

use std::fs::{File, OpenOptions};
use std::future::Future;
use std::path::Path;
use std::pin::Pin;
use std::sync::Arc;

use piui_nano::context_transfers::{
    ContextImportError, ContextImportReceipt, ImportKey, ImportWorkspaceId,
};
use piui_nano::{
    ContextTransferClient, ContextTransferError, NanoAccount, NanoAccountStateV1, NanoError,
};
use piui_runtime::workspace_runtime::NativeBlock;
use serde::{Deserialize, Serialize};
use tauri::State;

use crate::state::HostState;
use crate::workspace_api::WorkspaceError;
use crate::workspace_api::web_send::{WebSendFile, WebSendSource, read_source};

use super::NanoHost;

/// The spool folder under the Nano data folder.
const FOLDER: &str = "web-send";
/// Only a directory with this prefix in [`FOLDER`] is ever swept or created.
const TEMP_PREFIX: &str = "nano-send-";
const STAGING: &str = "files";
const ARCHIVE: &str = "archive.zip";

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum NanoWebSendError {
    SafeMode,
    SignInRequired,
    /// Another send is running.
    Busy,
    /// `consent` was not `true`.
    ConsentRequired,
    /// A malformed or repeated id, or a project that is not trusted.
    Invalid,
    /// The chat does not exist.
    NotFound,
    /// The workspace is not one of the account's workspaces.
    WorkspaceNotAllowed,
    /// An approved file is no longer available or changed while it was read.
    FileUnavailable,
    /// The chat has no complete user or assistant message to send.
    NothingToSend,
    TooLarge,
    Offline,
    RateLimited,
    CreditsExhausted,
    FeatureUnavailable,
    /// Nano Web cannot take files with a dialog (yet).
    AttachmentsNotSupported,
    /// Nano Web refused the archive.
    InvalidArchive,
    /// The same send is still running on the server; try again.
    InProgress,
    /// The server saw this key with another archive.
    Conflict,
    Unavailable,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct NanoWebSendRequest {
    session_id: String,
    /// One of the account's workspaces, chosen by the person.
    workspace_id: String,
    /// Canonical chat-file ids the person approved; may be empty.
    attachment_ids: Vec<String>,
    /// The person's explicit consent to send this chat and these files to
    /// the workspace. Anything but `true` is refused.
    consent: bool,
}

/// What the interface may show. No path, no Web dialog id, no address.
#[derive(Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct NanoWebSendV1 {
    workspace_name: String,
    /// User and assistant messages Nano Web stored.
    imported: u64,
    skipped: u64,
    /// Files in the archive.
    attachments: u64,
    /// The server already had this exact snapshot: no second dialog.
    replayed: bool,
}

type Pending<'a, T> = Pin<Box<dyn Future<Output = T> + Send + 'a>>;

/// The upload seam. The live one is the account's own client.
pub(crate) trait SendApi: Send + Sync {
    fn upload<'a>(
        &'a self,
        workspace: &'a ImportWorkspaceId,
        key: &'a ImportKey,
        archive: &'a File,
    ) -> Pending<'a, Result<ContextImportReceipt, ContextImportError>>;
}

struct Live(ContextTransferClient);

impl SendApi for Live {
    fn upload<'a>(
        &'a self,
        workspace: &'a ImportWorkspaceId,
        key: &'a ImportKey,
        archive: &'a File,
    ) -> Pending<'a, Result<ContextImportReceipt, ContextImportError>> {
        Box::pin(self.0.import_archive(workspace, key, archive))
    }
}

/// Builds the wire client; called only after the gate, so a signed-out
/// application and safe mode never reach it.
pub(crate) type Connect =
    dyn Fn(&NanoAccount, bool) -> Result<Box<dyn SendApi>, ContextTransferError> + Sync;

fn live_connect(
    account: &NanoAccount,
    safe_mode: bool,
) -> Result<Box<dyn SendApi>, ContextTransferError> {
    Ok(Box::new(Live(account.context_transfers(safe_mode)?)))
}

/// The history seam. The live one is the workspace's verified read.
pub(crate) trait Source: Send + Sync {
    fn read<'a>(
        &'a self,
        session_id: &'a str,
        approved: &'a [String],
        staging: &'a Path,
    ) -> Pending<'a, Result<WebSendSource, WorkspaceError>>;
}

struct HostSource<'a>(&'a HostState);

impl Source for HostSource<'_> {
    fn read<'a>(
        &'a self,
        session_id: &'a str,
        approved: &'a [String],
        staging: &'a Path,
    ) -> Pending<'a, Result<WebSendSource, WorkspaceError>> {
        Box::pin(read_source(self.0, session_id, approved, staging))
    }
}

/// One send at a time: the read, the spool and the upload are slow.
static OPERATION: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

/// Continues the chat as a new Nano Web dialog in a workspace of the account.
#[tauri::command]
pub async fn nano_web_send_v1(
    nano: State<'_, Arc<NanoHost>>,
    host: State<'_, HostState>,
    request: NanoWebSendRequest,
) -> Result<NanoWebSendV1, NanoWebSendError> {
    run_send(&nano, &host, &OPERATION, &live_connect, request).await
}

/// The same gate every account call uses: no safe mode, and signed in.
fn permitted(nano: &NanoHost, host: &HostState) -> Result<(), NanoWebSendError> {
    if host.safe_mode || nano.safe_mode {
        return Err(NanoWebSendError::SafeMode);
    }
    if nano.status().state != NanoAccountStateV1::SignedIn {
        return Err(NanoWebSendError::SignInRequired);
    }
    Ok(())
}

pub(crate) async fn run_send(
    nano: &NanoHost,
    host: &HostState,
    gate: &tokio::sync::Mutex<()>,
    connect: &Connect,
    request: NanoWebSendRequest,
) -> Result<NanoWebSendV1, NanoWebSendError> {
    // Consent first: a missing consent touches neither the account nor disk.
    if !request.consent {
        return Err(NanoWebSendError::ConsentRequired);
    }
    permitted(nano, host)?;
    let account = nano
        .live_account()
        .map_err(|_| NanoWebSendError::Unavailable)?;
    let api = connect(account, host.safe_mode || nano.safe_mode).map_err(connect_error)?;
    let _operation = gate.try_lock().map_err(|_| NanoWebSendError::Busy)?;
    let workspaces: Vec<(String, String)> = nano
        .status()
        .workspaces
        .into_iter()
        .map(|workspace| (workspace.id, workspace.name))
        .collect();
    let folder = nano.connector_home(FOLDER);
    let allowed = || permitted(nano, host);
    let source = HostSource(host);
    let flow = Flow {
        source: &source,
        api: api.as_ref(),
        folder: &folder,
        workspaces: &workspaces,
        gate: &allowed,
    };
    send(&flow, &request).await
}

fn connect_error(error: ContextTransferError) -> NanoWebSendError {
    match error {
        ContextTransferError::Account(NanoError::SafeMode) => NanoWebSendError::SafeMode,
        ContextTransferError::Account(NanoError::SignInRequired | NanoError::DeviceRevoked) => {
            NanoWebSendError::SignInRequired
        }
        _ => NanoWebSendError::Unavailable,
    }
}

/// Everything one send works with.
pub(crate) struct Flow<'a> {
    source: &'a dyn Source,
    api: &'a dyn SendApi,
    /// The spool folder.
    folder: &'a Path,
    /// The account's workspaces: id and name.
    workspaces: &'a [(String, String)],
    gate: &'a (dyn Fn() -> Result<(), NanoWebSendError> + Sync),
}

async fn send(
    flow: &Flow<'_>,
    request: &NanoWebSendRequest,
) -> Result<NanoWebSendV1, NanoWebSendError> {
    if !request.consent {
        return Err(NanoWebSendError::ConsentRequired);
    }
    (flow.gate)()?;
    let (workspace_id, workspace_name) = flow
        .workspaces
        .iter()
        .find(|(id, _)| *id == request.workspace_id)
        .ok_or(NanoWebSendError::WorkspaceNotAllowed)?;
    let workspace = ImportWorkspaceId::parse(workspace_id)
        .map_err(|_| NanoWebSendError::WorkspaceNotAllowed)?;

    prepare_folder(flow.folder).map_err(|_| NanoWebSendError::Unavailable)?;
    sweep(flow.folder);
    // Removed, with everything in it, on every way out of this function.
    let spool = tempfile::Builder::new()
        .prefix(TEMP_PREFIX)
        .tempdir_in(flow.folder)
        .map_err(|_| NanoWebSendError::Unavailable)?;
    let staging = spool.path().join(STAGING);
    std::fs::create_dir(&staging).map_err(|_| NanoWebSendError::Unavailable)?;

    let source = flow
        .source
        .read(&request.session_id, &request.attachment_ids, &staging)
        .await
        .map_err(source_error)?;
    let messages = export_messages(&source.blocks, &source.files)?;
    // A dialog of files alone is not a conversation: some turn must have text.
    if messages
        .iter()
        .all(|message| message.content.trim().is_empty())
    {
        return Err(NanoWebSendError::NothingToSend);
    }

    let attachments: Vec<archive::Attachment<'_>> = source
        .files
        .iter()
        .map(|file| archive::Attachment {
            name: &file.name,
            mime: file.mime,
            path: &file.path,
            size: file.size,
        })
        .collect();
    let spooled = OpenOptions::new()
        .read(true)
        .write(true)
        .create_new(true)
        .open(spool.path().join(ARCHIVE))
        .map_err(|_| NanoWebSendError::Unavailable)?;
    let built = archive::build(&spooled, &request.session_id, &messages, &attachments)
        .map_err(build_error)?;
    // What the spool holds is exactly what was hashed.
    if !spooled
        .metadata()
        .is_ok_and(|metadata| metadata.len() == built.bytes)
    {
        return Err(NanoWebSendError::Unavailable);
    }
    let key = ImportKey::for_snapshot(&workspace, &built.sha256)
        .map_err(|_| NanoWebSendError::Unavailable)?;

    // Sign-out or safe mode may have happened while the archive was built.
    (flow.gate)()?;
    let receipt = flow
        .api
        .upload(&workspace, &key, &spooled)
        .await
        .map_err(upload_error)?;
    Ok(NanoWebSendV1 {
        workspace_name: workspace_name.clone(),
        imported: receipt.imported,
        skipped: receipt.skipped,
        attachments: source.files.len() as u64,
        replayed: receipt.replayed,
    })
}

fn source_error(error: WorkspaceError) -> NanoWebSendError {
    match error.code {
        "SAFE_MODE" => NanoWebSendError::SafeMode,
        "INVALID_ARGUMENT" => NanoWebSendError::Invalid,
        "NOT_FOUND" => NanoWebSendError::NotFound,
        "CHAT_FILE_UNAVAILABLE" | "CHAT_FILE_FAILED" => NanoWebSendError::FileUnavailable,
        _ => NanoWebSendError::Unavailable,
    }
}

fn build_error(error: archive::BuildError) -> NanoWebSendError {
    match error {
        archive::BuildError::TooLarge => NanoWebSendError::TooLarge,
        archive::BuildError::Changed => NanoWebSendError::FileUnavailable,
        archive::BuildError::Io => NanoWebSendError::Unavailable,
    }
}

fn upload_error(error: ContextImportError) -> NanoWebSendError {
    use ContextImportError as E;
    use NanoError as N;
    match error {
        E::Account(N::SafeMode) => NanoWebSendError::SafeMode,
        E::Account(N::SignInRequired | N::DeviceRevoked) => NanoWebSendError::SignInRequired,
        E::Account(N::Offline) => NanoWebSendError::Offline,
        E::Account(N::RateLimited) => NanoWebSendError::RateLimited,
        E::Account(N::CreditsExhausted) => NanoWebSendError::CreditsExhausted,
        E::Account(N::FeatureUnavailable) => NanoWebSendError::FeatureUnavailable,
        E::Account(N::WorkspaceNotFound) => NanoWebSendError::WorkspaceNotAllowed,
        E::Account(_) | E::Protocol | E::Storage => NanoWebSendError::Unavailable,
        E::InvalidWorkspace | E::InvalidKey => NanoWebSendError::Invalid,
        E::AttachmentsNotSupported => NanoWebSendError::AttachmentsNotSupported,
        E::InvalidArchive => NanoWebSendError::InvalidArchive,
        E::IdempotencyConflict => NanoWebSendError::Conflict,
        E::ImportInProgress => NanoWebSendError::InProgress,
        E::TooLarge => NanoWebSendError::TooLarge,
    }
}

/// The rows of the archive: the shared export rule of
/// [`piui_runtime::web_dialog_export`], the same one the headless host uses.
/// A file attaches to the user turn it belongs to; one that belongs to an
/// assistant turn or to none follows in an empty-text user row, because Nano
/// Web takes files only from user rows (at most ten per row, no repeated
/// name). A truncated block is refused: nothing is silently shortened.
fn export_messages(
    blocks: &[NativeBlock],
    files: &[WebSendFile],
) -> Result<Vec<archive::Message>, NanoWebSendError> {
    let origins: Vec<archive::FileOrigin<'_>> = files
        .iter()
        .map(|file| archive::FileOrigin {
            name: &file.name,
            block_ids: &file.block_ids,
        })
        .collect();
    archive::export_messages(blocks, &origins)
        .map_err(|archive::ExportError::Truncated| NanoWebSendError::Unavailable)
}

/// The spool folder: private to the person on Unix, an ordinary app-data
/// folder on Windows (as every other Nano folder).
fn prepare_folder(folder: &Path) -> std::io::Result<()> {
    std::fs::create_dir_all(folder)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        std::fs::set_permissions(folder, std::fs::Permissions::from_mode(0o700))?;
    }
    Ok(())
}

/// Removes what a crash left behind: only a real (not linked) directory with
/// this module's prefix. One send runs at a time, so none of them is live.
fn sweep(folder: &Path) {
    let Ok(entries) = std::fs::read_dir(folder) else {
        return;
    };
    for entry in entries.flatten() {
        let named = entry
            .file_name()
            .to_str()
            .is_some_and(|name| name.starts_with(TEMP_PREFIX));
        let plain = std::fs::symlink_metadata(entry.path())
            .is_ok_and(|metadata| metadata.is_dir() && !metadata.file_type().is_symlink());
        if named && plain {
            let _ = std::fs::remove_dir_all(entry.path());
        }
    }
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;
    use std::sync::Mutex;
    use std::sync::atomic::{AtomicUsize, Ordering};

    use super::archive::tests::{binary, importer_accepts, read_zip};
    use super::*;
    use crate::nano::tests::test_dir;
    use piui_runtime::workspace_runtime::{BlockKind, BlockStatus};

    const SESSION: &str = "7f9d6b3e-8f6a-4c3a-9d5e-3f2c1a0b9e8d";
    const FIRST: &str = "ws_synthetic01";
    const SECOND: &str = "ws_synthetic02";

    #[derive(Clone)]
    struct FileSpec {
        id: &'static str,
        name: &'static str,
        bytes: Vec<u8>,
        blocks: Vec<&'static str>,
    }

    struct Seen {
        workspace: String,
        key: String,
        archive: Vec<u8>,
    }

    /// Serves a scripted history and stages scripted files like the real
    /// registry does: a copy of the bytes inside the staging directory.
    struct FakeSource {
        blocks: Vec<NativeBlock>,
        files: Vec<FileSpec>,
        refusal: Option<WorkspaceError>,
        originals: PathBuf,
        reads: AtomicUsize,
    }

    impl Source for FakeSource {
        fn read<'a>(
            &'a self,
            _session_id: &'a str,
            approved: &'a [String],
            staging: &'a Path,
        ) -> Pending<'a, Result<WebSendSource, WorkspaceError>> {
            self.reads.fetch_add(1, Ordering::SeqCst);
            let result = (|| {
                if let Some(refusal) = &self.refusal {
                    return Err(refusal.clone());
                }
                let mut files = Vec::new();
                for id in approved {
                    let spec = self
                        .files
                        .iter()
                        .find(|spec| spec.id == id)
                        .ok_or_else(WorkspaceError::invalid)?;
                    let original = self.originals.join(spec.id);
                    let staged = staging.join(spec.id);
                    std::fs::copy(&original, &staged).map_err(|_| WorkspaceError::io())?;
                    files.push(WebSendFile {
                        name: spec.name.to_owned(),
                        mime: "application/octet-stream",
                        block_ids: spec.blocks.iter().map(|id| (*id).to_owned()).collect(),
                        path: staged,
                        size: spec.bytes.len() as u64,
                    });
                }
                Ok(WebSendSource {
                    blocks: self.blocks.clone(),
                    files,
                })
            })();
            Box::pin(async move { result })
        }
    }

    struct FakeApi {
        answers: Mutex<Vec<Result<ContextImportReceipt, ContextImportError>>>,
        seen: Mutex<Vec<Seen>>,
    }

    impl FakeApi {
        fn answering(answers: Vec<Result<ContextImportReceipt, ContextImportError>>) -> Self {
            Self {
                answers: Mutex::new(answers),
                seen: Mutex::new(Vec::new()),
            }
        }

        fn calls(&self) -> usize {
            self.seen.lock().expect("seen").len()
        }
    }

    impl SendApi for FakeApi {
        fn upload<'a>(
            &'a self,
            workspace: &'a ImportWorkspaceId,
            key: &'a ImportKey,
            archive: &'a File,
        ) -> Pending<'a, Result<ContextImportReceipt, ContextImportError>> {
            use std::io::{Read as _, Seek as _, SeekFrom};
            let mut reader = archive.try_clone().expect("clone");
            reader.seek(SeekFrom::Start(0)).expect("seek");
            let mut bytes = Vec::new();
            reader.read_to_end(&mut bytes).expect("read archive");
            self.seen.lock().expect("seen").push(Seen {
                workspace: workspace.as_str().to_owned(),
                key: key.as_str().to_owned(),
                archive: bytes,
            });
            let answer = {
                let mut answers = self.answers.lock().expect("answers");
                if answers.len() > 1 {
                    answers.remove(0)
                } else {
                    answers.first().cloned().expect("a scripted answer")
                }
            };
            Box::pin(async move { answer })
        }
    }

    fn receipt(imported: u64, skipped: u64, replayed: bool) -> ContextImportReceipt {
        ContextImportReceipt {
            session_id: "hs_synthetic".into(),
            workspace_id: FIRST.into(),
            imported,
            skipped,
            replayed,
        }
    }

    fn block(id: &str, kind: BlockKind, text: Option<&str>) -> NativeBlock {
        NativeBlock {
            id: id.to_owned(),
            kind,
            label: String::new(),
            status: BlockStatus::Complete,
            text: text.map(str::to_owned),
            created_at: None,
            parent_id: None,
            safe_summary: None,
            title: None,
            tool_name: None,
            collapsible: None,
            truncated: None,
            fallback: None,
        }
    }

    fn history() -> Vec<NativeBlock> {
        vec![
            block(
                "b1",
                BlockKind::User,
                Some("Please review the attached data."),
            ),
            block("b2", BlockKind::Thinking, Some("private reasoning")),
            block("b3", BlockKind::Tool, Some("ls -la")),
            block("b4", BlockKind::Assistant, Some("Reviewed. See the notes.")),
        ]
    }

    struct Rig {
        directory: PathBuf,
        folder: PathBuf,
        originals: PathBuf,
    }

    impl Rig {
        fn new(purpose: &str) -> Self {
            let directory = test_dir(purpose);
            let originals = directory.join("originals");
            std::fs::create_dir_all(&originals).expect("originals");
            Self {
                folder: directory.join(FOLDER),
                originals,
                directory,
            }
        }

        fn source(&self, files: &[FileSpec]) -> FakeSource {
            for spec in files {
                std::fs::write(self.originals.join(spec.id), &spec.bytes).expect("original");
            }
            FakeSource {
                blocks: history(),
                files: files.to_vec(),
                refusal: None,
                originals: self.originals.clone(),
                reads: AtomicUsize::new(0),
            }
        }

        /// What the spool folder holds now.
        fn spool_entries(&self) -> usize {
            std::fs::read_dir(&self.folder).map_or(0, Iterator::count)
        }
    }

    impl Drop for Rig {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.directory);
        }
    }

    fn data_file() -> FileSpec {
        FileSpec {
            id: "11111111-1111-4111-8111-111111111111",
            name: "data.bin",
            bytes: binary(70_000, 5),
            blocks: vec!["b4"],
        }
    }

    fn notes_file() -> FileSpec {
        FileSpec {
            id: "22222222-2222-4222-8222-222222222222",
            name: "notes: final?.txt",
            bytes: b"plain notes\n".to_vec(),
            blocks: vec!["not-an-exported-block"],
        }
    }

    fn workspaces() -> Vec<(String, String)> {
        vec![
            (FIRST.to_owned(), "Personal".to_owned()),
            (SECOND.to_owned(), "Team".to_owned()),
        ]
    }

    fn ok_gate() -> Result<(), NanoWebSendError> {
        Ok(())
    }

    fn request(workspace: &str, ids: &[&str]) -> NanoWebSendRequest {
        NanoWebSendRequest {
            session_id: SESSION.to_owned(),
            workspace_id: workspace.to_owned(),
            attachment_ids: ids.iter().map(|id| (*id).to_owned()).collect(),
            consent: true,
        }
    }

    fn flow<'a>(
        rig: &'a Rig,
        source: &'a FakeSource,
        api: &'a FakeApi,
        workspaces: &'a [(String, String)],
    ) -> Flow<'a> {
        Flow {
            source,
            api,
            folder: &rig.folder,
            workspaces,
            gate: &ok_gate,
        }
    }

    #[tokio::test]
    async fn a_chat_and_its_approved_files_go_as_one_verified_archive() {
        let rig = Rig::new("web-send-happy");
        let data = data_file();
        let notes = notes_file();
        let source = rig.source(&[data.clone(), notes.clone()]);
        let api = FakeApi::answering(vec![Ok(receipt(2, 0, false))]);
        let list = workspaces();
        let sent = send(
            &flow(&rig, &source, &api, &list),
            &request(SECOND, &[data.id, notes.id]),
        )
        .await
        .expect("sent");
        assert_eq!(
            sent,
            NanoWebSendV1 {
                workspace_name: "Team".into(),
                imported: 2,
                skipped: 0,
                attachments: 2,
                replayed: false,
            }
        );
        let seen = api.seen.lock().expect("seen");
        assert_eq!(seen.len(), 1);
        // The workspace is the one the person chose, not the first.
        assert_eq!(seen[0].workspace, SECOND);
        let entries = read_zip(&seen[0].archive);
        // Two turns and two attachment rows: Nano Web takes files only from
        // user rows, so the assistant's file and the unlinked one each follow
        // in an empty-text user row.
        assert_eq!(importer_accepts(&entries), (4, 2));
        assert_eq!(entries[1].data, data.bytes, "binary bytes are untouched");
        assert_eq!(entries[2].data, notes.bytes);
        assert_eq!(entries[1].name, "attachments/1/file-data.bin");
        assert_eq!(entries[2].name, "attachments/2/file-notes_ final_.txt");
        // No reasoning and no tool step travels.
        let text = std::str::from_utf8(&entries[0].data).expect("utf-8");
        assert_eq!(text.lines().count(), 4);
        assert!(!text.contains("private reasoning") && !text.contains("ls -la"));
        let rows: Vec<serde_json::Value> = text
            .lines()
            .map(|line| serde_json::from_str(line).expect("json"))
            .collect();
        for (row, (role, empty, files)) in rows.iter().zip([
            ("user", false, 0),
            ("assistant", false, 0),
            ("user", true, 1),
            ("user", true, 1),
        ]) {
            assert_eq!(row["role"], role);
            assert_eq!(row["content"] == "", empty);
            assert_eq!(row["attachments"].as_array().expect("files").len(), files);
        }
        // No path, no local id of the chat file appears anywhere in the archive.
        let all = String::from_utf8_lossy(&seen[0].archive).into_owned();
        assert!(!all.contains(data.id) && !all.contains("originals"));
        // The spool is gone and the originals are untouched.
        assert_eq!(rig.spool_entries(), 0);
        assert_eq!(
            std::fs::read(rig.originals.join(data.id)).expect("kept"),
            data.bytes
        );
    }

    #[tokio::test]
    async fn the_same_snapshot_repeats_its_key_and_a_changed_one_does_not() {
        let rig = Rig::new("web-send-idempotency");
        let data = data_file();
        let source = rig.source(std::slice::from_ref(&data));
        let api = FakeApi::answering(vec![
            Ok(receipt(2, 0, false)),
            Ok(receipt(2, 0, true)),
            Ok(receipt(2, 0, false)),
            Ok(receipt(2, 0, false)),
            Ok(receipt(3, 0, false)),
        ]);
        let list = workspaces();
        let one = flow(&rig, &source, &api, &list);
        let first = send(&one, &request(FIRST, &[data.id]))
            .await
            .expect("first");
        let again = send(&one, &request(FIRST, &[data.id]))
            .await
            .expect("again");
        assert!(
            !first.replayed && again.replayed,
            "the server's replay is shown"
        );
        // Another workspace: a different key for the same bytes.
        send(&one, &request(SECOND, &[data.id]))
            .await
            .expect("other workspace");
        // Another file selection: another archive.
        send(&one, &request(FIRST, &[]))
            .await
            .expect("without the file");
        // A new message in the chat: another snapshot.
        let mut longer = rig.source(std::slice::from_ref(&data));
        longer
            .blocks
            .push(block("b5", BlockKind::User, Some("One more thing.")));
        let two = flow(&rig, &longer, &api, &list);
        send(&two, &request(FIRST, &[data.id]))
            .await
            .expect("changed chat");

        let seen = api.seen.lock().expect("seen");
        assert_eq!(seen.len(), 5);
        assert_eq!(seen[0].key, seen[1].key, "a retry repeats the key");
        assert_eq!(seen[0].archive, seen[1].archive, "and the exact bytes");
        let keys: std::collections::HashSet<&str> =
            seen.iter().map(|call| call.key.as_str()).collect();
        assert_eq!(
            keys.len(),
            4,
            "workspace, files and chat each change the key"
        );
        for call in seen.iter() {
            assert!(ImportKey::parse(&call.key).is_ok());
        }
    }

    #[tokio::test]
    async fn consent_workspace_and_gate_are_checked_before_anything_is_read() {
        let rig = Rig::new("web-send-gates");
        let source = rig.source(&[]);
        let api = FakeApi::answering(vec![Ok(receipt(2, 0, false))]);
        let list = workspaces();

        let mut without = request(FIRST, &[]);
        without.consent = false;
        assert_eq!(
            send(&flow(&rig, &source, &api, &list), &without).await,
            Err(NanoWebSendError::ConsentRequired)
        );
        // Not one of the account's workspaces (or empty): never a default.
        for other in ["ws_elsewhere", "", "ws_synthetic0", "WS_SYNTHETIC01"] {
            assert_eq!(
                send(&flow(&rig, &source, &api, &list), &request(other, &[])).await,
                Err(NanoWebSendError::WorkspaceNotAllowed),
                "{other:?}"
            );
        }
        // A malformed id in the account's list is not trusted either.
        let odd = vec![("not-a-workspace".to_owned(), "Odd".to_owned())];
        assert_eq!(
            send(
                &flow(&rig, &source, &api, &odd),
                &request("not-a-workspace", &[])
            )
            .await,
            Err(NanoWebSendError::WorkspaceNotAllowed)
        );
        // Safe mode or a signed-out account.
        for refusal in [NanoWebSendError::SafeMode, NanoWebSendError::SignInRequired] {
            let closed = move || -> Result<(), NanoWebSendError> { Err(refusal) };
            let gated = Flow {
                source: &source,
                api: &api,
                folder: &rig.folder,
                workspaces: &list,
                gate: &closed,
            };
            assert_eq!(send(&gated, &request(FIRST, &[])).await, Err(refusal));
        }
        assert_eq!(source.reads.load(Ordering::SeqCst), 0, "nothing was read");
        assert_eq!(api.calls(), 0, "nothing was sent");
        assert!(!rig.folder.exists(), "no spool was even created");
    }

    #[tokio::test]
    async fn the_gate_is_asked_again_before_the_upload() {
        let rig = Rig::new("web-send-regate");
        let source = rig.source(&[]);
        let api = FakeApi::answering(vec![Ok(receipt(2, 0, false))]);
        let list = workspaces();
        let asked = AtomicUsize::new(0);
        // Open for the first check, closed once the archive is built.
        let gate = || {
            if asked.fetch_add(1, Ordering::SeqCst) == 0 {
                Ok(())
            } else {
                Err(NanoWebSendError::SignInRequired)
            }
        };
        let flow = Flow {
            source: &source,
            api: &api,
            folder: &rig.folder,
            workspaces: &list,
            gate: &gate,
        };
        assert_eq!(
            send(&flow, &request(FIRST, &[])).await,
            Err(NanoWebSendError::SignInRequired)
        );
        assert_eq!(source.reads.load(Ordering::SeqCst), 1);
        assert_eq!(api.calls(), 0, "a sign-out during the build sends nothing");
        assert_eq!(rig.spool_entries(), 0);
    }

    #[tokio::test]
    async fn an_unknown_id_or_a_refused_read_fails_the_whole_send_and_keeps_the_original() {
        let rig = Rig::new("web-send-id-access");
        let data = data_file();
        let api = FakeApi::answering(vec![Ok(receipt(2, 0, false))]);
        let list = workspaces();

        // An attachment id the registry does not know.
        let source = rig.source(std::slice::from_ref(&data));
        assert_eq!(
            send(
                &flow(&rig, &source, &api, &list),
                &request(FIRST, &[data.id, "99999999-9999-4999-8999-999999999999"])
            )
            .await,
            Err(NanoWebSendError::Invalid)
        );
        // Each refusal of the host read has its own answer.
        let cases = [
            (WorkspaceError::not_found(), NanoWebSendError::NotFound),
            (WorkspaceError::invalid(), NanoWebSendError::Invalid),
            (WorkspaceError::safe_mode(), NanoWebSendError::SafeMode),
            (WorkspaceError::io(), NanoWebSendError::Unavailable),
            (
                WorkspaceError {
                    code: "CHAT_FILE_UNAVAILABLE",
                    message: "gone",
                    recoverable: true,
                },
                NanoWebSendError::FileUnavailable,
            ),
        ];
        for (refusal, expected) in cases {
            let mut refusing = rig.source(std::slice::from_ref(&data));
            refusing.refusal = Some(refusal);
            assert_eq!(
                send(
                    &flow(&rig, &refusing, &api, &list),
                    &request(FIRST, &[data.id])
                )
                .await,
                Err(expected)
            );
        }
        assert_eq!(api.calls(), 0, "no refusal reaches the network");
        assert_eq!(rig.spool_entries(), 0, "the spool is removed each time");
        assert_eq!(
            std::fs::read(rig.originals.join(data.id)).expect("original kept"),
            data.bytes
        );
    }

    #[tokio::test]
    async fn a_chat_without_a_complete_turn_or_with_a_truncated_one_sends_nothing() {
        let rig = Rig::new("web-send-empty");
        let api = FakeApi::answering(vec![Ok(receipt(2, 0, false))]);
        let list = workspaces();

        let mut streaming = block("s1", BlockKind::Assistant, Some("half an answer"));
        streaming.status = BlockStatus::Streaming;
        let mut empty = rig.source(&[]);
        empty.blocks = vec![
            block("t1", BlockKind::Tool, Some("output")),
            block("t2", BlockKind::Thinking, Some("thoughts")),
            block("t3", BlockKind::User, Some("   ")),
            block("t4", BlockKind::Assistant, None),
            streaming,
        ];
        assert_eq!(
            send(&flow(&rig, &empty, &api, &list), &request(FIRST, &[])).await,
            Err(NanoWebSendError::NothingToSend)
        );

        let mut clipped = rig.source(&[]);
        let mut long = block("c1", BlockKind::Assistant, Some("Clipped."));
        long.truncated = Some(true);
        clipped.blocks = vec![block("c0", BlockKind::User, Some("Hi")), long];
        assert_eq!(
            send(&flow(&rig, &clipped, &api, &list), &request(FIRST, &[])).await,
            Err(NanoWebSendError::Unavailable)
        );
        assert_eq!(api.calls(), 0);
        assert_eq!(rig.spool_entries(), 0);
    }

    #[tokio::test]
    async fn every_server_refusal_is_typed_deletes_the_spool_and_never_touches_the_original() {
        use ContextImportError as E;
        let rig = Rig::new("web-send-refusals");
        let data = data_file();
        let list = workspaces();
        let cases = [
            (
                E::AttachmentsNotSupported,
                NanoWebSendError::AttachmentsNotSupported,
            ),
            (E::InvalidArchive, NanoWebSendError::InvalidArchive),
            (E::IdempotencyConflict, NanoWebSendError::Conflict),
            (E::ImportInProgress, NanoWebSendError::InProgress),
            (E::TooLarge, NanoWebSendError::TooLarge),
            (E::Protocol, NanoWebSendError::Unavailable),
            (E::Storage, NanoWebSendError::Unavailable),
            (E::InvalidKey, NanoWebSendError::Invalid),
            (E::Account(NanoError::Offline), NanoWebSendError::Offline),
            (
                E::Account(NanoError::RateLimited),
                NanoWebSendError::RateLimited,
            ),
            (
                E::Account(NanoError::CreditsExhausted),
                NanoWebSendError::CreditsExhausted,
            ),
            (
                E::Account(NanoError::FeatureUnavailable),
                NanoWebSendError::FeatureUnavailable,
            ),
            (
                E::Account(NanoError::WorkspaceNotFound),
                NanoWebSendError::WorkspaceNotAllowed,
            ),
            (
                E::Account(NanoError::DeviceRevoked),
                NanoWebSendError::SignInRequired,
            ),
            (
                E::Account(NanoError::ClientTooOld),
                NanoWebSendError::Unavailable,
            ),
        ];
        for (refusal, expected) in cases {
            let source = rig.source(std::slice::from_ref(&data));
            let api = FakeApi::answering(vec![Err(refusal)]);
            assert_eq!(
                send(
                    &flow(&rig, &source, &api, &list),
                    &request(FIRST, &[data.id])
                )
                .await,
                Err(expected),
                "{refusal:?}"
            );
            assert_eq!(api.calls(), 1);
            assert_eq!(rig.spool_entries(), 0, "{refusal:?}");
            assert_eq!(
                std::fs::read(rig.originals.join(data.id)).expect("original kept"),
                data.bytes
            );
        }
    }

    #[tokio::test]
    async fn a_retry_after_a_running_import_sends_the_same_key_and_bytes() {
        let rig = Rig::new("web-send-in-progress");
        let data = data_file();
        let source = rig.source(std::slice::from_ref(&data));
        let api = FakeApi::answering(vec![
            Err(ContextImportError::ImportInProgress),
            Ok(receipt(2, 0, true)),
        ]);
        let list = workspaces();
        let one = flow(&rig, &source, &api, &list);
        assert_eq!(
            send(&one, &request(FIRST, &[data.id])).await,
            Err(NanoWebSendError::InProgress)
        );
        let done = send(&one, &request(FIRST, &[data.id]))
            .await
            .expect("retried");
        assert!(done.replayed);
        let seen = api.seen.lock().expect("seen");
        assert_eq!(seen[0].key, seen[1].key);
        assert_eq!(seen[0].archive, seen[1].archive);
    }

    #[tokio::test]
    async fn a_stale_spool_from_a_crash_is_swept_and_foreign_entries_are_left_alone() {
        let rig = Rig::new("web-send-sweep");
        std::fs::create_dir_all(rig.folder.join(format!("{TEMP_PREFIX}old"))).expect("stale");
        std::fs::write(
            rig.folder.join(format!("{TEMP_PREFIX}old/archive.zip")),
            b"PK",
        )
        .expect("stale file");
        std::fs::create_dir_all(rig.folder.join("keep-me")).expect("foreign dir");
        std::fs::write(rig.folder.join("notes.txt"), b"mine").expect("foreign file");
        let source = rig.source(&[]);
        let api = FakeApi::answering(vec![Ok(receipt(2, 0, false))]);
        let list = workspaces();
        send(&flow(&rig, &source, &api, &list), &request(FIRST, &[]))
            .await
            .expect("sent");
        assert!(!rig.folder.join(format!("{TEMP_PREFIX}old")).exists());
        assert!(rig.folder.join("keep-me").is_dir());
        assert_eq!(
            std::fs::read(rig.folder.join("notes.txt")).expect("kept"),
            b"mine"
        );
        assert_eq!(rig.spool_entries(), 2);
    }

    #[test]
    fn turns_keep_their_order_files_find_their_turn_and_long_turns_are_split() {
        let long = format!("{}\n{}", "a".repeat(15_000), "b".repeat(15_000));
        let blocks = vec![
            block("u1", BlockKind::User, Some("First")),
            block("x1", BlockKind::Custom, Some("a custom card")),
            block("a1", BlockKind::Assistant, Some(&long)),
            block("e1", BlockKind::Error, Some("boom")),
            block("c1", BlockKind::Compaction, Some("summary")),
            block("u2", BlockKind::User, Some("Last")),
        ];
        let file = |blocks: &[&'static str]| WebSendFile {
            name: "f".into(),
            mime: "text/plain",
            block_ids: blocks.iter().map(|id| (*id).to_owned()).collect(),
            path: PathBuf::new(),
            size: 0,
        };
        // One file of the long assistant turn, one of a block that is not
        // exported (a tool card), one with no block at all. (A file of a user
        // turn rides on that turn: see the runtime's export tests.)
        let files = vec![file(&["tool-9", "a1"]), file(&["tool-9"]), file(&[])];
        let messages = export_messages(&blocks, &files).expect("messages");
        let roles: Vec<&str> = messages.iter().map(|message| message.role).collect();
        // Nano Web takes files only from user rows, so the assistant's file
        // follows its turn in an empty-text user row, and the two files with
        // no exported block follow the text, one row each because both are
        // called `f` (a name is never repeated in one row).
        assert_eq!(
            roles,
            [
                "user",
                "assistant",
                "assistant",
                "user",
                "user",
                "user",
                "user"
            ]
        );
        assert_eq!(messages[0].content, "First");
        assert_eq!(
            [messages[1].content.as_str(), messages[2].content.as_str()].concat(),
            long,
            "the long turn is split without loss"
        );
        assert!(
            messages.iter().all(|message| {
                message.content.encode_utf16().count() <= archive::MESSAGE_UNITS
            })
        );
        assert!(messages[1].files.is_empty() && messages[2].files.is_empty());
        assert_eq!(
            (messages[3].content.as_str(), messages[3].files.as_slice()),
            ("", &[0][..])
        );
        assert_eq!(messages[4].content, "Last");
        assert!(messages[4].files.is_empty());
        assert_eq!(messages[5].files, [1]);
        assert_eq!(messages[6].files, [2]);
        assert!(
            messages
                .iter()
                .all(|message| message.role == "user" || message.files.is_empty()),
            "an assistant row never carries files"
        );
    }

    const CONTRACT: &str = include_str!(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../../contracts/nano-web-send-v1.ts"
    ));

    /// The quoted members of `export type <name> = 'a' | 'b';`.
    fn ts_union(name: &str) -> Vec<String> {
        let start = CONTRACT
            .find(&format!("export type {name} ="))
            .expect("union in the contract");
        let body = &CONTRACT[start..];
        let body = &body[..body.find(';').expect("end of the union")];
        body.split('\'')
            .skip(1)
            .step_by(2)
            .map(str::to_owned)
            .collect()
    }

    #[test]
    fn the_error_names_match_the_typescript_contract() {
        use NanoWebSendError as E;
        // Every variant, listed once: adding one without the contract fails.
        let all = [
            E::SafeMode,
            E::SignInRequired,
            E::Busy,
            E::ConsentRequired,
            E::Invalid,
            E::NotFound,
            E::WorkspaceNotAllowed,
            E::FileUnavailable,
            E::NothingToSend,
            E::TooLarge,
            E::Offline,
            E::RateLimited,
            E::CreditsExhausted,
            E::FeatureUnavailable,
            E::AttachmentsNotSupported,
            E::InvalidArchive,
            E::InProgress,
            E::Conflict,
            E::Unavailable,
        ];
        let mut rust: Vec<String> = all
            .iter()
            .map(|error| {
                serde_json::to_value(error)
                    .expect("json")
                    .as_str()
                    .expect("string")
                    .to_owned()
            })
            .collect();
        let mut typescript = ts_union("NanoWebSendErrorV1");
        rust.sort();
        typescript.sort();
        assert_eq!(rust, typescript);
        for literal in ["nano_web_send_v1", "nano-web-dialog-transfer-v1"] {
            assert!(CONTRACT.contains(&format!("'{literal}'")), "{literal}");
        }
    }

    #[test]
    fn the_request_refuses_unknown_fields_and_a_missing_consent() {
        let good = serde_json::json!({
            "sessionId": SESSION, "workspaceId": FIRST, "attachmentIds": [], "consent": true,
        });
        let parsed: NanoWebSendRequest = serde_json::from_value(good.clone()).expect("request");
        assert!(parsed.consent);
        let mut extra = good.clone();
        extra["path"] = serde_json::json!("C:/secret");
        assert!(serde_json::from_value::<NanoWebSendRequest>(extra).is_err());
        let mut missing = good;
        missing.as_object_mut().expect("object").remove("consent");
        assert!(serde_json::from_value::<NanoWebSendRequest>(missing).is_err());
    }

    #[tokio::test]
    async fn a_signed_out_application_and_safe_mode_make_no_account_call() {
        let directory = test_dir("web-send-signed-out");
        let called = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
        let connect_called = called.clone();
        let connect =
            move |_: &NanoAccount, _: bool| -> Result<Box<dyn SendApi>, ContextTransferError> {
                connect_called.store(true, Ordering::SeqCst);
                Err(ContextTransferError::NotFound)
            };
        for safe in [false, true] {
            let nano = NanoHost::for_tests(&directory, safe);
            let host = HostState::open(&directory.join("host"), safe).expect("host state");
            let gate = tokio::sync::Mutex::new(());
            let refused = run_send(&nano, &host, &gate, &connect, request(FIRST, &[]))
                .await
                .err();
            assert_eq!(
                refused,
                Some(if safe {
                    NanoWebSendError::SafeMode
                } else {
                    NanoWebSendError::SignInRequired
                })
            );
        }
        // And no consent: refused before the account is even looked at.
        let nano = NanoHost::for_tests(&directory, false);
        let host = HostState::open(&directory.join("host2"), false).expect("host state");
        let gate = tokio::sync::Mutex::new(());
        let mut without = request(FIRST, &[]);
        without.consent = false;
        assert_eq!(
            run_send(&nano, &host, &gate, &connect, without).await.err(),
            Some(NanoWebSendError::ConsentRequired)
        );
        assert!(
            !called.load(Ordering::SeqCst),
            "no account client was built"
        );
        assert!(!directory.join("nano").join(FOLDER).exists(), "no spool");
        let _ = std::fs::remove_dir_all(directory);
    }
}
