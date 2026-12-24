//! Filesystem publication and lock primitives with explicit replace semantics.

use std::fs::{self, File, OpenOptions};
use std::io;
use std::path::Path;

/// A process-scoped exclusive lock on a stable lock file.
///
/// Keep the lock file in place after releasing this value. Removing it can let
/// concurrent processes lock different inodes for the same logical lock.
#[derive(Debug)]
pub struct ExclusiveProcessLock {
    _file: File,
}

/// Try to acquire an exclusive lock without waiting for another process.
pub fn try_lock_exclusive(path: &Path) -> io::Result<ExclusiveProcessLock> {
    let mut options = OpenOptions::new();
    options.read(true).write(true).create(true).truncate(false);

    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        // Open the link itself so validation cannot lock an unrelated target.
        const FILE_FLAG_OPEN_REPARSE_POINT: u32 = 0x0020_0000;
        options
            .share_mode(0)
            .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT);
        let file = options.open(path).map_err(map_windows_lock_error)?;
        validate_lock_file(&file)?;
        Ok(ExclusiveProcessLock { _file: file })
    }

    #[cfg(unix)]
    {
        use std::os::fd::AsRawFd;
        use std::os::unix::fs::OpenOptionsExt;
        options.custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK);
        let file = options.open(path)?;
        validate_lock_file(&file)?;
        // SAFETY: `file` owns a valid descriptor for the duration of this call.
        let result = unsafe { libc::flock(file.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) };
        if result == 0 {
            Ok(ExclusiveProcessLock { _file: file })
        } else {
            let error = io::Error::last_os_error();
            if error.raw_os_error() == Some(libc::EWOULDBLOCK)
                || error.raw_os_error() == Some(libc::EAGAIN)
            {
                Err(io::Error::new(io::ErrorKind::WouldBlock, error))
            } else {
                Err(error)
            }
        }
    }

    #[cfg(not(any(windows, unix)))]
    {
        let _ = (options, path);
        Err(io::Error::new(
            io::ErrorKind::Unsupported,
            "exclusive process locks are unsupported on this platform",
        ))
    }
}

#[cfg(any(windows, unix))]
fn validate_lock_file(file: &File) -> io::Result<()> {
    let metadata = file.metadata()?;
    if !metadata.is_file() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "process lock must be a regular file",
        ));
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        if metadata.file_attributes() & 0x400 != 0 {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "process lock must not be a reparse point",
            ));
        }
    }
    Ok(())
}

/// Acquire an exclusive lock, waiting until the current owner releases it.
pub fn lock_exclusive(path: &Path) -> io::Result<ExclusiveProcessLock> {
    loop {
        match try_lock_exclusive(path) {
            Ok(lock) => return Ok(lock),
            Err(error) if error.kind() == io::ErrorKind::WouldBlock => {
                std::thread::sleep(std::time::Duration::from_millis(50));
            }
            Err(error) => return Err(error),
        }
    }
}

#[cfg(windows)]
fn map_windows_lock_error(error: io::Error) -> io::Error {
    if matches!(error.raw_os_error(), Some(32) | Some(33)) {
        io::Error::new(io::ErrorKind::WouldBlock, error)
    } else {
        error
    }
}

/// Move a sibling staging file into place without replacing an existing path.
/// The operation is atomic on supported local filesystems and removes `source`
/// only when publication succeeds.
pub fn rename_noreplace(source: &Path, destination: &Path) -> io::Result<()> {
    #[cfg(windows)]
    {
        use std::os::windows::ffi::OsStrExt;
        use windows::Win32::Storage::FileSystem::MoveFileW;
        use windows::core::PCWSTR;

        let source = source
            .as_os_str()
            .encode_wide()
            .chain(std::iter::once(0))
            .collect::<Vec<_>>();
        let destination = destination
            .as_os_str()
            .encode_wide()
            .chain(std::iter::once(0))
            .collect::<Vec<_>>();
        unsafe { MoveFileW(PCWSTR(source.as_ptr()), PCWSTR(destination.as_ptr())) }.map_err(
            |error| {
                let code = (error.code().0 as u32 & 0xffff) as i32;
                if matches!(code, 80 | 183) {
                    io::Error::new(io::ErrorKind::AlreadyExists, error)
                } else {
                    io::Error::from_raw_os_error(code)
                }
            },
        )
    }

    #[cfg(target_os = "linux")]
    {
        use std::ffi::CString;
        use std::os::unix::ffi::OsStrExt;

        let source = CString::new(source.as_os_str().as_bytes())
            .map_err(|_| io::Error::new(io::ErrorKind::InvalidInput, "source path contains NUL"))?;
        let destination = CString::new(destination.as_os_str().as_bytes()).map_err(|_| {
            io::Error::new(io::ErrorKind::InvalidInput, "destination path contains NUL")
        })?;
        // SAFETY: both C strings are NUL-terminated and remain alive for the call.
        let result = unsafe {
            libc::renameat2(
                libc::AT_FDCWD,
                source.as_ptr(),
                libc::AT_FDCWD,
                destination.as_ptr(),
                1,
            )
        };
        if result == 0 {
            Ok(())
        } else {
            Err(io::Error::last_os_error())
        }
    }

    #[cfg(target_os = "macos")]
    {
        use std::ffi::CString;
        use std::os::unix::ffi::OsStrExt;

        unsafe extern "C" {
            fn renamex_np(
                source: *const libc::c_char,
                destination: *const libc::c_char,
                flags: u32,
            ) -> libc::c_int;
        }
        const RENAME_EXCL: u32 = 0x0000_0004;
        let source = CString::new(source.as_os_str().as_bytes())
            .map_err(|_| io::Error::new(io::ErrorKind::InvalidInput, "source path contains NUL"))?;
        let destination = CString::new(destination.as_os_str().as_bytes()).map_err(|_| {
            io::Error::new(io::ErrorKind::InvalidInput, "destination path contains NUL")
        })?;
        // SAFETY: both C strings are NUL-terminated and remain alive for the call.
        let result = unsafe { renamex_np(source.as_ptr(), destination.as_ptr(), RENAME_EXCL) };
        if result == 0 {
            Ok(())
        } else {
            Err(io::Error::last_os_error())
        }
    }

    #[cfg(not(any(windows, target_os = "linux", target_os = "macos")))]
    {
        let _ = (source, destination);
        Err(io::Error::new(
            io::ErrorKind::Unsupported,
            "atomic no-replace rename is unsupported on this platform",
        ))
    }
}

/// Move a sibling staging file over `destination`, replacing an existing file.
/// On Windows the move is written through before it returns.
pub fn rename_replace(source: &Path, destination: &Path) -> io::Result<()> {
    #[cfg(windows)]
    {
        use std::os::windows::ffi::OsStrExt;
        use windows::Win32::Storage::FileSystem::{
            MOVEFILE_REPLACE_EXISTING, MOVEFILE_WRITE_THROUGH, MoveFileExW,
        };
        use windows::core::PCWSTR;

        let source = source
            .as_os_str()
            .encode_wide()
            .chain(std::iter::once(0))
            .collect::<Vec<_>>();
        let destination = destination
            .as_os_str()
            .encode_wide()
            .chain(std::iter::once(0))
            .collect::<Vec<_>>();
        unsafe {
            MoveFileExW(
                PCWSTR(source.as_ptr()),
                PCWSTR(destination.as_ptr()),
                MOVEFILE_REPLACE_EXISTING | MOVEFILE_WRITE_THROUGH,
            )
        }
        .map_err(io::Error::other)
    }

    #[cfg(not(windows))]
    {
        fs::rename(source, destination)
    }
}

/// Flush a directory entry change to disk. Only Unix exposes directory fsync;
/// elsewhere this is a no-op.
pub fn sync_directory(directory: &Path) -> io::Result<()> {
    #[cfg(unix)]
    {
        File::open(directory)?.sync_all()
    }

    #[cfg(not(unix))]
    {
        let _ = directory;
        Ok(())
    }
}

/// Whether metadata from `symlink_metadata` names a symbolic link or, on
/// Windows, any reparse point such as a junction.
pub fn is_link_or_reparse(metadata: &fs::Metadata) -> bool {
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        const FILE_ATTRIBUTE_REPARSE_POINT: u32 = 0x400;
        metadata.file_type().is_symlink()
            || metadata.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0
    }
    #[cfg(not(windows))]
    metadata.file_type().is_symlink()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    #[test]
    fn rename_noreplace_moves_without_replacing_an_existing_file() {
        let directory = tempfile::tempdir().unwrap();
        let source = directory.path().join("source");
        let destination = directory.path().join("destination");
        fs::write(&source, b"source").unwrap();
        fs::write(&destination, b"destination").unwrap();

        let error = rename_noreplace(&source, &destination).unwrap_err();

        assert_eq!(error.kind(), io::ErrorKind::AlreadyExists);
        assert_eq!(fs::read(&source).unwrap(), b"source");
        assert_eq!(fs::read(&destination).unwrap(), b"destination");
    }

    #[test]
    fn rename_noreplace_moves_when_the_destination_is_absent() {
        let directory = tempfile::tempdir().unwrap();
        let source = directory.path().join("source");
        let destination = directory.path().join("destination");
        fs::write(&source, b"source").unwrap();

        rename_noreplace(&source, &destination).unwrap();

        assert!(!source.exists());
        assert_eq!(fs::read(&destination).unwrap(), b"source");
    }

    #[test]
    fn rename_replace_overwrites_an_existing_file() {
        let directory = tempfile::tempdir().unwrap();
        let source = directory.path().join("source");
        let destination = directory.path().join("destination");
        fs::write(&source, b"source").unwrap();
        fs::write(&destination, b"destination").unwrap();

        rename_replace(&source, &destination).unwrap();
        sync_directory(directory.path()).unwrap();

        assert!(!source.exists());
        assert_eq!(fs::read(&destination).unwrap(), b"source");
    }

    #[test]
    fn link_or_reparse_rejects_links_but_not_plain_entries() {
        let directory = tempfile::tempdir().unwrap();
        let file = directory.path().join("file");
        fs::write(&file, b"file").unwrap();
        assert!(!is_link_or_reparse(&fs::symlink_metadata(&file).unwrap()));
        assert!(!is_link_or_reparse(
            &fs::symlink_metadata(directory.path()).unwrap()
        ));

        let link = directory.path().join("link");
        #[cfg(unix)]
        std::os::unix::fs::symlink(&file, &link).unwrap();
        #[cfg(windows)]
        if let Err(error) = std::os::windows::fs::symlink_file(&file, &link) {
            // ERROR_PRIVILEGE_NOT_HELD: symbolic links need Developer Mode or elevation.
            assert_eq!(error.raw_os_error(), Some(1314), "{error}");
            return;
        }
        assert!(is_link_or_reparse(&fs::symlink_metadata(&link).unwrap()));
    }

    #[test]
    fn exclusive_lock_rejects_a_directory() {
        let directory = tempfile::tempdir().unwrap();
        let sentinel = directory.path().join("sentinel");
        fs::write(&sentinel, b"keep").unwrap();
        assert!(try_lock_exclusive(directory.path()).is_err());
        assert_eq!(fs::read(sentinel).unwrap(), b"keep");
    }

    #[cfg(unix)]
    #[test]
    fn exclusive_lock_does_not_follow_a_symbolic_link() {
        let directory = tempfile::tempdir().unwrap();
        let sentinel = directory.path().join("sentinel");
        let lock = directory.path().join("process.lock");
        fs::write(&sentinel, b"keep").unwrap();
        std::os::unix::fs::symlink(&sentinel, &lock).unwrap();
        assert!(try_lock_exclusive(&lock).is_err());
        assert_eq!(fs::read(&sentinel).unwrap(), b"keep");
        assert!(fs::symlink_metadata(lock).unwrap().file_type().is_symlink());
    }

    #[test]
    fn exclusive_lock_blocks_another_process_lock_until_released() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("process.lock");
        let lock = try_lock_exclusive(&path).unwrap();

        assert_eq!(
            try_lock_exclusive(&path).unwrap_err().kind(),
            io::ErrorKind::WouldBlock
        );

        drop(lock);
        assert!(try_lock_exclusive(&path).is_ok());
    }
}
