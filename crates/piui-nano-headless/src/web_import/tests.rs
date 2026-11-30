//! Synthetic sessions only: a fake server, a fake importer and temporary
//! directories. No account, no network, no Node and no real dialog.

use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, Ordering};

use piui_nano::NanoError;
use sha2::Digest as _;

use super::*;

const WORKSPACE: &str = "ws_team";
const ID: &str = "ctr_AAECAwQFBgcICQoLDA0ODw";
const OTHER: &str = "ctr_BAECAwQFBgcICQoLDA0ODw";
const TRANSCRIPT_BYTES: &[u8] = b"{\"role\":\"user\",\"content\":\"hello\",\"attachments\":[]}\n{\"role\":\"assistant\",\"content\":\"hi\",\"attachments\":[{\"kind\":\"workspace-file\",\"archivePath\":\"attachments/1/file-a.txt\"}]}\n";
const ATTACHMENT: (&str, &[u8]) = ("attachments/1/file-a.txt", b"exact attachment bytes");

fn sha(bytes: &[u8]) -> String {
    format!("{:x}", Sha256::digest(bytes))
}

fn id(text: &str) -> TransferId {
    TransferId::parse(text).expect("transfer id")
}

fn offer(text: &str, workspace: &str) -> ContextTransferOffer {
    ContextTransferOffer {
        transfer_id: id(text),
        kind: "dialog-continuation".into(),
        schema: SCHEMA.into(),
        workspace_id: workspace.into(),
        created_at: "2026-11-28T10:00:00Z".into(),
        expires_at: "2099-01-01T00:00:00Z".into(),
        delivered: false,
    }
}

fn who() -> Who {
    Who {
        account: "account-1".into(),
        workspace: WORKSPACE.into(),
    }
}

/// A synthetic copy as the importer writes it: manifest last, files by path,
/// private to this user.
fn write_copy(
    parent: &Path,
    suffix: &str,
    transcript: &[u8],
    attachments: &[(&str, &[u8])],
) -> PathBuf {
    let directory = parent.join(format!("{COPY_PREFIX}{suffix}"));
    fs::create_dir_all(&directory).expect("copy");
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        fs::set_permissions(&directory, fs::Permissions::from_mode(0o700)).expect("mode");
    }
    fs::write(directory.join(TRANSCRIPT), transcript).expect("transcript");
    let mut files = vec![serde_json::json!({
        "path": TRANSCRIPT, "size": transcript.len(), "sha256": sha(transcript),
    })];
    for (path, bytes) in attachments {
        let target = directory.join(path);
        fs::create_dir_all(target.parent().expect("parent")).expect("folder");
        fs::write(&target, bytes).expect("attachment");
        files.push(serde_json::json!({
            "path": path, "size": bytes.len(), "sha256": sha(bytes),
        }));
    }
    let manifest = serde_json::json!({
        "schema": SCHEMA,
        "mode": MODE,
        "sourceSessionId": "synthetic-source",
        "files": files,
    });
    fs::write(
        directory.join(MANIFEST),
        serde_json::to_vec_pretty(&manifest).expect("manifest"),
    )
    .expect("manifest file");
    directory
}

/// A synthetic server and importer. It records every call, in order.
struct Fake {
    offers: Mutex<Vec<ContextTransferOffer>>,
    free: Option<u64>,
    authorized: AtomicBool,
    revoke_on_download: AtomicBool,
    revoke_on_import: AtomicBool,
    calls: Mutex<Vec<&'static str>>,
    limits: Mutex<Vec<u64>>,
    /// Answers of the acknowledgement in order; the last one repeats.
    acknowledgements: Mutex<Vec<Result<(), ContextTransferError>>>,
    download_error: Mutex<Option<ContextTransferError>>,
    import_error: Mutex<Option<WebDialogImportError>>,
    /// The receipt of this transfer, to prove it exists when the server is told.
    receipt: PathBuf,
    receipt_at_ack: Mutex<Vec<bool>>,
    imported: Mutex<u32>,
}

impl Fake {
    fn new(store: &Store, offers: Vec<ContextTransferOffer>) -> Self {
        Self {
            offers: Mutex::new(offers),
            free: Some(10_000_000),
            authorized: AtomicBool::new(true),
            revoke_on_download: AtomicBool::new(false),
            revoke_on_import: AtomicBool::new(false),
            calls: Mutex::new(Vec::new()),
            limits: Mutex::new(Vec::new()),
            acknowledgements: Mutex::new(vec![Ok(())]),
            download_error: Mutex::new(None),
            import_error: Mutex::new(None),
            receipt: store.root.join(ID).join(RECEIPT),
            receipt_at_ack: Mutex::new(Vec::new()),
            imported: Mutex::new(0),
        }
    }

    fn calls(&self) -> Vec<&'static str> {
        self.calls.lock().expect("calls").clone()
    }

    fn count(&self, name: &str) -> usize {
        self.calls().iter().filter(|call| **call == name).count()
    }
}

impl Port for Fake {
    async fn list(&self) -> Result<Vec<ContextTransferOffer>, ContextTransferError> {
        self.calls.lock().expect("calls").push("list");
        Ok(self.offers.lock().expect("offers").clone())
    }

    async fn download(
        &self,
        _id: &TransferId,
        limit: ArchiveLimit,
        _target: &mut PrivateArchiveFile,
    ) -> Result<ArchiveReceipt, ContextTransferError> {
        self.calls.lock().expect("calls").push("download");
        self.limits.lock().expect("limits").push(limit.get());
        if self.revoke_on_download.load(Ordering::SeqCst) {
            self.authorized.store(false, Ordering::SeqCst);
        }
        if let Some(error) = *self.download_error.lock().expect("error") {
            return Err(error);
        }
        Ok(ArchiveReceipt {
            bytes: 1,
            sha256: "0".repeat(64),
        })
    }

    async fn acknowledge(&self, _id: &TransferId) -> Result<(), ContextTransferError> {
        self.calls.lock().expect("calls").push("ack");
        self.receipt_at_ack
            .lock()
            .expect("receipt")
            .push(self.receipt.is_file());
        let mut answers = self.acknowledgements.lock().expect("answers");
        if answers.len() > 1 {
            answers.remove(0)
        } else {
            answers[0]
        }
    }

    async fn import(
        &self,
        archive: &Path,
        parent: &Path,
    ) -> Result<ImportedWebDialog, WebDialogImportError> {
        self.calls.lock().expect("calls").push("import");
        if self.revoke_on_import.load(Ordering::SeqCst) {
            self.authorized.store(false, Ordering::SeqCst);
        }
        if !archive.is_file() {
            return Err(WebDialogImportError::Refused);
        }
        if let Some(error) = self.import_error.lock().expect("error").take() {
            return Err(error);
        }
        let mut count = self.imported.lock().expect("count");
        *count += 1;
        let directory = write_copy(
            parent,
            &format!("synthetic{count}"),
            TRANSCRIPT_BYTES,
            &[ATTACHMENT],
        );
        Ok(ImportedWebDialog {
            directory,
            source_session_id: "synthetic-source".into(),
            messages: 2,
            attachments: 1,
        })
    }

    fn free_space(&self, _directory: &Path) -> Option<u64> {
        self.free
    }

    fn authorized(&self) -> bool {
        self.authorized.load(Ordering::SeqCst)
    }
}

fn fresh() -> (tempfile::TempDir, Store) {
    let root = tempfile::tempdir().expect("root");
    let store = Store::open(root.path()).expect("store");
    (root, store)
}

fn copies(folder: &Path) -> Vec<String> {
    let mut names: Vec<String> = fs::read_dir(folder)
        .expect("folder")
        .filter_map(Result::ok)
        .filter_map(|entry| entry.file_name().into_string().ok())
        .filter(|name| name.starts_with(COPY_PREFIX))
        .collect();
    names.sort();
    names
}

fn incoming_is_empty(store: &Store) -> bool {
    fs::read_dir(store.root.join(INCOMING))
        .expect("incoming")
        .next()
        .is_none()
}

fn receipt(store: &Store) -> Receipt {
    Receipt::read(&store.root.join(ID))
        .expect("readable")
        .expect("present")
}

// ---------------------------------------------------------------------------
// Commands
// ---------------------------------------------------------------------------

#[test]
fn the_web_commands_are_exact_and_nothing_else_is_one() {
    assert_eq!(parse("web-inbox"), Some(Command::Inbox));
    assert_eq!(parse("  web-inbox  "), Some(Command::Inbox));
    assert_eq!(parse("web-inbox now"), Some(Command::Usage));
    assert_eq!(
        parse(&format!("web-accept {ID}")),
        Some(Command::Accept(id(ID)))
    );
    assert_eq!(
        parse(&format!("  web-accept   {ID}  ")),
        Some(Command::Accept(id(ID)))
    );
    for bad in [
        "web-accept".to_owned(),
        "web-accept ctr_short".to_owned(),
        format!("web-accept {ID} {ID}"),
        "web-accept ../../etc/passwd".to_owned(),
        format!("web-accept {ID}/.."),
        "web-accept 00000000-0000-4000-8000-000000000000".to_owned(),
    ] {
        assert_eq!(parse(&bad), Some(Command::Usage), "{bad}");
    }
    assert_eq!(
        parse(&format!("web-prompt {ID}   summarise it")),
        Some(Command::Prompt(id(ID), "summarise it"))
    );
    for bad in [
        "web-prompt".to_owned(),
        format!("web-prompt {ID}"),
        format!("web-prompt {ID}   "),
        format!("web-prompt {ID} /exit"),
        format!("web-prompt {ID} !ls"),
        "web-prompt ctr_short hello".to_owned(),
    ] {
        assert_eq!(parse(&bad), Some(Command::Usage), "{bad}");
    }
    // `web-send` takes a transfer id and flags; its grammar is in `web_send`.
    for bad in ["web-send", "web-send now", "web-send --file a.txt"] {
        assert_eq!(parse(bad), Some(Command::Usage), "{bad}");
    }
    let transfer = "11111111-2222-4333-8444-555555555555";
    assert!(matches!(
        parse(&format!("web-send {transfer} --file a.txt")),
        Some(Command::Send(_))
    ));
    assert!(matches!(
        parse(&format!("web-send {ID}")),
        Some(Command::Send(_))
    ));
    for other in [
        "",
        "prompt x y",
        "web",
        "web-inboxes",
        "WEB-INBOX",
        "return 00000000-0000-4000-8000-000000000000",
        "my web-inbox",
    ] {
        assert_eq!(parse(other), None, "{other}");
    }
}

#[test]
fn a_manifest_path_is_the_transcript_or_one_numbered_attachment() {
    for good in [
        "messages.jsonl",
        "attachments/1/file-a.txt",
        "attachments/12/file-b",
        // `..` inside a legal name is text, as in the pinned JS importer.
        "attachments/1/file-a..b.txt",
        "attachments/1/file-..a",
    ] {
        assert!(safe_path(good), "{good}");
    }
    for bad in [
        "",
        "../messages.jsonl",
        "/messages.jsonl",
        "attachments/1/../../x",
        "attachments/0x/file-a",
        "attachments//file-a",
        "attachments/1/other",
        "attachments/1/file-",
        "attachments/1/file-a/extra",
        "attachments\\1\\file-a",
        "attachments/01/file-a",
        "attachments/1/..",
        "attachments/../file-a",
        "attachments/1/file-a*",
        "attachments/1/file-a|b",
        "attachments/1/file-a\u{202e}b",
        "C:file",
        "messages.jsonl/x",
        "manifest.json",
        "attachments/1/file-a\n",
    ] {
        assert!(!safe_path(bad), "{bad:?}");
    }
    assert!(safe_path(&format!("attachments/1/file-{}", "a".repeat(60))));
    assert!(!safe_path(&format!(
        "attachments/1/file-{}",
        "a".repeat(61)
    )));
}

// ---------------------------------------------------------------------------
// web-inbox
// ---------------------------------------------------------------------------

#[tokio::test]
async fn the_inbox_lists_only_this_workspace_and_downloads_nothing() {
    let (_root, store) = fresh();
    let mut newer = offer(OTHER, WORKSPACE);
    newer.created_at = "2026-11-28T12:00:00Z".into();
    let fake = Fake::new(
        &store,
        vec![
            offer(ID, WORKSPACE),
            offer("ctr_CAECAwQFBgcICQoLDA0ODw", "ws_other"),
            newer,
        ],
    );
    let rows = inbox(&fake, &store, &who()).await.expect("inbox");
    let listed: Vec<&str> = rows.iter().map(|row| row.id.as_str()).collect();
    assert_eq!(listed, [OTHER, ID], "newest first, this workspace only");
    assert!(rows.iter().all(|row| row.saved.is_none()));
    assert_eq!(fake.calls(), ["list"]);
    assert!(!store.root.join(ID).exists(), "listing writes nothing");
    assert!(!store.root.join(INCOMING).exists());
}

#[tokio::test]
async fn the_inbox_marks_a_transfer_this_host_already_restored() {
    let (_root, store) = fresh();
    let fake = Fake::new(&store, vec![offer(ID, WORKSPACE)]);
    *fake.acknowledgements.lock().expect("answers") =
        vec![Err(ContextTransferError::Account(NanoError::Offline))];
    accept(&fake, &store, &who(), &id(ID))
        .await
        .expect("accepted");
    let rows = inbox(&fake, &store, &who()).await.expect("inbox");
    assert_eq!(rows[0].saved, Some(false));
    let text = render_inbox(WORKSPACE, &rows);
    assert!(text.contains(ID) && text.contains("the server is not told yet"));
    // Another account on the same host sees no mark.
    let other = Who {
        account: "account-2".into(),
        ..who()
    };
    assert_eq!(
        inbox(&fake, &store, &other).await.expect("inbox")[0].saved,
        None
    );
}

#[test]
fn text_from_the_server_is_shown_without_control_characters() {
    let rows = [Row {
        id: id(ID),
        created_at: "2026\u{1b}[31m-11-28\n".into(),
        expires_at: "2099\r".into(),
        saved: None,
    }];
    let text = render_inbox("ws_\u{7}team", &rows);
    assert!(!text.chars().any(|ch| ch.is_control() && ch != '\n'));
    assert!(render_inbox(WORKSPACE, &[]).contains("No Nano Web dialog"));
}

// ---------------------------------------------------------------------------
// web-accept
// ---------------------------------------------------------------------------

#[tokio::test]
async fn accept_restores_verifies_records_and_only_then_acknowledges() {
    let (_root, store) = fresh();
    let fake = Fake::new(&store, vec![offer(ID, WORKSPACE)]);
    let accepted = accept(&fake, &store, &who(), &id(ID))
        .await
        .expect("accepted");
    assert_eq!(fake.calls(), ["list", "download", "import", "ack"]);
    // The size bound is the real free space of the volume, nothing else.
    assert_eq!(*fake.limits.lock().expect("limits"), [10_000_000]);
    // The receipt was already on disk when the server was told.
    assert_eq!(*fake.receipt_at_ack.lock().expect("receipt"), [true]);
    assert!(accepted.acknowledged && !accepted.reused);
    assert_eq!((accepted.messages, accepted.attachments), (2, 1));
    assert!(accepted.directory.join(TRANSCRIPT).is_file());
    assert_eq!(
        fs::read(accepted.directory.join(ATTACHMENT.0)).expect("attachment"),
        ATTACHMENT.1
    );
    let recorded = receipt(&store);
    assert!(recorded.acknowledged);
    assert_eq!(recorded.account, "account-1");
    assert_eq!(recorded.workspace, WORKSPACE);
    assert_eq!(recorded.transfer_id, ID);
    assert!(incoming_is_empty(&store), "the temporary archive is gone");
    // The verified copy is what the first prompt will quote.
    let local = open_local(&store, &who(), &id(ID)).await.expect("local");
    assert_eq!(local.directory, accepted.directory);
    assert!(local.context.starts_with(OPENING) && local.context.ends_with(CLOSING));
    assert!(
        local
            .context
            .contains("- attachments/1/file-a.txt (22 bytes)")
    );
    assert!(local.context.contains("\"content\":\"hello\""));
    let text = render_accepted(&accepted);
    assert!(text.contains(&accepted.directory.display().to_string()));
    assert!(text.contains(&format!("web-prompt {ID} <your first prompt>")));
    assert!(text.contains("No model was started"));
}

#[cfg(unix)]
#[tokio::test]
async fn everything_written_is_private_to_this_user() {
    use std::os::unix::fs::PermissionsExt as _;

    let (_root, store) = fresh();
    let fake = Fake::new(&store, vec![offer(ID, WORKSPACE)]);
    accept(&fake, &store, &who(), &id(ID))
        .await
        .expect("accepted");
    for folder in [
        store.root.clone(),
        store.root.join(INCOMING),
        store.root.join(ID),
    ] {
        let mode = fs::metadata(&folder).expect("folder").permissions().mode();
        assert_eq!(mode & 0o077, 0, "{folder:?}");
    }
    let mode = fs::metadata(store.root.join(ID).join(RECEIPT))
        .expect("receipt")
        .permissions()
        .mode();
    assert_eq!(mode & 0o077, 0);
}

#[tokio::test]
async fn a_lost_acknowledgement_is_repeated_without_a_second_result() {
    let (_root, store) = fresh();
    let fake = Fake::new(&store, vec![offer(ID, WORKSPACE)]);
    *fake.acknowledgements.lock().expect("answers") = vec![
        Err(ContextTransferError::Account(NanoError::Offline)),
        Ok(()),
    ];
    let first = accept(&fake, &store, &who(), &id(ID))
        .await
        .expect("accepted");
    assert!(!first.acknowledged && !first.reused);
    assert!(
        !receipt(&store).acknowledged,
        "the copy is saved and recorded"
    );
    assert!(render_accepted(&first).contains("repeat only the confirmation"));

    let second = accept(&fake, &store, &who(), &id(ID))
        .await
        .expect("replay");
    assert!(second.acknowledged && second.reused);
    assert_eq!(second.directory, first.directory);
    // One download, one import, one listing: only the acknowledgement repeated.
    assert_eq!(fake.calls(), ["list", "download", "import", "ack", "ack"]);
    assert_eq!(copies(&store.root.join(ID)).len(), 1, "no second copy");
    assert!(receipt(&store).acknowledged);

    // Once confirmed, choosing it again touches no server at all.
    let third = accept(&fake, &store, &who(), &id(ID)).await.expect("again");
    assert!(third.acknowledged && third.reused);
    assert_eq!(fake.calls().len(), 5);
}

#[tokio::test]
async fn an_offer_that_expired_after_the_copy_was_made_is_not_an_error() {
    let (_root, store) = fresh();
    let fake = Fake::new(&store, vec![offer(ID, WORKSPACE)]);
    *fake.acknowledgements.lock().expect("answers") = vec![Err(ContextTransferError::NotFound)];
    let accepted = accept(&fake, &store, &who(), &id(ID))
        .await
        .expect("accepted");
    assert!(accepted.acknowledged, "nothing is left to confirm");
    assert!(receipt(&store).acknowledged);
}

#[tokio::test]
async fn a_crash_after_the_import_adopts_the_copy_instead_of_importing_again() {
    let (_root, store) = fresh();
    let fake = Fake::new(&store, vec![offer(ID, WORKSPACE)]);
    let folder = store.create(&id(ID)).expect("folder");
    let finished = write_copy(&folder, "finished", TRANSCRIPT_BYTES, &[ATTACHMENT]);
    // The importer writes the manifest last: this one never finished.
    let unfinished = write_copy(&folder, "unfinished", TRANSCRIPT_BYTES, &[]);
    fs::remove_file(unfinished.join(MANIFEST)).expect("no manifest");
    let accepted = accept(&fake, &store, &who(), &id(ID))
        .await
        .expect("accepted");
    assert_eq!(fake.calls(), ["list", "ack"], "no download, no import");
    assert_eq!(accepted.directory, finished);
    assert!(
        !unfinished.exists(),
        "only the unfinished leftover is removed"
    );
    assert!(receipt(&store).acknowledged);
}

#[tokio::test]
async fn another_workspace_or_an_unknown_offer_is_never_taken() {
    let (_root, store) = fresh();
    let fake = Fake::new(&store, vec![offer(ID, "ws_other")]);
    assert!(matches!(
        accept(&fake, &store, &who(), &id(ID)).await,
        Err(WebError::NotFound)
    ));
    assert!(matches!(
        accept(&fake, &store, &who(), &id(OTHER)).await,
        Err(WebError::NotFound)
    ));
    assert_eq!(
        fake.count("download") + fake.count("import") + fake.count("ack"),
        0
    );
    assert!(!store.root.join(ID).exists());
    assert!(!store.root.join(OTHER).exists());
}

#[tokio::test]
async fn a_receipt_of_another_account_is_never_reused() {
    let (_root, store) = fresh();
    let fake = Fake::new(&store, vec![offer(ID, WORKSPACE)]);
    accept(&fake, &store, &who(), &id(ID))
        .await
        .expect("accepted");
    let calls = fake.calls().len();
    let other = Who {
        account: "account-2".into(),
        ..who()
    };
    assert!(matches!(
        accept(&fake, &store, &other, &id(ID)).await,
        Err(WebError::Foreign)
    ));
    assert!(matches!(
        open_local(&store, &other, &id(ID)).await,
        Err(WebError::Foreign)
    ));
    let elsewhere = Who {
        workspace: "ws_other".into(),
        ..who()
    };
    assert!(matches!(
        open_local(&store, &elsewhere, &id(ID)).await,
        Err(WebError::Foreign)
    ));
    assert_eq!(fake.calls().len(), calls, "no server call was made");
}

#[tokio::test]
async fn a_changed_copy_is_never_used_and_never_deleted() {
    let (_root, store) = fresh();
    let fake = Fake::new(&store, vec![offer(ID, WORKSPACE)]);
    let first = accept(&fake, &store, &who(), &id(ID))
        .await
        .expect("accepted");
    let mut bytes = fs::read(first.directory.join(TRANSCRIPT)).expect("transcript");
    bytes[10] ^= 1;
    fs::write(first.directory.join(TRANSCRIPT), &bytes).expect("tamper");
    assert!(matches!(
        open_local(&store, &who(), &id(ID)).await,
        Err(WebError::Damaged)
    ));

    // The server no longer offers it: nothing is replaced, the files stay.
    fake.offers.lock().expect("offers").clear();
    assert!(matches!(
        accept(&fake, &store, &who(), &id(ID)).await,
        Err(WebError::Damaged)
    ));
    assert_eq!(fake.count("download"), 1);
    assert_eq!(
        fs::read(first.directory.join(TRANSCRIPT)).expect("kept"),
        bytes
    );

    // While it is still offered, a fresh verified copy replaces the receipt's
    // target and the changed one is left where it is.
    fake.offers
        .lock()
        .expect("offers")
        .push(offer(ID, WORKSPACE));
    let second = accept(&fake, &store, &who(), &id(ID)).await.expect("fresh");
    assert_ne!(second.directory, first.directory);
    assert_eq!(fake.count("download"), 2);
    assert!(first.directory.exists());
    assert!(open_local(&store, &who(), &id(ID)).await.is_ok());
}

/// A real native history of the dialog, as the session leaves it.
fn native_history(store: &Store) -> PathBuf {
    let sessions = store.root.join(ID).join("session").join("sessions");
    fs::create_dir_all(&sessions).expect("sessions");
    let history = sessions.join("session.jsonl");
    fs::write(&history, b"{\"type\":\"session\"}\n").expect("history");
    history
}

#[tokio::test]
async fn a_copy_edited_by_the_model_reopens_only_with_a_native_history() {
    let (_root, store) = fresh();
    let fake = Fake::new(&store, vec![offer(ID, WORKSPACE)]);
    let accepted = accept(&fake, &store, &who(), &id(ID))
        .await
        .expect("accepted");
    fs::write(
        accepted.directory.join(ATTACHMENT.0),
        b"edited by the model",
    )
    .expect("edit");
    fs::write(accepted.directory.join(TRANSCRIPT), b"edited").expect("edit");
    // No native history: the changed copy is still refused.
    assert!(matches!(
        open_local(&store, &who(), &id(ID)).await,
        Err(WebError::Damaged)
    ));
    native_history(&store);
    let local = open_local(&store, &who(), &id(ID)).await.expect("reopened");
    assert!(local.reopen_only);
    assert!(local.context.is_empty());
    // Another account never reaches it.
    let other = Who {
        account: "account-2".into(),
        ..who()
    };
    assert!(matches!(
        open_local(&store, &other, &id(ID)).await,
        Err(WebError::Foreign)
    ));
    // An intact copy keeps the normal path.
    fs::write(accepted.directory.join(TRANSCRIPT), TRANSCRIPT_BYTES).expect("restore");
    fs::write(accepted.directory.join(ATTACHMENT.0), ATTACHMENT.1).expect("restore");
    assert!(
        !open_local(&store, &who(), &id(ID))
            .await
            .expect("ok")
            .reopen_only
    );
}

#[tokio::test]
async fn a_swapped_manifest_or_a_missing_file_is_never_reopened_even_with_a_history() {
    let (_root, store) = fresh();
    let fake = Fake::new(&store, vec![offer(ID, WORKSPACE)]);
    let accepted = accept(&fake, &store, &who(), &id(ID))
        .await
        .expect("accepted");
    native_history(&store);
    fs::remove_file(accepted.directory.join(ATTACHMENT.0)).expect("remove");
    assert!(matches!(
        open_local(&store, &who(), &id(ID)).await,
        Err(WebError::Damaged)
    ));
    fs::write(accepted.directory.join(ATTACHMENT.0), b"x").expect("back");
    let manifest = accepted.directory.join(MANIFEST);
    let mut bytes = fs::read(&manifest).expect("manifest");
    bytes.push(b' ');
    fs::write(&manifest, bytes).expect("tamper");
    assert!(matches!(
        open_local(&store, &who(), &id(ID)).await,
        Err(WebError::Damaged)
    ));
}

#[cfg(unix)]
#[tokio::test]
async fn a_linked_history_is_never_reopened() {
    let (_root, store) = fresh();
    let fake = Fake::new(&store, vec![offer(ID, WORKSPACE)]);
    let accepted = accept(&fake, &store, &who(), &id(ID))
        .await
        .expect("accepted");
    let history = native_history(&store);
    fs::write(accepted.directory.join(ATTACHMENT.0), b"edited").expect("edit");
    assert!(open_local(&store, &who(), &id(ID)).await.is_ok());
    let outside = store.root.join("outside.jsonl");
    fs::write(&outside, b"x\n").expect("outside");
    fs::remove_file(&history).expect("remove");
    std::os::unix::fs::symlink(&outside, &history).expect("link");
    assert!(matches!(
        open_local(&store, &who(), &id(ID)).await,
        Err(WebError::Damaged)
    ));
}

#[tokio::test]
async fn a_swapped_manifest_does_not_match_the_receipt() {
    let (_root, store) = fresh();
    let fake = Fake::new(&store, vec![offer(ID, WORKSPACE)]);
    let accepted = accept(&fake, &store, &who(), &id(ID))
        .await
        .expect("accepted");
    // Another internally consistent copy: its own files, its own manifest.
    let other = write_copy(
        &store.root,
        "other",
        b"{\"role\":\"user\",\"content\":\"x\",\"attachments\":[]}\n",
        &[],
    );
    fs::copy(other.join(MANIFEST), accepted.directory.join(MANIFEST)).expect("swap");
    fs::copy(other.join(TRANSCRIPT), accepted.directory.join(TRANSCRIPT)).expect("swap");
    fs::remove_dir_all(accepted.directory.join("attachments")).expect("swap");
    assert!(verify_copy(&accepted.directory).is_ok(), "self-consistent");
    assert!(matches!(
        open_local(&store, &who(), &id(ID)).await,
        Err(WebError::Damaged)
    ));
}

#[cfg(unix)]
#[tokio::test]
async fn a_link_inside_the_copy_is_refused() {
    let (_root, store) = fresh();
    let fake = Fake::new(&store, vec![offer(ID, WORKSPACE)]);
    let accepted = accept(&fake, &store, &who(), &id(ID))
        .await
        .expect("accepted");
    let outside = store.root.join("outside.jsonl");
    fs::write(&outside, TRANSCRIPT_BYTES).expect("outside");
    fs::remove_file(accepted.directory.join(TRANSCRIPT)).expect("remove");
    std::os::unix::fs::symlink(&outside, accepted.directory.join(TRANSCRIPT)).expect("link");
    // The bytes are identical, but a link is not the importer's regular file.
    assert!(verify_copy(&accepted.directory).is_err());
    assert!(matches!(
        open_local(&store, &who(), &id(ID)).await,
        Err(WebError::Damaged)
    ));
}

#[tokio::test]
async fn no_room_or_an_unmeasurable_volume_downloads_nothing() {
    let (_root, store) = fresh();
    let mut fake = Fake::new(&store, vec![offer(ID, WORKSPACE)]);
    fake.free = None;
    assert!(matches!(
        accept(&fake, &store, &who(), &id(ID)).await,
        Err(WebError::Space)
    ));
    fake.free = Some(0);
    assert!(matches!(
        accept(&fake, &store, &who(), &id(ID)).await,
        Err(WebError::Transfer(ContextTransferError::TooLarge))
    ));
    assert_eq!(
        fake.count("download") + fake.count("import") + fake.count("ack"),
        0
    );
    assert!(incoming_is_empty(&store));
}

#[tokio::test]
async fn a_failed_download_leaves_no_file_no_receipt_and_no_acknowledgement() {
    let (_root, store) = fresh();
    let fake = Fake::new(&store, vec![offer(ID, WORKSPACE)]);
    *fake.download_error.lock().expect("error") = Some(ContextTransferError::TooLarge);
    assert!(matches!(
        accept(&fake, &store, &who(), &id(ID)).await,
        Err(WebError::Transfer(ContextTransferError::TooLarge))
    ));
    assert_eq!(fake.calls(), ["list", "download"]);
    assert!(incoming_is_empty(&store));
    assert!(!store.root.join(ID).join(RECEIPT).exists());
}

#[tokio::test]
async fn a_refused_archive_leaves_nothing_and_acknowledges_nothing() {
    let (_root, store) = fresh();
    let fake = Fake::new(&store, vec![offer(ID, WORKSPACE)]);
    *fake.import_error.lock().expect("error") = Some(WebDialogImportError::Refused);
    assert!(matches!(
        accept(&fake, &store, &who(), &id(ID)).await,
        Err(WebError::Import(WebDialogImportError::Refused))
    ));
    assert_eq!(fake.calls(), ["list", "download", "import"]);
    assert!(incoming_is_empty(&store));
    assert!(copies(&store.root.join(ID)).is_empty());
    assert!(!store.root.join(ID).join(RECEIPT).exists());
    // The offer stays pending on the server, so a retry is possible.
    let accepted = accept(&fake, &store, &who(), &id(ID)).await.expect("retry");
    assert!(accepted.acknowledged);
}

#[tokio::test]
async fn losing_the_account_stops_the_flow_before_each_irreversible_step() {
    // Revoked while the archive streamed: nothing is imported.
    let (_root, store) = fresh();
    let fake = Fake::new(&store, vec![offer(ID, WORKSPACE)]);
    fake.revoke_on_download.store(true, Ordering::SeqCst);
    assert!(matches!(
        accept(&fake, &store, &who(), &id(ID)).await,
        Err(WebError::Unauthorized)
    ));
    assert_eq!(fake.calls(), ["list", "download"]);
    assert!(incoming_is_empty(&store));

    // Revoked during the import: the copy is recorded, the server is not told.
    let (_root, store) = fresh();
    let fake = Fake::new(&store, vec![offer(ID, WORKSPACE)]);
    fake.revoke_on_import.store(true, Ordering::SeqCst);
    let accepted = accept(&fake, &store, &who(), &id(ID)).await.expect("saved");
    assert!(!accepted.acknowledged);
    assert_eq!(fake.count("ack"), 0);
    assert!(!receipt(&store).acknowledged);

    // A signed-out host starts nothing at all.
    let (_root, store) = fresh();
    let fake = Fake::new(&store, vec![offer(ID, WORKSPACE)]);
    fake.authorized.store(false, Ordering::SeqCst);
    assert!(matches!(
        accept(&fake, &store, &who(), &id(ID)).await,
        Err(WebError::Unauthorized)
    ));
    assert!(fake.calls().is_empty());
}

#[tokio::test]
async fn a_prompt_needs_an_accepted_transfer() {
    let (_root, store) = fresh();
    assert!(matches!(
        open_local(&store, &who(), &id(ID)).await,
        Err(WebError::NotAccepted)
    ));
    store.create(&id(ID)).expect("folder");
    assert!(matches!(
        open_local(&store, &who(), &id(ID)).await,
        Err(WebError::NotAccepted)
    ));
}

#[tokio::test]
async fn a_long_dialog_quotes_only_its_recent_messages_and_never_the_closing_marker_early() {
    let (_root, store) = fresh();
    let folder = store.create(&id(ID)).expect("folder");
    let mut transcript = Vec::new();
    for index in 0..200 {
        transcript.extend_from_slice(
            format!(
                "{{\"role\":\"user\",\"content\":\"line {index} {}\",\"attachments\":[]}}\n",
                "x".repeat(400)
            )
            .as_bytes(),
        );
    }
    let directory = write_copy(&folder, "long", &transcript, &[]);
    let verified = verify(directory).await.ok().expect("verified");
    assert!(verified.partial && verified.messages == 200);
    let context = verified.context();
    assert!(context.contains("Recent messages (the complete transcript is messages.jsonl)"));
    assert!(context.contains("line 199"));
    assert!(!context.contains("\"line 0 "));
    // Every excerpt line is a whole JSON value.
    let excerpt = context
        .split("oldest first:\n")
        .nth(1)
        .and_then(|rest| rest.strip_suffix(&format!("\n{CLOSING}")))
        .expect("excerpt");
    assert!(
        excerpt
            .lines()
            .all(|line| serde_json::from_str::<serde_json::Value>(line).is_ok())
    );
    assert_eq!(
        context.matches(CLOSING).count(),
        2,
        "once in the notice, once as the end"
    );
}

#[tokio::test]
async fn a_receipt_names_its_attachments_by_manifest_number_and_exact_bytes() {
    let (_root, store) = fresh();
    let fake = Fake::new(&store, vec![offer(ID, WORKSPACE)]);
    let accepted = accept(&fake, &store, &who(), &id(ID))
        .await
        .expect("accepted");
    let (directory, files) = receipt_files(&store, &who(), &id(ID))
        .await
        .expect("receipt files");
    assert_eq!(directory, accepted.directory);
    assert_eq!(
        files,
        [ReceiptFile {
            id: "1".into(),
            name: "a.txt".into(),
            path: ATTACHMENT.0.into(),
            size: ATTACHMENT.1.len() as u64,
            sha256: sha(ATTACHMENT.1),
        }]
    );
    let mut opened = open_copy_file(&directory, ATTACHMENT.0).expect("open");
    let mut bytes = Vec::new();
    opened.read_to_end(&mut bytes).expect("read");
    assert_eq!(bytes, ATTACHMENT.1);
    // Only a manifest path of the copy opens: no parent step, no other root.
    for bad in [
        "../receipt.json",
        "attachments/1/../../manifest.json",
        "receipt.json",
        "/etc/passwd",
    ] {
        assert!(open_copy_file(&directory, bad).is_none(), "{bad}");
    }
    assert!(still_receipted(&store, &who(), &id(ID)));
    // Another account, workspace or an unknown dialog never reads this receipt.
    let mut other = who();
    other.account = "account-2".into();
    assert!(!still_receipted(&store, &other, &id(ID)));
    assert!(receipt_files(&store, &other, &id(ID)).await.is_err());
    assert!(receipt_files(&store, &who(), &id(OTHER)).await.is_err());
    // A manifest changed after the receipt is no receipt any more.
    let manifest = directory.join(MANIFEST);
    let mut text = fs::read(&manifest).expect("manifest");
    text.push(b' ');
    fs::write(&manifest, text).expect("edit");
    assert!(matches!(
        receipt_files(&store, &who(), &id(ID)).await,
        Err(WebError::Damaged)
    ));
}
