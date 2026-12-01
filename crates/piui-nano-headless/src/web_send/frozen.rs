//! The one frozen archive of a `web-send`, kept for a retry.
//!
//! A response lost after the server took the upload must not make the next
//! try send something else, so the exact archive is written once, privately
//! and durably, **before** the upload starts, and a retry reuses it byte for
//! byte (the server's `Idempotency-Key` is the SHA-256 of those bytes, so a
//! replay is recognised). It is never regenerated silently: a retry does not
//! read the session again, and a different request is refused while a frozen
//! archive exists.
//!
//! It lives in `~/.nano-harness-host/web-send/<scope>/`, where the scope is a
//! hash of the account, the workspace, the source (a transfer or a Web dialog)
//! and the native session identity, so a frozen archive can never be used for
//! another account, workspace, source or session. The folder holds only
//! `archive.zip` and `state.json`. `state.json` is written last and is the
//! commit marker: an archive without it is an unfinished leftover and is
//! replaced. The archive is hashed again on every use; a file that is not the
//! recorded regular file of the recorded size and SHA-256 is refused and never
//! deleted or replaced by this host. A finished or finally refused upload
//! removes the folder's two files; a lost answer keeps them.

use std::fs::{self, File};
use std::io::{ErrorKind, Read as _, Write as _};
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use sha2::{Digest as _, Sha256};

use super::SendError;
use crate::{is_link, private_directory};

const FOLDER: &str = "web-send";
const INCOMING: &str = "incoming";
pub(crate) const SPOOL_PREFIX: &str = "nano-send-";
const ARCHIVE: &str = "archive.zip";
const STATE: &str = "state.json";
const VERSION: u32 = 1;
const DOMAIN: &[u8] = b"nano-harness-web-send-scope-v1\0";

/// What the person asked for. A retry must repeat it exactly.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct Asked {
    pub files: Vec<String>,
    pub attachments: Vec<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct FileFact {
    pub name: String,
    pub size: u64,
    pub mime: String,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct State {
    pub version: u32,
    pub account: String,
    /// The destination workspace: the host's active workspace.
    pub workspace: String,
    /// `live:<uuid>` or `dialog:<ctr_id>`.
    pub source: String,
    pub native_id: String,
    pub asked: Asked,
    pub archive_sha256: String,
    pub archive_bytes: u64,
    /// Rows of the archive that carry text.
    pub messages: u64,
    pub files: Vec<FileFact>,
}

/// Who a frozen archive may serve.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Scope {
    pub account: String,
    pub workspace: String,
    pub source: String,
    pub native_id: String,
}

impl Scope {
    fn name(&self) -> String {
        let mut hash = Sha256::new();
        hash.update(DOMAIN);
        for part in [
            &self.account,
            &self.workspace,
            &self.source,
            &self.native_id,
        ] {
            hash.update((part.len() as u64).to_le_bytes());
            hash.update(part.as_bytes());
        }
        format!("{:x}", hash.finalize())[..48].to_owned()
    }

    fn matches(&self, state: &State) -> bool {
        state.version == VERSION
            && state.account == self.account
            && state.workspace == self.workspace
            && state.source == self.source
            && state.native_id == self.native_id
    }
}

/// A frozen archive, verified just now.
pub(crate) struct Frozen {
    pub state: State,
    pub archive: File,
}

#[derive(Clone)]
pub(crate) struct Store {
    root: PathBuf,
}

impl Store {
    pub(crate) fn open(host_root: &Path) -> Result<Self, SendError> {
        Ok(Self {
            root: private_directory(&host_root.join(FOLDER)).map_err(|_| SendError::Local)?,
        })
    }

    /// Where the staging copies and the archive being built live, until they
    /// are frozen or dropped.
    pub(crate) fn spool(&self) -> Result<PathBuf, SendError> {
        let spool = private_directory(&self.root.join(INCOMING)).map_err(|_| SendError::Local)?;
        // One send runs at a time: a leftover of a crash is not live. Only a
        // plain directory with this module's own prefix is ever removed.
        if let Ok(entries) = fs::read_dir(&spool) {
            for entry in entries.filter_map(Result::ok) {
                let ours = entry
                    .file_name()
                    .to_str()
                    .is_some_and(|name| name.starts_with(SPOOL_PREFIX));
                let plain = fs::symlink_metadata(entry.path())
                    .is_ok_and(|meta| meta.is_dir() && !is_link(&meta));
                if ours && plain {
                    let _ = fs::remove_dir_all(entry.path());
                }
            }
        }
        Ok(spool)
    }

    pub(crate) fn folder(&self, scope: &Scope) -> PathBuf {
        self.root.join(scope.name())
    }

    /// The verified frozen archive of `scope`, if there is one.
    ///
    /// # Errors
    /// `Frozen` when one exists but is not the recorded regular file, size
    /// and SHA-256, or does not belong to `scope`: it is left as it is.
    pub(crate) fn find(&self, scope: &Scope) -> Result<Option<Frozen>, SendError> {
        let folder = self.folder(scope);
        match fs::symlink_metadata(&folder) {
            Ok(meta) if meta.is_dir() && !is_link(&meta) => {}
            Ok(_) => return Err(SendError::Frozen(DAMAGED)),
            Err(error) if error.kind() == ErrorKind::NotFound => return Ok(None),
            Err(_) => return Err(SendError::Local),
        }
        let Some(bytes) = read_plain(&folder.join(STATE))? else {
            // No commit marker: an unfinished freeze, not a frozen archive.
            return Ok(None);
        };
        let state: State =
            serde_json::from_slice(&bytes).map_err(|_| SendError::Frozen(DAMAGED))?;
        if !scope.matches(&state) {
            return Err(SendError::Frozen(DAMAGED));
        }
        let path = folder.join(ARCHIVE);
        let meta = fs::symlink_metadata(&path).map_err(|_| SendError::Frozen(DAMAGED))?;
        if !meta.is_file() || is_link(&meta) || meta.len() != state.archive_bytes {
            return Err(SendError::Frozen(DAMAGED));
        }
        let mut archive = File::open(&path).map_err(|_| SendError::Frozen(DAMAGED))?;
        let mut hash = Sha256::new();
        let mut chunk = vec![0_u8; 64 * 1024];
        loop {
            let read = archive
                .read(&mut chunk)
                .map_err(|_| SendError::Frozen(DAMAGED))?;
            if read == 0 {
                break;
            }
            hash.update(&chunk[..read]);
        }
        if format!("{:x}", hash.finalize()) != state.archive_sha256 {
            return Err(SendError::Frozen(DAMAGED));
        }
        Ok(Some(Frozen { state, archive }))
    }

    /// A new private file to build the archive into, inside the scope's
    /// folder. Leftovers of an unfinished freeze are removed first; a
    /// committed one is never touched (`find` must have said `None`).
    pub(crate) fn begin(&self, scope: &Scope) -> Result<tempfile::NamedTempFile, SendError> {
        let folder = private_directory(&self.folder(scope)).map_err(|_| SendError::Local)?;
        if read_plain(&folder.join(STATE))?.is_some() {
            return Err(SendError::Frozen(DAMAGED));
        }
        {
            let name = ARCHIVE;
            let path = folder.join(name);
            if fs::symlink_metadata(&path).is_ok_and(|meta| meta.is_file() && !is_link(&meta)) {
                let _ = fs::remove_file(path);
            }
        }
        tempfile::Builder::new()
            .prefix(SPOOL_PREFIX)
            .tempfile_in(&folder)
            .map_err(|_| SendError::Local)
    }

    /// Makes the built archive the frozen one: flushed archive first, then the
    /// state that vouches for it, then the folder itself.
    pub(crate) fn commit(
        &self,
        scope: &Scope,
        built: tempfile::NamedTempFile,
        state: State,
    ) -> Result<Frozen, SendError> {
        let folder = self.folder(scope);
        if !scope.matches(&state)
            || built
                .as_file()
                .metadata()
                .map_or(true, |meta| meta.len() != state.archive_bytes)
        {
            return Err(SendError::Local);
        }
        built.as_file().sync_all().map_err(|_| SendError::Local)?;
        built
            .persist_noclobber(folder.join(ARCHIVE))
            .map_err(|_| SendError::Local)?;
        let json = serde_json::to_vec(&state).map_err(|_| SendError::Local)?;
        let mut marker = tempfile::Builder::new()
            .prefix(SPOOL_PREFIX)
            .tempfile_in(&folder)
            .map_err(|_| SendError::Local)?;
        marker.write_all(&json).map_err(|_| SendError::Local)?;
        marker.as_file().sync_all().map_err(|_| SendError::Local)?;
        marker
            .persist_noclobber(folder.join(STATE))
            .map_err(|_| SendError::Local)?;
        sync_directory(&folder).map_err(|_| SendError::Local)?;
        self.find(scope)?.ok_or(SendError::Local)
    }

    /// Removes the frozen archive of `scope` (state first, so a half-removed
    /// folder never looks frozen). Only its own two files are touched.
    pub(crate) fn discard(&self, scope: &Scope) {
        let folder = self.folder(scope);
        for name in [STATE, ARCHIVE] {
            let path = folder.join(name);
            if fs::symlink_metadata(&path).is_ok_and(|meta| meta.is_file() && !is_link(&meta)) {
                let _ = fs::remove_file(path);
            }
        }
        let _ = fs::remove_dir(&folder);
    }
}

const DAMAGED: &str = "a frozen archive of this session exists but is not intact or does not belong to this account, workspace and session; it was left untouched and nothing was sent";

fn read_plain(path: &Path) -> Result<Option<Vec<u8>>, SendError> {
    match fs::symlink_metadata(path) {
        Ok(meta) if meta.is_file() && !is_link(&meta) => {
            fs::read(path).map(Some).map_err(|_| SendError::Local)
        }
        Ok(_) => Err(SendError::Frozen(DAMAGED)),
        Err(error) if error.kind() == ErrorKind::NotFound => Ok(None),
        Err(_) => Err(SendError::Local),
    }
}

#[cfg(unix)]
fn sync_directory(path: &Path) -> std::io::Result<()> {
    File::open(path)?.sync_all()
}

#[cfg(not(unix))]
fn sync_directory(_path: &Path) -> std::io::Result<()> {
    Ok(())
}
