//! Filesystem identity and Windows link-count inspection for open files.
//!
//! This exposes no path, process, shell, or filesystem traversal API. It is
//! used by the managed-runtime verifier to reject an executable bundle entry
//! that is writable through an alias outside the managed bundle.

#[cfg(windows)]
use std::fs::File;
use std::io;
#[cfg(windows)]
use std::mem::MaybeUninit;
#[cfg(windows)]
use std::os::windows::io::AsRawHandle;
use std::path::Path;
#[cfg(windows)]
use windows_sys::Win32::Foundation::HANDLE;
#[cfg(windows)]
use windows_sys::Win32::Storage::FileSystem::{
    BY_HANDLE_FILE_INFORMATION, FILE_ID_INFO, FileIdInfo, GetFileInformationByHandle,
    GetFileInformationByHandleEx,
};

/// A device or volume ID and its native file ID. An ordinary read handle
/// allows the native application to continue sharing the file.
#[derive(Clone, Copy, Eq, PartialEq)]
pub struct NativeFileIdentity(u64, u128);

pub fn native_file_identity(path: &Path) -> io::Result<NativeFileIdentity> {
    let mut options = std::fs::OpenOptions::new();
    options.read(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        // Check the type from the open handle without blocking on a FIFO.
        options.custom_flags(libc::O_NONBLOCK);
    }
    let file = options.open(path)?;
    let metadata = file.metadata()?;
    if !metadata.is_file() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "expected a regular file",
        ));
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        Ok(NativeFileIdentity(
            metadata.dev(),
            u128::from(metadata.ino()),
        ))
    }
    #[cfg(windows)]
    {
        let (volume, id) = windows_file_identity(&file)?;
        Ok(NativeFileIdentity(volume, u128::from_le_bytes(id)))
    }
    #[cfg(not(any(windows, unix)))]
    {
        Err(io::Error::new(
            io::ErrorKind::Unsupported,
            "native file identity",
        ))
    }
}

#[cfg(windows)]
pub(crate) fn windows_file_identity(file: &File) -> io::Result<(u64, [u8; 16])> {
    let mut identity = MaybeUninit::<FILE_ID_INFO>::zeroed();
    let ok = unsafe {
        GetFileInformationByHandleEx(
            file.as_raw_handle() as HANDLE,
            FileIdInfo,
            identity.as_mut_ptr().cast(),
            u32::try_from(std::mem::size_of::<FILE_ID_INFO>()).map_err(io::Error::other)?,
        )
    };
    if ok == 0 {
        return Err(io::Error::last_os_error());
    }
    let identity = unsafe { identity.assume_init() };
    Ok((identity.VolumeSerialNumber, identity.FileId.Identifier))
}

/// Reads the native hard-link count for an already-open file handle.
///
/// The caller owns the handle and must fail closed if this query fails.
#[cfg(windows)]
pub fn windows_file_link_count(file: &File) -> std::io::Result<u32> {
    let mut information = MaybeUninit::<BY_HANDLE_FILE_INFORMATION>::zeroed();
    let ok = unsafe {
        GetFileInformationByHandle(file.as_raw_handle() as HANDLE, information.as_mut_ptr())
    };
    if ok == 0 {
        return Err(std::io::Error::last_os_error());
    }
    let information = unsafe { information.assume_init() };
    Ok(information.nNumberOfLinks)
}

#[cfg(test)]
mod tests {
    use super::native_file_identity;
    use std::{fs, time::SystemTime};

    #[test]
    fn native_file_identity_survives_aliasing_and_detects_replacement() {
        let suffix = SystemTime::now()
            .duration_since(SystemTime::UNIX_EPOCH)
            .expect("clock")
            .as_nanos();
        let folder =
            std::env::temp_dir().join(format!("piui-file-{}-{suffix}", std::process::id()));
        fs::create_dir(&folder).expect("fixture folder");
        let source = folder.join("source");
        let alias = folder.join("alias");
        fs::write(&source, b"first file").expect("source");
        fs::hard_link(&source, &alias).expect("alias");
        let first = native_file_identity(&source).expect("source identity");
        assert!(native_file_identity(&alias).is_ok_and(|identity| identity == first));
        fs::remove_file(&source).expect("discard path");
        fs::write(&source, b"different file").expect("replacement");
        assert!(native_file_identity(&source).is_ok_and(|identity| identity != first));
        fs::remove_dir_all(folder).expect("remove fixture");
    }
}
