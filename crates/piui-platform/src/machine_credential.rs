//! A generic credential bound to this Windows machine and logon account.

use std::io;
use std::ptr::{NonNull, null_mut};
use std::slice;

use windows_sys::Win32::Foundation::ERROR_NOT_FOUND;
use windows_sys::Win32::Security::Credentials::{
    CRED_MAX_CREDENTIAL_BLOB_SIZE, CRED_PERSIST_LOCAL_MACHINE, CRED_TYPE_GENERIC, CREDENTIALW,
    CredDeleteW, CredFree, CredReadW, CredWriteW,
};
use zeroize::{Zeroize, Zeroizing};

pub struct MachineCredential {
    target: Vec<u16>,
}

impl MachineCredential {
    pub fn new(target: &str) -> io::Result<Self> {
        if target.is_empty() || target.contains('\0') {
            return Err(io::ErrorKind::InvalidInput.into());
        }
        Ok(Self {
            target: target.encode_utf16().chain([0]).collect(),
        })
    }

    pub fn load(&self) -> io::Result<Option<Vec<u8>>> {
        let mut record = null_mut();
        // SAFETY: target is terminated UTF-16, and the output pointer is writable.
        let read = unsafe { CredReadW(self.target.as_ptr(), CRED_TYPE_GENERIC, 0, &mut record) };
        if read == 0 {
            let error = io::Error::last_os_error();
            return if not_found(&error) {
                Ok(None)
            } else {
                Err(error)
            };
        }
        let record = CredentialAllocation(NonNull::new(record).ok_or(io::ErrorKind::InvalidData)?);
        // SAFETY: a successful CredReadW returned the initialized allocated record.
        let credential = unsafe { record.0.as_ref() };
        if credential.Persist != CRED_PERSIST_LOCAL_MACHINE {
            return Err(io::ErrorKind::InvalidData.into());
        }
        let length = credential.CredentialBlobSize;
        if length == 0
            || length > CRED_MAX_CREDENTIAL_BLOB_SIZE
            || credential.CredentialBlob.is_null()
        {
            return Err(io::ErrorKind::InvalidData.into());
        }
        // SAFETY: the successful Windows read initialized this blob of the stated size.
        let bytes =
            unsafe { slice::from_raw_parts_mut(credential.CredentialBlob, length as usize) };
        let retained = bytes.to_vec();
        bytes.zeroize();
        Ok(Some(retained))
    }

    pub fn save(&self, secret: &[u8]) -> io::Result<()> {
        let length = u32::try_from(secret.len()).map_err(|_| io::ErrorKind::InvalidInput)?;
        if length == 0 || length > CRED_MAX_CREDENTIAL_BLOB_SIZE {
            return Err(io::ErrorKind::InvalidInput.into());
        }
        let mut blob = Zeroizing::new(secret.to_vec());
        let mut target = self.target.clone();
        let entry = CREDENTIALW {
            Type: CRED_TYPE_GENERIC,
            Persist: CRED_PERSIST_LOCAL_MACHINE,
            TargetName: target.as_mut_ptr(),
            CredentialBlobSize: length,
            CredentialBlob: blob.as_mut_ptr(),
            ..Default::default()
        };
        // SAFETY: both arrays outlive this synchronous call and match the record.
        if unsafe { CredWriteW(&entry, 0) } == 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(())
    }

    pub fn delete(&self) -> io::Result<()> {
        // SAFETY: target is terminated UTF-16.
        if unsafe { CredDeleteW(self.target.as_ptr(), CRED_TYPE_GENERIC, 0) } != 0 {
            return Ok(());
        }
        let error = io::Error::last_os_error();
        if not_found(&error) {
            Ok(())
        } else {
            Err(error)
        }
    }
}

fn not_found(error: &io::Error) -> bool {
    error.raw_os_error() == Some(ERROR_NOT_FOUND as i32)
}

struct CredentialAllocation(NonNull<CREDENTIALW>);

impl Drop for CredentialAllocation {
    fn drop(&mut self) {
        // SAFETY: this guard holds the unique allocation from CredReadW.
        unsafe { CredFree(self.0.as_ptr().cast()) };
    }
}
