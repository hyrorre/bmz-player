use std::fs;
use std::io::Read;
use std::os::unix::fs::OpenOptionsExt;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use tokio::sync::oneshot;

use super::super::{QueryError, Worker};
use super::{CHART, ProfileTestDir, Snapshot, import};

const PROFILE: &str = "BMZ_TEST_CHART_QUERY_PROFILE";
const LIBRARY: &str = "BMZ_TEST_CHART_QUERY_LIBRARY";

fn run_lookup() {
    let runtime = tokio::runtime::Builder::new_current_thread().build().unwrap();
    let mut worker = Worker::default();
    let library = std::path::PathBuf::from(std::env::var_os(LIBRARY).unwrap());
    let query = || Snapshot {
        library_path: library.clone(),
        profile_root: std::env::var_os(PROFILE).unwrap().into(),
        blocked_roots: Vec::new(),
        sha256: bmz_chart::hash::compute_chart_identity(CHART).file_sha256,
        play_source: None,
    };
    let (reply, rx) = oneshot::channel();
    let _entered = runtime.enter();
    worker.submit(query(), reply);
    // The parent closes stdin only after the query has opened the FIFO.
    assert_eq!(std::io::stdin().read(&mut [0]).unwrap(), 0);
    drop(rx); // Simulate the caller timing out without releasing the worker.
    let (reply, mut rx) = oneshot::channel();
    worker.submit(query(), reply);
    assert!(matches!(rx.try_recv(), Ok(Err(QueryError::Busy))));

    // A read transaction held across the FIFO read would pin the WAL here.
    let db =
        rusqlite::Connection::open_with_flags(library, rusqlite::OpenFlags::SQLITE_OPEN_READ_WRITE)
            .unwrap();
    db.execute_batch("PRAGMA wal_autocheckpoint=0; INSERT INTO probe VALUES (1);").unwrap();
    let (busy, frames, copied): (i64, i64, i64) = db
        .query_row("PRAGMA wal_checkpoint(PASSIVE)", [], |row| {
            Ok((row.get(0)?, row.get(1)?, row.get(2)?))
        })
        .unwrap();
    assert_eq!(busy, 0);
    assert!(frames > 0);
    assert_eq!(copied, frames);
    // Both the worker and the runtime must drop while the FIFO is still open.
}

#[test]
fn stalled_config_read_allows_checkpoint_and_shutdown() {
    if std::env::var_os(PROFILE).is_some() {
        run_lookup();
        return;
    }
    let data = ProfileTestDir::new();
    let mut boot = data.boot();
    let (query, _) = import(&mut boot, &data.paths.data_dir.join("songs"));
    boot.library_db
        .conn()
        .execute_batch("CREATE TABLE probe(value INTEGER); PRAGMA wal_checkpoint(TRUNCATE);")
        .unwrap();
    let config = &data.paths.config_toml;
    let saved = config.with_extension("saved");
    fs::rename(config, &saved).unwrap();
    assert!(Command::new("mkfifo").arg(config).status().unwrap().success());

    // Exercise actual process exit, with the writer held by the parent. Bound
    // both waits so a regression cannot hang the test suite.
    let mut child = Command::new(std::env::current_exe().unwrap())
        .args(["--exact", std::thread::current().name().unwrap()])
        .env(PROFILE, &query.profile_root)
        .env(LIBRARY, &query.library_path)
        .stdin(Stdio::piped())
        .spawn()
        .unwrap();
    let deadline = Instant::now() + Duration::from_secs(10);
    let mut writer = None;
    while Instant::now() < deadline {
        if let Some(status) = child.try_wait().unwrap() {
            assert!(status.success() && writer.is_some(), "lookup child exited: {status}");
            return;
        }
        if writer.is_none() {
            match fs::OpenOptions::new().write(true).custom_flags(libc::O_NONBLOCK).open(config) {
                Ok(file) => {
                    writer = Some(file);
                    fs::rename(&saved, config).unwrap();
                    drop(child.stdin.take());
                }
                Err(error) if error.raw_os_error() == Some(libc::ENXIO) => {}
                Err(error) => panic!("opening FIFO: {error}"),
            }
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    let _ = child.kill();
    child.wait().unwrap();
    panic!("timed out waiting for lookup child (FIFO opened: {})", writer.is_some());
}
