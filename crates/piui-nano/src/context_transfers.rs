//! Native client of the Web -> Nano context transfer
//! (`/api/desktop/v1/context-transfers`), shared by Nano Desktop and the
//! headless CLI.
//!
//! A person hands a Nano Web dialog to *this* device in Nano Web. The device
//! then
//!
//! 1. lists its pending offers ([`ContextTransferClient::list`]),
//! 2. downloads the `nano-web-dialog-transfer-v1` ZIP into a private file the
//!    caller owns ([`ContextTransferClient::download_archive`]), and
//! 3. confirms the offer **only after** the archive was imported successfully
//!    ([`ContextTransferClient::acknowledge`]). Nothing here acknowledges
//!    automatically: a download leaves the offer pending, so a failed import
//!    can be retried until the offer expires.
//!
//! # Trust model
//!
//! - Authentication is the account's own: the access token is obtained and a
//!   401 retried by [`NanoAccount`] (the ordinary `nano.desktop` scope, no
//!   second credential path). The token exists only inside this crate; it is
//!   in no return value, error, log or URL.
//! - A client is bound to the [`AccountGeneration`] it was created under.
//!   Every call re-checks that generation and the signed-in state before the
//!   request, after the response headers, on every streamed chunk and before
//!   success is reported. Sign-out, expiry, device revocation or a new sign-in
//!   cuts the request and the stream and fails closed. The caller must build
//!   a new client after such a change.
//! - A signed-out account and safe mode make no network call:
//!   [`ContextTransferClient::new`] refuses both before anything is built.
//! - The archive is raw bytes streamed chunk by chunk into a
//!   [`PrivateArchiveFile`]; it is never held in memory and never parsed here
//!   (the shipped importer verifies the ZIP and every file's SHA-256). Any
//!   failure empties the file again, so a partial archive is never left
//!   readable as a complete one.
//!
//! # Size limit
//!
//! The shipped importer (`nano/import-web-dialog.js`) has no fixed archive
//! size. Its only size rule is that the dialog must fit the free space of its
//! output directory, plus a manifest bound derived from the entries. This
//! client therefore invents no constant: the caller passes an
//! [`ArchiveLimit`] (the free space it can give the archive) and the limit is
//! enforced on `Content-Length` and again on the bytes actually received.

use std::fs::File;
use std::io::{Seek as _, SeekFrom};

use reqwest::Method;
use reqwest::StatusCode;
use reqwest::header::{ACCEPT, CONTENT_ENCODING, CONTENT_LENGTH, CONTENT_TYPE, HeaderMap};
use serde::{Deserialize, Serialize};
use sha2::{Digest as _, Sha256};
use tokio::io::AsyncWriteExt as _;
use tokio::sync::watch;

use crate::account::{AccountGeneration, NanoAccount};
use crate::config::NanoConfig;
use crate::error::NanoError;
use crate::net::{API_TIMEOUT, MAX_API_BODY, MAX_ERROR_BODY, read_capped};
use crate::status::{NanoAccountStateV1, NanoAccountStatusV1};
use crate::wire::NanoServerErrorCodeV1;

/// `kind` of an offer this client can import.
pub const CONTEXT_TRANSFER_KIND: &str = "dialog-continuation";
/// `schema` of the archive, the one `nano/import-web-dialog.js` accepts.
pub const CONTEXT_TRANSFER_SCHEMA: &str = "nano-web-dialog-transfer-v1";
/// The only content type an archive answer may carry.
pub const CONTEXT_TRANSFER_ARCHIVE_TYPE: &str = "application/zip";

/// Server error codes beyond the closed `NanoServerErrorCodeV1` set.
pub const CODE_TRANSFER_NOT_FOUND: &str = "transfer_not_found";
pub const CODE_DIALOG_BUSY: &str = "dialog_busy";
pub const CODE_EMPTY_DIALOG: &str = "empty_dialog";
pub const CODE_TRANSFER_NOT_DELIVERED: &str = "transfer_not_delivered";

const ID_PREFIX: &str = "ctr_";
/// `ctr_` plus the 22 characters of a base64url 128-bit value.
const ID_LENGTH: usize = 26;
/// Every ZIP the server writes starts with a local file header.
const ZIP_SIGNATURE: [u8; 4] = *b"PK\x03\x04";

/// A failure of a context transfer call.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum ContextTransferError {
    /// An account-level failure: sign-in required, device revoked, offline,
    /// feature switched off, rate limit, unsupported server.
    #[error(transparent)]
    Account(#[from] NanoError),
    /// The identifier is not a `ctr_` transfer id.
    #[error("the transfer id is not valid")]
    InvalidId,
    /// The offer does not exist for this device, was withdrawn or expired.
    #[error("the transfer was not found or has expired")]
    NotFound,
    /// A turn or an export holds the dialog on the server; retry later.
    #[error("the dialog is busy on the server")]
    DialogBusy,
    /// The dialog has no messages yet.
    #[error("the dialog has no messages yet")]
    EmptyDialog,
    /// The server has not delivered the archive, so it cannot confirm it.
    #[error("the archive was not delivered yet")]
    NotDelivered,
    /// The archive is larger than the caller's [`ArchiveLimit`].
    #[error("the archive is larger than the allowed size")]
    TooLarge,
    /// The answer is outside the context transfer contract.
    #[error("the server answer is outside the context transfer contract")]
    Protocol,
    /// The target is not an empty, regular, private file.
    #[error("the archive file is not an empty private regular file")]
    NotPrivate,
    /// The archive file could not be written.
    #[error("the archive file could not be written")]
    Storage,
}

/// `ctr_<22 base64url characters>`: the server's `IsId`, checked before the
/// value reaches a URL.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(try_from = "String", into = "String")]
pub struct TransferId(String);

impl TransferId {
    /// # Errors
    /// [`ContextTransferError::InvalidId`] for any other shape.
    pub fn parse(value: &str) -> Result<Self, ContextTransferError> {
        let body = value
            .strip_prefix(ID_PREFIX)
            .ok_or(ContextTransferError::InvalidId)?;
        if value.len() != ID_LENGTH
            || !body
                .bytes()
                .all(|byte| byte.is_ascii_alphanumeric() || byte == b'-' || byte == b'_')
        {
            return Err(ContextTransferError::InvalidId);
        }
        Ok(Self(value.to_owned()))
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl TryFrom<String> for TransferId {
    type Error = ContextTransferError;

    fn try_from(value: String) -> Result<Self, Self::Error> {
        Self::parse(&value)
    }
}

impl From<TransferId> for String {
    fn from(id: TransferId) -> Self {
        id.0
    }
}

/// One pending offer: `NanoContextTransferOfferV1` in
/// `contracts/nano-context-transfer-v1.ts`. It carries no secret.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ContextTransferOffer {
    pub transfer_id: TransferId,
    pub kind: String,
    pub schema: String,
    /// The workspace the dialog belongs to; compare with the account's
    /// selected workspace before importing.
    pub workspace_id: String,
    /// RFC 3339 UTC.
    pub created_at: String,
    /// RFC 3339 UTC. An expired offer disappears from the server.
    pub expires_at: String,
    /// The archive was downloaded completely once; the offer awaits its
    /// acknowledgement.
    pub delivered: bool,
}

impl ContextTransferOffer {
    fn supported(&self) -> bool {
        self.kind == CONTEXT_TRANSFER_KIND && self.schema == CONTEXT_TRANSFER_SCHEMA
    }
}

#[derive(Deserialize)]
struct OfferList {
    transfers: Vec<ContextTransferOffer>,
}

/// How many archive bytes the caller can accept. The importer's own rule is
/// the free space of its output directory, so the caller derives this from
/// that directory; there is no built-in default.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ArchiveLimit(u64);

impl ArchiveLimit {
    /// # Errors
    /// [`ContextTransferError::TooLarge`] for zero: nothing fits.
    pub fn new(bytes: u64) -> Result<Self, ContextTransferError> {
        if bytes == 0 {
            return Err(ContextTransferError::TooLarge);
        }
        Ok(Self(bytes))
    }

    pub fn get(self) -> u64 {
        self.0
    }
}

/// What a finished download proves: the byte count and SHA-256 of exactly
/// what is in the file. The archive is verified entry by entry by the
/// importer, not here.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ArchiveReceipt {
    pub bytes: u64,
    /// Lowercase hex.
    pub sha256: String,
}

/// An explicitly private archive target the caller created: an empty regular
/// file that only this user can read (on Unix: no group or other bits; on
/// Windows the ACL of the caller's directory is the guarantee, as elsewhere
/// in this crate). Create it with `tempfile::NamedTempFile` or `OpenOptions`
/// with `create_new` and mode `0600` in a private directory, and delete it
/// after the import.
///
/// Every download starts by emptying it and every failure empties it again.
#[derive(Debug)]
pub struct PrivateArchiveFile {
    file: File,
}

impl PrivateArchiveFile {
    /// # Errors
    /// [`ContextTransferError::NotPrivate`] for a non-regular, non-empty or
    /// (on Unix) group/other-accessible file.
    pub fn new(file: File) -> Result<Self, ContextTransferError> {
        let metadata = file
            .metadata()
            .map_err(|_| ContextTransferError::NotPrivate)?;
        if !metadata.is_file() || metadata.len() != 0 {
            return Err(ContextTransferError::NotPrivate);
        }
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt as _;
            if metadata.permissions().mode() & 0o077 != 0 {
                return Err(ContextTransferError::NotPrivate);
            }
        }
        Ok(Self { file })
    }

    /// The handle, positioned at the start, for the importer to read.
    ///
    /// # Errors
    /// [`ContextTransferError::Storage`] when it cannot be rewound.
    pub fn into_file(mut self) -> Result<File, ContextTransferError> {
        self.file
            .seek(SeekFrom::Start(0))
            .map_err(|_| ContextTransferError::Storage)?;
        Ok(self.file)
    }

    fn reset(&mut self) -> Result<(), ContextTransferError> {
        self.file
            .set_len(0)
            .map_err(|_| ContextTransferError::Storage)?;
        self.file
            .seek(SeekFrom::Start(0))
            .map_err(|_| ContextTransferError::Storage)?;
        Ok(())
    }
}

/// The context transfer client of one signed-in account generation. Cheap to
/// clone. It performs no network call until a method is awaited.
#[derive(Clone)]
pub struct ContextTransferClient {
    account: NanoAccount,
    generation: AccountGeneration,
    config: NanoConfig,
}

impl std::fmt::Debug for ContextTransferClient {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ContextTransferClient")
            .field("account", &self.account)
            .finish_non_exhaustive()
    }
}

impl NanoAccount {
    /// A context transfer client bound to the current signed-in generation.
    ///
    /// # Errors
    /// See [`ContextTransferClient::new`].
    pub fn context_transfers(
        &self,
        safe_mode: bool,
    ) -> Result<ContextTransferClient, ContextTransferError> {
        ContextTransferClient::new(self, safe_mode)
    }
}

impl ContextTransferClient {
    /// Binds a client to the account's current generation. Makes no network
    /// call.
    ///
    /// # Errors
    /// [`NanoError::SafeMode`] in safe mode, [`NanoError::SignInRequired`]
    /// unless the account is signed in. Both are raised before any request.
    pub fn new(account: &NanoAccount, safe_mode: bool) -> Result<Self, ContextTransferError> {
        if safe_mode {
            return Err(NanoError::SafeMode.into());
        }
        let (generation, status) = account.status_with_generation();
        if status.state != NanoAccountStateV1::SignedIn {
            return Err(NanoError::SignInRequired.into());
        }
        Ok(Self {
            account: account.clone(),
            generation,
            config: account.config().clone(),
        })
    }

    /// Test seam: the requests of this client go to another loopback origin
    /// while the account (and its tokens) stay those of the fake server.
    #[cfg(test)]
    fn with_origin(mut self, origin: &str) -> Self {
        self.config = NanoConfig::from_parts(Some(origin), "0.3.0").expect("test origin");
        self
    }

    /// The offers waiting for this device that this client can import.
    /// Offers of another `kind` or `schema` are skipped; a malformed offer
    /// (for example an invalid id) refuses the whole answer.
    ///
    /// # Errors
    /// [`ContextTransferError`]; `Account(FeatureUnavailable)` while the
    /// server has the feature switched off.
    pub async fn list(&self) -> Result<Vec<ContextTransferOffer>, ContextTransferError> {
        let mut response = self
            .send(
                Method::GET,
                &["context-transfers"],
                "application/json",
                Some(API_TIMEOUT),
            )
            .await?;
        if !response.status().is_success() {
            return Err(refusal(response).await);
        }
        let body = read_capped(&mut response, MAX_API_BODY).await?;
        self.ensure_current()?;
        let list: OfferList =
            serde_json::from_slice(&body).map_err(|_| ContextTransferError::Protocol)?;
        Ok(list
            .transfers
            .into_iter()
            .filter(ContextTransferOffer::supported)
            .collect())
    }

    /// Streams the archive of `id` into `target`, replacing whatever it
    /// held. It may be repeated until the offer is acknowledged or expires
    /// (the server keeps it pending), and it never acknowledges.
    ///
    /// Fails closed, emptying `target`, on: a refusal, anything but `200`
    /// with exactly `application/zip` and no content encoding, a declared or
    /// received size above `limit`, a body that is empty, does not start
    /// like a ZIP or ends before its declared length, a connection that
    /// breaks, a storage error, and any change of the account generation
    /// while it runs (sign-out, expiry, revocation, new sign-in). If the
    /// returned future is dropped the file's content is unspecified: discard
    /// it.
    ///
    /// # Errors
    /// [`ContextTransferError`]; `DialogBusy` is worth retrying later,
    /// `NotFound` is final.
    pub async fn download_archive(
        &self,
        id: &TransferId,
        limit: ArchiveLimit,
        target: &mut PrivateArchiveFile,
    ) -> Result<ArchiveReceipt, ContextTransferError> {
        target.reset()?;
        let result = self.stream_archive(id, limit, target).await;
        if result.is_err() {
            // The error already tells the story; a failed reset only means
            // the caller must discard the file, which it does on any error.
            let _ = target.reset();
        }
        result
    }

    /// Tells the server the archive was imported. Call it only after the
    /// import succeeded; calling it again after a lost answer is safe (the
    /// server answers success for a repeat until the offer expires).
    ///
    /// # Errors
    /// `NotDelivered` when the server never finished sending the archive,
    /// `NotFound` when the offer is gone (expired or withdrawn), otherwise
    /// as [`ContextTransferClient::list`].
    pub async fn acknowledge(&self, id: &TransferId) -> Result<(), ContextTransferError> {
        let response = self
            .send(
                Method::POST,
                &["context-transfers", id.as_str(), "ack"],
                "application/json",
                Some(API_TIMEOUT),
            )
            .await?;
        if response.status() == StatusCode::NO_CONTENT {
            // The server has the confirmation: report it even if the account
            // changed an instant later (the headers were checked in `send`).
            return Ok(());
        }
        if response.status().is_success() {
            return Err(ContextTransferError::Protocol);
        }
        Err(refusal(response).await)
    }

    async fn stream_archive(
        &self,
        id: &TransferId,
        limit: ArchiveLimit,
        target: &PrivateArchiveFile,
    ) -> Result<ArchiveReceipt, ContextTransferError> {
        let mut response = self
            .send(
                Method::GET,
                &["context-transfers", id.as_str(), "archive"],
                CONTEXT_TRANSFER_ARCHIVE_TYPE,
                None,
            )
            .await?;
        if !response.status().is_success() {
            return Err(refusal(response).await);
        }
        if response.status() != StatusCode::OK
            || !is_zip(response.headers())
            || !is_identity(response.headers())
        {
            return Err(ContextTransferError::Protocol);
        }
        let declared = response.content_length();
        match declared {
            Some(0) => return Err(ContextTransferError::Protocol),
            Some(length) if length > limit.get() => return Err(ContextTransferError::TooLarge),
            _ => {}
        }

        let mut file = tokio::fs::File::from_std(
            target
                .file
                .try_clone()
                .map_err(|_| ContextTransferError::Storage)?,
        );
        let mut status = self.account.subscribe();
        let mut hash = Sha256::new();
        let mut head: Vec<u8> = Vec::with_capacity(ZIP_SIGNATURE.len());
        let mut written: u64 = 0;
        let received: Result<(), ContextTransferError> = async {
            loop {
                let chunk = tokio::select! {
                    biased;
                    () = self.account_ended(&mut status) => return Err(self.ended()),
                    chunk = response.chunk() => chunk.map_err(|_| NanoError::Offline)?,
                };
                let Some(chunk) = chunk else { break };
                written = written
                    .checked_add(chunk.len() as u64)
                    .ok_or(ContextTransferError::TooLarge)?;
                if written > limit.get() {
                    return Err(ContextTransferError::TooLarge);
                }
                if head.len() < ZIP_SIGNATURE.len() {
                    let take = (ZIP_SIGNATURE.len() - head.len()).min(chunk.len());
                    head.extend_from_slice(&chunk[..take]);
                    if head.len() == ZIP_SIGNATURE.len() && head != ZIP_SIGNATURE {
                        return Err(ContextTransferError::Protocol);
                    }
                }
                hash.update(&chunk);
                file.write_all(&chunk)
                    .await
                    .map_err(|_| ContextTransferError::Storage)?;
            }
            Ok(())
        }
        .await;
        // On every outcome, wait for any in-flight blocking write, flush, and
        // release the writer before the caller may truncate the file.
        let flushed = file.flush().await;
        drop(file.into_std().await);
        received?;
        flushed.map_err(|_| ContextTransferError::Storage)?;

        if written == 0 || head != ZIP_SIGNATURE || declared.is_some_and(|length| length != written)
        {
            return Err(ContextTransferError::Protocol);
        }
        self.ensure_current()?;
        let on_disk = target
            .file
            .metadata()
            .map_err(|_| ContextTransferError::Storage)?
            .len();
        if on_disk != written {
            return Err(ContextTransferError::Storage);
        }
        Ok(ArchiveReceipt {
            bytes: written,
            sha256: format!("{:x}", hash.finalize()),
        })
    }

    /// Sends one request through the account's authorized path. The signed-in
    /// generation is checked before it, raced against it, and checked again
    /// when the headers arrive; a 401 is retried by the account only while
    /// the generation is current.
    async fn send(
        &self,
        method: Method,
        segments: &[&str],
        accept: &'static str,
        timeout: Option<std::time::Duration>,
    ) -> Result<reqwest::Response, ContextTransferError> {
        self.ensure_current()?;
        let url = self.config.api_url(segments);
        let mut status = self.account.subscribe();
        let response = tokio::select! {
            biased;
            () = self.account_ended(&mut status) => return Err(self.ended()),
            result = self.account.send_link_request(self.generation, |client, token| {
                let request = client
                    .request(method.clone(), url.clone())
                    .bearer_auth(token)
                    .header(ACCEPT, accept);
                match timeout {
                    Some(timeout) => request.timeout(timeout),
                    None => request,
                }
            }) => result?,
        };
        self.ensure_current()?;
        Ok(response)
    }

    fn ensure_current(&self) -> Result<(), ContextTransferError> {
        let (generation, status) = self.account.status_with_generation();
        if generation != self.generation || status.state != NanoAccountStateV1::SignedIn {
            return Err(self.ended());
        }
        Ok(())
    }

    /// Why the generation ended: a revoked device stays distinguishable from
    /// an ordinary sign-out, because the person must sign in again either
    /// way but should learn that this device was removed.
    fn ended(&self) -> ContextTransferError {
        let status = self.account.status();
        if status.state == NanoAccountStateV1::Expired
            && status.last_error == Some(NanoError::DeviceRevoked)
        {
            return NanoError::DeviceRevoked.into();
        }
        NanoError::SignInRequired.into()
    }

    /// Resolves once the generation changed or the account is no longer
    /// signed in.
    async fn account_ended(&self, status: &mut watch::Receiver<NanoAccountStatusV1>) {
        loop {
            let ended = self.account.generation() != self.generation
                || status.borrow_and_update().state != NanoAccountStateV1::SignedIn;
            if ended || status.changed().await.is_err() {
                return;
            }
        }
    }
}

#[derive(Deserialize)]
struct Refusal {
    error: RefusalDetail,
}

#[derive(Deserialize)]
struct RefusalDetail {
    code: String,
}

/// Maps a refused answer. The transfer codes are outside the closed
/// `NanoServerErrorCodeV1` set, so the body is read as plain text first.
async fn refusal(mut response: reqwest::Response) -> ContextTransferError {
    let status = response.status().as_u16();
    let code = read_capped(&mut response, MAX_ERROR_BODY)
        .await
        .ok()
        .and_then(|body| serde_json::from_slice::<Refusal>(&body).ok())
        .map(|body| body.error.code);
    classify(status, code.as_deref())
}

fn classify(status: u16, code: Option<&str>) -> ContextTransferError {
    match code {
        Some(CODE_TRANSFER_NOT_FOUND) => return ContextTransferError::NotFound,
        Some(CODE_DIALOG_BUSY) => return ContextTransferError::DialogBusy,
        Some(CODE_EMPTY_DIALOG) => return ContextTransferError::EmptyDialog,
        Some(CODE_TRANSFER_NOT_DELIVERED) => return ContextTransferError::NotDelivered,
        _ => {}
    }
    let known = code.and_then(|code| {
        serde_json::from_value::<NanoServerErrorCodeV1>(serde_json::Value::from(code)).ok()
    });
    ContextTransferError::Account(match known {
        Some(code) => NanoError::from_server_code(code),
        None => NanoError::from_http_status(status),
    })
}

/// Exactly one `Content-Type`, `application/zip`, without parameters.
fn is_zip(headers: &HeaderMap) -> bool {
    let mut values = headers.get_all(CONTENT_TYPE).iter();
    matches!(
        (values.next(), values.next()),
        (Some(value), None)
            if value.to_str().is_ok_and(|value| value.eq_ignore_ascii_case(CONTEXT_TRANSFER_ARCHIVE_TYPE))
    )
}

/// No content encoding: the bytes stored are the bytes the server wrote.
fn is_identity(headers: &HeaderMap) -> bool {
    headers.get_all(CONTENT_ENCODING).iter().all(|value| {
        value
            .to_str()
            .is_ok_and(|value| value.trim().eq_ignore_ascii_case("identity"))
    })
}

// ---------------------------------------------------------------------------
// Device -> Nano Web: continue a dialog as a new Web dialog
// ---------------------------------------------------------------------------

/// `POST /api/desktop/v1/workspaces/{workspaceId}/context-imports`: the
/// archive is the same `nano-web-dialog-transfer-v1` ZIP the importer reads,
/// built by the caller from a concrete snapshot.
pub const CODE_ATTACHMENTS_NOT_SUPPORTED: &str = "attachments_not_supported";
pub const CODE_INVALID_ARCHIVE: &str = "invalid_archive";
pub const CODE_IDEMPOTENCY_CONFLICT: &str = "idempotency_conflict";
pub const CODE_IMPORT_IN_PROGRESS: &str = "import_in_progress";

const WORKSPACE_PREFIX: &str = "ws_";
/// The server's own rule for `Idempotency-Key`: `^[A-Za-z0-9_-]{16,64}$`.
const IMPORT_KEY_MIN: usize = 16;
const IMPORT_KEY_MAX: usize = 64;
/// Domain separation of [`ImportKey::for_snapshot`].
const IMPORT_KEY_DOMAIN: &[u8] = b"nano-desktop-context-import-v1\0";
/// The upload is a single request that carries the whole archive. Same bound
/// as the account's other upload (dictation): a slow link is not a hang.
const IMPORT_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(300);
/// Read size of the upload stream; a buffer, not a limit.
const UPLOAD_CHUNK: usize = 64 * 1024;

/// A failure of [`ContextTransferClient::import_archive`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum ContextImportError {
    /// An account-level failure: sign-in required, device revoked, offline,
    /// feature or workspace unavailable, credits, rate limit.
    #[error(transparent)]
    Account(#[from] NanoError),
    /// The workspace id is not a `ws_` identifier.
    #[error("the workspace id is not valid")]
    InvalidWorkspace,
    /// The idempotency key does not match the server's rule.
    #[error("the idempotency key is not valid")]
    InvalidKey,
    /// The server (still) cannot take files with a dialog.
    #[error("the server does not accept attachments with an imported dialog")]
    AttachmentsNotSupported,
    /// The server refused the ZIP, or the file is not a ZIP.
    #[error("the archive was refused")]
    InvalidArchive,
    /// The key was already used for another archive.
    #[error("the idempotency key belongs to another archive")]
    IdempotencyConflict,
    /// The first request with this key is still running; retry later.
    #[error("the same import is still running")]
    ImportInProgress,
    /// Larger than the plan's `maxRequestBytes` or refused as such by the
    /// server (`413`).
    #[error("the archive is larger than the server accepts")]
    TooLarge,
    /// The answer is outside the context import contract.
    #[error("the server answer is outside the context import contract")]
    Protocol,
    /// The archive file could not be read.
    #[error("the archive file could not be read")]
    Storage,
}

impl From<ContextTransferError> for ContextImportError {
    fn from(error: ContextTransferError) -> Self {
        match error {
            ContextTransferError::Account(error) => Self::Account(error),
            ContextTransferError::TooLarge => Self::TooLarge,
            ContextTransferError::Storage | ContextTransferError::NotPrivate => Self::Storage,
            _ => Self::Protocol,
        }
    }
}

/// `ws_…`: a workspace id as `GET /api/desktop/v1/me` lists it, checked
/// before it reaches a URL.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ImportWorkspaceId(String);

impl ImportWorkspaceId {
    /// # Errors
    /// [`ContextImportError::InvalidWorkspace`] for any other shape.
    pub fn parse(value: &str) -> Result<Self, ContextImportError> {
        let body = value
            .strip_prefix(WORKSPACE_PREFIX)
            .ok_or(ContextImportError::InvalidWorkspace)?;
        if body.is_empty()
            || !body
                .bytes()
                .all(|byte| byte.is_ascii_alphanumeric() || byte == b'-' || byte == b'_')
        {
            return Err(ContextImportError::InvalidWorkspace);
        }
        Ok(Self(value.to_owned()))
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

/// `Idempotency-Key` of one import.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ImportKey(String);

impl ImportKey {
    /// # Errors
    /// [`ContextImportError::InvalidKey`] unless it matches the server rule.
    pub fn parse(value: &str) -> Result<Self, ContextImportError> {
        if !(IMPORT_KEY_MIN..=IMPORT_KEY_MAX).contains(&value.len())
            || !value
                .bytes()
                .all(|byte| byte.is_ascii_alphanumeric() || byte == b'-' || byte == b'_')
        {
            return Err(ContextImportError::InvalidKey);
        }
        Ok(Self(value.to_owned()))
    }

    /// The stable key of one concrete snapshot: the target workspace and the
    /// SHA-256 of the exact archive bytes. The same snapshot sent again (a
    /// lost answer, a retry) repeats the key and the server answers
    /// `replayed`; a different snapshot, or the same archive for another
    /// workspace, is a different key. Nothing is stored locally.
    ///
    /// # Errors
    /// [`ContextImportError::InvalidKey`] unless `archive_sha256` is 64
    /// lowercase hex characters.
    pub fn for_snapshot(
        workspace: &ImportWorkspaceId,
        archive_sha256: &str,
    ) -> Result<Self, ContextImportError> {
        if archive_sha256.len() != 64
            || !archive_sha256
                .bytes()
                .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
        {
            return Err(ContextImportError::InvalidKey);
        }
        let mut hash = Sha256::new();
        hash.update(IMPORT_KEY_DOMAIN);
        hash.update(workspace.as_str().as_bytes());
        hash.update([0]);
        hash.update(archive_sha256.as_bytes());
        Self::parse(&format!("{:x}", hash.finalize()))
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

/// `NanoDesktopContextImportDto`: the new Web dialog the server created.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ContextImportReceipt {
    /// The Web dialog id. The WebView does not need it.
    pub session_id: String,
    pub workspace_id: String,
    /// User and assistant messages written.
    pub imported: u64,
    /// Rows the server skipped (tool and empty rows).
    pub skipped: u64,
    /// The key was already used for the same archive: no second dialog.
    pub replayed: bool,
}

impl ContextTransferClient {
    /// Uploads `archive` (a complete `nano-web-dialog-transfer-v1` ZIP in a
    /// regular file) as a new dialog of `workspace`, with `key` as its
    /// `Idempotency-Key`. The file is only read; the caller keeps it and
    /// deletes it. The archive is streamed from the file with a declared
    /// `Content-Length`; it is never held in memory and never parsed here.
    ///
    /// Same account rules as every call of this client: the signed-in
    /// generation is checked before the request, raced against it, and
    /// re-checked on the headers; sign-out, expiry, revocation or a new
    /// sign-in cuts the upload and fails closed. Once the server answered
    /// `200`/`201` the receipt is reported even if the account changed an
    /// instant later: the dialog exists.
    ///
    /// If the plan limit (`limits.maxRequestBytes`) of `workspace` is known
    /// here, that is when `workspace` is the selected one, a larger archive
    /// is refused before any request. For another workspace the server's
    /// `413` is the only bound; this client invents no constant.
    ///
    /// # Errors
    /// [`ContextImportError`]. `ImportInProgress` is worth retrying with the
    /// same key; `AttachmentsNotSupported`, `InvalidArchive` and
    /// `IdempotencyConflict` are final for this archive.
    pub async fn import_archive(
        &self,
        workspace: &ImportWorkspaceId,
        key: &ImportKey,
        archive: &File,
    ) -> Result<ContextImportReceipt, ContextImportError> {
        let metadata = archive
            .metadata()
            .map_err(|_| ContextImportError::Storage)?;
        let length = metadata.len();
        if !metadata.is_file() || length == 0 {
            return Err(ContextImportError::InvalidArchive);
        }
        let mut head = [0_u8; ZIP_SIGNATURE.len()];
        {
            use std::io::Read as _;
            let mut reader = archive
                .try_clone()
                .map_err(|_| ContextImportError::Storage)?;
            reader
                .seek(SeekFrom::Start(0))
                .map_err(|_| ContextImportError::Storage)?;
            reader
                .read_exact(&mut head)
                .map_err(|_| ContextImportError::InvalidArchive)?;
        }
        if head != ZIP_SIGNATURE {
            return Err(ContextImportError::InvalidArchive);
        }
        let (_, status) = self.account.status_with_generation();
        if status.selected_workspace_id.as_deref() == Some(workspace.as_str())
            && status
                .entitlements
                .is_some_and(|entitlements| length > entitlements.limits.max_request_bytes)
        {
            return Err(ContextImportError::TooLarge);
        }
        self.ensure_current()?;

        let url = self
            .config
            .api_url(&["workspaces", workspace.as_str(), "context-imports"]);
        let unreadable = std::sync::atomic::AtomicBool::new(false);
        let mut changes = self.account.subscribe();
        let response = tokio::select! {
            biased;
            () = self.account_ended(&mut changes) => return Err(self.ended().into()),
            result = self.account.send_link_request(self.generation, |client, token| {
                client
                    .post(url.clone())
                    .bearer_auth(token)
                    .header(ACCEPT, "application/json")
                    .header(CONTENT_TYPE, CONTEXT_TRANSFER_ARCHIVE_TYPE)
                    .header(CONTENT_LENGTH, length)
                    .header("idempotency-key", key.as_str())
                    .timeout(IMPORT_TIMEOUT)
                    .body(upload_body(archive, length, &unreadable))
            }) => result?,
        };
        if unreadable.load(std::sync::atomic::Ordering::SeqCst) {
            return Err(ContextImportError::Storage);
        }
        let mut response = response;
        if !response.status().is_success() {
            // A refusal of a generation that already ended is the account's.
            self.ensure_current()?;
            return Err(import_refusal(response).await);
        }
        if !matches!(response.status(), StatusCode::OK | StatusCode::CREATED) {
            return Err(ContextImportError::Protocol);
        }
        let body = read_capped(&mut response, MAX_API_BODY)
            .await
            .map_err(ContextImportError::Account)?;
        let receipt: ContextImportReceipt =
            serde_json::from_slice(&body).map_err(|_| ContextImportError::Protocol)?;
        if receipt.workspace_id != workspace.as_str()
            || receipt.session_id.is_empty()
            || receipt.imported == 0
        {
            return Err(ContextImportError::Protocol);
        }
        Ok(receipt)
    }
}

/// A request body that streams exactly `length` bytes of `archive` from its
/// start, on its own handle. The account may build the request again after a
/// `401`, so every call rewinds. A file that cannot be reopened or ends
/// early breaks the request; `unreadable` tells the caller why.
fn upload_body(
    archive: &File,
    length: u64,
    unreadable: &std::sync::atomic::AtomicBool,
) -> reqwest::Body {
    use tokio::io::AsyncReadExt as _;

    let opened = archive.try_clone().and_then(|mut file| {
        file.seek(SeekFrom::Start(0))?;
        Ok(file)
    });
    let Ok(file) = opened else {
        unreadable.store(true, std::sync::atomic::Ordering::SeqCst);
        return reqwest::Body::from(bytes::Bytes::new());
    };
    let file = tokio::fs::File::from_std(file);
    reqwest::Body::wrap_stream(futures_util::stream::unfold(
        (file, 0_u64),
        move |(mut file, sent)| async move {
            if sent >= length {
                return None;
            }
            let want = (length - sent).min(UPLOAD_CHUNK as u64) as usize;
            let mut buffer = vec![0_u8; want];
            match file.read(&mut buffer).await {
                Ok(0) => Some((
                    Err(std::io::Error::from(std::io::ErrorKind::UnexpectedEof)),
                    (file, length),
                )),
                Ok(read) => {
                    buffer.truncate(read);
                    Some((
                        Ok::<_, std::io::Error>(bytes::Bytes::from(buffer)),
                        (file, sent + read as u64),
                    ))
                }
                Err(error) => Some((Err(error), (file, length))),
            }
        },
    ))
}

async fn import_refusal(mut response: reqwest::Response) -> ContextImportError {
    let status = response.status().as_u16();
    let code = read_capped(&mut response, MAX_ERROR_BODY)
        .await
        .ok()
        .and_then(|body| serde_json::from_slice::<Refusal>(&body).ok())
        .map(|body| body.error.code);
    classify_import(status, code.as_deref())
}

fn classify_import(status: u16, code: Option<&str>) -> ContextImportError {
    match code {
        Some(CODE_ATTACHMENTS_NOT_SUPPORTED) => return ContextImportError::AttachmentsNotSupported,
        Some(CODE_INVALID_ARCHIVE) => return ContextImportError::InvalidArchive,
        Some(CODE_IDEMPOTENCY_CONFLICT) => return ContextImportError::IdempotencyConflict,
        Some(CODE_IMPORT_IN_PROGRESS) => return ContextImportError::ImportInProgress,
        _ => {}
    }
    let known = code.and_then(|code| {
        serde_json::from_value::<NanoServerErrorCodeV1>(serde_json::Value::from(code)).ok()
    });
    if status == 413 || known == Some(NanoServerErrorCodeV1::PayloadTooLarge) {
        return ContextImportError::TooLarge;
    }
    ContextImportError::Account(match known {
        Some(code) => NanoError::from_server_code(code),
        None => NanoError::from_http_status(status),
    })
}

#[cfg(test)]
mod tests {
    use std::convert::Infallible;
    use std::io::{self, Read as _, Seek as _, SeekFrom, Write as _};
    use std::net::{Ipv4Addr, SocketAddr};
    use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
    use std::time::Duration;

    use bytes::Bytes;
    use http::{Request, Response};
    use http_body_util::combinators::UnsyncBoxBody;
    use http_body_util::{BodyExt as _, Full, StreamBody};
    use hyper::body::{Frame, Incoming};
    use hyper::server::conn::http1;
    use hyper::service::service_fn;
    use hyper_util::rt::TokioIo;
    use serde_json::{Value, json};
    use sha2::Digest as _;
    use tokio::net::TcpListener;
    use tokio::sync::{Notify, mpsc, oneshot};

    use super::*;
    use crate::testing::FakeNano;
    use crate::wire::tests::ts_union;

    const CONTRACT: &str = include_str!(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../contracts/nano-context-transfer-v1.ts"
    ));
    const ID: &str = "ctr_AAECAwQFBgcICQoLDA0ODw";
    const OTHER_ID: &str = "ctr_BAECAwQFBgcICQoLDA0ODw";
    const THIRD_ID: &str = "ctr_CAECAwQFBgcICQoLDA0ODw";
    const PATH: &str = "/api/desktop/v1/context-transfers";

    type Body = UnsyncBoxBody<Bytes, io::Error>;
    type Frames = mpsc::UnboundedSender<Result<Bytes, io::Error>>;

    /// What the synthetic server answers on one route.
    #[derive(Clone)]
    enum Reply {
        Json(u16, Value),
        Status(u16),
        Archive {
            content_type: &'static str,
            encoding: Option<&'static str>,
            body: Bytes,
        },
        /// The body fed by the test through [`TestServer::stream`].
        Stream,
    }

    #[derive(Clone, Debug)]
    struct Call {
        method: String,
        uri: String,
        authorization: String,
        accept: String,
    }

    struct Script {
        /// The full `Authorization` value the server accepts.
        accepted: String,
        /// Refuse every request with this 401 code instead.
        auth_failure: Option<&'static str>,
        calls: Vec<Call>,
        list: Reply,
        archive: Reply,
        ack: Reply,
        stream: Option<mpsc::UnboundedReceiver<Result<Bytes, io::Error>>>,
        /// A `Content-Length` to announce on the streamed body.
        declared_length: Option<u64>,
        requested: Arc<Notify>,
    }

    struct TestServer {
        origin: String,
        state: Arc<Mutex<Script>>,
        _shutdown: oneshot::Sender<()>,
    }

    impl TestServer {
        async fn start() -> Self {
            let listener = TcpListener::bind(SocketAddr::from((Ipv4Addr::LOCALHOST, 0)))
                .await
                .expect("bind context transfer server");
            let origin = format!(
                "http://127.0.0.1:{}",
                listener.local_addr().expect("addr").port()
            );
            let state = Arc::new(Mutex::new(Script {
                accepted: String::new(),
                auth_failure: None,
                calls: Vec::new(),
                list: Reply::Json(200, json!({ "transfers": [] })),
                archive: Reply::Status(404),
                ack: Reply::Status(204),
                stream: None,
                declared_length: None,
                requested: Arc::new(Notify::new()),
            }));
            let (shutdown, mut stopped) = oneshot::channel::<()>();
            let served = state.clone();
            tokio::spawn(async move {
                loop {
                    tokio::select! {
                        _ = &mut stopped => break,
                        accepted = listener.accept() => {
                            let Ok((stream, _)) = accepted else { continue };
                            let state = served.clone();
                            tokio::spawn(async move {
                                let service = service_fn(move |request: Request<Incoming>| {
                                    let state = state.clone();
                                    async move { Ok::<_, Infallible>(route(&state, &request)) }
                                });
                                let _ = http1::Builder::new()
                                    .serve_connection(TokioIo::new(stream), service)
                                    .await;
                            });
                        }
                    }
                }
            });
            Self {
                origin,
                state,
                _shutdown: shutdown,
            }
        }

        fn script(&self) -> MutexGuard<'_, Script> {
            self.state.lock().unwrap_or_else(PoisonError::into_inner)
        }

        fn calls(&self) -> Vec<Call> {
            self.script().calls.clone()
        }

        fn requested(&self) -> Arc<Notify> {
            self.script().requested.clone()
        }

        /// Arms the streamed body; keep the sender alive to keep it open.
        fn stream(&self) -> Frames {
            let (sender, receiver) = mpsc::unbounded_channel();
            let mut script = self.script();
            script.stream = Some(receiver);
            script.archive = Reply::Stream;
            sender
        }
    }

    fn full(bytes: impl Into<Bytes>) -> Body {
        Full::new(bytes.into())
            .map_err(|never: Infallible| match never {})
            .boxed_unsync()
    }

    fn error_body(code: &str) -> Value {
        json!({ "error": { "code": code, "message": "synthetic", "retryable": false } })
    }

    fn reply(status: u16, content_type: Option<&str>, body: Body) -> Response<Body> {
        let mut response = Response::new(body);
        *response.status_mut() = http::StatusCode::from_u16(status).expect("status");
        if let Some(content_type) = content_type {
            response.headers_mut().insert(
                http::header::CONTENT_TYPE,
                http::HeaderValue::from_str(content_type).expect("content type"),
            );
        }
        response
    }

    fn route(state: &Mutex<Script>, request: &Request<Incoming>) -> Response<Body> {
        let header = |name: &str| {
            request
                .headers()
                .get(name)
                .and_then(|value| value.to_str().ok())
                .unwrap_or_default()
                .to_owned()
        };
        let mut script = state.lock().unwrap_or_else(PoisonError::into_inner);
        let authorization = header("authorization");
        script.calls.push(Call {
            method: request.method().to_string(),
            uri: request.uri().to_string(),
            authorization: authorization.clone(),
            accept: header("accept"),
        });
        script.requested.notify_one();
        if let Some(code) = script.auth_failure {
            return reply(
                401,
                Some("application/json"),
                full(error_body(code).to_string()),
            );
        }
        if authorization != script.accepted {
            return reply(
                401,
                Some("application/json"),
                full(error_body("token_expired").to_string()),
            );
        }
        let path = request.uri().path();
        let answer = match (request.method().as_str(), path.strip_prefix(PATH)) {
            ("GET", Some("")) => script.list.clone(),
            ("GET", Some(rest)) if rest.ends_with("/archive") => script.archive.clone(),
            ("POST", Some(rest)) if rest.ends_with("/ack") => script.ack.clone(),
            _ => Reply::Json(404, error_body(CODE_TRANSFER_NOT_FOUND)),
        };
        match answer {
            Reply::Json(status, value) => {
                reply(status, Some("application/json"), full(value.to_string()))
            }
            Reply::Status(status) => reply(status, None, full(Bytes::new())),
            Reply::Archive {
                content_type,
                encoding,
                body,
            } => {
                let mut response = reply(200, Some(content_type), full(body));
                if let Some(encoding) = encoding {
                    response.headers_mut().insert(
                        http::header::CONTENT_ENCODING,
                        http::HeaderValue::from_static(encoding),
                    );
                }
                response
            }
            Reply::Stream => {
                let Some(receiver) = script.stream.take() else {
                    return reply(500, None, full(Bytes::new()));
                };
                let frames = futures_util::stream::unfold(receiver, |mut receiver| async move {
                    receiver
                        .recv()
                        .await
                        .map(|item| (item.map(Frame::data), receiver))
                });
                let mut response = reply(
                    200,
                    Some(CONTEXT_TRANSFER_ARCHIVE_TYPE),
                    StreamBody::new(frames).boxed_unsync(),
                );
                if let Some(length) = script.declared_length {
                    response.headers_mut().insert(
                        http::header::CONTENT_LENGTH,
                        http::HeaderValue::from(length),
                    );
                }
                response
            }
        }
    }

    struct Fixture {
        /// Keeps the fake account server alive.
        _nano: FakeNano,
        server: TestServer,
        account: NanoAccount,
        client: ContextTransferClient,
    }

    async fn fixture() -> Fixture {
        let nano = FakeNano::start().await;
        let (account, _store) = nano.signed_in().await;
        let server = TestServer::start().await;
        let token = account.access_token().await.expect("access token");
        server.script().accepted = format!("Bearer {}", token.expose());
        let client = account
            .context_transfers(false)
            .expect("client")
            .with_origin(&server.origin);
        Fixture {
            _nano: nano,
            server,
            account,
            client,
        }
    }

    fn id() -> TransferId {
        TransferId::parse(ID).expect("id")
    }

    fn limit(bytes: u64) -> ArchiveLimit {
        ArchiveLimit::new(bytes).expect("limit")
    }

    fn private_file() -> PrivateArchiveFile {
        PrivateArchiveFile::new(
            tempfile::NamedTempFile::new()
                .expect("temp file")
                .into_file(),
        )
        .expect("private file")
    }

    fn contents(file: &PrivateArchiveFile) -> Vec<u8> {
        let mut reader = file.file.try_clone().expect("clone");
        reader.seek(SeekFrom::Start(0)).expect("seek");
        let mut bytes = Vec::new();
        reader.read_to_end(&mut bytes).expect("read");
        bytes
    }

    fn zip_bytes(length: usize) -> Bytes {
        let mut bytes = ZIP_SIGNATURE.to_vec();
        bytes.extend((0..length).map(|index| (index % 251) as u8));
        Bytes::from(bytes)
    }

    fn archive(body: Bytes) -> Reply {
        Reply::Archive {
            content_type: CONTEXT_TRANSFER_ARCHIVE_TYPE,
            encoding: None,
            body,
        }
    }

    fn offer(id: &str, kind: &str, schema: &str) -> Value {
        json!({
            "transferId": id, "kind": kind, "schema": schema,
            "workspaceId": "ws_synthetic01",
            "createdAt": "2026-11-28T10:00:00Z", "expiresAt": "2026-11-28T10:10:00Z",
            "delivered": false,
        })
    }

    // -----------------------------------------------------------------------
    // Parse
    // -----------------------------------------------------------------------

    #[test]
    fn a_transfer_id_matches_the_server_rule_exactly() {
        let dashes = format!("ctr_{}", "-_".repeat(11));
        for valid in [ID, dashes.as_str(), "ctr_zzzzzzzzzzzzzzzzzzzzzz"] {
            assert_eq!(TransferId::parse(valid).expect(valid).as_str(), valid);
        }
        for invalid in [
            "",
            "ctr_",
            "ctr_AAECAwQFBgcICQoLDA0OD",
            "ctr_AAECAwQFBgcICQoLDA0ODw0",
            "CTR_AAECAwQFBgcICQoLDA0ODw",
            "dev_AAECAwQFBgcICQoLDA0ODw",
            "ctr_AAECAwQFBgcICQoLDA0OD+",
            "ctr_AAECAwQFBgcICQoLDA0OD/",
            "ctr_AAECAwQFBgcICQoLDA0OD.",
            "ctr_AAECAwQFBgcICQoLDA0OD=",
            "ctr_../../etc/passwd_____",
            "ctr_AAECAwQFBgcICQoLDA0ODw ",
            "ctr_AAECAwQFBgcICQoLDA0OD\u{e9}",
        ] {
            assert_eq!(
                TransferId::parse(invalid),
                Err(ContextTransferError::InvalidId),
                "{invalid:?}"
            );
        }
        assert!(serde_json::from_value::<TransferId>(json!("ctr_short")).is_err());
        assert_eq!(serde_json::to_value(id()).expect("serialize"), json!(ID));
    }

    #[test]
    fn the_wire_names_match_the_typescript_contract() {
        assert_eq!(
            ts_union(CONTRACT, "NanoContextTransferErrorCodeV1"),
            [
                CODE_TRANSFER_NOT_FOUND,
                CODE_DIALOG_BUSY,
                CODE_EMPTY_DIALOG,
                CODE_TRANSFER_NOT_DELIVERED,
            ]
        );
        for literal in [
            CONTEXT_TRANSFER_KIND,
            CONTEXT_TRANSFER_SCHEMA,
            CONTEXT_TRANSFER_ARCHIVE_TYPE,
            "/api/desktop/v1/context-transfers",
        ] {
            assert!(CONTRACT.contains(&format!("'{literal}'")), "{literal}");
        }
    }

    #[test]
    fn refusals_map_to_typed_errors() {
        use NanoError as N;
        let account = ContextTransferError::Account;
        assert_eq!(
            classify(404, Some(CODE_TRANSFER_NOT_FOUND)),
            ContextTransferError::NotFound
        );
        assert_eq!(
            classify(409, Some(CODE_DIALOG_BUSY)),
            ContextTransferError::DialogBusy
        );
        assert_eq!(
            classify(422, Some(CODE_EMPTY_DIALOG)),
            ContextTransferError::EmptyDialog
        );
        assert_eq!(
            classify(409, Some(CODE_TRANSFER_NOT_DELIVERED)),
            ContextTransferError::NotDelivered
        );
        assert_eq!(
            classify(403, Some("feature_not_in_plan")),
            account(N::FeatureUnavailable)
        );
        assert_eq!(classify(429, Some("rate_limited")), account(N::RateLimited));
        assert_eq!(
            classify(401, Some("device_revoked")),
            account(N::DeviceRevoked)
        );
        // An unknown code falls back to the status.
        assert_eq!(classify(503, Some("teapot")), account(N::Offline));
        assert_eq!(classify(503, None), account(N::Offline));
        assert_eq!(classify(404, None), account(N::UnsupportedServer));
    }

    #[test]
    fn a_limit_of_zero_is_refused() {
        assert_eq!(ArchiveLimit::new(0), Err(ContextTransferError::TooLarge));
        assert_eq!(limit(7).get(), 7);
    }

    #[test]
    fn only_an_empty_regular_file_is_a_private_archive_target() {
        let mut used = tempfile::NamedTempFile::new()
            .expect("temp file")
            .into_file();
        used.write_all(b"old archive").expect("write");
        assert_eq!(
            PrivateArchiveFile::new(used).err(),
            Some(ContextTransferError::NotPrivate)
        );
        let empty = tempfile::NamedTempFile::new()
            .expect("temp file")
            .into_file();
        assert!(PrivateArchiveFile::new(empty).is_ok());
    }

    #[cfg(unix)]
    #[test]
    fn a_group_readable_file_is_not_private() {
        use std::os::unix::fs::PermissionsExt as _;
        let file = tempfile::tempfile().expect("temp file");
        file.set_permissions(std::fs::Permissions::from_mode(0o644))
            .expect("chmod");
        assert_eq!(
            PrivateArchiveFile::new(file).err(),
            Some(ContextTransferError::NotPrivate)
        );
    }

    // -----------------------------------------------------------------------
    // Offline, safe mode, generation
    // -----------------------------------------------------------------------

    #[tokio::test]
    async fn safe_mode_and_a_signed_out_account_make_no_request() {
        let nano = FakeNano::start().await;
        let (account, _store) = nano.account_with_stored_token();
        // Signed out: the stored token has not been restored.
        assert_eq!(
            ContextTransferClient::new(&account, false).err(),
            Some(ContextTransferError::Account(NanoError::SignInRequired))
        );
        assert_eq!(
            ContextTransferClient::new(&account, true).err(),
            Some(ContextTransferError::Account(NanoError::SafeMode))
        );
        assert!(nano.state().clients.is_empty(), "no request of any kind");

        // Safe mode wins even for a signed-in account.
        let (signed_in, _store) = nano.signed_in().await;
        let before = nano.state().clients.len();
        assert_eq!(
            signed_in.context_transfers(true).err(),
            Some(ContextTransferError::Account(NanoError::SafeMode))
        );
        assert_eq!(nano.state().clients.len(), before);
    }

    #[tokio::test]
    async fn a_client_of_a_finished_generation_sends_nothing() {
        let f = fixture().await;
        let mut file = private_file();
        f.account.sign_out(false).await.expect("sign out");
        let signed_out = Some(ContextTransferError::Account(NanoError::SignInRequired));
        assert_eq!(f.client.list().await.err(), signed_out);
        assert_eq!(
            f.client
                .download_archive(&id(), limit(1024), &mut file)
                .await
                .err(),
            signed_out
        );
        assert_eq!(f.client.acknowledge(&id()).await.err(), signed_out);
        assert!(f.server.calls().is_empty());
    }

    #[tokio::test]
    async fn sign_out_cuts_a_running_stream_and_empties_the_file() {
        let f = fixture().await;
        let frames = f.server.stream();
        let requested = f.server.requested();
        let mut file = private_file();
        let transfer = id();
        let download = f
            .client
            .download_archive(&transfer, limit(1 << 20), &mut file);
        let cut = async {
            requested.notified().await;
            frames.send(Ok(zip_bytes(1024))).expect("chunk");
            tokio::time::sleep(Duration::from_millis(100)).await;
            f.account.sign_out(false).await.expect("sign out");
        };
        let (result, ()) = tokio::join!(download, cut);
        assert_eq!(
            result.err(),
            Some(ContextTransferError::Account(NanoError::SignInRequired))
        );
        drop(frames);
        assert!(contents(&file).is_empty());
        assert!(f.server.calls().iter().all(|call| call.method == "GET"));
    }

    #[tokio::test]
    async fn a_revoked_device_fails_closed_and_expires_the_account() {
        let f = fixture().await;
        f.server.script().auth_failure = Some("device_revoked");
        let mut file = private_file();
        assert_eq!(
            f.client
                .download_archive(&id(), limit(1024), &mut file)
                .await
                .err(),
            Some(ContextTransferError::Account(NanoError::DeviceRevoked))
        );
        assert!(contents(&file).is_empty());
        assert_eq!(f.account.status().state, NanoAccountStateV1::Expired);
    }

    #[tokio::test]
    async fn the_bearer_comes_from_the_account_and_a_401_is_retried_with_a_refreshed_one() {
        let f = fixture().await;
        // The first token is refused; the account refreshes and retries once.
        f.server.script().accepted = "Bearer access-2".to_owned();
        assert!(f.client.list().await.expect("list").is_empty());
        let calls = f.server.calls();
        assert_eq!(
            calls
                .iter()
                .map(|call| call.authorization.as_str())
                .collect::<Vec<_>>(),
            ["Bearer access-1", "Bearer access-2"]
        );
        assert!(
            calls
                .iter()
                .all(|call| call.uri == PATH && call.method == "GET")
        );
    }

    // -----------------------------------------------------------------------
    // List
    // -----------------------------------------------------------------------

    #[tokio::test]
    async fn list_reads_offers_and_skips_foreign_kinds() {
        let f = fixture().await;
        f.server.script().list = Reply::Json(
            200,
            json!({ "transfers": [
                offer(ID, CONTEXT_TRANSFER_KIND, CONTEXT_TRANSFER_SCHEMA),
                offer(OTHER_ID, "something-else", CONTEXT_TRANSFER_SCHEMA),
                offer(THIRD_ID, CONTEXT_TRANSFER_KIND, "nano-web-dialog-transfer-v9"),
            ] }),
        );
        let offers = f.client.list().await.expect("list");
        assert_eq!(offers.len(), 1);
        assert_eq!(offers[0].transfer_id, id());
        assert_eq!(offers[0].workspace_id, "ws_synthetic01");
        assert_eq!(offers[0].expires_at, "2026-11-28T10:10:00Z");
        assert!(!offers[0].delivered);
        let calls = f.server.calls();
        assert_eq!(calls.len(), 1);
        assert_eq!(calls[0].accept, "application/json");
        assert_eq!(calls[0].authorization, f.server.script().accepted);
    }

    #[tokio::test]
    async fn list_refuses_a_malformed_answer_and_maps_a_switched_off_feature() {
        let f = fixture().await;
        for malformed in [
            json!({ "transfers": [offer("ctr_../../x", CONTEXT_TRANSFER_KIND, CONTEXT_TRANSFER_SCHEMA)] }),
            json!({ "transfers": [{ "transferId": ID }] }),
            json!({ "offers": [] }),
        ] {
            f.server.script().list = Reply::Json(200, malformed);
            assert_eq!(
                f.client.list().await.err(),
                Some(ContextTransferError::Protocol)
            );
        }
        f.server.script().list = Reply::Json(403, error_body("feature_not_in_plan"));
        assert_eq!(
            f.client.list().await.err(),
            Some(ContextTransferError::Account(NanoError::FeatureUnavailable))
        );
    }

    // -----------------------------------------------------------------------
    // Download
    // -----------------------------------------------------------------------

    #[tokio::test]
    async fn download_writes_the_raw_bytes_and_never_acknowledges() {
        let f = fixture().await;
        let body = zip_bytes(300_000);
        f.server.script().archive = archive(body.clone());
        let mut file = private_file();
        let receipt = f
            .client
            .download_archive(&id(), limit(1 << 20), &mut file)
            .await
            .expect("download");
        assert_eq!(receipt.bytes, body.len() as u64);
        assert_eq!(receipt.sha256, format!("{:x}", Sha256::digest(&body)));
        assert_eq!(contents(&file), body.to_vec());
        let calls = f.server.calls();
        assert_eq!(calls.len(), 1, "a download is not an acknowledgement");
        assert_eq!(calls[0].method, "GET");
        assert_eq!(calls[0].uri, format!("{PATH}/{ID}/archive"));
        assert_eq!(calls[0].accept, CONTEXT_TRANSFER_ARCHIVE_TYPE);
        assert_eq!(calls[0].authorization, f.server.script().accepted);
        // The importer reads the same bytes from the start.
        let mut imported = Vec::new();
        file.into_file()
            .expect("file")
            .read_to_end(&mut imported)
            .expect("read");
        assert_eq!(imported, body.to_vec());
    }

    #[tokio::test]
    async fn a_repeated_download_replaces_the_previous_content() {
        let f = fixture().await;
        let mut file = private_file();
        f.server.script().archive = archive(zip_bytes(900));
        f.client
            .download_archive(&id(), limit(1 << 20), &mut file)
            .await
            .expect("first");
        let second = zip_bytes(100);
        f.server.script().archive = archive(second.clone());
        let receipt = f
            .client
            .download_archive(&id(), limit(1 << 20), &mut file)
            .await
            .expect("second");
        assert_eq!(receipt.bytes, second.len() as u64);
        assert_eq!(contents(&file), second.to_vec());
    }

    #[tokio::test]
    async fn download_fails_closed_on_a_wrong_type_encoding_signature_or_empty_body() {
        let f = fixture().await;
        let mut file = private_file();
        let wrong = |content_type, encoding, body: Bytes| Reply::Archive {
            content_type,
            encoding,
            body,
        };
        for reply in [
            wrong("text/html", None, zip_bytes(64)),
            wrong("application/octet-stream", None, zip_bytes(64)),
            wrong("application/zip; charset=utf-8", None, zip_bytes(64)),
            wrong("application/zip", Some("gzip"), zip_bytes(64)),
            wrong(
                "application/zip",
                None,
                Bytes::from_static(b"<html>not a zip</html>"),
            ),
            wrong("application/zip", None, Bytes::from_static(b"PK")),
            wrong("application/zip", None, Bytes::new()),
            Reply::Status(204),
        ] {
            f.server.script().archive = reply;
            assert_eq!(
                f.client
                    .download_archive(&id(), limit(1 << 20), &mut file)
                    .await
                    .err(),
                Some(ContextTransferError::Protocol)
            );
            assert!(contents(&file).is_empty(), "no partial archive is kept");
        }
        assert_eq!(
            f.server
                .calls()
                .iter()
                .filter(|call| call.method != "GET")
                .count(),
            0
        );
    }

    #[tokio::test]
    async fn download_enforces_the_limit_on_the_declared_length() {
        let f = fixture().await;
        let mut file = private_file();
        f.server.script().archive = archive(zip_bytes(4092));
        assert_eq!(
            f.client
                .download_archive(&id(), limit(1024), &mut file)
                .await
                .err(),
            Some(ContextTransferError::TooLarge)
        );
        assert!(contents(&file).is_empty());

        // Exactly at the limit still fits; one byte less does not.
        let body = zip_bytes(60);
        f.server.script().archive = archive(body.clone());
        f.client
            .download_archive(&id(), limit(body.len() as u64), &mut file)
            .await
            .expect("at the limit");
        assert_eq!(
            f.client
                .download_archive(&id(), limit(body.len() as u64 - 1), &mut file)
                .await
                .err(),
            Some(ContextTransferError::TooLarge)
        );
        assert!(contents(&file).is_empty());
    }

    #[tokio::test]
    async fn download_enforces_the_limit_on_a_stream_of_unknown_length() {
        let f = fixture().await;
        let frames = f.server.stream();
        frames
            .send(Ok(Bytes::from_static(b"PK\x03\x04abcd")))
            .expect("chunk");
        frames
            .send(Ok(Bytes::from_static(b"efghij")))
            .expect("chunk");
        let mut file = private_file();
        assert_eq!(
            f.client
                .download_archive(&id(), limit(10), &mut file)
                .await
                .err(),
            Some(ContextTransferError::TooLarge)
        );
        assert!(contents(&file).is_empty());
        drop(frames);
    }

    #[tokio::test]
    async fn download_fails_closed_when_the_connection_breaks() {
        let f = fixture().await;
        let mut file = private_file();

        // The server body fails after some bytes.
        let frames = f.server.stream();
        frames.send(Ok(zip_bytes(1000))).expect("chunk");
        frames.send(Err(io::Error::other("cut"))).expect("cut");
        assert_eq!(
            f.client
                .download_archive(&id(), limit(1 << 20), &mut file)
                .await
                .err(),
            Some(ContextTransferError::Account(NanoError::Offline))
        );
        assert!(contents(&file).is_empty());
        drop(frames);

        // The server announces more bytes than it sends, then closes.
        let frames = f.server.stream();
        f.server.script().declared_length = Some(5000);
        frames.send(Ok(zip_bytes(1000))).expect("chunk");
        drop(frames);
        let result = f
            .client
            .download_archive(&id(), limit(1 << 20), &mut file)
            .await;
        assert!(result.is_err(), "{result:?}");
        assert!(contents(&file).is_empty());
    }

    #[tokio::test]
    async fn download_maps_refusals_and_empties_the_file() {
        let f = fixture().await;
        let mut file = private_file();
        let cases = [
            (404, CODE_TRANSFER_NOT_FOUND, ContextTransferError::NotFound),
            (409, CODE_DIALOG_BUSY, ContextTransferError::DialogBusy),
            (422, CODE_EMPTY_DIALOG, ContextTransferError::EmptyDialog),
            (
                403,
                "feature_not_in_plan",
                ContextTransferError::Account(NanoError::FeatureUnavailable),
            ),
            (
                429,
                "rate_limited",
                ContextTransferError::Account(NanoError::RateLimited),
            ),
            (
                503,
                "upstream_unavailable",
                ContextTransferError::Account(NanoError::Offline),
            ),
        ];
        for (status, code, expected) in cases {
            f.server.script().archive = Reply::Json(status, error_body(code));
            assert_eq!(
                f.client
                    .download_archive(&id(), limit(1 << 20), &mut file)
                    .await
                    .err(),
                Some(expected),
                "{code}"
            );
            assert!(contents(&file).is_empty());
        }
    }

    // -----------------------------------------------------------------------
    // Acknowledge
    // -----------------------------------------------------------------------

    #[tokio::test]
    async fn acknowledge_is_explicit_and_repeatable() {
        let f = fixture().await;
        f.client.acknowledge(&id()).await.expect("ack");
        f.client
            .acknowledge(&id())
            .await
            .expect("a lost answer is repeated");
        let calls = f.server.calls();
        assert_eq!(calls.len(), 2);
        for call in &calls {
            assert_eq!(call.method, "POST");
            assert_eq!(call.uri, format!("{PATH}/{ID}/ack"));
            assert_eq!(call.authorization, f.server.script().accepted);
        }
    }

    #[tokio::test]
    async fn acknowledge_maps_refusals_and_refuses_an_unexpected_success() {
        let f = fixture().await;
        f.server.script().ack = Reply::Json(409, error_body(CODE_TRANSFER_NOT_DELIVERED));
        assert_eq!(
            f.client.acknowledge(&id()).await.err(),
            Some(ContextTransferError::NotDelivered)
        );
        f.server.script().ack = Reply::Json(404, error_body(CODE_TRANSFER_NOT_FOUND));
        assert_eq!(
            f.client.acknowledge(&id()).await.err(),
            Some(ContextTransferError::NotFound)
        );
        f.server.script().ack = Reply::Json(200, json!({}));
        assert_eq!(
            f.client.acknowledge(&id()).await.err(),
            Some(ContextTransferError::Protocol)
        );
    }
}

#[cfg(test)]
mod import_tests {
    use std::collections::HashMap;
    use std::convert::Infallible;
    use std::io::{Read as _, Seek as _, SeekFrom, Write as _};
    use std::net::{Ipv4Addr, SocketAddr};
    use std::sync::{Arc, Mutex, PoisonError};

    use bytes::Bytes;
    use http::{Request, Response};
    use http_body_util::{BodyExt as _, Full};
    use hyper::body::Incoming;
    use hyper::server::conn::http1;
    use hyper::service::service_fn;
    use hyper_util::rt::TokioIo;
    use serde_json::{Value, json};
    use tokio::net::TcpListener;
    use tokio::sync::oneshot;

    use super::*;
    use crate::testing::{FakeNano, wait_for};

    const WORKSPACE: &str = "ws_synthetic01";
    const OTHER_WORKSPACE: &str = "ws_synthetic02";

    #[derive(Clone, Debug)]
    struct Seen {
        method: String,
        uri: String,
        headers: HashMap<String, String>,
        body: Vec<u8>,
    }

    struct Script {
        accepted: String,
        calls: Vec<Seen>,
        /// Answers in order; the last one repeats.
        answers: Vec<(u16, Value)>,
    }

    struct Server {
        origin: String,
        state: Arc<Mutex<Script>>,
        _shutdown: oneshot::Sender<()>,
    }

    impl Server {
        async fn start() -> Self {
            let listener = TcpListener::bind(SocketAddr::from((Ipv4Addr::LOCALHOST, 0)))
                .await
                .expect("bind context import server");
            let origin = format!(
                "http://127.0.0.1:{}",
                listener.local_addr().expect("addr").port()
            );
            let state = Arc::new(Mutex::new(Script {
                accepted: String::new(),
                calls: Vec::new(),
                answers: vec![(404, error("workspace_not_found"))],
            }));
            let (shutdown, mut stopped) = oneshot::channel::<()>();
            let served = state.clone();
            tokio::spawn(async move {
                loop {
                    tokio::select! {
                        _ = &mut stopped => break,
                        accepted = listener.accept() => {
                            let Ok((stream, _)) = accepted else { continue };
                            let state = served.clone();
                            tokio::spawn(async move {
                                let service = service_fn(move |request: Request<Incoming>| {
                                    let state = state.clone();
                                    async move { Ok::<_, Infallible>(answer(&state, request).await) }
                                });
                                let _ = http1::Builder::new()
                                    .serve_connection(TokioIo::new(stream), service)
                                    .await;
                            });
                        }
                    }
                }
            });
            Self {
                origin,
                state,
                _shutdown: shutdown,
            }
        }

        fn script(&self) -> std::sync::MutexGuard<'_, Script> {
            self.state.lock().unwrap_or_else(PoisonError::into_inner)
        }

        fn answer(&self, status: u16, body: Value) {
            self.script().answers = vec![(status, body)];
        }

        fn calls(&self) -> Vec<Seen> {
            self.script().calls.clone()
        }
    }

    fn error(code: &str) -> Value {
        json!({ "error": { "code": code, "message": "synthetic", "retryable": false } })
    }

    async fn answer(state: &Mutex<Script>, request: Request<Incoming>) -> Response<Full<Bytes>> {
        let (parts, body) = request.into_parts();
        let body = body
            .collect()
            .await
            .map(|all| all.to_bytes())
            .unwrap_or_default();
        let headers: HashMap<String, String> = parts
            .headers
            .iter()
            .map(|(name, value)| {
                (
                    name.as_str().to_owned(),
                    value.to_str().unwrap_or_default().to_owned(),
                )
            })
            .collect();
        let mut script = state.lock().unwrap_or_else(PoisonError::into_inner);
        script.calls.push(Seen {
            method: parts.method.to_string(),
            uri: parts.uri.to_string(),
            headers: headers.clone(),
            body: body.to_vec(),
        });
        let (status, value) = if headers.get("authorization") != Some(&script.accepted) {
            (401, error("token_expired"))
        } else if script.answers.len() > 1 {
            script.answers.remove(0)
        } else {
            script.answers[0].clone()
        };
        let mut response = Response::new(Full::new(Bytes::from(value.to_string())));
        *response.status_mut() = http::StatusCode::from_u16(status).expect("status");
        response.headers_mut().insert(
            http::header::CONTENT_TYPE,
            http::HeaderValue::from_static("application/json"),
        );
        response
    }

    struct Fixture {
        _nano: FakeNano,
        server: Server,
        account: NanoAccount,
        client: ContextTransferClient,
    }

    async fn fixture() -> Fixture {
        let nano = FakeNano::start().await;
        let (account, _store) = nano.signed_in().await;
        let server = Server::start().await;
        let token = account.access_token().await.expect("access token");
        server.script().accepted = format!("Bearer {}", token.expose());
        let client = account
            .context_transfers(false)
            .expect("client")
            .with_origin(&server.origin);
        Fixture {
            _nano: nano,
            server,
            account,
            client,
        }
    }

    fn workspace() -> ImportWorkspaceId {
        ImportWorkspaceId::parse(WORKSPACE).expect("workspace")
    }

    fn key() -> ImportKey {
        ImportKey::parse("0123456789abcdef0123456789abcdef").expect("key")
    }

    /// A binary fixture that starts like a ZIP and holds every byte value.
    fn archive_bytes() -> Vec<u8> {
        let mut bytes = ZIP_SIGNATURE.to_vec();
        bytes.extend((0..=255_u8).cycle().take(200_000));
        bytes
    }

    fn file_with(bytes: &[u8]) -> File {
        let mut file = tempfile::tempfile().expect("temp file");
        file.write_all(bytes).expect("write");
        // A used handle must not matter: the upload always starts at zero.
        file.seek(SeekFrom::End(0)).expect("seek");
        file
    }

    fn contents(file: &File) -> Vec<u8> {
        let mut reader = file.try_clone().expect("clone");
        reader.seek(SeekFrom::Start(0)).expect("seek");
        let mut bytes = Vec::new();
        reader.read_to_end(&mut bytes).expect("read");
        bytes
    }

    fn receipt(replayed: bool) -> Value {
        json!({
            "sessionId": "hs_synthetic", "workspaceId": WORKSPACE,
            "imported": 3, "skipped": 1, "replayed": replayed,
        })
    }

    #[tokio::test]
    async fn the_exact_archive_goes_with_its_length_key_and_bearer() {
        let f = fixture().await;
        f.server.answer(201, receipt(false));
        let bytes = archive_bytes();
        let sent = f
            .client
            .import_archive(&workspace(), &key(), &file_with(&bytes))
            .await
            .expect("imported");
        assert_eq!(
            sent,
            ContextImportReceipt {
                session_id: "hs_synthetic".into(),
                workspace_id: WORKSPACE.into(),
                imported: 3,
                skipped: 1,
                replayed: false,
            }
        );
        let calls = f.server.calls();
        assert_eq!(calls.len(), 1);
        let call = &calls[0];
        assert_eq!(call.method, "POST");
        assert_eq!(
            call.uri,
            format!("/api/desktop/v1/workspaces/{WORKSPACE}/context-imports")
        );
        assert_eq!(call.headers["authorization"], f.server.script().accepted);
        assert_eq!(call.headers["content-type"], "application/zip");
        assert_eq!(call.headers["content-length"], bytes.len().to_string());
        assert!(
            !call.headers.contains_key("transfer-encoding"),
            "the declared length, not chunked"
        );
        assert_eq!(call.headers["idempotency-key"], key().as_str());
        assert_eq!(call.body, bytes, "byte for byte");
        assert!(!call.headers.contains_key("dpop"));
    }

    #[tokio::test]
    async fn a_repeat_with_the_same_key_reports_the_replay_and_sends_the_same_bytes() {
        let f = fixture().await;
        let file = file_with(&archive_bytes());
        f.server.answer(201, receipt(false));
        let first = f
            .client
            .import_archive(&workspace(), &key(), &file)
            .await
            .expect("first");
        f.server.answer(200, receipt(true));
        let again = f
            .client
            .import_archive(&workspace(), &key(), &file)
            .await
            .expect("again");
        assert!(!first.replayed && again.replayed);
        let calls = f.server.calls();
        assert_eq!(calls.len(), 2);
        assert_eq!(calls[0].body, calls[1].body);
        assert_eq!(
            calls[0].headers["idempotency-key"],
            calls[1].headers["idempotency-key"]
        );
    }

    #[tokio::test]
    async fn refusals_map_to_typed_errors_and_the_archive_stays_with_the_caller() {
        use NanoError as N;
        let f = fixture().await;
        let bytes = archive_bytes();
        let file = file_with(&bytes);
        let cases: [(u16, &str, ContextImportError); 10] = [
            (
                422,
                "attachments_not_supported",
                ContextImportError::AttachmentsNotSupported,
            ),
            (422, "invalid_archive", ContextImportError::InvalidArchive),
            (
                409,
                "idempotency_conflict",
                ContextImportError::IdempotencyConflict,
            ),
            (
                409,
                "import_in_progress",
                ContextImportError::ImportInProgress,
            ),
            (413, "payload_too_large", ContextImportError::TooLarge),
            (
                404,
                "workspace_not_found",
                ContextImportError::Account(N::WorkspaceNotFound),
            ),
            (
                403,
                "desktop_local_disabled",
                ContextImportError::Account(N::FeatureUnavailable),
            ),
            (
                402,
                "credits_exhausted",
                ContextImportError::Account(N::CreditsExhausted),
            ),
            (
                429,
                "rate_limited",
                ContextImportError::Account(N::RateLimited),
            ),
            (
                503,
                "upstream_unavailable",
                ContextImportError::Account(N::Offline),
            ),
        ];
        for (status, code, expected) in cases {
            f.server.answer(status, error(code));
            assert_eq!(
                f.client
                    .import_archive(&workspace(), &key(), &file)
                    .await
                    .err(),
                Some(expected),
                "{status} {code}"
            );
        }
        // Without a readable body the status decides.
        assert_eq!(classify_import(413, None), ContextImportError::TooLarge);
        assert_eq!(
            classify_import(422, None),
            ContextImportError::Account(N::UnsupportedServer)
        );
        assert_eq!(contents(&file), bytes, "a refusal never changes the spool");
    }

    #[tokio::test]
    async fn an_answer_outside_the_contract_is_a_protocol_error() {
        let f = fixture().await;
        let file = file_with(&archive_bytes());
        // Another workspace, an empty import, a missing field, a wrong success.
        for (status, body) in [
            (
                201,
                json!({ "sessionId": "hs_1", "workspaceId": OTHER_WORKSPACE, "imported": 1, "skipped": 0, "replayed": false }),
            ),
            (
                201,
                json!({ "sessionId": "hs_1", "workspaceId": WORKSPACE, "imported": 0, "skipped": 0, "replayed": false }),
            ),
            (
                201,
                json!({ "sessionId": "", "workspaceId": WORKSPACE, "imported": 1, "skipped": 0, "replayed": false }),
            ),
            (201, json!({ "workspaceId": WORKSPACE })),
            (202, receipt(false)),
        ] {
            f.server.answer(status, body.clone());
            assert_eq!(
                f.client
                    .import_archive(&workspace(), &key(), &file)
                    .await
                    .err(),
                Some(ContextImportError::Protocol),
                "{status} {body}"
            );
        }
    }

    #[tokio::test]
    async fn a_bad_file_workspace_or_key_makes_no_request() {
        let f = fixture().await;
        f.server.answer(201, receipt(false));
        let not_zip = file_with(b"not a zip archive at all");
        assert_eq!(
            f.client
                .import_archive(&workspace(), &key(), &not_zip)
                .await
                .err(),
            Some(ContextImportError::InvalidArchive)
        );
        let empty = tempfile::tempfile().expect("temp file");
        assert_eq!(
            f.client
                .import_archive(&workspace(), &key(), &empty)
                .await
                .err(),
            Some(ContextImportError::InvalidArchive)
        );
        for bad in [
            "",
            "ws_",
            "WS_x",
            "ws_a/b",
            "ws_a b",
            "ws_..",
            "ws_\u{e9}",
            "synthetic01",
        ] {
            assert_eq!(
                ImportWorkspaceId::parse(bad),
                Err(ContextImportError::InvalidWorkspace),
                "{bad:?}"
            );
        }
        assert_eq!(workspace().as_str(), WORKSPACE);
        let long = "a".repeat(65);
        for bad in [
            "",
            "short",
            "0123456789abcde",
            long.as_str(),
            "0123456789abcdef!",
            "0123456789abcdef.",
            "0123456789abcdef/../",
        ] {
            assert_eq!(
                ImportKey::parse(bad),
                Err(ContextImportError::InvalidKey),
                "{bad:?}"
            );
        }
        let mixed = "A_-".repeat(21);
        let longest = "z".repeat(64);
        for good in ["0123456789abcdef", mixed.as_str(), longest.as_str()] {
            assert_eq!(ImportKey::parse(good).expect(good).as_str(), good);
        }
        assert!(f.server.calls().is_empty(), "nothing was sent");
    }

    #[test]
    fn the_snapshot_key_is_stable_and_bound_to_the_workspace_and_the_exact_bytes() {
        let one = "a".repeat(64);
        let two = format!("{}b", "a".repeat(63));
        let a = ImportKey::for_snapshot(&workspace(), &one).expect("key");
        assert_eq!(a, ImportKey::for_snapshot(&workspace(), &one).expect("key"));
        assert_ne!(a, ImportKey::for_snapshot(&workspace(), &two).expect("key"));
        let other = ImportWorkspaceId::parse(OTHER_WORKSPACE).expect("workspace");
        assert_ne!(a, ImportKey::for_snapshot(&other, &one).expect("key"));
        // The server's rule holds: 64 characters of the allowed alphabet.
        assert_eq!(a.as_str().len(), 64);
        assert!(ImportKey::parse(a.as_str()).is_ok());
        let upper = "A".repeat(64);
        let beyond = "g".repeat(64);
        let short = "a".repeat(63);
        for bad in ["", "A", upper.as_str(), beyond.as_str(), short.as_str()] {
            assert_eq!(
                ImportKey::for_snapshot(&workspace(), bad),
                Err(ContextImportError::InvalidKey),
                "{bad:?}"
            );
        }
    }

    #[tokio::test]
    async fn the_plan_limit_of_the_selected_workspace_refuses_before_any_request() {
        let f = fixture().await;
        let status = wait_for(&f.account, |status| status.entitlements.is_some()).await;
        let selected = status.selected_workspace_id.expect("selected workspace");
        let limit = status
            .entitlements
            .expect("entitlements")
            .limits
            .max_request_bytes;
        let id = ImportWorkspaceId::parse(&selected).expect("workspace");
        f.server.answer(
            201,
            json!({
                "sessionId": "hs_1", "workspaceId": selected,
                "imported": 1, "skipped": 0, "replayed": false,
            }),
        );
        // A sparse file that starts like a ZIP, one byte over the plan limit.
        let mut big = tempfile::tempfile().expect("temp file");
        big.write_all(&ZIP_SIGNATURE).expect("signature");
        big.set_len(limit + 1).expect("length");
        assert_eq!(
            f.client.import_archive(&id, &key(), &big).await.err(),
            Some(ContextImportError::TooLarge)
        );
        assert!(f.server.calls().is_empty(), "refused before the request");
        // Exactly at the limit is allowed (the server stays the authority).
        big.set_len(limit).expect("length");
        f.client
            .import_archive(&id, &key(), &big)
            .await
            .expect("within the limit");
        assert_eq!(f.server.calls().len(), 1);
    }

    #[tokio::test]
    async fn a_signed_out_account_sends_nothing_and_safe_mode_builds_no_client() {
        let f = fixture().await;
        f.server.answer(201, receipt(false));
        assert_eq!(
            f.account.context_transfers(true).err(),
            Some(ContextTransferError::Account(NanoError::SafeMode))
        );
        f.account.sign_out(false).await.expect("local sign-out");
        assert_eq!(
            f.client
                .import_archive(&workspace(), &key(), &file_with(&archive_bytes()))
                .await
                .err(),
            Some(ContextImportError::Account(NanoError::SignInRequired))
        );
        assert!(f.server.calls().is_empty());
    }
}
