use std::path::Path;

pub(crate) fn persist(
    tmp: tempfile::NamedTempFile,
    path: &Path,
) -> Result<std::fs::File, tempfile::PersistError> {
    #[cfg(windows)]
    {
        persist_with_retry(tmp, path, std::thread::sleep)
    }
    #[cfg(not(windows))]
    {
        tmp.persist(path)
    }
}

#[cfg(windows)]
fn persist_with_retry(
    mut tmp: tempfile::NamedTempFile,
    path: &Path,
    mut wait: impl FnMut(std::time::Duration),
) -> Result<std::fs::File, tempfile::PersistError> {
    // A reader can briefly prevent MoveFileExW from replacing the destination.
    // Keep the completed temp file and never unlink the destination ourselves.
    for delay_ms in [2, 4, 8, 16] {
        match tmp.persist(path) {
            Err(error) if replace_busy(path, &error.error) => {
                tmp = error.file;
                wait(std::time::Duration::from_millis(delay_ms));
            }
            result => return result,
        }
    }
    tmp.persist(path)
}

#[cfg(windows)]
fn replace_busy(path: &Path, error: &std::io::Error) -> bool {
    use windows_sys::Win32::Foundation::{
        ERROR_ACCESS_DENIED, ERROR_LOCK_VIOLATION, ERROR_SHARING_VIOLATION,
    };

    match error.raw_os_error().map(|code| code as u32) {
        Some(ERROR_SHARING_VIOLATION | ERROR_LOCK_VIOLATION) => true,
        // Windows also reports access denied for open destinations. Skip obvious
        // permanent failures such as a directory or a read-only file.
        Some(ERROR_ACCESS_DENIED) => std::fs::symlink_metadata(path)
            .is_ok_and(|meta| meta.is_file() && !meta.permissions().readonly()),
        _ => false,
    }
}

#[cfg(all(test, windows))]
mod tests {
    use super::*;
    use std::io::Write;

    #[test]
    fn replace_retries_the_same_temp_file_after_a_reader_closes() {
        use std::os::windows::fs::OpenOptionsExt;
        use windows_sys::Win32::Storage::FileSystem::FILE_SHARE_READ;

        let root = tempfile::tempdir().unwrap();
        let target = root.path().join("target.json");
        std::fs::write(&target, b"old").unwrap();
        let mut reader = Some(
            std::fs::File::options().read(true).share_mode(FILE_SHARE_READ).open(&target).unwrap(),
        );
        let mut tmp = tempfile::NamedTempFile::new_in(root.path()).unwrap();
        tmp.write_all(b"new").unwrap();
        let pending = tmp.path().to_owned();

        persist_with_retry(tmp, &target, |_| {
            assert_eq!(std::fs::read(&target).unwrap(), b"old");
            assert_eq!(std::fs::read(&pending).unwrap(), b"new");
            drop(reader.take());
        })
        .unwrap();
        assert!(reader.is_none());
        assert!(!pending.exists());
        assert_eq!(std::fs::read(&target).unwrap(), b"new");
    }

    #[test]
    fn persistent_lock_exhausts_the_retry_schedule() {
        use std::os::windows::fs::OpenOptionsExt;
        use windows_sys::Win32::Storage::FileSystem::FILE_SHARE_READ;

        let root = tempfile::tempdir().unwrap();
        let target = root.path().join("target.json");
        std::fs::write(&target, b"old").unwrap();
        let _reader =
            std::fs::File::options().read(true).share_mode(FILE_SHARE_READ).open(&target).unwrap();
        let tmp = tempfile::NamedTempFile::new_in(root.path()).unwrap();
        let mut delays = Vec::new();
        persist_with_retry(tmp, &target, |delay| delays.push(delay.as_millis())).unwrap_err();
        assert_eq!(delays, [2, 4, 8, 16]);
    }

    #[test]
    fn replace_does_not_wait_on_success_or_a_directory_target() {
        let root = tempfile::tempdir().unwrap();
        let target = root.path().join("target.json");
        let persist = |path: &Path| {
            let tmp = tempfile::NamedTempFile::new_in(root.path()).unwrap();
            persist_with_retry(tmp, path, |_| panic!("unexpected retry for {path:?}"))
        };
        persist(&target).unwrap();
        assert!(persist(root.path()).is_err());
    }

    #[test]
    fn replace_limits_retries_to_possible_windows_lock_errors() {
        use windows_sys::Win32::Foundation::{
            ERROR_ACCESS_DENIED, ERROR_DISK_FULL, ERROR_LOCK_VIOLATION, ERROR_SHARING_VIOLATION,
        };

        let root = tempfile::tempdir().unwrap();
        let target = root.path().join("target.json");
        let busy =
            |code: u32| replace_busy(&target, &std::io::Error::from_raw_os_error(code as i32));
        assert!(!busy(ERROR_ACCESS_DENIED));
        std::fs::write(&target, b"old").unwrap();
        assert!(busy(ERROR_ACCESS_DENIED));
        assert!(busy(ERROR_SHARING_VIOLATION));
        assert!(busy(ERROR_LOCK_VIOLATION));
        assert!(!busy(ERROR_DISK_FULL));

        let original = target.metadata().unwrap().permissions();
        let mut readonly = original.clone();
        readonly.set_readonly(true);
        std::fs::set_permissions(&target, readonly).unwrap();
        assert!(!busy(ERROR_ACCESS_DENIED));
        std::fs::set_permissions(&target, original).unwrap();
    }
}
