use std::fs;
use std::io::{ErrorKind, Write as _};
use std::path::{Path, PathBuf};

use piui_remote_host::ids::{AccountId, CommandId};
use piui_remote_host::work_transfer::Handover;
use serde::{Deserialize, Serialize};

use crate::permission::Permission;
use crate::{Error, is_link};

#[derive(Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Admission {
    pub handover: Handover,
    pub account: AccountId,
    pub workspace: String,
    /// The highest mode this admission allowed. A record written before the
    /// setting existed ran read-only, and the missing field means exactly that.
    #[serde(default)]
    pub(crate) permission: Permission,
}

impl Admission {
    /// Record the local decision before asking the source to release. Only
    /// the independently verified ownership record lets a recovery launch.
    pub fn write(&self, root: &Path) -> Result<(), Error> {
        let path = record_path(root, self.handover.id)?;
        if let Some(previous) = Self::read_if_present(&path)? {
            // A replay keeps the first decision's mode. Callers take the lower
            // of it and the mode they computed now.
            return if previous.same_transfer(self) {
                Ok(())
            } else {
                Err(Error::Refused)
            };
        }
        let parent = path.parent().ok_or(Error::Local)?;
        let mut file = tempfile::NamedTempFile::new_in(parent).map_err(|_| Error::Local)?;
        let content = serde_json::to_vec(self).map_err(|_| Error::Local)?;
        file.write_all(&content).map_err(|_| Error::Local)?;
        file.as_file().sync_all().map_err(|_| Error::Local)?;
        file.persist_noclobber(&path).map_err(|_| Error::Local)?;
        #[cfg(unix)]
        fs::File::open(parent)
            .and_then(|directory| directory.sync_all())
            .map_err(|_| Error::Local)?;
        Ok(())
    }

    /// The same exact offer, account and workspace; the mode is not compared.
    pub fn same_transfer(&self, other: &Self) -> bool {
        self.handover == other.handover
            && self.account == other.account
            && self.workspace == other.workspace
    }

    pub fn load(root: &Path, id: CommandId) -> Result<Self, Error> {
        Self::read_if_present(&record_path(root, id)?)?
            .filter(|record| record.handover.id == id)
            .ok_or(Error::Refused)
    }

    fn read_if_present(path: &Path) -> Result<Option<Self>, Error> {
        let metadata = match fs::symlink_metadata(path) {
            Ok(value) => value,
            Err(error) if error.kind() == ErrorKind::NotFound => return Ok(None),
            Err(_) => return Err(Error::Local),
        };
        if !metadata.is_file() || is_link(&metadata) {
            return Err(Error::Local);
        }
        let bytes = fs::read(path).map_err(|_| Error::Local)?;
        serde_json::from_slice(&bytes)
            .map(Some)
            .map_err(|_| Error::Local)
    }
}

fn record_path(root: &Path, id: CommandId) -> Result<PathBuf, Error> {
    let directory = root.join("work").join(id.to_string());
    let metadata = fs::symlink_metadata(&directory).map_err(|_| Error::Local)?;
    if !metadata.is_dir()
        || is_link(&metadata)
        || fs::canonicalize(&directory).map_err(|_| Error::Local)? != directory
    {
        return Err(Error::Local);
    }
    Ok(directory.join("host-admission.json"))
}
