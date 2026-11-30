//! Free space of the volume that holds a path.
//!
//! One safe, read-only question for hosts that must bound a download by what
//! the disk can really take (the Nano Web context archive in Nano Desktop and
//! in the headless host). It opens no file, creates nothing and follows no
//! caller-supplied length: the operating system answers for the path.

use std::path::Path;

/// Bytes the current user may still write on the volume that holds `path`.
///
/// `path` should name an existing directory (or a file in one). The answer is
/// what the user can really use: on Unix `f_bavail * f_frsize` of `statvfs`
/// (the space left for unprivileged users, not the root-only reserve) and on
/// Windows the free bytes available to the caller, which respects disk quotas.
///
/// Returns `None` when the volume cannot be measured: the path does not exist
/// or is not reachable, it holds an interior NUL, the byte count overflows, or
/// the platform has no implementation. Callers must treat `None` as "unknown"
/// and fail closed; it never means "zero bytes".
///
/// The value is a snapshot. Another process can use the space right after the
/// call, so a caller that writes must still handle a full disk.
#[must_use]
pub fn available_space(path: &Path) -> Option<u64> {
    platform::available_space(path)
}

#[cfg(windows)]
mod platform {
    use std::os::windows::ffi::OsStrExt as _;
    use std::path::Path;

    use windows_sys::Win32::Storage::FileSystem::GetDiskFreeSpaceExW;

    pub(super) fn available_space(path: &Path) -> Option<u64> {
        let wide: Vec<u16> = path
            .as_os_str()
            .encode_wide()
            .chain(std::iter::once(0))
            .collect();
        // A NUL before the end would silently cut the path short.
        if wide[..wide.len() - 1].contains(&0) {
            return None;
        }
        let mut available: u64 = 0;
        // SAFETY: `wide` is NUL-terminated and outlives the call, `available`
        // is a valid out pointer, and the two other out parameters are
        // optional (null).
        let measured = unsafe {
            GetDiskFreeSpaceExW(
                wide.as_ptr(),
                &mut available,
                std::ptr::null_mut(),
                std::ptr::null_mut(),
            )
        };
        (measured != 0).then_some(available)
    }
}

#[cfg(unix)]
mod platform {
    use std::path::Path;

    #[allow(clippy::unnecessary_cast)] // the statvfs field widths differ by platform
    pub(super) fn available_space(path: &Path) -> Option<u64> {
        use std::os::unix::ffi::OsStrExt as _;

        let path = std::ffi::CString::new(path.as_os_str().as_bytes()).ok()?;
        let mut stats = std::mem::MaybeUninit::<libc::statvfs>::uninit();
        // SAFETY: `path` is a NUL-terminated string that outlives the call and
        // `stats` is a valid out pointer.
        if unsafe { libc::statvfs(path.as_ptr(), stats.as_mut_ptr()) } != 0 {
            return None;
        }
        // SAFETY: `statvfs` returned 0, so it filled the structure.
        let stats = unsafe { stats.assume_init() };
        (stats.f_bavail as u64).checked_mul(stats.f_frsize as u64)
    }
}

#[cfg(not(any(unix, windows)))]
mod platform {
    use std::path::Path;

    pub(super) fn available_space(_path: &Path) -> Option<u64> {
        None
    }
}

#[cfg(test)]
mod tests {
    use super::available_space;

    #[test]
    fn a_real_directory_reports_its_volume() {
        let directory = std::env::temp_dir();
        assert!(directory.is_dir(), "the test needs a temporary directory");
        // Zero is a legitimate answer on a full disk, so only the measurement
        // itself is asserted: `Some` means the operating system answered.
        assert!(available_space(&directory).is_some());
    }

    #[test]
    fn a_missing_directory_is_unknown_not_zero() {
        let missing = std::env::temp_dir()
            .join(format!("piui-platform-no-such-{}", std::process::id()))
            .join("nested");
        assert!(!missing.exists());
        assert_eq!(available_space(&missing), None);
    }
}
