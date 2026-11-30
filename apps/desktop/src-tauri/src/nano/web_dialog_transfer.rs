//! Continues a Nano Web dialog that the person handed to *this* device in Nano
//! Web, with no manual ZIP. It joins `piui_nano::context_transfers` (the wire
//! client) to the importer path of [`super::web_dialog`], which stays the one
//! place that verifies an archive and registers the copy.
//!
//! 1. [`nano_web_dialog_offers_v1`] lists the offers waiting for this device
//!    and for the account's selected workspace. Nothing is downloaded.
//! 2. [`nano_web_dialog_accept_v1`] receives one `{transferId, workspaceId}`
//!    the person chose. The host asks the server again and takes only an offer
//!    that matches **both** values; the WebView never supplies an address, a
//!    path or a token.
//! 3. The archive streams into a temporary private file, is handed to the same
//!    [`import_archive`] as the "From archive" path (restricted project, same
//!    trust review), and the temporary file is deleted on every outcome.
//! 4. The offer is acknowledged **only after** the import was recorded in a
//!    durable local ledger. A lost acknowledgement leaves the ledger entry: the
//!    next choice of that offer re-verifies the local copy and only repeats the
//!    acknowledgement, so the local project is never recorded twice.
//!
//! A signed-out application and safe mode are refused before the account is
//! touched: no discovery, no request. The size bound is the free space the
//! caller measures on the archive's volume (the importer's own rule, see
//! `piui_nano::context_transfers`); nothing is invented here. The context
//! block still goes to the person's first message, in the existing composer.

use std::future::Future;
use std::io::Write as _;
use std::path::{Path, PathBuf};
use std::pin::Pin;
use std::sync::Arc;

use piui_nano::{
    ArchiveLimit, ArchiveReceipt, ContextTransferClient, ContextTransferError,
    ContextTransferOffer, NanoAccount, NanoError, PrivateArchiveFile, TransferId,
};
use piui_platform::available_space;
use serde::{Deserialize, Serialize};
use tauri::State;

use crate::state::HostState;

use super::NanoHost;
use super::web_dialog::{
    IMPORT_FOLDER, NanoWebDialogError, NanoWebDialogV1, OPERATION, RunImport, bundled_import,
    discard, import_archive, permitted, verified_context,
};

/// The folder (under the Nano data folder) of the ledger and of the temporary
/// archives.
const FOLDER: &str = "web-dialog-transfers";
/// Temporary archives live here, apart from the ledger.
const INCOMING: &str = "incoming";
/// Only a regular file with this prefix in `INCOMING` is ever swept.
const TEMP_PREFIX: &str = "nano-context-";
const LEDGER: &str = "ledger.json";
const LEDGER_VERSION: u32 = 1;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum NanoWebTransferError {
    SafeMode,
    SignInRequired,
    Busy,
    InvalidArchive,
    Unavailable,
    /// The offer is gone, expired, or is not this device's for this workspace.
    NotFound,
    /// The dialog is busy on the server; try again later.
    DialogBusy,
    EmptyDialog,
    /// The archive does not fit the free space of this computer.
    TooLarge,
    Offline,
}

impl From<NanoWebDialogError> for NanoWebTransferError {
    fn from(error: NanoWebDialogError) -> Self {
        match error {
            NanoWebDialogError::SafeMode => Self::SafeMode,
            NanoWebDialogError::SignInRequired => Self::SignInRequired,
            NanoWebDialogError::Busy => Self::Busy,
            NanoWebDialogError::InvalidArchive => Self::InvalidArchive,
            NanoWebDialogError::Unavailable => Self::Unavailable,
        }
    }
}

impl From<ContextTransferError> for NanoWebTransferError {
    fn from(error: ContextTransferError) -> Self {
        match error {
            ContextTransferError::Account(NanoError::SafeMode) => Self::SafeMode,
            ContextTransferError::Account(NanoError::SignInRequired | NanoError::DeviceRevoked) => {
                Self::SignInRequired
            }
            ContextTransferError::Account(NanoError::Offline) => Self::Offline,
            ContextTransferError::Account(_) => Self::Unavailable,
            ContextTransferError::InvalidId | ContextTransferError::NotFound => Self::NotFound,
            ContextTransferError::DialogBusy => Self::DialogBusy,
            ContextTransferError::EmptyDialog => Self::EmptyDialog,
            ContextTransferError::TooLarge => Self::TooLarge,
            ContextTransferError::NotDelivered
            | ContextTransferError::Protocol
            | ContextTransferError::NotPrivate
            | ContextTransferError::Storage => Self::Unavailable,
        }
    }
}

/// One offer the person may choose. No archive, address, path or token.
#[derive(Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct NanoWebDialogOfferV1 {
    transfer_id: String,
    workspace_id: String,
    workspace_name: String,
    created_at: String,
    expires_at: String,
    /// A copy of this offer is already on this computer and only its
    /// acknowledgement is outstanding.
    opened: bool,
}

/// The reference block and counts of [`NanoWebDialogV1`], plus whether the
/// server has been told.
#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct NanoWebDialogAcceptedV1 {
    workspace_id: String,
    messages: u64,
    attachments: u64,
    context: String,
    /// `false`: the copy is saved and usable, the server has not confirmed it
    /// yet. Choosing the same offer again repeats only the confirmation.
    acknowledged: bool,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct NanoWebDialogAcceptRequest {
    transfer_id: String,
    workspace_id: String,
}

type Pending<'a, T> = Pin<Box<dyn Future<Output = T> + Send + 'a>>;

/// The wire client seam. The live one is `ContextTransferClient`; tests use a
/// synthetic one.
pub(crate) trait TransferApi: Send + Sync {
    fn list(&self) -> Pending<'_, Result<Vec<ContextTransferOffer>, ContextTransferError>>;
    fn download<'a>(
        &'a self,
        id: &'a TransferId,
        limit: ArchiveLimit,
        target: &'a mut PrivateArchiveFile,
    ) -> Pending<'a, Result<ArchiveReceipt, ContextTransferError>>;
    fn acknowledge<'a>(
        &'a self,
        id: &'a TransferId,
    ) -> Pending<'a, Result<(), ContextTransferError>>;
}

struct Live(ContextTransferClient);

impl TransferApi for Live {
    fn list(&self) -> Pending<'_, Result<Vec<ContextTransferOffer>, ContextTransferError>> {
        Box::pin(self.0.list())
    }

    fn download<'a>(
        &'a self,
        id: &'a TransferId,
        limit: ArchiveLimit,
        target: &'a mut PrivateArchiveFile,
    ) -> Pending<'a, Result<ArchiveReceipt, ContextTransferError>> {
        Box::pin(self.0.download_archive(id, limit, target))
    }

    fn acknowledge<'a>(
        &'a self,
        id: &'a TransferId,
    ) -> Pending<'a, Result<(), ContextTransferError>> {
        Box::pin(self.0.acknowledge(id))
    }
}

/// Builds the wire client for the account. It is called only after the gate:
/// a signed-out application and safe mode never reach it.
pub(crate) type Connect =
    dyn Fn(&NanoAccount, bool) -> Result<Box<dyn TransferApi>, ContextTransferError> + Sync;

fn live_connect(
    account: &NanoAccount,
    safe_mode: bool,
) -> Result<Box<dyn TransferApi>, ContextTransferError> {
    Ok(Box::new(Live(account.context_transfers(safe_mode)?)))
}

struct Opened {
    api: Box<dyn TransferApi>,
    /// The account's selected workspace: its id and its name.
    selected: Option<(String, String)>,
}

/// Everything one operation works with.
pub(crate) struct Transfer<'a> {
    host: &'a HostState,
    api: &'a dyn TransferApi,
    /// The ledger and the temporary archives.
    folder: &'a Path,
    /// The importer's output folder.
    output: &'a Path,
    selected: Option<(&'a str, &'a str)>,
    free_space: &'a (dyn Fn(&Path) -> Option<u64> + Sync),
    gate: &'a (dyn Fn() -> Result<(), NanoWebDialogError> + Sync),
}

/// The same gate as the archive path, then the wire client. Signed out or in
/// safe mode, `connect` is never called.
fn open(
    nano: &NanoHost,
    host: &HostState,
    connect: &Connect,
) -> Result<Opened, NanoWebTransferError> {
    permitted(nano, host)?;
    let account = nano
        .live_account()
        .map_err(|_| NanoWebTransferError::Unavailable)?;
    let api = connect(account, host.safe_mode || nano.safe_mode)?;
    let status = nano.status();
    let selected = status.selected_workspace_id.as_deref().and_then(|id| {
        status
            .workspaces
            .iter()
            .find(|workspace| workspace.id == id)
            .map(|workspace| (workspace.id.clone(), workspace.name.clone()))
    });
    Ok(Opened { api, selected })
}

/// The offers waiting for this device in the selected workspace.
#[tauri::command]
pub async fn nano_web_dialog_offers_v1(
    nano: State<'_, Arc<NanoHost>>,
    host: State<'_, HostState>,
) -> Result<Vec<NanoWebDialogOfferV1>, NanoWebTransferError> {
    run_offers(&nano, &host, &live_connect).await
}

/// Imports the one offer the person chose.
#[tauri::command]
pub async fn nano_web_dialog_accept_v1(
    nano: State<'_, Arc<NanoHost>>,
    host: State<'_, HostState>,
    request: NanoWebDialogAcceptRequest,
) -> Result<NanoWebDialogAcceptedV1, NanoWebTransferError> {
    let import = bundled_import(nano.connector_home("runtime"));
    run_accept(&nano, &host, &OPERATION, &live_connect, request, import).await
}

pub(crate) async fn run_offers(
    nano: &NanoHost,
    host: &HostState,
    connect: &Connect,
) -> Result<Vec<NanoWebDialogOfferV1>, NanoWebTransferError> {
    let opened = open(nano, host, connect)?;
    let folder = nano.connector_home(FOLDER);
    let output = nano.connector_home(IMPORT_FOLDER);
    let allowed = || permitted(nano, host);
    let selected = opened
        .selected
        .as_ref()
        .map(|(id, name)| (id.as_str(), name.as_str()));
    let transfer = Transfer {
        host,
        api: opened.api.as_ref(),
        folder: &folder,
        output: &output,
        selected,
        free_space: &available_space,
        gate: &allowed,
    };
    list_offers(&transfer).await
}

pub(crate) async fn run_accept(
    nano: &NanoHost,
    host: &HostState,
    gate: &tokio::sync::Mutex<()>,
    connect: &Connect,
    request: NanoWebDialogAcceptRequest,
    import: RunImport,
) -> Result<NanoWebDialogAcceptedV1, NanoWebTransferError> {
    let opened = open(nano, host, connect)?;
    let _operation = gate.try_lock().map_err(|_| NanoWebTransferError::Busy)?;
    let folder = nano.connector_home(FOLDER);
    let output = nano.connector_home(IMPORT_FOLDER);
    let allowed = || permitted(nano, host);
    let selected = opened
        .selected
        .as_ref()
        .map(|(id, name)| (id.as_str(), name.as_str()));
    let transfer = Transfer {
        host,
        api: opened.api.as_ref(),
        folder: &folder,
        output: &output,
        selected,
        free_space: &available_space,
        gate: &allowed,
    };
    accept(&transfer, &request, import).await
}

async fn list_offers(
    transfer: &Transfer<'_>,
) -> Result<Vec<NanoWebDialogOfferV1>, NanoWebTransferError> {
    // No workspace selected: nothing can be imported, so nothing is asked.
    let Some((workspace_id, workspace_name)) = transfer.selected else {
        return Ok(Vec::new());
    };
    let offers = transfer.api.list().await?;
    let known = Ledger::new(transfer.folder).load().unwrap_or_default();
    let mut shown: Vec<NanoWebDialogOfferV1> = offers
        .into_iter()
        .filter(|offer| offer.workspace_id == workspace_id)
        .map(|offer| {
            let opened = known.iter().any(|entry| {
                entry.transfer_id == offer.transfer_id.as_str()
                    && entry.workspace_id == offer.workspace_id
            });
            NanoWebDialogOfferV1 {
                transfer_id: offer.transfer_id.as_str().to_owned(),
                workspace_id: offer.workspace_id,
                workspace_name: workspace_name.to_owned(),
                created_at: offer.created_at,
                expires_at: offer.expires_at,
                opened,
            }
        })
        .collect();
    // Newest first; RFC 3339 UTC strings order by time.
    shown.sort_by(|a, b| b.created_at.cmp(&a.created_at));
    Ok(shown)
}

async fn accept(
    transfer: &Transfer<'_>,
    request: &NanoWebDialogAcceptRequest,
    import: RunImport,
) -> Result<NanoWebDialogAcceptedV1, NanoWebTransferError> {
    let id = TransferId::parse(&request.transfer_id).map_err(|_| NanoWebTransferError::NotFound)?;
    let Some((selected, _)) = transfer.selected else {
        return Err(NanoWebTransferError::NotFound);
    };
    if request.workspace_id != selected {
        return Err(NanoWebTransferError::NotFound);
    }
    // The server decides what exists: identify the offer by both values.
    let offer = transfer
        .api
        .list()
        .await?
        .into_iter()
        .find(|offer| offer.transfer_id == id && offer.workspace_id == request.workspace_id)
        .ok_or(NanoWebTransferError::NotFound)?;

    let ledger = Ledger::new(transfer.folder);
    let known = ledger
        .load()
        .map_err(|_| NanoWebTransferError::Unavailable)?
        .into_iter()
        .find(|entry| entry.transfer_id == id.as_str() && entry.workspace_id == offer.workspace_id);
    let reused = match known {
        Some(entry) => reopen(transfer.host, &entry).await,
        None => None,
    };
    let dialog = match reused {
        Some(dialog) => dialog,
        None => fresh(transfer, &ledger, &id, &offer, import).await?,
    };
    Ok(confirm(transfer, &ledger, &id, dialog).await)
}

/// Downloads, imports and records one offer.
async fn fresh(
    transfer: &Transfer<'_>,
    ledger: &Ledger,
    id: &TransferId,
    offer: &ContextTransferOffer,
    import: RunImport,
) -> Result<NanoWebDialogV1, NanoWebTransferError> {
    let dialog = download_and_import(transfer, id, import).await?;
    let entry = Entry {
        transfer_id: id.as_str().to_owned(),
        workspace_id: offer.workspace_id.clone(),
        project_id: dialog.workspace_id.clone(),
        messages: dialog.messages,
        attachments: dialog.attachments,
        expires_at: offer.expires_at.clone(),
    };
    // The record is the commit point: without it no acknowledgement is sent,
    // and the import is undone so a retry cannot leave a second copy.
    if ledger.remember(entry).is_err() {
        undo_import(transfer.host, &dialog.workspace_id).await;
        return Err(NanoWebTransferError::Unavailable);
    }
    Ok(dialog)
}

/// Sends the acknowledgement for a durably recorded import. A lost answer is
/// not an error of the import: the ledger entry stays for the next attempt.
async fn confirm(
    transfer: &Transfer<'_>,
    ledger: &Ledger,
    id: &TransferId,
    dialog: NanoWebDialogV1,
) -> NanoWebDialogAcceptedV1 {
    let acknowledged = match transfer.api.acknowledge(id).await {
        // `NotFound`: the offer is gone (expired or already confirmed); there is nothing left to confirm.
        Ok(()) | Err(ContextTransferError::NotFound) => true,
        Err(_) => false,
    };
    if acknowledged {
        let _ = ledger.forget(id);
    }
    NanoWebDialogAcceptedV1 {
        workspace_id: dialog.workspace_id,
        messages: dialog.messages,
        attachments: dialog.attachments,
        context: dialog.context,
        acknowledged,
    }
}

async fn download_and_import(
    transfer: &Transfer<'_>,
    id: &TransferId,
    import: RunImport,
) -> Result<NanoWebDialogV1, NanoWebTransferError> {
    let incoming = transfer.folder.join(INCOMING);
    prepare_incoming(&incoming).map_err(|_| NanoWebTransferError::Unavailable)?;
    let free = (transfer.free_space)(&incoming).ok_or(NanoWebTransferError::Unavailable)?;
    let limit = ArchiveLimit::new(free)?;
    let (file, path) = create_archive(&incoming).map_err(|_| NanoWebTransferError::Unavailable)?;
    // Dropped in reverse order on every early return: the handle first, then
    // the file itself.
    let mut target = PrivateArchiveFile::new(file)?;
    transfer.api.download(id, limit, &mut target).await?;
    // The importer reads the file by path: release this handle first.
    drop(target.into_file()?);
    (transfer.gate)()?;
    let imported = import_archive(transfer.host, transfer.output, path.to_path_buf(), import).await;
    let _ = path.close();
    Ok(imported?)
}

/// The local copy of a recorded import, verified again against its manifest.
/// `None` when the project or its copy is gone: the offer is imported anew.
async fn reopen(host: &HostState, entry: &Entry) -> Option<NanoWebDialogV1> {
    let directory = {
        let index = host.index.lock().ok()?;
        index
            .canonical_project_path(&entry.project_id)
            .ok()
            .flatten()?
    };
    let context = tokio::task::spawn_blocking(move || verified_context(&directory))
        .await
        .ok()
        .flatten()?;
    Some(NanoWebDialogV1 {
        workspace_id: entry.project_id.clone(),
        messages: entry.messages,
        attachments: entry.attachments,
        context,
    })
}

/// Removes the registry entry and the copy of an import that could not be
/// recorded. Only a `nano-web-dialog-*` directory is ever removed.
async fn undo_import(host: &HostState, project_id: &str) {
    let _operation = host.live_runtime_operation_gate.lock().await;
    let directory = host
        .index
        .lock()
        .ok()
        .and_then(|index| index.canonical_project_path(project_id).ok().flatten());
    if let Ok(mut index) = host.index.lock() {
        let _ = index.remove_project_registry_entry(project_id);
    }
    if let Some(directory) = directory {
        discard(&directory);
    }
}

/// A folder only this user can enter on Unix; an ordinary app-data folder on
/// Windows, as every other Nano folder.
fn private_folder(folder: &Path) -> std::io::Result<()> {
    std::fs::create_dir_all(folder)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        std::fs::set_permissions(folder, std::fs::Permissions::from_mode(0o700))?;
    }
    Ok(())
}

/// Creates the temporary folder and sweeps what an earlier crash left: only
/// regular files with this feature's own prefix.
fn prepare_incoming(incoming: &Path) -> std::io::Result<()> {
    if let Some(parent) = incoming.parent() {
        private_folder(parent)?;
    }
    private_folder(incoming)?;
    for entry in std::fs::read_dir(incoming)? {
        let entry = entry?;
        let ours = entry
            .file_name()
            .to_str()
            .is_some_and(|name| name.starts_with(TEMP_PREFIX));
        if ours && entry.file_type().is_ok_and(|kind| kind.is_file()) {
            let _ = std::fs::remove_file(entry.path());
        }
    }
    Ok(())
}

/// A new, empty, private temporary file (mode `0600` on Unix) and the guard
/// that deletes it.
fn create_archive(incoming: &Path) -> std::io::Result<(std::fs::File, tempfile::TempPath)> {
    let named = tempfile::Builder::new()
        .prefix(TEMP_PREFIX)
        .suffix(".zip")
        .tempfile_in(incoming)?;
    Ok(named.into_parts())
}

/// One import that was recorded locally. No path, no token, no archive.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Entry {
    transfer_id: String,
    /// The server workspace of the offer.
    workspace_id: String,
    /// The local restricted project that holds the copy.
    project_id: String,
    messages: u64,
    attachments: u64,
    /// RFC 3339 UTC. After it the server no longer lists the offer, so the
    /// entry is dropped: this is the whole retention rule.
    expires_at: String,
}

#[derive(Serialize, Deserialize)]
struct LedgerFile {
    version: u32,
    entries: Vec<Entry>,
}

/// The durable record that makes a lost acknowledgement harmless.
struct Ledger {
    path: PathBuf,
}

impl Ledger {
    fn new(folder: &Path) -> Self {
        Self {
            path: folder.join(LEDGER),
        }
    }

    /// The recorded imports that can still be listed by the server. A record
    /// that cannot be read is set aside, never trusted or overwritten.
    fn load(&self) -> std::io::Result<Vec<Entry>> {
        let bytes = match std::fs::read(&self.path) {
            Ok(bytes) => bytes,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
            Err(error) => return Err(error),
        };
        let parsed = serde_json::from_slice::<LedgerFile>(&bytes)
            .ok()
            .filter(|file| file.version == LEDGER_VERSION);
        let Some(file) = parsed else {
            let _ = std::fs::rename(&self.path, self.path.with_extension("corrupt"));
            return Ok(Vec::new());
        };
        let now = chrono::Utc::now();
        Ok(file
            .entries
            .into_iter()
            .filter(|entry| !expired(&entry.expires_at, now))
            .collect())
    }

    /// Replaces the entry of the same transfer id.
    fn remember(&self, entry: Entry) -> std::io::Result<()> {
        let mut entries = self.load()?;
        entries.retain(|known| known.transfer_id != entry.transfer_id);
        entries.push(entry);
        self.save(&entries)
    }

    fn forget(&self, id: &TransferId) -> std::io::Result<()> {
        let mut entries = self.load()?;
        let before = entries.len();
        entries.retain(|known| known.transfer_id != id.as_str());
        if entries.len() == before {
            return Ok(());
        }
        self.save(&entries)
    }

    /// Temporary file, flush to disk, atomic rename, then the folder itself.
    fn save(&self, entries: &[Entry]) -> std::io::Result<()> {
        let bytes = serde_json::to_vec(&LedgerFile {
            version: LEDGER_VERSION,
            entries: entries.to_vec(),
        })
        .map_err(std::io::Error::other)?;
        if let Some(parent) = self.path.parent() {
            private_folder(parent)?;
        }
        let temporary = self.path.with_extension("json.tmp");
        {
            let mut file = std::fs::File::create(&temporary)?;
            file.write_all(&bytes)?;
            file.sync_all()?;
        }
        std::fs::rename(&temporary, &self.path)?;
        #[cfg(unix)]
        if let Some(parent) = self.path.parent() {
            std::fs::File::open(parent)?.sync_all()?;
        }
        Ok(())
    }
}

fn expired(expires_at: &str, now: chrono::DateTime<chrono::Utc>) -> bool {
    chrono::DateTime::parse_from_rfc3339(expires_at).is_ok_and(|at| at < now)
}

#[cfg(test)]
mod tests {
    use std::sync::Mutex;
    use std::sync::atomic::{AtomicBool, Ordering};

    use piui_runtime::web_dialog_import::{ImportedWebDialog, WebDialogImportError};
    use sha2::{Digest as _, Sha256};

    use super::*;
    use crate::nano::tests::test_dir;

    const WORKSPACE: &str = "ws-team";
    const ID: &str = "ctr_AAECAwQFBgcICQoLDA0ODw";
    const OTHER_ID: &str = "ctr_BAECAwQFBgcICQoLDA0ODw";
    const THIRD_ID: &str = "ctr_CAECAwQFBgcICQoLDA0ODw";

    fn offer(id: &str, workspace: &str) -> ContextTransferOffer {
        ContextTransferOffer {
            transfer_id: TransferId::parse(id).expect("id"),
            kind: "dialog-continuation".into(),
            schema: "nano-web-dialog-transfer-v1".into(),
            workspace_id: workspace.into(),
            created_at: "2026-11-28T10:00:00Z".into(),
            expires_at: "2099-01-01T00:00:00Z".into(),
            delivered: false,
        }
    }

    fn request(id: &str, workspace: &str) -> NanoWebDialogAcceptRequest {
        NanoWebDialogAcceptRequest {
            transfer_id: id.into(),
            workspace_id: workspace.into(),
        }
    }

    /// A synthetic server: it records every call and answers the
    /// acknowledgements in order (the last answer repeats).
    struct FakeApi {
        offers: Vec<ContextTransferOffer>,
        calls: Mutex<Vec<String>>,
        acknowledgements: Mutex<Vec<Result<(), ContextTransferError>>>,
    }

    impl FakeApi {
        fn new(
            offers: Vec<ContextTransferOffer>,
            acknowledgements: Vec<Result<(), ContextTransferError>>,
        ) -> Self {
            Self {
                offers,
                calls: Mutex::new(Vec::new()),
                acknowledgements: Mutex::new(acknowledgements),
            }
        }

        fn calls(&self) -> Vec<String> {
            self.calls.lock().expect("calls").clone()
        }

        fn count(&self, prefix: &str) -> usize {
            self.calls()
                .iter()
                .filter(|call| call.starts_with(prefix))
                .count()
        }
    }

    impl TransferApi for FakeApi {
        fn list(&self) -> Pending<'_, Result<Vec<ContextTransferOffer>, ContextTransferError>> {
            self.calls.lock().expect("calls").push("list".into());
            let offers = self.offers.clone();
            Box::pin(async move { Ok(offers) })
        }

        fn download<'a>(
            &'a self,
            id: &'a TransferId,
            _limit: ArchiveLimit,
            _target: &'a mut PrivateArchiveFile,
        ) -> Pending<'a, Result<ArchiveReceipt, ContextTransferError>> {
            self.calls
                .lock()
                .expect("calls")
                .push(format!("download {}", id.as_str()));
            Box::pin(async {
                Ok(ArchiveReceipt {
                    bytes: 4,
                    sha256: String::new(),
                })
            })
        }

        fn acknowledge<'a>(
            &'a self,
            id: &'a TransferId,
        ) -> Pending<'a, Result<(), ContextTransferError>> {
            self.calls
                .lock()
                .expect("calls")
                .push(format!("ack {}", id.as_str()));
            let answer = {
                let mut answers = self.acknowledgements.lock().expect("answers");
                if answers.len() > 1 {
                    answers.remove(0)
                } else {
                    answers.first().copied().unwrap_or(Ok(()))
                }
            };
            Box::pin(async move { answer })
        }
    }

    fn roomy(_: &Path) -> Option<u64> {
        Some(1 << 20)
    }

    fn full(_: &Path) -> Option<u64> {
        Some(0)
    }

    fn open_gate() -> Result<(), NanoWebDialogError> {
        Ok(())
    }

    struct Rig {
        directory: PathBuf,
        host: HostState,
        folder: PathBuf,
        output: PathBuf,
    }

    fn rig(purpose: &str) -> Rig {
        let directory = test_dir(purpose);
        let host = HostState::open(&directory.join("host"), false).expect("host state");
        Rig {
            folder: directory.join(FOLDER),
            output: directory.join("web-dialogs"),
            host,
            directory,
        }
    }

    fn transfer<'a>(rig: &'a Rig, api: &'a FakeApi) -> Transfer<'a> {
        Transfer {
            host: &rig.host,
            api,
            folder: &rig.folder,
            output: &rig.output,
            selected: Some((WORKSPACE, "Team")),
            free_space: &roomy,
            gate: &open_gate,
        }
    }

    fn projects(host: &HostState) -> usize {
        host.index
            .lock()
            .expect("index")
            .list_projects()
            .expect("projects")
            .len()
    }

    /// A verified copy as the importer writes it: transcript, then manifest.
    fn write_copy(parent: &Path) -> PathBuf {
        let directory = parent.join(format!("nano-web-dialog-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&directory).expect("copy");
        let transcript = b"{\"role\":\"user\",\"content\":\"Hello\",\"attachments\":[]}\n";
        std::fs::write(directory.join("messages.jsonl"), transcript).expect("transcript");
        let manifest = serde_json::json!({
            "schema": "nano-web-dialog-transfer-v1",
            "mode": "continuation-copy",
            "sourceSessionId": "synthetic-source",
            "files": [{
                "path": "messages.jsonl",
                "size": transcript.len(),
                "sha256": format!("{:x}", Sha256::digest(transcript)),
            }],
        });
        std::fs::write(
            directory.join("manifest.json"),
            serde_json::to_vec(&manifest).expect("manifest"),
        )
        .expect("manifest file");
        directory
    }

    /// Records each archive path the importer was given and whether the
    /// temporary file existed at that moment.
    fn importing(seen: &Arc<Mutex<Vec<(PathBuf, bool)>>>) -> RunImport {
        let sink = Arc::clone(seen);
        Box::new(move |archive, parent| {
            sink.lock()
                .expect("seen")
                .push((archive.clone(), archive.is_file()));
            Box::pin(async move {
                Ok(ImportedWebDialog {
                    directory: write_copy(&parent),
                    source_session_id: "synthetic-source".into(),
                    messages: 1,
                    attachments: 0,
                })
            })
        })
    }

    #[tokio::test]
    async fn a_signed_out_application_and_safe_mode_make_no_transfer_call() {
        let directory = test_dir("transfer-signed-out");
        let called = Arc::new(AtomicBool::new(false));
        let seen_call = Arc::clone(&called);
        let connect =
            move |_: &NanoAccount, _: bool| -> Result<Box<dyn TransferApi>, ContextTransferError> {
                seen_call.store(true, Ordering::SeqCst);
                Err(ContextTransferError::Account(NanoError::Offline))
            };
        for (safe, expected) in [
            (false, NanoWebTransferError::SignInRequired),
            (true, NanoWebTransferError::SafeMode),
        ] {
            let nano = NanoHost::for_tests(&directory, safe);
            let host =
                HostState::open(&directory.join(format!("host-{safe}")), safe).expect("host state");
            let listed = run_offers(&nano, &host, &connect).await;
            assert_eq!(listed.err(), Some(expected));
            let accepted = run_accept(
                &nano,
                &host,
                &tokio::sync::Mutex::new(()),
                &connect,
                request(ID, WORKSPACE),
                Box::new(|_, _| panic!("nothing is imported")),
            )
            .await;
            assert_eq!(accepted.err(), Some(expected));
        }
        assert!(!called.load(Ordering::SeqCst), "the wire client was built");
        assert!(!directory.join("nano").join(FOLDER).exists());
        let _ = std::fs::remove_dir_all(directory);
    }

    #[tokio::test]
    async fn only_the_offers_of_the_selected_workspace_are_listed_and_none_is_downloaded() {
        let rig = rig("transfer-list");
        let api = FakeApi::new(
            vec![
                offer(ID, WORKSPACE),
                offer(THIRD_ID, "ws-other"),
                offer(OTHER_ID, WORKSPACE),
            ],
            vec![Ok(())],
        );
        let listed = list_offers(&transfer(&rig, &api)).await.expect("offers");
        let ids: Vec<&str> = listed
            .iter()
            .map(|offer| offer.transfer_id.as_str())
            .collect();
        assert_eq!(ids, vec![ID, OTHER_ID]);
        assert!(listed.iter().all(|offer| !offer.opened));
        assert_eq!(api.count("download"), 0);
        let _ = std::fs::remove_dir_all(rig.directory);
    }

    #[tokio::test]
    async fn the_person_chosen_offer_is_the_only_one_downloaded_and_imported() {
        let rig = rig("transfer-choice");
        let api = FakeApi::new(
            vec![
                offer(ID, WORKSPACE),
                offer(OTHER_ID, WORKSPACE),
                offer(THIRD_ID, "ws-other"),
            ],
            vec![Ok(())],
        );
        let seen = Arc::new(Mutex::new(Vec::new()));
        let before = projects(&rig.host);
        // The right id with the wrong workspace, another workspace, an id the
        // server does not list and a malformed id: all refused, nothing fetched.
        for bad in [
            request(ID, "ws-other"),
            request(THIRD_ID, "ws-other"),
            request("ctr_DAECAwQFBgcICQoLDA0ODw", WORKSPACE),
            request("not-an-id", WORKSPACE),
        ] {
            let refused = accept(&transfer(&rig, &api), &bad, importing(&seen)).await;
            assert_eq!(refused.err(), Some(NanoWebTransferError::NotFound));
        }
        assert_eq!(api.count("download"), 0);
        assert!(seen.lock().expect("seen").is_empty());

        let accepted = accept(
            &transfer(&rig, &api),
            &request(OTHER_ID, WORKSPACE),
            importing(&seen),
        )
        .await
        .expect("accepted");
        assert!(accepted.acknowledged);
        assert!(accepted.context.contains("Hello"));
        assert_eq!(api.count("download"), 1);
        assert!(api.calls().contains(&format!("download {OTHER_ID}")));
        assert!(api.calls().contains(&format!("ack {OTHER_ID}")));
        assert_eq!(api.count(&format!("ack {ID}")), 0);
        assert_eq!(projects(&rig.host), before + 1);
        // The project is restricted: the existing trust review still decides.
        let summary = rig
            .host
            .index
            .lock()
            .expect("index")
            .project_summary(&accepted.workspace_id)
            .expect("summary")
            .expect("project");
        assert_eq!(summary.trust_state, piui_index::TrustState::Restricted);
        let _ = std::fs::remove_dir_all(rig.directory);
    }

    #[tokio::test]
    async fn a_lost_acknowledgement_is_repeated_and_never_imports_a_second_copy() {
        let rig = rig("transfer-lost-ack");
        let api = FakeApi::new(
            vec![offer(ID, WORKSPACE)],
            vec![
                Err(ContextTransferError::Account(NanoError::Offline)),
                Ok(()),
            ],
        );
        let seen = Arc::new(Mutex::new(Vec::new()));
        let before = projects(&rig.host);
        let ledger = Ledger::new(&rig.folder);

        let first = accept(
            &transfer(&rig, &api),
            &request(ID, WORKSPACE),
            importing(&seen),
        )
        .await
        .expect("opened");
        assert!(!first.acknowledged, "the answer was lost");
        assert_eq!(projects(&rig.host), before + 1);
        assert_eq!(ledger.load().expect("ledger").len(), 1);
        let listed = list_offers(&transfer(&rig, &api)).await.expect("offers");
        assert!(listed[0].opened, "the list shows the copy is already here");

        let second = accept(
            &transfer(&rig, &api),
            &request(ID, WORKSPACE),
            Box::new(|_, _| panic!("a recorded import is never repeated")),
        )
        .await
        .expect("confirmed");
        assert!(second.acknowledged);
        assert_eq!(second.workspace_id, first.workspace_id);
        assert!(second.context.contains("Hello"));
        assert_eq!(projects(&rig.host), before + 1);
        assert_eq!(api.count("download"), 1);
        assert_eq!(api.count("ack"), 2);
        assert!(ledger.load().expect("ledger").is_empty());
        let _ = std::fs::remove_dir_all(rig.directory);
    }

    #[tokio::test]
    async fn a_recorded_copy_that_is_gone_is_imported_again_once() {
        let rig = rig("transfer-gone");
        let api = FakeApi::new(
            vec![offer(ID, WORKSPACE)],
            vec![
                Err(ContextTransferError::Account(NanoError::Offline)),
                Ok(()),
            ],
        );
        let seen = Arc::new(Mutex::new(Vec::new()));
        let first = accept(
            &transfer(&rig, &api),
            &request(ID, WORKSPACE),
            importing(&seen),
        )
        .await
        .expect("opened");
        let removed = rig
            .host
            .index
            .lock()
            .expect("index")
            .remove_project_registry_entry(&first.workspace_id)
            .expect("removed");
        assert!(removed);
        let before = projects(&rig.host);
        let again = accept(
            &transfer(&rig, &api),
            &request(ID, WORKSPACE),
            importing(&seen),
        )
        .await
        .expect("imported again");
        assert!(again.acknowledged);
        assert_ne!(again.workspace_id, first.workspace_id);
        assert_eq!(projects(&rig.host), before + 1);
        assert_eq!(Ledger::new(&rig.folder).load().expect("ledger").len(), 0);
        let _ = std::fs::remove_dir_all(rig.directory);
    }

    #[tokio::test]
    async fn a_refused_archive_deletes_the_temporary_file_and_is_never_acknowledged() {
        let rig = rig("transfer-refused");
        let api = FakeApi::new(vec![offer(ID, WORKSPACE)], vec![Ok(())]);
        let seen = Arc::new(Mutex::new(Vec::<(PathBuf, bool)>::new()));
        let sink = Arc::clone(&seen);
        let import: RunImport = Box::new(move |archive, _| {
            sink.lock()
                .expect("seen")
                .push((archive.clone(), archive.is_file()));
            Box::pin(async { Err(WebDialogImportError::Refused) })
        });
        let before = projects(&rig.host);
        let refused = accept(&transfer(&rig, &api), &request(ID, WORKSPACE), import).await;
        assert_eq!(refused.err(), Some(NanoWebTransferError::InvalidArchive));
        let seen = seen.lock().expect("seen");
        assert_eq!(seen.len(), 1);
        assert!(seen[0].1, "the importer got a real file");
        assert!(!seen[0].0.exists(), "the temporary copy was deleted");
        assert_eq!(
            std::fs::read_dir(rig.folder.join(INCOMING))
                .expect("incoming")
                .count(),
            0
        );
        assert_eq!(api.count("ack"), 0);
        assert_eq!(projects(&rig.host), before);
        assert!(Ledger::new(&rig.folder).load().expect("ledger").is_empty());
        let _ = std::fs::remove_dir_all(rig.directory);
    }

    #[tokio::test]
    async fn no_free_space_stops_before_anything_is_downloaded() {
        let rig = rig("transfer-full");
        let api = FakeApi::new(vec![offer(ID, WORKSPACE)], vec![Ok(())]);
        let tight = Transfer {
            free_space: &full,
            ..transfer(&rig, &api)
        };
        let refused = accept(
            &tight,
            &request(ID, WORKSPACE),
            Box::new(|_, _| panic!("nothing is imported")),
        )
        .await;
        assert_eq!(refused.err(), Some(NanoWebTransferError::TooLarge));
        assert_eq!(api.count("download"), 0);
        let _ = std::fs::remove_dir_all(rig.directory);
    }

    #[test]
    fn the_ledger_drops_expired_offers_and_sets_an_unreadable_record_aside() {
        let directory = test_dir("transfer-ledger");
        let ledger = Ledger::new(&directory);
        let entry = |id: &str, expires: &str| Entry {
            transfer_id: id.into(),
            workspace_id: WORKSPACE.into(),
            project_id: "project".into(),
            messages: 1,
            attachments: 0,
            expires_at: expires.into(),
        };
        ledger
            .remember(entry(ID, "2000-01-01T00:00:00Z"))
            .expect("old");
        ledger
            .remember(entry(OTHER_ID, "2099-01-01T00:00:00Z"))
            .expect("new");
        let kept: Vec<String> = ledger
            .load()
            .expect("ledger")
            .into_iter()
            .map(|entry| entry.transfer_id)
            .collect();
        assert_eq!(kept, vec![OTHER_ID.to_owned()]);
        std::fs::write(directory.join(LEDGER), b"not json").expect("damage");
        assert!(ledger.load().expect("ledger").is_empty());
        assert!(directory.join("ledger.corrupt").exists());
        let _ = std::fs::remove_dir_all(directory);
    }

    #[test]
    fn free_space_is_measured_on_the_real_volume() {
        let directory = test_dir("transfer-space");
        assert!(available_space(&directory).is_some_and(|bytes| bytes > 0));
        let _ = std::fs::remove_dir_all(directory);
    }
}
