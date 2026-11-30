//! Runs the shipped Nano Harness `import-web-dialog` command for a trusted
//! host caller. The command is the only code that reads the archive: it
//! checks the ZIP structure, the manifest, every size and SHA-256, and writes
//! a fresh private `nano-web-dialog-*` directory under the output parent.
//!
//! The caller supplies the archive path from a native file chooser and a
//! private, host-owned output directory. Nothing here takes a command, an
//! argument or an executable from the archive or the WebView. The command
//! starts no model request and makes no network call.

use std::fs;
use std::path::{Path, PathBuf};

use serde::Deserialize;
use thiserror::Error;

use crate::git::runner::run_contained;
use crate::git::{GitAccess, GitRequest, STATUS_OUTPUT_LIMIT, WORKTREE_ADD_TIMEOUT, plain_path};

/// The directory name prefix `importWebDialog` gives to its `mkdtemp` result.
const DIRECTORY_PREFIX: &str = "nano-web-dialog-";
/// The source dialog id bound of the Hermes session sharing contract, as
/// `sessionIdLength` in the importer (UTF-16 code units).
const SOURCE_SESSION_ID_UNITS: usize = 200;

#[derive(Debug, Error, PartialEq, Eq)]
pub enum WebDialogImportError {
    /// The bundled Nano Harness is missing, could not start or answered with
    /// something other than its receipt.
    #[error("the bundled Nano Harness could not import this archive")]
    Unavailable,
    /// The importer refused the archive or the paths were not usable.
    #[error("the Nano Web archive was refused")]
    Refused,
}

/// A verified copy of one exported Web dialog.
#[derive(Debug, PartialEq, Eq)]
pub struct ImportedWebDialog {
    /// A new private directory that is a direct child of the output parent.
    pub directory: PathBuf,
    pub source_session_id: String,
    pub messages: u64,
    pub attachments: u64,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Receipt {
    directory: PathBuf,
    source_session_id: String,
    messages: u64,
    attachments: u64,
}

/// Imports with the Nano Harness that ships inside the Windows release.
///
/// # Errors
///
/// [`WebDialogImportError::Unavailable`] where no bundled runtime exists.
pub async fn import_bundled_web_dialog(
    cache: &Path,
    archive: &Path,
    output_parent: &Path,
) -> Result<ImportedWebDialog, WebDialogImportError> {
    #[cfg(bundled_nano_runtime)]
    {
        let cache = cache.to_owned();
        let bundle = tokio::task::spawn_blocking(move || crate::bundled_nano::prepare(&cache))
            .await
            .map_err(|_| WebDialogImportError::Unavailable)?
            .map_err(|_| WebDialogImportError::Unavailable)?;
        import_installed_web_dialog(
            &bundle.join(crate::bundled_nano::NODE),
            &bundle.join(crate::bundled_nano::NANO_CLI),
            archive,
            output_parent,
        )
        .await
    }
    #[cfg(not(bundled_nano_runtime))]
    {
        let _ = (cache, archive, output_parent);
        Err(WebDialogImportError::Unavailable)
    }
}

/// Imports with an explicitly selected installation. The host supplies the
/// trusted Node and the package-owned Nano entry.
///
/// # Errors
///
/// See [`WebDialogImportError`].
pub async fn import_installed_web_dialog(
    node: &Path,
    cli: &Path,
    archive: &Path,
    output_parent: &Path,
) -> Result<ImportedWebDialog, WebDialogImportError> {
    let (node, cli) = crate::work_checkpoint::installed_nano_paths(node, cli)
        .map_err(|_| WebDialogImportError::Unavailable)?;
    // The person chose the archive in a native dialog; following a shortcut to
    // it is theirs to decide. The importer reads the bytes either way.
    let archive = fs::canonicalize(archive).map_err(|_| WebDialogImportError::Refused)?;
    if !fs::metadata(&archive).is_ok_and(|metadata| metadata.is_file()) {
        return Err(WebDialogImportError::Refused);
    }
    let parent = private_parent(output_parent)?;
    let environment =
        crate::script_runner::script_environment(&crate::search_path::host_environment());
    let output = run_contained(
        &plain_path(&node),
        GitRequest {
            cwd: &plain_path(&parent),
            args: vec![
                plain_path(&cli).into_os_string(),
                "import-web-dialog".into(),
                plain_path(&archive).into_os_string(),
                "--output".into(),
                plain_path(&parent).into_os_string(),
            ],
            stdin: &[],
            stdout_limit: STATUS_OUTPUT_LIMIT,
            timeout: WORKTREE_ADD_TIMEOUT,
            access: GitAccess::Read,
        },
        &environment,
    )
    .await
    .map_err(|_| WebDialogImportError::Unavailable)?;
    if !output.success() {
        return Err(WebDialogImportError::Refused);
    }
    parse_receipt(&parent, &output.stdout)
}

/// The host-owned output directory: an existing directory that is not a link.
fn private_parent(path: &Path) -> Result<PathBuf, WebDialogImportError> {
    let metadata = fs::symlink_metadata(path).map_err(|_| WebDialogImportError::Refused)?;
    if !metadata.is_dir() || is_link(&metadata) {
        return Err(WebDialogImportError::Refused);
    }
    fs::canonicalize(path).map_err(|_| WebDialogImportError::Refused)
}

#[cfg(windows)]
fn is_link(metadata: &fs::Metadata) -> bool {
    use std::os::windows::fs::MetadataExt as _;
    const FILE_ATTRIBUTE_REPARSE_POINT: u32 = 0x0400;
    metadata.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0
}

#[cfg(not(windows))]
fn is_link(metadata: &fs::Metadata) -> bool {
    metadata.file_type().is_symlink()
}

/// Accepts the importer's receipt only for a new direct child of `parent`.
fn parse_receipt(parent: &Path, stdout: &[u8]) -> Result<ImportedWebDialog, WebDialogImportError> {
    let receipt: Receipt =
        serde_json::from_slice(stdout).map_err(|_| WebDialogImportError::Unavailable)?;
    let units = receipt.source_session_id.encode_utf16().count();
    if receipt.source_session_id.trim().is_empty()
        || units > SOURCE_SESSION_ID_UNITS
        || receipt.messages == 0
        || !receipt.directory.is_absolute()
    {
        return Err(WebDialogImportError::Unavailable);
    }
    let metadata =
        fs::symlink_metadata(&receipt.directory).map_err(|_| WebDialogImportError::Unavailable)?;
    if !metadata.is_dir() || is_link(&metadata) {
        return Err(WebDialogImportError::Unavailable);
    }
    let directory =
        fs::canonicalize(&receipt.directory).map_err(|_| WebDialogImportError::Unavailable)?;
    let named = directory
        .file_name()
        .and_then(|name| name.to_str())
        .is_some_and(|name| name.starts_with(DIRECTORY_PREFIX));
    if directory.parent() != Some(parent) || !named {
        return Err(WebDialogImportError::Unavailable);
    }
    Ok(ImportedWebDialog {
        directory: plain_path(&directory),
        source_session_id: receipt.source_session_id,
        messages: receipt.messages,
        attachments: receipt.attachments,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn receipt(directory: &Path, id: &str, messages: u64) -> Vec<u8> {
        serde_json::to_vec(&serde_json::json!({
            "directory": directory,
            "sourceSessionId": id,
            "messages": messages,
            "attachments": 2,
        }))
        .expect("receipt")
    }

    fn parent_and_child() -> (tempfile::TempDir, PathBuf, PathBuf) {
        let root = tempfile::tempdir().expect("temporary directory");
        let parent = private_parent(root.path()).expect("parent");
        let child = parent.join(format!("{DIRECTORY_PREFIX}abc123"));
        fs::create_dir(&child).expect("child");
        (root, parent, child)
    }

    #[test]
    fn a_new_direct_child_is_accepted_with_the_importers_counts() {
        let (_root, parent, child) = parent_and_child();
        let imported =
            parse_receipt(&parent, &receipt(&child, "session-1", 3)).expect("accepted receipt");
        assert_eq!(imported.source_session_id, "session-1");
        assert_eq!((imported.messages, imported.attachments), (3, 2));
        assert_eq!(imported.directory.file_name(), child.file_name());
    }

    #[test]
    fn a_receipt_outside_the_output_directory_or_with_another_name_is_refused() {
        let (root, parent, child) = parent_and_child();
        let other = tempfile::tempdir().expect("other directory");
        let elsewhere = other.path().join(format!("{DIRECTORY_PREFIX}x"));
        fs::create_dir(&elsewhere).expect("elsewhere");
        let plain = parent.join("not-an-import");
        fs::create_dir(&plain).expect("plain");
        let nested = child.join(format!("{DIRECTORY_PREFIX}nested"));
        fs::create_dir(&nested).expect("nested");
        for directory in [
            &elsewhere,
            &plain,
            &nested,
            &parent,
            &root.path().join("none"),
        ] {
            assert_eq!(
                parse_receipt(&parent, &receipt(directory, "session-1", 1)),
                Err(WebDialogImportError::Unavailable),
                "{directory:?}"
            );
        }
    }

    #[test]
    fn a_malformed_receipt_is_never_trusted() {
        let (_root, parent, child) = parent_and_child();
        let long = "x".repeat(SOURCE_SESSION_ID_UNITS + 1);
        for bad in [
            receipt(&child, "", 1),
            receipt(&child, "   ", 1),
            receipt(&child, &long, 1),
            receipt(&child, "session-1", 0),
            b"not json".to_vec(),
            serde_json::to_vec(&serde_json::json!({
                "directory": child,
                "sourceSessionId": "session-1",
                "messages": 1,
                "attachments": 0,
                "extra": true,
            }))
            .expect("receipt"),
        ] {
            assert_eq!(
                parse_receipt(&parent, &bad),
                Err(WebDialogImportError::Unavailable)
            );
        }
        let longest = "x".repeat(SOURCE_SESSION_ID_UNITS);
        assert!(parse_receipt(&parent, &receipt(&child, &longest, 1)).is_ok());
    }

    #[test]
    fn the_output_directory_must_be_an_existing_directory() {
        let root = tempfile::tempdir().expect("temporary directory");
        let file = root.path().join("file");
        fs::write(&file, b"x").expect("file");
        assert_eq!(private_parent(&file), Err(WebDialogImportError::Refused));
        assert_eq!(
            private_parent(&root.path().join("missing")),
            Err(WebDialogImportError::Refused)
        );
    }

    #[cfg(not(bundled_nano_runtime))]
    #[tokio::test]
    async fn without_a_bundled_runtime_nothing_runs() {
        let root = tempfile::tempdir().expect("temporary directory");
        assert_eq!(
            import_bundled_web_dialog(root.path(), &root.path().join("a.zip"), root.path()).await,
            Err(WebDialogImportError::Unavailable)
        );
    }
}
