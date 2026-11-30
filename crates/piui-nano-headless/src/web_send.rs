//! Headless session -> Nano Web: `web-send <transfer-id> [--file <relative>]...
//! [--attachment <id>]...`.
//!
//! The command sends a **copy** of one live native session of this host to the
//! signed-in account's active workspace as a new Nano Web dialog. It uses the
//! same authenticated client call as Nano Desktop
//! ([`piui_nano::ContextTransferClient::import_archive`]), the same
//! idempotency key rule ([`ImportKey::for_snapshot`]) and the same archive
//! writer ([`piui_runtime::web_dialog_export`]); the Nano server is unchanged.
//!
//! # Sources
//!
//! - a live transfer, named by its UUID: the work this host admitted, still
//!   owns at the admitted generation and runs;
//! - a restored Web dialog, named by its `ctr_` id, whose first typed
//!   `web-prompt` already started a native session in this process.
//!
//! The text of the conversation comes from a **typed native snapshot** that the
//! owning session task takes while it is idle (`NativeSnapshot.blocks`). This
//! module never reads or writes a history JSONL file, starts no session and
//! changes nothing local: a busy or unconfirmed session simply refuses.
//!
//! # Files
//!
//! `--file` and `--attachment` are the only way a file leaves, and `files`
//! enforces what each may be. Nano Web takes files only from user rows, at
//! most ten per row and never a repeated name in one row, and only a supported
//! type (`policy`, checked before any server call). Because a headless history
//! does not say which turn a file belongs to, every file travels in an
//! empty-text user row after the text (the shared export rule packs them).
//!
//! # Consent and authority
//!
//! Files are first copied into a private staging directory only to measure
//! them exactly; nothing is archived, frozen or uploaded without the
//! person's typed answer at this terminal, which names the destination
//! workspace and account and lists every file with its exact byte size
//! (`terminal::approve_web_send`). Immediately before the upload the signed-in
//! generation and workspace are checked again, and so is the local ownership
//! of the source (a transfer's admitted generation; a dialog's receipt).
//!
//! # Retry
//!
//! The exact archive is frozen privately before the upload (`frozen`) and
//! reused byte for byte by a retry after a lost answer, scoped to account,
//! workspace, source and native session identity. It is never regenerated
//! silently. A finished or finally refused upload removes it.

mod files;
mod frozen;
mod policy;
#[cfg(test)]
mod tests;

use std::fs::File;
use std::future::Future;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use piui_nano::context_transfers::{
    ContextImportError, ContextImportReceipt, ImportKey, ImportWorkspaceId,
};
use piui_nano::{AccountGeneration, ContextTransferClient, NanoAccount, NanoError, TransferId};
use piui_remote_host::ids::CommandId;
use piui_runtime::web_dialog_export::{
    self as export, Attachment, BuildError, ExportError, FileOrigin, Message,
};
use piui_runtime::workspace_runtime::{
    NativeBlock, NativeSnapshot, NativeTaskStatus, SessionStatus,
};
use thiserror::Error;
use tokio::sync::oneshot;

use crate::native;
use crate::terminal::{self, Console};
use crate::web_import::{self, Web};
use crate::{Settings, is_link};

use files::Staged;
pub(crate) use frozen::{Asked, FileFact, Frozen, Scope, State, Store};

// ---------------------------------------------------------------------------
// Errors
// ---------------------------------------------------------------------------

#[derive(Debug, Error)]
pub(crate) enum SendError {
    #[error("the private Nano Web send directory is not usable")]
    Local,
    #[error("this account or workspace is no longer authorized here")]
    Unauthorized,
    #[error("{0}")]
    Source(&'static str),
    #[error("{label}: {reason}")]
    File { label: String, reason: &'static str },
    #[error("{0}")]
    Refused(&'static str),
    #[error("{0}")]
    Frozen(&'static str),
    #[error("the files are larger than the plan's request limit; nothing was sent")]
    TooLarge,
    #[error("the free space of the private directory could not be measured or is too small")]
    Space,
    #[error("{}", describe(.error, *.kept))]
    Upload {
        error: ContextImportError,
        kept: bool,
    },
}

/// A refusal of the server that no retry of the same archive can change: the
/// frozen archive is dropped so the person can change the request. Everything
/// else (offline, rate limit, an upload still running, an account problem, a
/// lost answer) keeps it.
fn is_final(error: ContextImportError) -> bool {
    matches!(
        error,
        ContextImportError::AttachmentsNotSupported
            | ContextImportError::InvalidArchive
            | ContextImportError::IdempotencyConflict
            | ContextImportError::TooLarge
            | ContextImportError::InvalidWorkspace
            | ContextImportError::InvalidKey
    )
}

/// Fixed text per kind of failure: never the server's wording, a path or a
/// token. `kept` says whether the frozen archive waits for a retry.
fn describe(error: &ContextImportError, kept: bool) -> String {
    use ContextImportError as E;
    let what = match error {
        E::Account(NanoError::Offline) => {
            "Nano could not reach the server; the answer may have been lost"
        }
        E::Account(NanoError::RateLimited) => "Nano Web is limiting requests right now",
        E::Account(NanoError::CreditsExhausted) => "the workspace has no credits left for Nano Web",
        E::Account(NanoError::FeatureUnavailable) => {
            "continuing in Nano Web is not available for this account"
        }
        E::Account(NanoError::WorkspaceNotFound) => {
            "the workspace is not available to this account"
        }
        E::Account(NanoError::SignInRequired | NanoError::DeviceRevoked) => {
            "this host is not signed in"
        }
        E::Account(NanoError::SafeMode) => "safe mode makes no account call",
        E::Account(_) | E::Protocol => "Nano Web answered in a way this host does not understand",
        E::Storage => "the frozen archive could not be read",
        E::InvalidWorkspace | E::InvalidKey => "the workspace or the idempotency key is not valid",
        E::AttachmentsNotSupported => {
            "Nano Web refused the files: its runtime cannot store them with a dialog, or a file name, type or count is not accepted"
        }
        E::InvalidArchive => "Nano Web refused the archive",
        E::IdempotencyConflict => "the server saw this key with another archive",
        E::ImportInProgress => "the same upload is still running on the server",
        E::TooLarge => "the archive is larger than the server accepts",
    };
    if kept {
        format!(
            "{what}. The exact archive is kept frozen: repeat the same web-send command to retry it; it is never regenerated"
        )
    } else {
        format!(
            "{what}. The frozen archive was dropped; nothing more will be sent unless you run web-send again"
        )
    }
}

// ---------------------------------------------------------------------------
// The command
// ---------------------------------------------------------------------------

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Source {
    /// A live transfer this host admitted.
    Live(CommandId),
    /// A restored Web dialog with a session started here.
    Dialog(TransferId),
}

impl Source {
    pub(crate) fn id(&self) -> String {
        match self {
            Self::Live(id) => id.to_string(),
            Self::Dialog(id) => id.as_str().to_owned(),
        }
    }

    fn label(&self) -> String {
        match self {
            Self::Live(id) => format!("transfer {id}"),
            Self::Dialog(id) => format!("Web dialog {}", id.as_str()),
        }
    }

    fn scope_name(&self) -> String {
        match self {
            Self::Live(id) => format!("live:{id}"),
            Self::Dialog(id) => format!("dialog:{}", id.as_str()),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Request {
    pub source: Source,
    pub files: Vec<String>,
    pub attachments: Vec<String>,
}

impl Request {
    fn asked(&self) -> Asked {
        Asked {
            files: self.files.clone(),
            attachments: self.attachments.clone(),
        }
    }
}

/// Splits on blanks; a double-quoted part keeps its blanks. No escapes: a
/// quote inside a name cannot be written, which no accepted path needs.
fn tokens(text: &str) -> Option<Vec<String>> {
    let mut found = Vec::new();
    let mut current = String::new();
    let mut quoted = false;
    let mut started = false;
    for character in text.chars() {
        match character {
            '"' => {
                quoted = !quoted;
                started = true;
            }
            character if character.is_whitespace() && !quoted => {
                if started {
                    found.push(std::mem::take(&mut current));
                    started = false;
                }
            }
            character => {
                current.push(character);
                started = true;
            }
        }
    }
    if quoted {
        return None;
    }
    if started {
        found.push(current);
    }
    Some(found)
}

/// `<transfer-id> [--file <relative>]... [--attachment <id>]...`, the text
/// after `web-send`. `None` is a usage error.
pub(crate) fn parse(rest: &str) -> Option<Request> {
    let mut parts = tokens(rest)?.into_iter();
    let id = parts.next()?;
    let source = match CommandId::parse(&id) {
        Ok(id) => Source::Live(id),
        Err(_) => Source::Dialog(TransferId::parse(&id).ok()?),
    };
    let (mut files, mut attachments) = (Vec::new(), Vec::new());
    while let Some(flag) = parts.next() {
        let value = parts.next()?;
        if value.trim().is_empty() || value.starts_with("--") || value.chars().any(char::is_control)
        {
            return None;
        }
        match flag.as_str() {
            "--file" => files.push(value),
            "--attachment" => attachments.push(value),
            _ => return None,
        }
    }
    Some(Request {
        source,
        files,
        attachments,
    })
}

// ---------------------------------------------------------------------------
// What the registry knows about a session
// ---------------------------------------------------------------------------

/// One attachment the receipt of a session names.
#[derive(Clone, Debug)]
pub(crate) struct Receipted {
    pub id: String,
    pub name: String,
    /// Where the opener finds it: an absolute path of a checkpoint, a
    /// relative archive path of a Web dialog's copy.
    pub locator: String,
    /// The size and SHA-256 its manifest recorded, if it recorded any.
    pub expect: Option<(u64, String)>,
}

type Opener = Arc<dyn Fn(&Receipted) -> Result<File, &'static str> + Send + Sync>;

/// Everything about a running session that does not need to ask it.
#[derive(Clone)]
pub(crate) struct Known {
    pub native_id: String,
    /// The approved workspace root for `--file`.
    pub project: PathBuf,
    /// The root is the copy of a Web dialog, whose own files are reserved.
    pub dialog: bool,
    pub receipt: Vec<Receipted>,
    pub open_receipt: Opener,
}

impl Known {
    /// A received transfer: its project, and the attachments its checkpoint
    /// prepared (ids and absolute paths below `attachments_root`).
    pub(crate) fn checkpoint(
        native_id: String,
        project: PathBuf,
        attachments_root: PathBuf,
        attachments: Vec<(String, PathBuf)>,
    ) -> Self {
        let receipt = attachments
            .into_iter()
            .filter_map(|(id, path)| {
                let name = path.file_name()?.to_str()?.to_owned();
                Some(Receipted {
                    id,
                    name,
                    locator: path.to_str()?.to_owned(),
                    expect: None,
                })
            })
            .collect();
        Self {
            native_id,
            project,
            dialog: false,
            receipt,
            open_receipt: Arc::new(move |receipted| {
                open_under(&attachments_root, Path::new(&receipted.locator))
            }),
        }
    }

    /// A restored Web dialog: its verified copy and the attachments of its
    /// manifest.
    pub(crate) fn dialog(
        native_id: String,
        directory: PathBuf,
        files: Vec<web_import::ReceiptFile>,
    ) -> Self {
        let receipt = files
            .into_iter()
            .map(|file| Receipted {
                id: file.id,
                name: file.name,
                locator: file.path,
                expect: Some((file.size, file.sha256)),
            })
            .collect();
        let root = directory.clone();
        Self {
            native_id,
            project: directory,
            dialog: true,
            receipt,
            open_receipt: Arc::new(move |receipted| {
                web_import::open_copy_file(&root, &receipted.locator)
                    .ok_or("it is not in the verified copy any more")
            }),
        }
    }
}

#[cfg(test)]
impl Known {
    /// A workspace of plain files and no receipt.
    pub(crate) fn for_test(project: &Path) -> Self {
        Self {
            native_id: "native-test".to_owned(),
            project: project.to_owned(),
            dialog: false,
            receipt: Vec::new(),
            open_receipt: Arc::new(|_| Err("no receipt")),
        }
    }
}

/// A file below `root` reached without a link: the path is its own canonical
/// form.
fn open_under(root: &Path, path: &Path) -> Result<File, &'static str> {
    let root = std::fs::canonicalize(root).map_err(|_| "the receipt is not available")?;
    let canonical = std::fs::canonicalize(path).map_err(|_| "it is not available")?;
    let metadata = std::fs::symlink_metadata(path).map_err(|_| "it is not available")?;
    if canonical != path
        || !canonical.starts_with(&root)
        || !metadata.is_file()
        || is_link(&metadata)
    {
        return Err("it is not a plain file of the receipt");
    }
    File::open(&canonical).map_err(|_| "it could not be opened")
}

// ---------------------------------------------------------------------------
// The idle snapshot of a session actor
// ---------------------------------------------------------------------------

/// What an owning session task reports while it is idle.
pub(crate) struct Idle {
    pub blocks: Vec<NativeBlock>,
    pub native_id: String,
}

pub(crate) type Reply = oneshot::Sender<Result<Idle, &'static str>>;

/// A typed snapshot is usable for a send only when the session is idle with
/// nothing pending, and is exactly the identity the registry holds.
pub(crate) fn idle_from(
    snapshot: NativeSnapshot,
    native_id: &str,
    bound: bool,
) -> Result<Idle, &'static str> {
    if snapshot.status != SessionStatus::Idle
        || !snapshot.approvals.is_empty()
        || snapshot
            .tasks
            .iter()
            .any(|task| task.status == NativeTaskStatus::Running)
    {
        return Err("the session is not idle; wait for its answer and repeat the command");
    }
    if !bound || snapshot.native_id != native_id {
        return Err("the session did not confirm its own identity");
    }
    Ok(Idle {
        blocks: snapshot.blocks,
        native_id: snapshot.native_id,
    })
}

// ---------------------------------------------------------------------------
// The seam: the account, the volume
// ---------------------------------------------------------------------------

pub(crate) trait Port: Send + Sync {
    fn upload(
        &self,
        workspace: &ImportWorkspaceId,
        key: &ImportKey,
        archive: &File,
    ) -> impl Future<Output = Result<ContextImportReceipt, ContextImportError>> + Send;
    /// The signed-in generation and workspace of the start are still current.
    fn authorized(&self) -> bool;
    /// Bytes still writable on the volume of `directory`; `None` refuses.
    fn free_space(&self, directory: &Path) -> Option<u64>;
    /// The plan's `maxRequestBytes` of the destination workspace, if known.
    fn request_limit(&self) -> Option<u64>;
}

pub(crate) struct Live {
    client: ContextTransferClient,
    account: NanoAccount,
    settings: Settings,
    generation: AccountGeneration,
}

impl Live {
    /// Binds to the current signed-in generation of the expected account and
    /// workspace. Makes no network call.
    pub(crate) fn connect(account: &NanoAccount, settings: &Settings) -> Result<Self, SendError> {
        let (generation, _) =
            native::workspace_gate(account, settings).map_err(|_| SendError::Unauthorized)?;
        Ok(Self {
            client: account
                .context_transfers(false)
                .map_err(|_| SendError::Unauthorized)?,
            account: account.clone(),
            settings: settings.clone(),
            generation,
        })
    }
}

impl Port for Live {
    async fn upload(
        &self,
        workspace: &ImportWorkspaceId,
        key: &ImportKey,
        archive: &File,
    ) -> Result<ContextImportReceipt, ContextImportError> {
        self.client.import_archive(workspace, key, archive).await
    }

    fn authorized(&self) -> bool {
        native::workspace_gate(&self.account, &self.settings)
            .map(|gate| gate.0)
            .ok()
            == Some(self.generation)
    }

    fn free_space(&self, directory: &Path) -> Option<u64> {
        piui_platform::available_space(directory)
    }

    fn request_limit(&self) -> Option<u64> {
        self.account
            .status()
            .entitlements
            .filter(|entitled| entitled.workspace_id == self.settings.workspace)
            .map(|entitled| entitled.limits.max_request_bytes)
    }
}

// ---------------------------------------------------------------------------
// Plan: what would be sent
// ---------------------------------------------------------------------------

/// What the person is asked to approve. For a frozen archive it is read from
/// its state, so it describes exactly the bytes that will go.
#[derive(Debug, PartialEq, Eq)]
pub(crate) struct Summary {
    pub source: String,
    pub native_id: String,
    pub workspace: String,
    pub messages: u64,
    pub files: Vec<FileFact>,
    pub frozen: bool,
}

impl Summary {
    fn total(&self) -> u64 {
        self.files.iter().map(|file| file.size).sum()
    }

    /// The exact line that approves this send: it names the source and the
    /// destination workspace, so a habitual "yes" never sends.
    pub(crate) fn answer(&self, id: &str) -> String {
        format!("send {id} to {}", self.workspace)
    }

    pub(crate) fn prompt(&self, email: &str, id: &str) -> String {
        let mut text = format!(
            "Send {} to Nano Web?\nDestination: a NEW Web dialog in workspace {} of the Nano account {}.\nSource: native session {} (a copy of its conversation text, {} messages; tool steps and reasoning are not sent; the local session is not changed).\n",
            self.source, self.workspace, email, self.native_id, self.messages
        );
        if self.frozen {
            text.push_str(
                "This is the FROZEN archive of an earlier web-send of this session, sent again byte for byte; it is not rebuilt from the session now.\n",
            );
        }
        if self.files.is_empty() {
            text.push_str("Files: none.\n");
        } else {
            text.push_str("Files (exact bytes, each in a message of its own with no text):\n");
            for file in &self.files {
                text.push_str(&format!(
                    "  {}  {} bytes  {}\n",
                    file.name
                        .chars()
                        .filter(|ch| !ch.is_control())
                        .collect::<String>(),
                    file.size,
                    file.mime
                ));
            }
            text.push_str(&format!("Total: {} bytes.\n", self.total()));
        }
        text.push_str(&format!(
            "Type {} to send it, anything else to refuse and send nothing:",
            self.answer(id)
        ));
        text
    }
}

/// The staged files and rows of a request, before anything is frozen.
pub(crate) struct Plan {
    /// Removed, with the staged copies, on every way out.
    spool: tempfile::TempDir,
    staged: Vec<Staged>,
    rows: Vec<Message>,
    text_rows: u64,
    asked: Asked,
    native_id: String,
}

impl Plan {
    pub(crate) fn summary(&self, source: &Source, workspace: &str) -> Summary {
        Summary {
            source: source.label(),
            native_id: self.native_id.clone(),
            workspace: workspace.to_owned(),
            messages: self.text_rows,
            files: self
                .staged
                .iter()
                .map(|file| FileFact {
                    name: file.name.clone(),
                    size: file.size,
                    mime: file.mime.to_owned(),
                })
                .collect(),
            frozen: false,
        }
    }
}

impl Summary {
    fn of_frozen(frozen: &Frozen, source: &Source) -> Self {
        Self {
            source: source.label(),
            native_id: frozen.state.native_id.clone(),
            workspace: frozen.state.workspace.clone(),
            messages: frozen.state.messages,
            files: frozen.state.files.clone(),
            frozen: true,
        }
    }
}

/// Stages the named files and shapes the rows of the archive. Reads the
/// originals, writes only inside the private spool, and touches nothing else.
pub(crate) fn plan<P: Port>(
    port: &P,
    store: &Store,
    known: &Known,
    request: &Request,
    idle: Idle,
) -> Result<Plan, SendError> {
    if idle.native_id != known.native_id {
        return Err(SendError::Source(
            "the session reported another native identity than the one this host holds",
        ));
    }
    let found = files::candidates(known, &request.files, &request.attachments)?;
    files::screen(&found)?;
    let spool_root = store.spool()?;
    let transcript: u64 = idle
        .blocks
        .iter()
        .map(|block| block.text.as_ref().map_or(0, |text| text.len() as u64))
        .sum();
    // The staged copy and the archive both live on this volume.
    let need = files::total(&found)?
        .saturating_mul(2)
        .saturating_add(transcript);
    if port.free_space(&spool_root).is_none_or(|free| free < need) {
        return Err(SendError::Space);
    }
    let spool = tempfile::Builder::new()
        .prefix(frozen::SPOOL_PREFIX)
        .tempdir_in(&spool_root)
        .map_err(|_| SendError::Local)?;
    let staged = files::stage(found, spool.path(), port.request_limit())?;
    let origins: Vec<FileOrigin<'_>> = staged
        .iter()
        .map(|file| FileOrigin {
            name: &file.name,
            block_ids: &[],
        })
        .collect();
    let rows =
        export::export_messages(&idle.blocks, &origins).map_err(|ExportError::Truncated| {
            SendError::Refused(
                "a message of the session is cut short by the history reader; nothing was sent",
            )
        })?;
    let text_rows = rows
        .iter()
        .filter(|row| !row.content.trim().is_empty())
        .count() as u64;
    if text_rows == 0 {
        return Err(SendError::Refused(
            "the session has no complete user or assistant message to send",
        ));
    }
    Ok(Plan {
        spool,
        staged,
        rows,
        text_rows,
        asked: request.asked(),
        native_id: idle.native_id,
    })
}

/// Builds the archive of an approved plan into the scope's own folder and
/// freezes it there, durably, before anything is uploaded. The staging copies
/// are removed with the plan.
pub(crate) fn freeze(
    plan: Plan,
    store: &Store,
    scope: &Scope,
    source: &Source,
) -> Result<Frozen, SendError> {
    let built_file = store.begin(scope)?;
    let attachments: Vec<Attachment<'_>> = plan
        .staged
        .iter()
        .map(|file| Attachment {
            name: &file.name,
            mime: file.mime,
            path: &file.path,
            size: file.size,
        })
        .collect();
    let built = export::build(built_file.as_file(), &source.id(), &plan.rows, &attachments)
        .map_err(|error| match error {
            BuildError::TooLarge => SendError::TooLarge,
            BuildError::Changed => SendError::File {
                label: "a staged file".to_owned(),
                reason: "it changed while the archive was built",
            },
            BuildError::Io => SendError::Local,
        })?;
    let state = State {
        version: 1,
        account: scope.account.clone(),
        workspace: scope.workspace.clone(),
        source: scope.source.clone(),
        native_id: scope.native_id.clone(),
        asked: plan.asked.clone(),
        archive_sha256: built.sha256,
        archive_bytes: built.bytes,
        messages: plan.text_rows,
        files: plan
            .staged
            .iter()
            .map(|file| FileFact {
                name: file.name.clone(),
                size: file.size,
                mime: file.mime.to_owned(),
            })
            .collect(),
    };
    let frozen = store.commit(scope, built_file, state)?;
    drop(plan.spool);
    Ok(frozen)
}

// ---------------------------------------------------------------------------
// Upload
// ---------------------------------------------------------------------------

/// Uploads the frozen archive once. `current` is the local ownership of the
/// source, asked immediately before the request together with the account.
/// A finished or finally refused upload removes the frozen archive; any other
/// failure keeps it.
pub(crate) async fn deliver<P: Port>(
    port: &P,
    store: &Store,
    scope: &Scope,
    frozen: &Frozen,
    current: &(dyn Fn() -> bool + Send + Sync),
) -> Result<ContextImportReceipt, SendError> {
    if !port.authorized() || !current() {
        return Err(SendError::Unauthorized);
    }
    let workspace =
        ImportWorkspaceId::parse(&frozen.state.workspace).map_err(|_| SendError::Unauthorized)?;
    let key = ImportKey::for_snapshot(&workspace, &frozen.state.archive_sha256)
        .map_err(|_| SendError::Local)?;
    match port.upload(&workspace, &key, &frozen.archive).await {
        Ok(receipt) => {
            store.discard(scope);
            Ok(receipt)
        }
        Err(error) => {
            let kept = !is_final(error);
            if !kept {
                store.discard(scope);
            }
            Err(SendError::Upload { error, kept })
        }
    }
}

// ---------------------------------------------------------------------------
// The interactive driver
// ---------------------------------------------------------------------------

/// What `web-send` needs from the running host.
pub(crate) struct Hosting<'a> {
    pub host: &'a piui_nano::connected_host::ConnectedExecutionHost,
    pub running: &'a native::Sessions,
}

/// The local ownership of a live transfer, read fresh each time it is asked.
type Current = Arc<dyn Fn() -> bool + Send + Sync>;

struct Resolved {
    known: Known,
    current: Current,
    scope_source: String,
}

impl Web {
    /// Runs one `web-send`. Everything up to the person's answer happens
    /// here, in the console's turn; the upload then runs on its own task.
    pub(crate) async fn send(
        &self,
        request: Request,
        hosting: Hosting<'_>,
        console: Option<&mut Console>,
    ) {
        let Some(guard) = self.guard() else { return };
        let id = request.source.id();
        match self.prepare_send(&request, &hosting, console).await {
            Ok(ready) => {
                let (_, _, root, who) = self.parts();
                tokio::spawn(async move {
                    let _guard = guard;
                    let result: Result<ContextImportReceipt, SendError> = async {
                        let store = Store::open(&root)?;
                        deliver(
                            &*ready.live,
                            &store,
                            &ready.scope,
                            &ready.frozen,
                            &*ready.current,
                        )
                        .await
                    }
                    .await;
                    match result {
                        Ok(receipt) => println!(
                            "Nano Web stored {} messages ({} skipped) of {} as a new dialog in workspace {}{}.",
                            receipt.imported,
                            receipt.skipped,
                            ready.label,
                            who.workspace,
                            if receipt.replayed {
                                "; the server already had this exact archive, so no second dialog was made"
                            } else {
                                ""
                            }
                        ),
                        Err(error) => eprintln!("Nano could not send {id} to Nano Web: {error}"),
                    }
                });
            }
            Err(error) => eprintln!("Nano could not send {id} to Nano Web: {error}"),
        }
    }

    async fn resolve(&self, source: &Source, hosting: &Hosting<'_>) -> Result<Resolved, SendError> {
        match source {
            Source::Live(id) => {
                let record = crate::admitted(hosting.host, &self.settings, *id).map_err(|_| {
                    SendError::Source(
                        "this transfer was not admitted by this host for this account and workspace",
                    )
                })?;
                let ownership = hosting
                    .host
                    .owner_store()
                    .map_err(|_| SendError::Source("the ownership journal is not available"))?;
                if !ownership.owns_received(&record.handover).unwrap_or(false) {
                    return Err(SendError::Source("this host no longer owns this transfer"));
                }
                let known = hosting.running.send_known(*id).ok_or(SendError::Source(
                    "this transfer has no live session here; start the host with --resume or admit it first",
                ))?;
                let db = hosting.host.root().join("ownership.sqlite3");
                let handover = record.handover.clone();
                let current: Current =
                    Arc::new(move || native::owns_transferred_generation(&db, &handover));
                Ok(Resolved {
                    known,
                    current,
                    scope_source: source.scope_name(),
                })
            }
            Source::Dialog(id) => {
                let store = web_import::Store::open(&self.root).map_err(|_| SendError::Local)?;
                let native_id = self.sessions.native_id(id).ok_or(SendError::Source(
                    "this dialog has no live session here; type web-prompt <ctr_id> <text> first",
                ))?;
                let (directory, files) = web_import::receipt_files(&store, &self.who, id)
                    .await
                    .map_err(|_| {
                        SendError::Source(
                            "the saved copy of this dialog is not intact or not accepted here",
                        )
                    })?;
                let (root, who, id) = (self.root.clone(), self.who.clone(), id.clone());
                let current: Current = Arc::new(move || {
                    web_import::Store::open(&root)
                        .ok()
                        .is_some_and(|store| web_import::still_receipted(&store, &who, &id))
                });
                Ok(Resolved {
                    known: Known::dialog(native_id, directory, files),
                    current,
                    scope_source: source.scope_name(),
                })
            }
        }
    }

    /// The idle snapshot of the owning session task.
    async fn ask(
        &self,
        source: &Source,
        hosting: &Hosting<'_>,
        known: &Known,
    ) -> Result<Idle, SendError> {
        let answer = match source {
            Source::Live(id) => hosting.running.idle_snapshot(*id).await,
            Source::Dialog(id) => self.sessions.idle_snapshot(id).await,
        };
        let idle = answer.map_err(SendError::Source)?;
        if idle.native_id != known.native_id {
            return Err(SendError::Source(
                "the session reported another native identity than the one this host holds",
            ));
        }
        Ok(idle)
    }

    async fn prepare_send(
        &self,
        request: &Request,
        hosting: &Hosting<'_>,
        console: Option<&mut Console>,
    ) -> Result<Ready, SendError> {
        if !terminal::interactive() {
            return Err(SendError::Refused(
                "web-send needs a local terminal: it asks for your approval there",
            ));
        }
        let live = Arc::new(Live::connect(&self.account, &self.settings)?);
        let resolved = self.resolve(&request.source, hosting).await?;
        let store = Store::open(&self.root)?;
        let scope = Scope {
            account: self.who.account.clone(),
            workspace: self.who.workspace.clone(),
            source: resolved.scope_source.clone(),
            native_id: resolved.known.native_id.clone(),
        };
        let id = request.source.id();
        let frozen = match store.find(&scope)? {
            Some(frozen) => {
                // A retry reuses the frozen archive as it is. A different
                // request is refused, never mixed in or regenerated.
                if frozen.state.asked != request.asked() {
                    return Err(SendError::Frozen(
                        "a frozen archive of this session from an earlier web-send exists with other files; repeat that exact command to retry it. It is never replaced silently",
                    ));
                }
                let summary = Summary::of_frozen(&frozen, &request.source);
                self.consent(&summary, &id, console).await?;
                frozen
            }
            None => {
                let idle = self.ask(&request.source, hosting, &resolved.known).await?;
                let (port, held, known, asked) = (
                    Arc::clone(&live),
                    store.clone(),
                    resolved.known.clone(),
                    request.clone(),
                );
                let planned =
                    tokio::task::spawn_blocking(move || plan(&*port, &held, &known, &asked, idle))
                        .await
                        .map_err(|_| SendError::Local)??;
                let summary = planned.summary(&request.source, &self.who.workspace);
                self.consent(&summary, &id, console).await?;
                // The session may have been taken away while the person read.
                if !live.authorized() || !(resolved.current)() {
                    return Err(SendError::Unauthorized);
                }
                let (held, kept_scope, kept_source) =
                    (store.clone(), scope.clone(), request.source.clone());
                tokio::task::spawn_blocking(move || {
                    freeze(planned, &held, &kept_scope, &kept_source)
                })
                .await
                .map_err(|_| SendError::Local)??
            }
        };
        Ok(Ready {
            live,
            frozen,
            scope,
            current: resolved.current,
            label: request.source.label(),
        })
    }

    async fn consent(
        &self,
        summary: &Summary,
        id: &str,
        console: Option<&mut Console>,
    ) -> Result<(), SendError> {
        let prompt = summary.prompt(&self.settings.email, id);
        if terminal::approve_web_send(&prompt, &summary.answer(id), console).await {
            Ok(())
        } else {
            Err(SendError::Refused(
                "it was not approved at this terminal; nothing was sent",
            ))
        }
    }
}

struct Ready {
    /// The connection bound to the generation the person approved under.
    live: Arc<Live>,
    frozen: Frozen,
    scope: Scope,
    current: Current,
    label: String,
}
