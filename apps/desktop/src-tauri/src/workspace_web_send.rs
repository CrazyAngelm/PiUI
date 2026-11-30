//! Host-side read for "Continue in Nano Web" (`nano/web_send.rs`).
//!
//! It lives under the workspace module because only that module may touch the
//! session registry, the verified native history read and the chat-file
//! registry. It adds no history format and no second extraction of native
//! state:
//!
//! - the transcript is the existing process-free, persisted history read of a
//!   locally verified session id ([`super::persisted_history_blocks`]); it
//!   never reopens a closed chat, starts a runtime or stops one;
//! - an attachment is only ever an id the person approved. The canonical
//!   registry ([`chat_files`]) re-resolves each id for this session, holds the
//!   inspected handle and copies the exact bytes into the caller's private
//!   staging directory, refusing a file that changed while it was copied. An
//!   id that is unknown, repeated or no longer available fails the whole read:
//!   nothing is skipped silently.
//!
//! Nothing here touches the network, Git, a native process or the session's
//! own files.

use super::{
    WorkspaceError, chat_files, persisted_history_blocks, validate_session_id,
    verified_project_directory,
};
use crate::state::HostState;
use piui_runtime::workspace_runtime::NativeBlock;
use serde::Deserialize;
use std::fs;
use std::io::Read as _;
use std::path::{Path, PathBuf};

/// Bytes read to identify a staged file; the same head the chat-file registry
/// inspects.
const HEAD_BYTES: u64 = 4_096;

/// One approved attachment, copied byte for byte into the staging directory.
pub(crate) struct WebSendFile {
    /// The display name of the file, never a path.
    pub(crate) name: String,
    /// What the first bytes prove, as a media type.
    pub(crate) mime: &'static str,
    /// The history blocks the file belongs to.
    pub(crate) block_ids: Vec<String>,
    /// The staged copy, inside the caller's staging directory.
    pub(crate) path: PathBuf,
    pub(crate) size: u64,
}

pub(crate) struct WebSendSource {
    pub(crate) blocks: Vec<NativeBlock>,
    /// In the order of the approved ids.
    pub(crate) files: Vec<WebSendFile>,
}

#[derive(Deserialize)]
struct CatalogRow {
    id: String,
    name: String,
    blocks: Vec<(String, serde::de::IgnoredAny)>,
}

/// Reads the persisted history of `session_id` and stages exactly the
/// `approved` attachments into `staging`.
///
/// # Errors
/// `NOT_FOUND` for an unknown session, project or attachment id,
/// `INVALID_ARGUMENT` for a malformed or repeated id, and the registry's own
/// refusal for a file that is unavailable or changed. Safe mode is refused.
pub(crate) async fn read_source(
    host: &HostState,
    session_id: &str,
    approved: &[String],
    staging: &Path,
) -> Result<WebSendSource, WorkspaceError> {
    if host.safe_mode {
        return Err(WorkspaceError::safe_mode());
    }
    validate_session_id(session_id)?;
    let blocks = persisted_history_blocks(host, session_id).await?;
    let files = if approved.is_empty() {
        Vec::new()
    } else {
        stage_files(host, session_id, approved, staging)?
    };
    Ok(WebSendSource { blocks, files })
}

fn stage_files(
    host: &HostState,
    session_id: &str,
    approved: &[String],
    staging: &Path,
) -> Result<Vec<WebSendFile>, WorkspaceError> {
    let record = host.workspace.record(session_id)?;
    // Files leave the computer only from a project the person trusted.
    let directory = verified_project_directory(host, &record.workspace_id, true)?;
    let cwd = host.workspace.launch_cwd(session_id, &directory)?;
    let roots = host.workspace.transferred_file_roots(&record)?;
    let held = host
        .workspace
        .inner
        .chat_files
        .transfer_files(session_id, &cwd, &roots, approved)?;
    let staged = chat_files::copy_transfer_files(held, staging)?;

    let catalog = staged
        .iter()
        .find(|item| item.id == chat_files::TRANSFERRED_FILES_CATALOG)
        .ok_or_else(WorkspaceError::io)?;
    let rows: Vec<CatalogRow> =
        serde_json::from_slice(&fs::read(&catalog.source).map_err(|_| WorkspaceError::io())?)
            .map_err(|_| WorkspaceError::io())?;

    let mut files = Vec::with_capacity(approved.len());
    for id in approved {
        let item = staged
            .iter()
            .find(|item| &item.id == id)
            .ok_or_else(WorkspaceError::invalid)?;
        let row = rows
            .iter()
            .find(|row| &row.id == id)
            .ok_or_else(WorkspaceError::io)?;
        let mut head = Vec::new();
        let opened = fs::File::open(&item.source).map_err(|_| WorkspaceError::io())?;
        let size = opened.metadata().map_err(|_| WorkspaceError::io())?.len();
        opened
            .take(HEAD_BYTES)
            .read_to_end(&mut head)
            .map_err(|_| WorkspaceError::io())?;
        let extension = row
            .name
            .trim_end_matches(['.', ' '])
            .rsplit_once('.')
            .filter(|(stem, extension)| !stem.is_empty() && !extension.is_empty())
            .map(|(_, extension)| extension.to_ascii_lowercase());
        files.push(WebSendFile {
            name: row.name.clone(),
            mime: chat_files::sniff_media(&head, extension.as_deref()).mime,
            block_ids: row.blocks.iter().map(|(block, _)| block.clone()).collect(),
            path: item.source.clone(),
            size,
        });
    }
    Ok(files)
}

#[cfg(test)]
mod tests {
    use super::super::{HarnessKind, PermissionMode, PersistedSession, now_string};
    use super::*;
    use chat_files::{ChatFileOrigin, ChatFilesCommand, ChatFilesResult};
    use piui_index::TrustState;
    use piui_platform::ProjectDirectory;
    use std::sync::Arc;
    use uuid::Uuid;

    const TEXT: &str = "Keep my native history.";

    struct Fixture {
        scratch: tempfile::TempDir,
        host: HostState,
        session_id: String,
        project: PathBuf,
        workspace_id: String,
    }

    impl Fixture {
        fn staging(&self) -> PathBuf {
            let staging = self.scratch.path().join("staging");
            fs::create_dir_all(&staging).unwrap();
            staging
        }

        fn staged(&self) -> usize {
            fs::read_dir(self.staging()).unwrap().count()
        }

        /// Registers `path` for the session as a file of one history block.
        fn register(&self, block: &str, path: &Path, origin: ChatFileOrigin) -> bool {
            let registry = &self.host.workspace.inner.chat_files;
            let scope = registry.scope(&self.session_id, Some(&self.project), &[]);
            registry.register_path(
                &self.session_id,
                block,
                path,
                origin,
                Some(&self.project),
                &scope,
            )
        }

        async fn listed(&self) -> Vec<chat_files::ChatFile> {
            let result = chat_files::run_chat_files(
                &self.host,
                ChatFilesCommand::List {
                    session_id: self.session_id.clone(),
                },
                chat_files::native_save_dialog(),
                Arc::new(chat_files::NativeActions),
            )
            .await
            .unwrap();
            let ChatFilesResult::Files { files, .. } = result else {
                panic!("expected the file list")
            };
            files
        }
    }

    /// A Nano chat with a synthetic one-message native history, in a project
    /// that is trusted or only restricted.
    fn fixture(trusted: bool, safe_mode: bool) -> Fixture {
        let scratch = tempfile::tempdir().unwrap();
        let host = HostState::open(scratch.path(), safe_mode).unwrap();
        let project = scratch.path().join("project");
        fs::create_dir(&project).unwrap();
        let directory = ProjectDirectory::resolve(&project).unwrap();
        let trust = if trusted {
            TrustState::Trusted
        } else {
            TrustState::Restricted
        };
        let workspace_id = host
            .index
            .lock()
            .unwrap()
            .register_project_directory(&directory, None, trust)
            .unwrap()
            .id;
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
            "message":{"role":"user","content":[{"type":"text","text":TEXT}],"timestamp":1767225600000_u64}
        });
        fs::write(&path, format!("{header}\n{message}\n")).unwrap();
        host.workspace
            .insert_record(PersistedSession {
                composer: Default::default(),
                usage: Vec::new(),
                id: session_id.clone(),
                workspace_id: workspace_id.clone(),
                harness: HarnessKind::Nano,
                title: "Chat".to_owned(),
                updated_at: now_string(),
                model: None,
                nano_connector: false,
                thinking_level: None,
                permission_mode: PermissionMode::Native,
                profile_id: None,
                run_id: None,
                member_id: None,
                native_id: Some(native_id.to_owned()),
                native_path: Some(path.to_string_lossy().into_owned()),
                revision: 0,
                materialized: Some(true),
            })
            .unwrap();
        Fixture {
            scratch,
            host,
            session_id,
            project,
            workspace_id,
        }
    }

    fn binary(length: usize) -> Vec<u8> {
        (0..length)
            .map(|index| (index as u8).wrapping_mul(31).wrapping_add(7))
            .collect()
    }

    #[tokio::test]
    async fn the_history_and_exactly_the_approved_file_are_read_without_changing_anything() {
        let f = fixture(true, false);
        let original = f.project.join("data.bin");
        let bytes = binary(70_000);
        fs::write(&original, &bytes).unwrap();
        fs::write(f.project.join("other.txt"), b"not approved").unwrap();
        assert!(f.register("block-1", &original, ChatFileOrigin::Written));
        assert!(f.register(
            "block-2",
            &f.project.join("other.txt"),
            ChatFileOrigin::Written
        ));
        let listed = f.listed().await;
        let id = listed
            .iter()
            .find(|file| file.name == "data.bin")
            .expect("registered file")
            .id
            .clone();

        let staging = f.staging();
        let source = read_source(&f.host, &f.session_id, std::slice::from_ref(&id), &staging)
            .await
            .unwrap();
        assert!(
            source
                .blocks
                .iter()
                .any(|block| block.text.as_deref() == Some(TEXT)),
            "the persisted transcript"
        );
        assert_eq!(source.files.len(), 1, "only the approved file");
        let file = &source.files[0];
        assert_eq!(file.name, "data.bin");
        assert_eq!(file.block_ids, ["block-1"]);
        assert_eq!(file.size, bytes.len() as u64);
        assert!(file.path.starts_with(&staging), "a copy in the spool");
        assert_ne!(file.path, original);
        assert_eq!(fs::read(&file.path).unwrap(), bytes, "byte for byte");
        // The original and the unapproved file are exactly as they were.
        assert_eq!(fs::read(&original).unwrap(), bytes);
        assert_eq!(
            fs::read(f.project.join("other.txt")).unwrap(),
            b"not approved"
        );

        // Without approval no file is read, and no copy is made.
        let empty = f.scratch.path().join("empty");
        fs::create_dir(&empty).unwrap();
        let history = read_source(&f.host, &f.session_id, &[], &empty)
            .await
            .unwrap();
        assert!(history.files.is_empty());
        assert_eq!(fs::read_dir(&empty).unwrap().count(), 0);
    }

    #[tokio::test]
    async fn an_unknown_repeated_malformed_or_out_of_scope_id_fails_without_a_copy() {
        let f = fixture(true, false);
        let original = f.project.join("data.bin");
        fs::write(&original, binary(100)).unwrap();
        assert!(f.register("block-1", &original, ChatFileOrigin::Written));
        // The session's own folders are the only place a file the agent merely
        // read may come from: this one never receives an id.
        let outside = f.scratch.path().join("outside.txt");
        fs::write(&outside, b"secret").unwrap();
        assert!(!f.register("block-9", &outside, ChatFileOrigin::Read));
        let listed = f.listed().await;
        assert_eq!(listed.len(), 1);
        assert!(listed.iter().all(|file| file.name != "outside.txt"));
        let id = listed[0].id.clone();

        let staging = f.staging();
        let unknown = Uuid::new_v4().to_string();
        for ids in [
            vec!["not-a-uuid".to_owned()],
            vec![String::new()],
            vec!["../outside.txt".to_owned()],
            vec![unknown.clone()],
            vec![id.clone(), unknown],
            vec![id.clone(), id.clone()],
        ] {
            let refused = read_source(&f.host, &f.session_id, &ids, &staging).await;
            assert!(refused.is_err(), "{ids:?}");
            assert_eq!(f.staged(), 0, "{ids:?}: nothing was copied");
        }
        assert_eq!(
            read_source(&f.host, &f.session_id, &[id.clone(), id], &staging)
                .await
                .err()
                .map(|error| error.code),
            Some("INVALID_ARGUMENT"),
            "a repeated id is invalid"
        );
        assert_eq!(
            fs::read(&original).unwrap(),
            binary(100),
            "the original is untouched"
        );
        assert_eq!(fs::read(&outside).unwrap(), b"secret");
    }

    #[tokio::test]
    async fn a_missing_chat_a_malformed_id_and_safe_mode_are_refused_before_any_read() {
        let f = fixture(true, false);
        let staging = f.staging();
        let missing = Uuid::new_v4().to_string();
        assert_eq!(
            read_source(&f.host, &missing, &[], &staging)
                .await
                .err()
                .map(|error| error.code),
            Some("NOT_FOUND")
        );
        for malformed in ["", "not-a-uuid", "../x", "7f9d6b3e"] {
            assert_eq!(
                read_source(&f.host, malformed, &[], &staging)
                    .await
                    .err()
                    .map(|error| error.code),
                Some("INVALID_ARGUMENT"),
                "{malformed:?}"
            );
        }
        let safe = fixture(true, true);
        assert_eq!(
            read_source(&safe.host, &safe.session_id, &[], &safe.staging())
                .await
                .err()
                .map(|error| error.code),
            Some("SAFE_MODE")
        );
    }

    #[tokio::test]
    async fn files_leave_only_a_trusted_project_while_its_history_stays_readable() {
        let f = fixture(false, false);
        let staging = f.staging();
        let history = read_source(&f.host, &f.session_id, &[], &staging)
            .await
            .unwrap();
        assert!(
            history
                .blocks
                .iter()
                .any(|block| block.text.as_deref() == Some(TEXT))
        );
        let expected = verified_project_directory(&f.host, &f.workspace_id, true)
            .err()
            .expect("a restricted project is not trusted")
            .code;
        let refused = read_source(
            &f.host,
            &f.session_id,
            &[Uuid::new_v4().to_string()],
            &staging,
        )
        .await
        .err()
        .expect("files from an untrusted project are refused");
        assert_eq!(refused.code, expected);
        assert_eq!(f.staged(), 0);
    }
}
