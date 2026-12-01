//! Pairing identity kept in a platform credential store (ADR-080). The lock
//! identifies the same installation across processes and contains no secret.

use std::fs::{self, File, OpenOptions};
use std::path::{Path, PathBuf};
use std::sync::Arc;

use piui_remote_host::identity::{
    CustodyBackend, CustodyError, IdentitySecretStore, KeyCustody, OwnedSecretEntry, SecretBytes,
    StoreError,
};
use sha2::{Digest, Sha256};

const SERVICE: &str = "dev.piui.nano.execution-host";

struct EntryStore {
    lock: PathBuf,
    name: String,
}

/// Open an identity for an existing, application-owned installation directory.
/// This does not create an identity until the caller requests one from custody.
pub fn host_key_custody(root: &Path) -> Result<KeyCustody, CustodyError> {
    let root = fs::canonicalize(root).map_err(|_| StoreError)?;
    if !root.is_absolute() || !root.is_dir() {
        return Err(StoreError.into());
    }
    let name = format!(
        "{:x}",
        Sha256::digest(root.to_str().ok_or(StoreError)?.as_bytes())
    );
    KeyCustody::open(Arc::new(EntryStore {
        lock: root.join("execution-identity.lock"),
        name,
    }))
}

impl IdentitySecretStore for EntryStore {
    fn durable_backend(&self) -> Option<CustodyBackend> {
        #[cfg(windows)]
        return Some(CustodyBackend::WindowsCredentialManager);
        #[cfg(target_os = "linux")]
        return Some(CustodyBackend::SecretService);
        #[cfg(target_os = "macos")]
        return Some(CustodyBackend::MacosKeychain);
        #[cfg(not(any(windows, target_os = "linux", target_os = "macos")))]
        return None;
    }

    fn own(&self) -> Result<Box<dyn OwnedSecretEntry + '_>, StoreError> {
        let lock = open_lock(&self.lock)?;
        lock.try_lock().map_err(|_| StoreError)?;
        Ok(Box::new(Lease {
            _lock: lock,
            name: &self.name,
        }))
    }
}

fn open_lock(path: &Path) -> Result<File, StoreError> {
    let mut options = OpenOptions::new();
    options.read(true).write(true).create(true).truncate(false);
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        use windows_sys::Win32::Storage::FileSystem::FILE_FLAG_OPEN_REPARSE_POINT;
        options.custom_flags(FILE_FLAG_OPEN_REPARSE_POINT);
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600).custom_flags(libc::O_NOFOLLOW);
    }
    // The installation directory is trusted. Reject non-regular entries and
    // never use the lock for storage.
    let file = options.open(path).map_err(|_| StoreError)?;
    let metadata = file.metadata().map_err(|_| StoreError)?;
    if !metadata.is_file() || metadata.len() != 0 {
        return Err(StoreError);
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        use windows_sys::Win32::Storage::FileSystem::FILE_ATTRIBUTE_REPARSE_POINT;
        if metadata.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0 {
            return Err(StoreError);
        }
    }
    if !fs::symlink_metadata(path)
        .map_err(|_| StoreError)?
        .is_file()
    {
        return Err(StoreError);
    }
    Ok(file)
}

struct Lease<'a> {
    _lock: File,
    name: &'a str,
}

#[cfg(windows)]
impl Lease<'_> {
    fn entry(&self) -> Result<piui_platform::MachineCredential, StoreError> {
        piui_platform::MachineCredential::new(&format!("{SERVICE}/{}", self.name))
            .map_err(|_| StoreError)
    }
}

#[cfg(windows)]
impl OwnedSecretEntry for Lease<'_> {
    fn load(&self) -> Result<Option<SecretBytes>, StoreError> {
        self.entry()?
            .load()
            .map(|item| item.map(SecretBytes::new))
            .map_err(|_| StoreError)
    }

    fn save(&mut self, secret: &[u8]) -> Result<(), StoreError> {
        self.entry()?.save(secret).map_err(|_| StoreError)
    }

    fn delete(&mut self) -> Result<(), StoreError> {
        self.entry()?.delete().map_err(|_| StoreError)
    }
}

#[cfg(any(target_os = "linux", target_os = "macos"))]
impl Lease<'_> {
    fn entry(&self) -> Result<keyring::Entry, StoreError> {
        keyring::Entry::new(SERVICE, self.name).map_err(|_| StoreError)
    }
}

#[cfg(any(target_os = "linux", target_os = "macos"))]
impl OwnedSecretEntry for Lease<'_> {
    fn load(&self) -> Result<Option<SecretBytes>, StoreError> {
        match self.entry()?.get_secret() {
            Ok(key) => Ok(Some(SecretBytes::new(key))),
            Err(keyring::Error::NoEntry) => Ok(None),
            Err(_) => Err(StoreError),
        }
    }

    fn save(&mut self, secret: &[u8]) -> Result<(), StoreError> {
        self.entry()?.set_secret(secret).map_err(|_| StoreError)
    }

    fn delete(&mut self) -> Result<(), StoreError> {
        match self.entry()?.delete_credential() {
            Ok(()) | Err(keyring::Error::NoEntry) => Ok(()),
            Err(_) => Err(StoreError),
        }
    }
}

#[cfg(not(any(windows, target_os = "linux", target_os = "macos")))]
impl OwnedSecretEntry for Lease<'_> {
    fn load(&self) -> Result<Option<SecretBytes>, StoreError> {
        Err(StoreError)
    }
    fn save(&mut self, _secret: &[u8]) -> Result<(), StoreError> {
        Err(StoreError)
    }
    fn delete(&mut self) -> Result<(), StoreError> {
        Err(StoreError)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn two_store_handles_cannot_own_the_same_entry() {
        let root = tempfile::tempdir().expect("state");
        let path = root.path().join("identity.lock");
        let first = EntryStore {
            lock: path.clone(),
            name: "synthetic-test".to_owned(),
        };
        let second = EntryStore {
            lock: path.clone(),
            name: "synthetic-test".to_owned(),
        };
        let lease = first.own().expect("first lease");
        assert!(second.own().is_err());
        assert_eq!(fs::metadata(path).expect("lock").len(), 0);
        drop(lease);
        assert!(second.own().is_ok());
    }

    #[cfg(windows)]
    #[test]
    fn windows_credential_manager_restores_the_same_machine_identity() {
        struct TestCredential(KeyCustody);
        impl Drop for TestCredential {
            fn drop(&mut self) {
                let _ = self.0.destroy();
            }
        }
        let root = tempfile::tempdir().expect("private test state");
        let custody = TestCredential(host_key_custody(root.path()).expect("custody"));
        assert!(custody.0.load().expect("missing credential").is_none());
        let identity = custody.0.load_or_create().expect("save credential");
        let same_installation = host_key_custody(root.path()).expect("reopen");
        assert_eq!(
            same_installation
                .load()
                .expect("read credential")
                .expect("identity")
                .spki(),
            identity.spki()
        );
        assert_eq!(
            fs::metadata(root.path().join("execution-identity.lock"))
                .expect("lock")
                .len(),
            0
        );
        same_installation.destroy().expect("remove test credential");
        assert!(custody.0.load().expect("removed").is_none());
    }

    #[cfg(unix)]
    #[test]
    fn a_linked_lock_is_refused_before_it_can_create_a_file() {
        let root = tempfile::tempdir().expect("state");
        let lock = root.path().join("identity.lock");
        let absent = root.path().join("must-not-exist");
        std::os::unix::fs::symlink(&absent, &lock).expect("fixture link");
        assert!(open_lock(&lock).is_err());
        assert!(!absent.exists());
    }
}
