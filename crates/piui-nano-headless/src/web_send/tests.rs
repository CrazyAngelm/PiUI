//! Synthetic sessions only: a fake account port, temporary directories and
//! typed blocks. No account, no network, no Node and no production service.

use std::collections::BTreeSet;
use std::fs;
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

use piui_runtime::workspace_runtime::{BlockKind, BlockStatus};
use serde_json::json;
use sha2::{Digest as _, Sha256};

use super::*;

const WORKSPACE: &str = "ws_team";
const ACCOUNT: &str = "account-1";
const NATIVE: &str = "native-1";
const TRANSFER: &str = "11111111-2222-4333-8444-555555555555";
const DIALOG: &str = "ctr_AAECAwQFBgcICQoLDA0ODw";

fn sha(bytes: &[u8]) -> String {
    format!("{:x}", Sha256::digest(bytes))
}

fn block(id: &str, kind: BlockKind, text: &str) -> NativeBlock {
    NativeBlock {
        id: id.to_owned(),
        kind,
        label: String::new(),
        status: BlockStatus::Complete,
        text: Some(text.to_owned()),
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

fn conversation() -> Vec<NativeBlock> {
    vec![
        block("u1", BlockKind::User, "Please analyse the data."),
        block("t1", BlockKind::Thinking, "private reasoning"),
        block("a1", BlockKind::Assistant, "Done, I wrote notes.txt."),
    ]
}

fn idle(blocks: Vec<NativeBlock>) -> Idle {
    Idle {
        blocks,
        native_id: NATIVE.to_owned(),
    }
}

struct Seen {
    workspace: String,
    key: String,
    archive: Vec<u8>,
}

struct Fake {
    free: Option<u64>,
    limit: Option<u64>,
    authorized: AtomicBool,
    answers: Mutex<Vec<Result<ContextImportReceipt, ContextImportError>>>,
    seen: Mutex<Vec<Seen>>,
}

impl Fake {
    fn answering(answers: Vec<Result<ContextImportReceipt, ContextImportError>>) -> Self {
        Self {
            free: Some(u64::MAX / 4),
            limit: None,
            authorized: AtomicBool::new(true),
            answers: Mutex::new(answers),
            seen: Mutex::new(Vec::new()),
        }
    }

    fn calls(&self) -> usize {
        self.seen.lock().expect("seen").len()
    }
}

impl Port for Fake {
    async fn upload(
        &self,
        workspace: &ImportWorkspaceId,
        key: &ImportKey,
        archive: &File,
    ) -> Result<ContextImportReceipt, ContextImportError> {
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
        let mut answers = self.answers.lock().expect("answers");
        if answers.len() > 1 {
            answers.remove(0)
        } else {
            answers[0].clone()
        }
    }

    fn authorized(&self) -> bool {
        self.authorized.load(Ordering::SeqCst)
    }

    fn free_space(&self, _directory: &Path) -> Option<u64> {
        self.free
    }

    fn request_limit(&self) -> Option<u64> {
        self.limit
    }
}

fn receipt(imported: u64, replayed: bool) -> ContextImportReceipt {
    ContextImportReceipt {
        session_id: "hs_synthetic".into(),
        workspace_id: WORKSPACE.into(),
        imported,
        skipped: 0,
        replayed,
    }
}

fn scope(source: &Source, native: &str) -> Scope {
    Scope {
        account: ACCOUNT.into(),
        workspace: WORKSPACE.into(),
        source: source.scope_name(),
        native_id: native.into(),
    }
}

fn live() -> Source {
    Source::Live(CommandId::parse(TRANSFER).expect("transfer"))
}

/// A host directory, a project with a user file, and a checkpoint attachment
/// the model's session left behind.
struct Rig {
    host: tempfile::TempDir,
    project: tempfile::TempDir,
    attachments: tempfile::TempDir,
}

impl Rig {
    fn new() -> Self {
        let rig = Self {
            host: tempfile::tempdir().expect("host"),
            project: tempfile::tempdir().expect("project"),
            attachments: tempfile::tempdir().expect("attachments"),
        };
        fs::create_dir_all(rig.project.path().join("reports")).expect("reports");
        fs::write(rig.project.path().join("reports/data.csv"), "a,b\n1,2\n").expect("csv");
        fs::write(rig.project.path().join("notes.txt"), "assistant notes\n").expect("notes");
        fs::create_dir_all(rig.project.path().join(".git")).expect("git");
        fs::write(rig.project.path().join(".git/config"), "[core]").expect("config");
        fs::write(rig.project.path().join("tool.exe"), "MZ").expect("exe");
        rig
    }

    fn known(&self) -> Known {
        let held = fs::canonicalize(self.attachments.path()).expect("root");
        let report = held.join("report.pdf");
        fs::write(&report, b"%PDF-1.7 synthetic").expect("pdf");
        let report = fs::canonicalize(report).expect("canonical");
        Known::checkpoint(
            NATIVE.to_owned(),
            fs::canonicalize(self.project.path()).expect("project"),
            held,
            vec![("att-1".to_owned(), report)],
        )
    }

    fn store(&self) -> Store {
        Store::open(self.host.path()).expect("store")
    }
}

fn request(files: &[&str], attachments: &[&str]) -> Request {
    Request {
        source: live(),
        files: files.iter().map(|file| (*file).to_owned()).collect(),
        attachments: attachments.iter().map(|id| (*id).to_owned()).collect(),
    }
}

/// An independent minimal reader of the "stored" ZIP the writer produces.
fn read_entries(bytes: &[u8]) -> Vec<(String, Vec<u8>)> {
    let u16_at = |at: usize| usize::from(u16::from_le_bytes([bytes[at], bytes[at + 1]]));
    let u32_at = |at: usize| {
        u32::from_le_bytes([bytes[at], bytes[at + 1], bytes[at + 2], bytes[at + 3]]) as usize
    };
    let end = bytes.len() - 22;
    assert_eq!(u32_at(end), 0x0605_4b50);
    let count = u16_at(end + 10);
    let mut at = u32_at(end + 16);
    let mut entries = Vec::new();
    for _ in 0..count {
        assert_eq!(u32_at(at), 0x0201_4b50);
        let size = u32_at(at + 24);
        let name_length = u16_at(at + 28);
        let local = u32_at(at + 42);
        let name = String::from_utf8(bytes[at + 46..at + 46 + name_length].to_vec()).expect("name");
        let start = local + 30 + u16_at(local + 26);
        entries.push((name, bytes[start..start + size].to_vec()));
        at += 46 + name_length;
    }
    entries
}

fn rows(entries: &[(String, Vec<u8>)]) -> Vec<serde_json::Value> {
    std::str::from_utf8(&entries[0].1)
        .expect("utf-8")
        .lines()
        .map(|line| serde_json::from_str(line).expect("json"))
        .collect()
}

/// What the server's importer demands of an archive, applied to the entries.
fn assert_server_would_accept(entries: &[(String, Vec<u8>)]) {
    assert_eq!(entries[0].0, "messages.jsonl");
    assert_eq!(entries.last().expect("manifest").0, "manifest.json");
    let manifest: serde_json::Value =
        serde_json::from_slice(&entries.last().expect("manifest").1).expect("manifest json");
    assert_eq!(manifest["schema"], "nano-web-dialog-transfer-v1");
    assert_eq!(manifest["mode"], "continuation-copy");
    let listed = manifest["files"].as_array().expect("files");
    assert_eq!(listed.len(), entries.len() - 1);
    for file in listed {
        let entry = entries
            .iter()
            .find(|(name, _)| name == file["path"].as_str().expect("path"))
            .expect("listed entry");
        assert_eq!(file["size"].as_u64(), Some(entry.1.len() as u64));
        assert_eq!(file["sha256"].as_str(), Some(sha(&entry.1).as_str()));
    }
    let mut referenced = BTreeSet::new();
    for row in rows(entries) {
        let files = row["attachments"].as_array().expect("attachments");
        // The server takes files only from user rows, at most ten each, and
        // never one name twice in a row.
        assert!(files.is_empty() || row["role"] == "user", "{row}");
        assert!(files.len() <= 10, "{row}");
        let mut names = BTreeSet::new();
        for file in files {
            let path = file["archivePath"].as_str().expect("path");
            assert!(referenced.insert(path.to_owned()), "{path} used once");
            let name = path.rsplit('/').next().expect("name").to_lowercase();
            assert!(names.insert(name), "a name twice in one row: {row}");
        }
    }
    let carried: BTreeSet<String> = entries[1..entries.len() - 1]
        .iter()
        .map(|(name, _)| name.clone())
        .collect();
    assert_eq!(referenced, carried, "every file is used, none is extra");
}

// ---------------------------------------------------------------------------
// Command
// ---------------------------------------------------------------------------

#[test]
fn the_command_is_an_id_and_exact_flags() {
    let parsed = parse(&format!(
        "{TRANSFER} --file reports/data.csv --attachment att-1 --file \"my docs/a b.txt\""
    ))
    .expect("request");
    assert_eq!(parsed.source, live());
    assert_eq!(parsed.files, ["reports/data.csv", "my docs/a b.txt"]);
    assert_eq!(parsed.attachments, ["att-1"]);
    let dialog = parse(DIALOG).expect("dialog");
    assert_eq!(
        dialog.source,
        Source::Dialog(TransferId::parse(DIALOG).expect("id"))
    );
    assert!(dialog.files.is_empty() && dialog.attachments.is_empty());
    for bad in [
        "",
        "   ",
        "not-an-id",
        "ctr_short",
        &format!("{TRANSFER} --file"),
        &format!("{TRANSFER} --file --attachment a"),
        &format!("{TRANSFER} --file \"unterminated"),
        &format!("{TRANSFER} --files a.txt"),
        &format!("{TRANSFER} a.txt"),
        &format!("{TRANSFER} --file \"\""),
        &format!("{TRANSFER} --file a\u{7}b"),
        // A transfer id that is not a random v4 UUID is not a transfer.
        "00000000-0000-0000-0000-000000000000 --file a.txt",
    ] {
        assert!(parse(bad).is_none(), "{bad:?}");
    }
}

// ---------------------------------------------------------------------------
// What is sent
// ---------------------------------------------------------------------------

#[tokio::test]
async fn a_user_file_and_an_unlinked_attachment_each_go_in_an_empty_user_row() {
    let rig = Rig::new();
    let store = rig.store();
    let known = rig.known();
    let source = live();
    let fake = Fake::answering(vec![Ok(receipt(3, false))]);
    let asked = request(&["reports/data.csv"], &["att-1"]);
    let planned = plan(&fake, &store, &known, &asked, idle(conversation())).expect("plan");
    // What the person is shown is exactly what is staged.
    let summary = planned.summary(&source, WORKSPACE);
    assert_eq!(
        summary
            .files
            .iter()
            .map(|file| (file.name.as_str(), file.size, file.mime.as_str()))
            .collect::<Vec<_>>(),
        [
            ("data.csv", 8, "text/csv"),
            ("report.pdf", 18, "application/pdf")
        ]
    );
    assert_eq!(summary.messages, 2, "the user and assistant turns");
    let scope = scope(&source, NATIVE);
    let frozen = freeze(planned, &store, &scope, &source).expect("frozen");
    let delivered = deliver(&fake, &store, &scope, &frozen, &|| true)
        .await
        .expect("delivered");
    assert_eq!(delivered.imported, 3);

    let seen = fake.seen.lock().expect("seen");
    assert_eq!(seen.len(), 1);
    assert_eq!(seen[0].workspace, WORKSPACE);
    let entries = read_entries(&seen[0].archive);
    assert_eq!(
        entries
            .iter()
            .map(|(name, _)| name.as_str())
            .collect::<Vec<_>>(),
        [
            "messages.jsonl",
            "attachments/1/file-data.csv",
            "attachments/2/file-report.pdf",
            "manifest.json"
        ]
    );
    assert_eq!(entries[1].1, b"a,b\n1,2\n");
    assert_eq!(entries[2].1, b"%PDF-1.7 synthetic");
    assert_server_would_accept(&entries);
    let transcript = rows(&entries);
    assert_eq!(transcript.len(), 3, "no reasoning row, one files-only row");
    assert_eq!(transcript[0]["role"], "user");
    assert_eq!(transcript[1]["role"], "assistant");
    assert_eq!(
        transcript[1]["attachments"].as_array().map(Vec::len),
        Some(0)
    );
    assert_eq!(transcript[2]["role"], "user");
    assert_eq!(transcript[2]["content"], "");
    assert_eq!(
        transcript[2]["attachments"].as_array().map(Vec::len),
        Some(2)
    );
    // No path of this host and no local id leaks into the archive.
    let everything = String::from_utf8_lossy(&seen[0].archive).into_owned();
    assert!(!everything.contains("private reasoning"));
    assert!(!everything.contains(&rig.project.path().to_string_lossy().into_owned()));
    // The key is the shared rule over exactly these bytes.
    let workspace = ImportWorkspaceId::parse(WORKSPACE).expect("workspace");
    assert_eq!(
        seen[0].key,
        ImportKey::for_snapshot(&workspace, &sha(&seen[0].archive))
            .expect("key")
            .as_str()
    );
    // Nothing local was edited: the originals are as they were.
    assert_eq!(
        fs::read(rig.project.path().join("reports/data.csv")).expect("kept"),
        b"a,b\n1,2\n"
    );
}

#[tokio::test]
async fn a_text_only_send_needs_no_files() {
    let rig = Rig::new();
    let store = rig.store();
    let source = live();
    let fake = Fake::answering(vec![Ok(receipt(2, false))]);
    let planned = plan(
        &fake,
        &store,
        &rig.known(),
        &request(&[], &[]),
        idle(conversation()),
    )
    .expect("plan");
    let scope = scope(&source, NATIVE);
    let frozen = freeze(planned, &store, &scope, &source).expect("frozen");
    deliver(&fake, &store, &scope, &frozen, &|| true)
        .await
        .expect("sent");
    let entries = read_entries(&fake.seen.lock().expect("seen")[0].archive);
    assert_eq!(entries.len(), 2);
    assert_eq!(rows(&entries).len(), 2);
    assert_server_would_accept(&entries);
}

#[tokio::test]
async fn more_than_ten_files_and_repeated_names_are_split_over_rows() {
    let rig = Rig::new();
    for index in 0..11 {
        fs::write(
            rig.project.path().join(format!("f{index}.txt")),
            format!("file {index}"),
        )
        .expect("file");
    }
    fs::create_dir_all(rig.project.path().join("a")).expect("a");
    fs::create_dir_all(rig.project.path().join("b")).expect("b");
    fs::write(rig.project.path().join("a/Same.txt"), "one").expect("one");
    fs::write(rig.project.path().join("b/same.TXT"), "two").expect("two");
    let store = rig.store();
    let source = live();
    let names: Vec<String> = (0..11).map(|index| format!("f{index}.txt")).collect();
    let mut files: Vec<&str> = names.iter().map(String::as_str).collect();
    files.extend(["a/Same.txt", "b/same.TXT"]);
    let fake = Fake::answering(vec![Ok(receipt(5, false))]);
    let planned = plan(
        &fake,
        &store,
        &rig.known(),
        &request(&files, &[]),
        idle(conversation()),
    )
    .expect("plan");
    let scope = scope(&source, NATIVE);
    let frozen = freeze(planned, &store, &scope, &source).expect("frozen");
    deliver(&fake, &store, &scope, &frozen, &|| true)
        .await
        .expect("sent");
    let entries = read_entries(&fake.seen.lock().expect("seen")[0].archive);
    assert_server_would_accept(&entries);
    let transcript = rows(&entries);
    let sizes: Vec<usize> = transcript
        .iter()
        .map(|row| row["attachments"].as_array().map_or(0, Vec::len))
        .collect();
    // 13 files: ten in the first row, the third of a repeated pair spills.
    assert_eq!(sizes.iter().sum::<usize>(), 13);
    assert!(sizes.iter().all(|count| *count <= 10), "{sizes:?}");
    assert!(
        transcript.len() >= 4,
        "extra attachment rows exist: {sizes:?}"
    );
}

// ---------------------------------------------------------------------------
// Rejections: no server call, no frozen archive, nothing local changed
// ---------------------------------------------------------------------------

fn refused(rig: &Rig, fake: &Fake, asked: &Request, blocks: Vec<NativeBlock>) -> SendError {
    let store = rig.store();
    let outcome = plan(fake, &store, &rig.known(), asked, idle(blocks));
    assert_eq!(fake.calls(), 0, "a refusal never reaches the server");
    let frozen_folders = fs::read_dir(rig.host.path().join("web-send"))
        .expect("folder")
        .filter_map(Result::ok)
        .filter(|entry| entry.file_name() != "incoming")
        .count();
    assert_eq!(frozen_folders, 0, "nothing was frozen");
    match outcome {
        Err(error) => error,
        Ok(_) => panic!("{asked:?} must be refused"),
    }
}

#[test]
fn unsupported_files_are_refused_before_any_copy_or_server_call() {
    let rig = Rig::new();
    let fake = Fake::answering(vec![Ok(receipt(2, false))]);
    for (name, reason) in [("tool.exe", policy::Refusal::Type)] {
        match refused(
            &rig,
            &fake,
            &request(&["notes.txt", name], &[]),
            conversation(),
        ) {
            SendError::File {
                label,
                reason: text,
            } => {
                assert_eq!(label, format!("--file {name}"));
                assert_eq!(text, reason.text());
            }
            other => panic!("{other:?}"),
        }
    }
    // Nothing was staged: the spool holds no copy.
    let spool = rig.host.path().join("web-send/incoming");
    let leftovers = fs::read_dir(spool)
        .map(|entries| entries.filter_map(Result::ok).count())
        .unwrap_or(0);
    assert_eq!(leftovers, 0);
}

#[test]
fn paths_outside_the_approved_workspace_are_refused() {
    let rig = Rig::new();
    let fake = Fake::answering(vec![Ok(receipt(2, false))]);
    let outside = std::env::temp_dir().join("outside-the-project.txt");
    let absolute = outside.to_string_lossy().into_owned();
    for bad in [
        absolute.as_str(),
        "/etc/hosts",
        "C:\\Windows\\win.ini",
        "../escape.txt",
        "reports/../../escape.txt",
        ".git/config",
        "reports//data.csv",
        "missing.txt",
        "reports",
    ] {
        assert!(
            matches!(
                refused(&rig, &fake, &request(&[bad], &[]), conversation()),
                SendError::File { .. }
            ),
            "{bad:?}"
        );
    }
}

#[test]
fn an_attachment_must_be_one_the_receipt_names() {
    let rig = Rig::new();
    let fake = Fake::answering(vec![Ok(receipt(2, false))]);
    for bad in ["att-2", "", "../report.pdf", "0", "report.pdf"] {
        assert!(
            matches!(
                refused(&rig, &fake, &request(&[], &[bad]), conversation()),
                SendError::File { .. }
            ),
            "{bad:?}"
        );
    }
    // The receipt's attachment may not have been swapped for a link or moved.
    let known = rig.known();
    let path = rig.attachments.path().join("report.pdf");
    fs::remove_file(&path).expect("remove");
    let store = rig.store();
    assert!(matches!(
        plan(
            &fake,
            &store,
            &known,
            &request(&[], &["att-1"]),
            idle(conversation())
        ),
        Err(SendError::File { .. })
    ));
}

#[test]
fn the_plan_limit_the_free_space_and_an_empty_conversation_refuse_early() {
    let rig = Rig::new();
    let store = rig.store();
    let mut fake = Fake::answering(vec![Ok(receipt(2, false))]);
    fake.limit = Some(5);
    assert!(matches!(
        plan(
            &fake,
            &store,
            &rig.known(),
            &request(&["reports/data.csv"], &[]),
            idle(conversation())
        ),
        Err(SendError::TooLarge)
    ));
    fake.limit = None;
    fake.free = None;
    assert!(matches!(
        plan(
            &fake,
            &store,
            &rig.known(),
            &request(&["notes.txt"], &[]),
            idle(conversation())
        ),
        Err(SendError::Space)
    ));
    fake.free = Some(1);
    assert!(matches!(
        plan(
            &fake,
            &store,
            &rig.known(),
            &request(&["notes.txt"], &[]),
            idle(conversation())
        ),
        Err(SendError::Space)
    ));
    fake.free = Some(u64::MAX / 4);
    // Files alone are not a conversation, and a cut-short block is not sent.
    assert!(matches!(
        plan(
            &fake,
            &store,
            &rig.known(),
            &request(&["notes.txt"], &[]),
            idle(vec![])
        ),
        Err(SendError::Refused(_))
    ));
    let mut cut = conversation();
    cut[2].truncated = Some(true);
    assert!(matches!(
        plan(&fake, &store, &rig.known(), &request(&[], &[]), idle(cut)),
        Err(SendError::Refused(_))
    ));
    // Another native identity than the one the registry holds.
    let other = Idle {
        blocks: conversation(),
        native_id: "native-2".into(),
    };
    assert!(matches!(
        plan(&fake, &store, &rig.known(), &request(&[], &[]), other),
        Err(SendError::Source(_))
    ));
    assert_eq!(fake.calls(), 0);
}

#[test]
fn a_refused_consent_leaves_nothing_behind() {
    // The consent comes between the plan and the freeze: a plan that is
    // dropped (the person typed anything but the exact line) writes no frozen
    // archive and removes its staged copies.
    let rig = Rig::new();
    let store = rig.store();
    let fake = Fake::answering(vec![Ok(receipt(2, false))]);
    let planned = plan(
        &fake,
        &store,
        &rig.known(),
        &request(&["notes.txt"], &[]),
        idle(conversation()),
    )
    .expect("plan");
    drop(planned);
    let source = live();
    assert!(store.find(&scope(&source, NATIVE)).expect("find").is_none());
    let spool = rig.host.path().join("web-send/incoming");
    assert_eq!(fs::read_dir(spool).expect("spool").count(), 0);
    assert_eq!(fake.calls(), 0);
}

#[test]
fn the_consent_names_the_destination_and_every_exact_size() {
    let summary = Summary {
        source: "transfer 11111111-2222-4333-8444-555555555555".into(),
        native_id: NATIVE.into(),
        workspace: WORKSPACE.into(),
        messages: 4,
        files: vec![
            FileFact {
                name: "data.csv".into(),
                size: 8,
                mime: "text/csv".into(),
            },
            FileFact {
                name: "bad\u{7}name.txt".into(),
                size: 1_234_567,
                mime: "text/plain".into(),
            },
        ],
        frozen: false,
    };
    let prompt = summary.prompt("owner@example.com", TRANSFER);
    assert!(prompt.contains("workspace ws_team"));
    assert!(prompt.contains("owner@example.com"));
    assert!(prompt.contains("NEW Web dialog"));
    assert!(prompt.contains("data.csv  8 bytes"));
    assert!(
        prompt.contains("badname.txt  1234567 bytes"),
        "no control characters"
    );
    assert!(prompt.contains("Total: 1234575 bytes."));
    assert!(prompt.contains("4 messages"));
    assert!(!prompt.contains("FROZEN"));
    assert_eq!(
        summary.answer(TRANSFER),
        format!("send {TRANSFER} to ws_team")
    );
    assert!(prompt.ends_with(&format!(
        "Type send {TRANSFER} to ws_team to send it, anything else to refuse and send nothing:"
    )));
    let again = Summary {
        frozen: true,
        ..summary
    };
    assert!(
        again
            .prompt("owner@example.com", TRANSFER)
            .contains("FROZEN")
    );
    let none = Summary {
        files: Vec::new(),
        ..again
    };
    assert!(
        none.prompt("owner@example.com", TRANSFER)
            .contains("Files: none.")
    );
}

// ---------------------------------------------------------------------------
// The frozen archive and the retry
// ---------------------------------------------------------------------------

#[tokio::test]
async fn a_lost_answer_keeps_the_exact_archive_and_a_retry_sends_the_same_bytes() {
    let rig = Rig::new();
    let store = rig.store();
    let source = live();
    let fake = Fake::answering(vec![
        Err(ContextImportError::Account(NanoError::Offline)),
        Ok(receipt(3, true)),
    ]);
    let asked = request(&["reports/data.csv"], &["att-1"]);
    let planned = plan(&fake, &store, &rig.known(), &asked, idle(conversation())).expect("plan");
    let scope = scope(&source, NATIVE);
    let frozen = freeze(planned, &store, &scope, &source).expect("frozen");
    let first = deliver(&fake, &store, &scope, &frozen, &|| true).await;
    match first {
        Err(SendError::Upload { kept: true, .. }) => {}
        other => panic!("{other:?}"),
    }
    drop(frozen);

    // The session moves on and a file changes: a retry still sends the old bytes.
    fs::write(rig.project.path().join("reports/data.csv"), "changed\n").expect("change");
    let again = store
        .find(&scope)
        .expect("find")
        .expect("the frozen archive is still there");
    assert_eq!(again.state.asked, asked.asked());
    assert_eq!(
        Summary::of_frozen(&again, &source).files[0].size,
        8,
        "the consent describes the frozen bytes, not the file now"
    );
    let delivered = deliver(&fake, &store, &scope, &again, &|| true)
        .await
        .expect("retry");
    assert!(delivered.replayed);
    let seen = fake.seen.lock().expect("seen");
    assert_eq!(seen.len(), 2);
    assert_eq!(seen[0].key, seen[1].key, "the retry repeats the key");
    assert_eq!(seen[0].archive, seen[1].archive, "and the exact bytes");
    assert_eq!(sha(&seen[0].archive), again.state.archive_sha256);
    // A finished upload removes it: nothing stays to be sent again.
    assert!(store.find(&scope).expect("find").is_none());
}

#[tokio::test]
async fn only_a_final_refusal_drops_the_frozen_archive() {
    for (error, kept) in [
        (ContextImportError::Account(NanoError::Offline), true),
        (ContextImportError::Account(NanoError::RateLimited), true),
        (ContextImportError::ImportInProgress, true),
        (ContextImportError::Protocol, true),
        (ContextImportError::Storage, true),
        (
            ContextImportError::Account(NanoError::CreditsExhausted),
            true,
        ),
        (ContextImportError::AttachmentsNotSupported, false),
        (ContextImportError::InvalidArchive, false),
        (ContextImportError::IdempotencyConflict, false),
        (ContextImportError::TooLarge, false),
    ] {
        let rig = Rig::new();
        let store = rig.store();
        let source = live();
        let fake = Fake::answering(vec![Err(error)]);
        let planned = plan(
            &fake,
            &store,
            &rig.known(),
            &request(&[], &[]),
            idle(conversation()),
        )
        .expect("plan");
        let scope = scope(&source, NATIVE);
        let frozen = freeze(planned, &store, &scope, &source).expect("frozen");
        let outcome = deliver(&fake, &store, &scope, &frozen, &|| true).await;
        match outcome {
            Err(SendError::Upload { kept: reported, .. }) => {
                assert_eq!(reported, kept, "{error:?}")
            }
            other => panic!("{error:?}: {other:?}"),
        }
        assert_eq!(
            store.find(&scope).expect("find").is_some(),
            kept,
            "{error:?}"
        );
    }
}

#[tokio::test]
async fn ownership_and_generation_are_checked_immediately_before_the_upload() {
    let rig = Rig::new();
    let store = rig.store();
    let source = live();
    let fake = Fake::answering(vec![Ok(receipt(2, false))]);
    let planned = plan(
        &fake,
        &store,
        &rig.known(),
        &request(&[], &[]),
        idle(conversation()),
    )
    .expect("plan");
    let scope = scope(&source, NATIVE);
    let frozen = freeze(planned, &store, &scope, &source).expect("frozen");
    // The local ownership moved away while the person read the consent.
    let lost = deliver(&fake, &store, &scope, &frozen, &|| false).await;
    assert!(matches!(lost, Err(SendError::Unauthorized)));
    // So did the signed-in generation.
    fake.authorized.store(false, Ordering::SeqCst);
    let signed_out = deliver(&fake, &store, &scope, &frozen, &|| true).await;
    assert!(matches!(signed_out, Err(SendError::Unauthorized)));
    assert_eq!(fake.calls(), 0, "no request was made");
    assert!(
        store.find(&scope).expect("find").is_some(),
        "the frozen archive waits for a retry"
    );
    // The check runs on every attempt, not once.
    let checks = AtomicUsize::new(0);
    fake.authorized.store(true, Ordering::SeqCst);
    deliver(&fake, &store, &scope, &frozen, &|| {
        checks.fetch_add(1, Ordering::SeqCst);
        true
    })
    .await
    .expect("sent");
    assert_eq!(checks.load(Ordering::SeqCst), 1);
}

#[test]
fn a_frozen_archive_serves_only_its_own_account_workspace_source_and_session() {
    let rig = Rig::new();
    let store = rig.store();
    let source = live();
    let fake = Fake::answering(vec![Ok(receipt(2, false))]);
    let planned = plan(
        &fake,
        &store,
        &rig.known(),
        &request(&[], &[]),
        idle(conversation()),
    )
    .expect("plan");
    let own = scope(&source, NATIVE);
    freeze(planned, &store, &own, &source).expect("frozen");
    assert!(store.find(&own).expect("own").is_some());
    let mut other_account = own.clone();
    other_account.account = "account-2".into();
    let mut other_workspace = own.clone();
    other_workspace.workspace = "ws_other".into();
    let mut other_source = own.clone();
    other_source.source = Source::Dialog(TransferId::parse(DIALOG).expect("id")).scope_name();
    let mut other_session = own.clone();
    other_session.native_id = "native-2".into();
    for foreign in [other_account, other_workspace, other_source, other_session] {
        assert!(
            store.find(&foreign).expect("foreign").is_none(),
            "{foreign:?}"
        );
    }
}

#[test]
fn a_damaged_or_foreign_frozen_archive_is_refused_and_left_untouched() {
    let rig = Rig::new();
    let store = rig.store();
    let source = live();
    let fake = Fake::answering(vec![Ok(receipt(2, false))]);
    let planned = plan(
        &fake,
        &store,
        &rig.known(),
        &request(&[], &[]),
        idle(conversation()),
    )
    .expect("plan");
    let scope = scope(&source, NATIVE);
    let frozen = freeze(planned, &store, &scope, &source).expect("frozen");
    let folder = store.folder(&scope);
    drop(frozen);
    let archive = folder.join("archive.zip");
    let state = folder.join("state.json");

    // A flipped byte: the size matches, the SHA-256 does not.
    let original = fs::read(&archive).expect("archive");
    let mut flipped = original.clone();
    flipped[40] ^= 1;
    fs::write(&archive, &flipped).expect("flip");
    assert!(matches!(store.find(&scope), Err(SendError::Frozen(_))));
    assert_eq!(fs::read(&archive).expect("untouched"), flipped);
    // A new freeze is not allowed over it either: never replaced silently.
    assert!(matches!(store.begin(&scope), Err(SendError::Frozen(_))));
    assert!(archive.is_file() && state.is_file());

    // A truncated archive.
    fs::write(&archive, &original[..original.len() - 1]).expect("truncate");
    assert!(matches!(store.find(&scope), Err(SendError::Frozen(_))));
    fs::write(&archive, &original).expect("restore");
    assert!(store.find(&scope).expect("find").is_some());

    // A state of another native session copied into this scope's folder.
    let mut foreign: serde_json::Value =
        serde_json::from_slice(&fs::read(&state).expect("state")).expect("json");
    foreign["nativeId"] = json!("native-2");
    fs::write(&state, serde_json::to_vec(&foreign).expect("bytes")).expect("foreign");
    assert!(matches!(store.find(&scope), Err(SendError::Frozen(_))));
}

#[test]
fn an_archive_without_its_commit_marker_is_a_leftover_not_a_frozen_archive() {
    let rig = Rig::new();
    let store = rig.store();
    let source = live();
    let scope = scope(&source, NATIVE);
    let leftover = store.begin(&scope).expect("begin");
    // A crash before the commit: the build file was never made the archive.
    let folder = leftover.path().parent().expect("folder").to_owned();
    fs::write(folder.join("archive.zip"), b"PK partial").expect("archive");
    assert!(store.find(&scope).expect("find").is_none());
    let fresh = store.begin(&scope).expect("begin again");
    assert!(
        !folder.join("archive.zip").exists(),
        "the leftover was replaced"
    );
    drop(fresh);
}

// ---------------------------------------------------------------------------
// The typed idle snapshot
// ---------------------------------------------------------------------------

fn snapshot(status: &str, id: &str) -> NativeSnapshot {
    let support = json!({"supported": true, "enforcement": "native"});
    serde_json::from_value(json!({
        "nativeId": id, "nativePath": null, "materialized": true, "title": "T",
        "status": status,
        "blocks": [{"id": "u1", "kind": "user", "label": "x", "status": "complete", "text": "hi"}],
        "approvals": [], "models": [],
        "capabilities": {
            "prompt": support, "resume": support, "models": support,
            "approvals": support, "instructions": support, "toolPolicy": support,
            "nativeSubagents": {"supported": false, "enforcement": "unsupported"},
        },
    }))
    .expect("synthetic snapshot")
}

#[test]
fn only_an_idle_session_at_its_own_identity_gives_a_snapshot() {
    let ok = idle_from(snapshot("idle", NATIVE), NATIVE, true).expect("idle");
    assert_eq!(ok.native_id, NATIVE);
    assert_eq!(ok.blocks.len(), 1);
    for busy in ["running", "failed", "closed"] {
        assert!(
            idle_from(snapshot(busy, NATIVE), NATIVE, true).is_err(),
            "{busy}"
        );
    }
    assert!(idle_from(snapshot("idle", "native-2"), NATIVE, true).is_err());
    assert!(idle_from(snapshot("idle", NATIVE), NATIVE, false).is_err());
}
