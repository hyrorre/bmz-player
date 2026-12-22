use super::test_support::*;
use super::*;
use crate::config::app_config::{AppConfig, PathEntry};
use crate::storage::library_db::LibraryDatabase;

pub(super) fn chart_identity(bytes: &[u8]) -> ChartDownloadIdentity {
    let imported = bmz_chart::import::import_chart_bytes_with_random_source(
        Path::new("chart.bms"),
        bytes,
        bmz_chart::import::BmsRandomSource::Seed(None),
        false,
    )
    .unwrap();
    ChartDownloadIdentity {
        sha256: Some(imported.chart.identity.file_sha256),
        md5: Some(imported.chart.identity.file_md5),
    }
}

pub(super) fn identified_request(
    root: &Path,
    api: &str,
    bytes: &[u8],
    id: u64,
) -> ChartDownloadRequest {
    let identity = chart_identity(bytes);
    ChartDownloadRequest {
        keep_archive: false,
        merge: Default::default(),
        request_id: id,
        title: "Same title".into(),
        save_dir: root.join("songs/http"),
        action: MissingChartAction::Http {
            api_url: api.into(),
            md5: crate::storage::common::hash_to_hex(&identity.md5.unwrap()),
            sha256: crate::storage::common::hash_to_hex(&identity.sha256.unwrap()),
        },
        identity,
    }
}

#[test]
fn shared_http_archive_registers_multiple_chart_hashes_before_completion() {
    let first = b"#TITLE Same title\n#BPM 120\n#00011:01\n";
    let second = b"#TITLE Same title\n#BPM 180\n#00011:01\n";
    let body = archive(&[("song/first.bms", first), ("song/second.bms", second)]);
    let server = HttpFixture::with_handler(
        move |path| {
            if path == "/archive" {
                (200, "application/octet-stream".into(), body.clone())
            } else {
                (
                    200,
                    "application/json".into(),
                    br#"{"result":"success","data":{"song_url":"/archive"}}"#.to_vec(),
                )
            }
        },
        Duration::from_millis(10),
    );
    let root = tempfile::tempdir().unwrap();
    let api = format!("{}/{{md5}}", server.url);
    let mut manager = ChartDownloadManager::default();
    let (a, _) = manager.submit(identified_request(root.path(), &api, first, 1));
    let (b, _) = manager.submit(identified_request(root.path(), &api, second, 2));
    wait(&mut manager, 3, |m| m.tasks().iter().all(|t| t.state() == DownloadState::Scanning));
    let scans = manager.take_scan_requests();
    assert_eq!(scans.len(), 2);
    assert_eq!(scans[0].1.scan_path, scans[1].1.scan_path);
    let batch = BulkDownloadBatch {
        scope: BulkDownloadScope { source_url: "table".into(), level: None },
        counts: Default::default(),
        targets: vec![(a, chart_identity(first)), (b, chart_identity(second))],
    };
    assert_eq!(batch.merged_count(&manager), 1);
    let db_path = root.path().join("library.db");
    crate::storage::migration::migrate_library_db(&db_path).unwrap();
    let mut db = LibraryDatabase::open(&db_path).unwrap();
    assert!(
        !registered_download_identity(&db, &chart_identity(first), &scans[0].1.scan_path).unwrap()
    );
    let mut config = AppConfig::default();
    config.scan.use_everything = false;
    crate::songs_cmd::ensure_download_song_root(
        &mut config.songs.roots,
        &scans[0].1.root_dir.to_string_lossy(),
    );
    db.set_configured_song_roots(&config.songs.roots).unwrap();
    let roots = vec![PathEntry {
        disable_ir: false,
        path: scans[0].1.scan_path.to_string_lossy().into_owned(),
        enabled: true,
        recursive: true,
    }];
    let report =
        crate::storage::scan::scan_song_roots(&mut db, &roots, &config.scan, 1, true).unwrap();
    assert_eq!(report.summary.imported, 2);
    let excluded = db
        .conn()
        .prepare("SELECT id,path FROM chart_files")
        .unwrap()
        .query_map([], |row| Ok((row.get(0)?, row.get(1)?)))
        .unwrap()
        .collect::<rusqlite::Result<_>>()
        .unwrap();
    let retained = verify_scan_downloads(&db, scans.clone(), &excluded).unwrap();
    assert!(retained[0].identities.is_empty());
    let registrations = verify_download_registrations(&db, scans.clone()).unwrap();
    assert_eq!(registrations.len(), 1);
    assert_eq!(registrations[0].task_ids.len(), 2);
    let registered = registrations[0].identities.clone();
    for (id, result) in &scans {
        assert!(registered_download_identity(&db, &result.identity, &result.scan_path).unwrap());
        manager.finish_scan(*id, &registered, None);
    }
    assert_eq!(manager.task(a).unwrap().state(), DownloadState::Completed);
    assert_eq!(manager.task(b).unwrap().state(), DownloadState::Completed);
    let unknown = ChartDownloadIdentity { sha256: Some([99; 32]), md5: None };
    assert!(!registered_download_identity(&db, &unknown, &scans[0].1.scan_path).unwrap());
    // A matching title is never evidence of a successful requested download.
    let (missing, _) = manager.submit(request(root.path(), &api, 99));
    wait(&mut manager, 3, |m| m.task(missing).unwrap().state() == DownloadState::Scanning);
    manager.finish_scan(missing, &registered, None);
    assert_eq!(manager.task(missing).unwrap().state(), DownloadState::Failed);
    assert_eq!(manager.task(a).unwrap().state(), DownloadState::Completed);
}

#[test]
fn failed_http_task_does_not_stop_other_tasks_and_can_retry() {
    use std::sync::atomic::{AtomicBool, Ordering};
    let fail = Arc::new(AtomicBool::new(true));
    let worker_fail = Arc::clone(&fail);
    let server = HttpFixture::with_handler(
        move |path| {
            if path.starts_with("/01") && worker_fail.load(Ordering::Relaxed) {
                (500, "text/plain".into(), b"temporary failure".to_vec())
            } else {
                (
                    200,
                    "application/octet-stream".into(),
                    archive(&[("chart.bms", b"#TITLE Fixture")]),
                )
            }
        },
        Duration::from_millis(5),
    );
    let root = tempfile::tempdir().unwrap();
    let api = format!("{}/{{md5}}", server.url);
    let mut manager = ChartDownloadManager::default();
    let (a, _) = manager.submit(request(root.path(), &api, 1));
    let (b, _) = manager.submit(request(root.path(), &api, 2));
    wait(&mut manager, 3, |m| {
        m.task(a).unwrap().state() == DownloadState::Failed
            && m.task(b).unwrap().state() == DownloadState::Scanning
    });
    assert!(manager.task(a).unwrap().error.as_ref().unwrap().contains("500"));
    fail.store(false, Ordering::Relaxed);
    manager.retry(a);
    wait(&mut manager, 3, |m| m.task(a).unwrap().state() == DownloadState::Scanning);
    assert_ne!(
        manager.task(a).unwrap().result.as_ref().unwrap().scan_path,
        manager.task(b).unwrap().result.as_ref().unwrap().scan_path
    );
    for entry in std::fs::read_dir(root.path().join("songs/http")).unwrap() {
        assert!(!entry.unwrap().file_name().to_string_lossy().starts_with(".bmz-"));
    }
}

#[test]
fn invalid_http_payloads_and_404_leave_no_staging_files() {
    let payloads = [
        (404, "text/plain", b"not found".to_vec()),
        (200, "application/json", b"{invalid".to_vec()),
        (200, "application/json", br#"{"result":"fail","data":{"song_url":"/archive"}}"#.to_vec()),
        (200, "text/plain", br#"{"unknown":true}"#.to_vec()),
        (200, "application/octet-stream", vec![0x37, 0x7a, 0xbc, 0xaf, 0x27, 0x1c, 0, 0]),
    ];
    for (status, content_type, body) in payloads {
        let root = tempfile::tempdir().unwrap();
        let server = HttpFixture::with_handler(
            move |_| (status, content_type.into(), body.clone()),
            Duration::ZERO,
        );
        let mut manager = ChartDownloadManager::default();
        let (id, _) = manager.submit(request(root.path(), &format!("{}/{{md5}}", server.url), 1));
        wait(&mut manager, 1, |m| m.task(id).unwrap().state() == DownloadState::Failed);
        assert_eq!(std::fs::read_dir(root.path().join("songs/http")).unwrap().count(), 0);
    }
}

#[test]
fn tar_path_traversal_and_cross_platform_escapes_are_rejected() {
    let root = tempfile::tempdir().unwrap();
    let input = root.path().join("bad.tar.gz");
    let mut header = tar::Header::new_gnu();
    let name = b"../outside.bms";
    header.as_mut_bytes()[..name.len()].copy_from_slice(name);
    header.set_size(1);
    header.set_mode(0o644);
    header.set_cksum();
    let encoder = flate2::write::GzEncoder::new(
        File::create(&input).unwrap(),
        flate2::Compression::default(),
    );
    let mut builder = tar::Builder::new(encoder);
    builder.append(&header, &b"X"[..]).unwrap();
    builder.into_inner().unwrap().finish().unwrap();
    assert!(extract_tar_gz(&input, &root.path().join("staging")).is_err());
    assert!(!root.path().join("outside.bms").exists());
}

#[test]
fn unknown_content_length_reports_bytes_without_a_percentage() {
    let body = archive(&[("chart.bms", b"#TITLE Fixture")]);
    let size = body.len();
    let server = HttpFixture::raw(
        move |_| {
            let mut response = b"HTTP/1.1 200 OK\r\nContent-Type: application/octet-stream\r\nConnection: close\r\n\r\n".to_vec();
            response.extend_from_slice(&body);
            response
        },
        Duration::ZERO,
    );
    let root = tempfile::tempdir().unwrap();
    let mut manager = ChartDownloadManager::default();
    let (id, _) = manager.submit(request(root.path(), &format!("{}/{{md5}}", server.url), 1));
    wait(&mut manager, 1, |m| m.task(id).unwrap().state() == DownloadState::Scanning);
    assert_eq!(manager.task(id).unwrap().control.bytes(), (size as u64, None));
}

#[test]
fn oversized_headers_and_metadata_are_rejected_without_archive_files() {
    for metadata in [false, true] {
        let size = if metadata { MAX_METADATA_BYTES + 1 } else { MAX_DOWNLOAD_BYTES + 1 };
        let content_type = if metadata { "application/json" } else { "application/octet-stream" };
        let server = HttpFixture::raw(
            move |_| {
                format!("HTTP/1.1 200 OK\r\nContent-Type: {content_type}\r\nContent-Length: {size}\r\nConnection: close\r\n\r\n").into_bytes()
            },
            Duration::ZERO,
        );
        let root = tempfile::tempdir().unwrap();
        let mut manager = ChartDownloadManager::default();
        let (id, _) = manager.submit(request(root.path(), &format!("{}/{{md5}}", server.url), 1));
        wait(&mut manager, 1, |m| m.task(id).unwrap().state() == DownloadState::Failed);
        assert_eq!(std::fs::read_dir(root.path().join("songs/http")).unwrap().count(), 0);
    }
}

#[tokio::test]
async fn timed_out_and_cancelled_requests_clean_only_their_own_staging() {
    let server = HttpFixture::new(
        archive(&[("chart.bms", b"#TITLE Fixture")]),
        Duration::from_millis(150),
        200,
    );
    let root = tempfile::tempdir().unwrap();
    let existing = root.path().join("songs/http/existing");
    std::fs::create_dir_all(&existing).unwrap();
    std::fs::write(existing.join("keep.bms"), b"KEEP").unwrap();
    let services =
        DownloadServices { timeout: Some(Duration::from_millis(25)), ..Default::default() };
    let result = download_chart_controlled(
        request(root.path(), &format!("{}/{{md5}}", server.url), 1),
        Arc::default(),
        Arc::new(services),
        None,
    )
    .await;
    assert!(result.is_err());
    assert_eq!(std::fs::read_dir(root.path().join("songs/http")).unwrap().count(), 1);
    let mut manager = ChartDownloadManager::default();
    let (id, _) = manager.submit(request(root.path(), &format!("{}/{{md5}}", server.url), 2));
    manager.poll(1);
    let deadline = std::time::Instant::now() + Duration::from_secs(2);
    while server.requests.load(Ordering::Relaxed) < 2 && std::time::Instant::now() < deadline {
        tokio::time::sleep(Duration::from_millis(2)).await;
    }
    manager.cancel(id);
    wait(&mut manager, 1, |m| m.task(id).unwrap().state() == DownloadState::Cancelled);
    assert_eq!(std::fs::read(existing.join("keep.bms")).unwrap(), b"KEEP");
    assert_eq!(std::fs::read_dir(root.path().join("songs/http")).unwrap().count(), 1);
}

#[test]
fn cancellation_interrupts_archive_reader_and_stops_before_committing() {
    let control = DownloadControl::default();
    control.cancel();
    let root = tempfile::tempdir().unwrap();
    let input = root.path().join("archive.tar.gz");
    std::fs::write(&input, archive(&[("chart.bms", b"#TITLE Test")])).unwrap();
    assert!(extract_archive_controlled(&input, &root.path().join("staging"), &control).is_err());
    assert!(!root.path().join("staging/chart.bms").exists());
}

#[test]
fn redirected_metadata_resolves_relative_urls_from_the_final_response() {
    let body = archive(&[("chart.bms", b"#TITLE Redirect")]);
    let server = HttpFixture::raw(
        move |path| {
            if path.starts_with("/entry/") {
                b"HTTP/1.1 302 Found\r\nLocation: /meta/path/index\r\nContent-Length: 0\r\nConnection: close\r\n\r\n".to_vec()
            } else {
                let (kind, data) = if path == "/meta/path/index" {
                    ("application/octet-stream", br#"{"downloadURL":"archive"}"#.to_vec())
                } else {
                    assert_eq!(path, "/meta/path/archive");
                    ("application/octet-stream", body.clone())
                };
                let mut response = format!("HTTP/1.1 200 OK\r\nContent-Type: {kind}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n", data.len()).into_bytes();
                response.extend(data);
                response
            }
        },
        Duration::ZERO,
    );
    let root = tempfile::tempdir().unwrap();
    let mut manager = ChartDownloadManager::default();
    let (id, _) = manager.submit(request(root.path(), &format!("{}/entry/{{md5}}", server.url), 1));
    wait(&mut manager, 1, |m| m.task(id).unwrap().state() == DownloadState::Scanning);
    assert!(
        manager.task(id).unwrap().result.as_ref().unwrap().scan_path.join("chart.bms").is_file()
    );
    assert_eq!(server.requests.load(Ordering::Relaxed), 3);
}

#[test]
fn declared_oversized_tar_file_is_rejected_before_reading_its_contents() {
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("oversized.tar.gz");
    let mut header = tar::Header::new_gnu();
    header.set_path("large.bin").unwrap();
    header.set_size(crate::song_archive::ArchiveLimits::default().file_bytes + 1);
    header.set_mode(0o644);
    header.set_cksum();
    let mut encoder =
        flate2::write::GzEncoder::new(File::create(&path).unwrap(), flate2::Compression::default());
    encoder.write_all(header.as_bytes()).unwrap();
    encoder.finish().unwrap();
    let error = extract_tar_gz(&path, &root.path().join("output")).unwrap_err();
    assert!(format!("{error:#}").contains("size limit"));
    assert!(!root.path().join("output/large.bin").exists());
}

#[test]
fn gzip_checksum_is_verified_after_the_tar_end_marker() {
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("bad.tar.gz");
    let mut body = archive(&[("chart.bms", b"#TITLE Test")]);
    let checksum = body.len() - 8;
    body[checksum] ^= 0xff;
    std::fs::write(&path, body).unwrap();
    assert!(extract_tar_gz(&path, &root.path().join("staging")).is_err());
}

#[tokio::test]
async fn cancelling_an_extraction_waiter_does_not_wait_for_the_other_archive() {
    let root = tempfile::tempdir().unwrap();
    let server = HttpFixture::new(archive(&[("chart.bms", b"#TITLE Test")]), Duration::ZERO, 200);
    let services = Arc::new(DownloadServices::default());
    let permit = services.extraction.acquire().await.unwrap();
    let control = Arc::new(DownloadControl::default());
    let future = tokio::spawn(download_chart_controlled(
        request(root.path(), &format!("{}/{{md5}}", server.url), 1),
        Arc::clone(&control),
        Arc::clone(&services),
        None,
    ));
    let deadline = std::time::Instant::now() + Duration::from_secs(5);
    while control.bytes().0 == 0 {
        assert!(std::time::Instant::now() < deadline);
        tokio::time::sleep(Duration::from_millis(2)).await;
    }
    control.cancel();
    assert!(tokio::time::timeout(Duration::from_secs(1), future).await.unwrap().unwrap().is_err());
    assert_eq!(std::fs::read_dir(root.path().join("songs/http")).unwrap().count(), 0);
    drop(permit);
}

#[test]
fn manager_shutdown_waits_for_private_temporary_files_to_be_cleaned() {
    let root = tempfile::tempdir().unwrap();
    let server = HttpFixture::new(
        archive(&[("chart.bms", b"#TITLE Test")]),
        Duration::from_millis(100),
        200,
    );
    let mut manager = ChartDownloadManager::default();
    manager.submit(request(root.path(), &format!("{}/{{md5}}", server.url), 1));
    manager.poll(1);
    let deadline = std::time::Instant::now() + Duration::from_secs(5);
    while server.requests.load(Ordering::Relaxed) == 0 {
        assert!(std::time::Instant::now() < deadline);
        std::thread::sleep(Duration::from_millis(2));
    }
    drop(manager);
    assert_eq!(std::fs::read_dir(root.path().join("songs/http")).unwrap().count(), 0);
}

#[test]
fn late_download_completions_attach_without_consuming_other_scan_requests() {
    let result = |id: u64, directory: &str| ChartDownloadResult {
        residual_path: None,
        archive_cache_key: None,
        archive_sha256: None,
        request_id: id,
        identity: ChartDownloadIdentity::default(),
        source: ChartDownloadSource::Http,
        root_dir: PathBuf::from("downloads"),
        scan_path: PathBuf::from(directory),
    };
    let mut pending =
        vec![(1, result(1, "shared")), (2, result(2, "unrelated")), (3, result(3, "shared"))];
    assert_eq!(attach_download_registrations(&mut pending, Path::new("shared")), vec![1, 3]);
    assert_eq!(pending.len(), 1);
    assert_eq!(pending[0].0, 2);
    assert!(attach_download_registrations(&mut pending, Path::new("shared")).is_empty());
    assert_eq!(attach_download_registrations(&mut pending, Path::new("unrelated")), vec![2]);
    assert!(pending.is_empty());
}

#[test]
fn task_errors_do_not_expose_request_tokens() {
    let root = tempfile::tempdir().unwrap();
    let server = HttpFixture::new(b"error".to_vec(), Duration::ZERO, 500);
    let mut manager = ChartDownloadManager::default();
    let (id, _) = manager.submit(request(
        root.path(),
        &format!("{}/{{md5}}?token=private-fixture-token", server.url),
        1,
    ));
    wait(&mut manager, 1, |m| m.task(id).unwrap().state() == DownloadState::Failed);
    let error = manager.task(id).unwrap().error.as_ref().unwrap();
    assert!(error.contains("500"));
    assert!(!error.contains("private-fixture-token"));
}

#[test]
fn retry_of_missing_chart_refetches_an_updated_archive_without_deleting_old_songs() {
    use std::sync::atomic::AtomicBool;
    let expected = b"#TITLE Expected\n#BPM 120\n#00011:01\n";
    let updated = Arc::new(AtomicBool::new(false));
    let worker_updated = Arc::clone(&updated);
    let server = HttpFixture::with_handler(
        move |_| {
            let bytes = if worker_updated.load(Ordering::Relaxed) {
                &expected[..]
            } else {
                &b"#TITLE Other\n#BPM 180\n#00011:01\n"[..]
            };
            (200, "application/octet-stream".into(), archive(&[("song/chart.bms", bytes)]))
        },
        Duration::ZERO,
    );
    let root = tempfile::tempdir().unwrap();
    let mut manager = ChartDownloadManager::default();
    let (id, _) = manager.submit(identified_request(
        root.path(),
        &format!("{}/{{md5}}", server.url),
        expected,
        1,
    ));
    wait(&mut manager, 1, |m| m.task(id).unwrap().state() == DownloadState::Scanning);
    let old = manager.take_scan_requests().pop().unwrap().1;
    let db_path = root.path().join("library.db");
    crate::storage::migration::migrate_library_db(&db_path).unwrap();
    let mut db = LibraryDatabase::open(&db_path).unwrap();
    let mut config = AppConfig::default();
    config.scan.use_everything = false;
    db.set_configured_song_roots(&[PathEntry {
        disable_ir: false,
        path: old.root_dir.to_string_lossy().into_owned(),
        enabled: true,
        recursive: true,
    }])
    .unwrap();
    let scan = |db: &mut LibraryDatabase, dir: &Path| {
        crate::storage::scan::scan_song_roots(
            db,
            &[PathEntry {
                disable_ir: false,
                path: dir.to_string_lossy().into_owned(),
                enabled: true,
                recursive: true,
            }],
            &config.scan,
            1,
            true,
        )
        .unwrap();
        downloaded_chart_identities(db, dir).unwrap()
    };
    manager.finish_scan(id, &scan(&mut db, &old.scan_path), None);
    assert!(manager.task(id).unwrap().registration_missing);
    updated.store(true, Ordering::Relaxed);
    manager.retry(id);
    assert!(manager.task(id).unwrap().result.is_none());
    wait(&mut manager, 1, |m| m.task(id).unwrap().state() == DownloadState::Scanning);
    let new = manager.take_scan_requests().pop().unwrap().1;
    manager.finish_scan(id, &scan(&mut db, &new.scan_path), None);
    assert_eq!(manager.task(id).unwrap().state(), DownloadState::Completed);
    assert_eq!(server.requests.load(Ordering::Relaxed), 2);
    assert_ne!(old.scan_path, new.scan_path);
    assert!(old.scan_path.join("song/chart.bms").is_file());
}

#[test]
fn retry_of_missing_chart_skips_an_unchanged_archive_until_the_source_updates() {
    use std::sync::atomic::AtomicBool;
    let expected = b"#TITLE Expected\n#BPM 120\n#00011:01\n";
    let updated = Arc::new(AtomicBool::new(false));
    let worker_updated = Arc::clone(&updated);
    let server = HttpFixture::with_handler(
        move |_| {
            let bytes = if worker_updated.load(Ordering::Relaxed) {
                &expected[..]
            } else {
                &b"#TITLE Other\n#BPM 180\n#00011:01\n"[..]
            };
            (200, "application/octet-stream".into(), archive(&[("song/chart.bms", bytes)]))
        },
        Duration::ZERO,
    );
    let root = tempfile::tempdir().unwrap();
    let songs = root.path().join("songs/http");
    let mut manager = ChartDownloadManager::default();
    let (id, _) = manager.submit(identified_request(
        root.path(),
        &format!("{}/{{md5}}", server.url),
        expected,
        1,
    ));
    wait(&mut manager, 1, |m| m.task(id).unwrap().state() == DownloadState::Scanning);
    let old = manager.take_scan_requests().pop().unwrap().1;
    assert!(old.archive_sha256.is_some());
    manager.finish_scan(id, &[], None);
    assert!(manager.task(id).unwrap().registration_missing);

    // Same bytes: fetched again, but never extracted into a second folder.
    for attempt in 2..=3 {
        manager.retry(id);
        wait(&mut manager, 1, |m| m.task(id).unwrap().state() == DownloadState::Failed);
        let task = manager.task(id).unwrap();
        assert!(task.archive_unchanged);
        assert!(task.result.is_none());
        assert_eq!(server.requests.load(Ordering::Relaxed), attempt);
        assert_eq!(std::fs::read_dir(&songs).unwrap().count(), 1);
        assert!(manager.take_scan_requests().is_empty());
    }

    updated.store(true, Ordering::Relaxed);
    manager.retry(id);
    assert!(!manager.task(id).unwrap().archive_unchanged);
    wait(&mut manager, 1, |m| m.task(id).unwrap().state() == DownloadState::Scanning);
    let new = manager.take_scan_requests().pop().unwrap().1;
    assert_ne!(old.scan_path, new.scan_path);
    assert_ne!(old.archive_sha256, new.archive_sha256);
    assert!(old.scan_path.join("song/chart.bms").is_file());
    assert_eq!(std::fs::read_dir(&songs).unwrap().count(), 2);
}

#[test]
fn retry_extracts_the_same_archive_again_after_the_previous_folder_is_removed() {
    let server = HttpFixture::new(
        archive(&[("song/chart.bms", b"#TITLE Other\n#BPM 180\n#00011:01\n")]),
        Duration::ZERO,
        200,
    );
    let root = tempfile::tempdir().unwrap();
    let mut manager = ChartDownloadManager::default();
    let (id, _) = manager.submit(identified_request(
        root.path(),
        &format!("{}/{{md5}}", server.url),
        b"#TITLE Expected\n#BPM 120\n#00011:01\n",
        1,
    ));
    wait(&mut manager, 1, |m| m.task(id).unwrap().state() == DownloadState::Scanning);
    let old = manager.take_scan_requests().pop().unwrap().1;
    manager.finish_scan(id, &[], None);
    manager.retry(id);
    std::fs::remove_dir_all(&old.scan_path).unwrap();
    wait(&mut manager, 1, |m| m.task(id).unwrap().state() == DownloadState::Scanning);
    let new = manager.take_scan_requests().pop().unwrap().1;
    assert!(new.scan_path.join("song/chart.bms").is_file());
    assert!(!manager.task(id).unwrap().archive_unchanged);
}

/// 保存先の部分スキャンを実行し、対象ハッシュの登録確認まで進める。
fn register_scans(
    db_path: &Path,
    config: &mut AppConfig,
    manager: &mut ChartDownloadManager,
    scans: Vec<(DownloadTaskId, ChartDownloadResult)>,
) {
    let mut db = LibraryDatabase::open(db_path).unwrap();
    for (_, result) in &scans {
        crate::songs_cmd::ensure_download_song_root(
            &mut config.songs.roots,
            &result.root_dir.to_string_lossy(),
        );
    }
    db.set_configured_song_roots(&config.songs.roots).unwrap();
    let roots: Vec<_> = scans
        .iter()
        .map(|(_, result)| PathEntry {
            disable_ir: false,
            path: result.scan_path.to_string_lossy().into_owned(),
            enabled: true,
            recursive: true,
        })
        .collect();
    crate::storage::scan::scan_song_roots(&mut db, &roots, &config.scan, 1, true).unwrap();
    for registration in verify_download_registrations(&db, scans.clone()).unwrap() {
        for id in &registration.task_ids {
            manager.finish_scan(*id, &registration.identities, None);
        }
    }
}

#[test]
fn custom_save_dir_saves_http_and_ipfs_charts_and_registers_their_folders() {
    let http_chart = b"#TITLE Custom root HTTP\n#BPM 120\n#00011:01\n";
    let ipfs_chart = b"#TITLE Custom root IPFS\n#BPM 150\n#00011:01\n";
    let http_body = archive(&[("http-song/chart.bms", http_chart)]);
    let ipfs_body = archive(&[("chart.bms", ipfs_chart)]);
    let server = HttpFixture::with_handler(
        move |path| {
            let body = if path.starts_with("/ipfs/") { &ipfs_body } else { &http_body };
            (200, "application/octet-stream".into(), body.clone())
        },
        Duration::from_millis(5),
    );
    let root = tempfile::tempdir().unwrap();
    // 既定の data/songs とは別の、空白を含むフォルダを方式ごとに指定する。
    let custom_http = root.path().join("My BMS").join("http downloads");
    let custom_ipfs = root.path().join("IPFS charts");
    let mut http =
        identified_request(root.path(), &format!("{}/{{md5}}", server.url), http_chart, 1);
    http.save_dir = custom_http.clone();
    let ipfs_identity = chart_identity(ipfs_chart);
    let ipfs = ChartDownloadRequest {
        keep_archive: false,
        merge: Default::default(),
        request_id: 2,
        identity: ipfs_identity.clone(),
        action: MissingChartAction::Ipfs {
            api_url: format!("{}/ipfs/{{cid}}", server.url),
            cids: vec!["QmYwAPJzv5CZsnA625s3Xf2nemtYgPpHdWEz79ojWnPbdG".into()],
        },
        title: "Custom root IPFS".into(),
        save_dir: custom_ipfs.clone(),
    };
    let mut manager = ChartDownloadManager::default();
    let (http_id, _) = manager.submit(http);
    let (ipfs_id, _) = manager.submit(ipfs);
    wait(&mut manager, 3, |m| m.tasks().iter().all(|t| t.state() == DownloadState::Scanning));
    let scans = manager.take_scan_requests();
    assert_eq!(scans.len(), 2);
    for (id, result) in &scans {
        // 指定したフォルダの直下へ保存し、方式別のサブフォルダを付けない。
        let expected = if *id == http_id { &custom_http } else { &custom_ipfs };
        assert_eq!(&result.root_dir, expected);
        assert_eq!(result.scan_path.parent(), Some(expected.as_path()));
    }
    assert!(!root.path().join("songs").exists());

    let db_path = root.path().join("library.db");
    crate::storage::migration::migrate_library_db(&db_path).unwrap();
    let mut config = AppConfig::default();
    config.scan.use_everything = false;
    register_scans(&db_path, &mut config, &mut manager, scans);
    assert_eq!(manager.task(http_id).unwrap().state(), DownloadState::Completed);
    assert_eq!(manager.task(ipfs_id).unwrap().state(), DownloadState::Completed);
    for folder in [&custom_http, &custom_ipfs] {
        let folder = crate::paths::normalize_library_path(&folder.to_string_lossy());
        assert!(
            config.songs.roots.iter().any(|entry| {
                entry.enabled
                    && entry.recursive
                    && crate::paths::normalize_library_path(&entry.path).trim_end_matches('/')
                        == folder.trim_end_matches('/')
            }),
            "{folder} is not registered: {:?}",
            config.songs.roots
        );
    }
}

#[test]
fn changed_save_dir_keeps_earlier_tasks_and_their_retries_on_the_original_root() {
    use std::sync::atomic::{AtomicBool, Ordering};
    let fail = Arc::new(AtomicBool::new(true));
    let worker_fail = Arc::clone(&fail);
    let server = HttpFixture::with_handler(
        move |path| {
            if path.starts_with("/01") && worker_fail.load(Ordering::Relaxed) {
                (500, "text/plain".into(), b"temporary failure".to_vec())
            } else {
                (
                    200,
                    "application/octet-stream".into(),
                    archive(&[("chart.bms", b"#TITLE Fixture")]),
                )
            }
        },
        Duration::from_millis(5),
    );
    let root = tempfile::tempdir().unwrap();
    let (before, after) = (root.path().join("before"), root.path().join("after"));
    let api = format!("{}/{{md5}}", server.url);
    let queued = |save_dir: &Path, number| {
        let mut request = request(root.path(), &api, number);
        request.save_dir = save_dir.into();
        request
    };
    let mut manager = ChartDownloadManager::default();
    let (earlier, _) = manager.submit(queued(&before, 1));
    wait(&mut manager, 3, |m| m.task(earlier).unwrap().state() == DownloadState::Failed);

    // 保存先を変更した後の要求は、同じハッシュでも以前の保存先のタスクへ統合しない。
    let (same_hash, merged) = manager.submit(queued(&after, 1));
    assert!(!merged);
    assert_ne!(same_hash, earlier);
    let (later, merged) = manager.submit(queued(&after, 2));
    assert!(!merged);
    wait(&mut manager, 3, |m| {
        m.task(same_hash).unwrap().state() == DownloadState::Failed
            && m.task(later).unwrap().state() == DownloadState::Scanning
    });
    assert!(manager.task(later).unwrap().result.as_ref().unwrap().scan_path.starts_with(&after));

    // 再試行は投入時の保存先を使う。
    fail.store(false, Ordering::Relaxed);
    manager.retry(earlier);
    manager.retry(same_hash);
    wait(&mut manager, 3, |m| {
        [earlier, same_hash]
            .iter()
            .all(|id| m.task(*id).unwrap().state() == DownloadState::Scanning)
    });
    let result = |id| manager.task(id).unwrap().result.clone().unwrap();
    assert_eq!(result(earlier).root_dir, before);
    assert!(result(earlier).scan_path.starts_with(&before));
    assert_eq!(result(same_hash).root_dir, after);
    assert!(result(same_hash).scan_path.starts_with(&after));
    assert!(!root.path().join("songs").exists());
}

#[test]
fn transfer_sharing_keeps_merge_plans_separate_from_full_downloads() {
    let root = tempfile::tempdir().unwrap();
    let mut manager = ChartDownloadManager::default();
    let ordinary = request(root.path(), "https://example.org/{md5}", 1);
    let mut append = ordinary.clone();
    append.merge.database = Some(root.path().join("library.db"));
    let (full, _) = manager.submit(ordinary.clone());
    let (diff, _) = manager.submit(append.clone());
    assert_ne!(full, diff);
    assert_eq!(manager.submit(ordinary), (full, true));
    assert_eq!(manager.submit(append.clone()), (diff, true));
    manager.task(diff).unwrap().control.set_state(DownloadState::Completed);
    assert_ne!(manager.submit(append).0, diff);
}

#[test]
fn differential_download_preserves_existing_files_and_falls_back_to_full_packages() {
    use crate::storage::{migration::migrate_library_db, scan::scan_song_roots};
    const BASE: &[u8] = b"#TITLE Base\n#BPM 120\n#WAV01 kit.wav\n#00111:01\n";
    const DIFF: &[u8] = b"#TITLE Base [Extra]\n#BPM 120\n#WAV01 kit.wav\n#00212:01\n";
    const BASE_CID: &str = "bafybase00000000000000000000";
    const APPEND_CID: &str = "bafyappend00000000000000000000";
    const MOON: &[u8] = b"#TITLE Moon\n#BPM 130\n#WAV01 bell.wav\n#00111:01\n";
    const LOST: &[u8] = b"#TITLE Lost\n#BPM 140\n#WAV01 lost.wav\n#00111:01\n";
    for scenario in [
        "mixed-http",
        "held-http",
        "publish-failure",
        "append",
        "preferred-append",
        "raw-append",
        "invalid-append",
        "full-http",
        "conflicting-http",
        "incomplete-http",
        "keep-archive",
        "disabled",
    ] {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().canonicalize().unwrap();
        let db_path = root.join("library.db");
        migrate_library_db(&db_path).unwrap();
        let mut db = LibraryDatabase::open(&db_path).unwrap();
        let songs = root.join("library");
        let base = songs.join("original");
        std::fs::create_dir_all(&base).unwrap();
        std::fs::write(base.join("base.bms"), BASE).unwrap();
        std::fs::write(base.join("kit.wav"), b"base").unwrap();
        let sibling = songs.join("second-copy");
        if scenario == "preferred-append" {
            std::fs::create_dir(&sibling).unwrap();
            std::fs::write(sibling.join("base.bms"), BASE).unwrap();
            std::fs::write(sibling.join("kit.wav"), b"base").unwrap();
        }
        let mixed = matches!(scenario, "mixed-http" | "held-http" | "publish-failure");
        let moon = songs.join("moon");
        if mixed {
            std::fs::create_dir(&moon).unwrap();
            std::fs::write(moon.join("moon.bms"), MOON).unwrap();
            std::fs::write(moon.join("bell.wav"), b"moon").unwrap();
        }
        let roots = [PathEntry {
            disable_ir: false,
            path: crate::paths::normalize_library_path(&songs.to_string_lossy()),
            enabled: true,
            recursive: true,
        }];
        db.set_configured_song_roots(&roots).unwrap();
        let mut scan = AppConfig::default().scan;
        scan.use_everything = false;
        scan_song_roots(&mut db, &roots, &scan, 5, true).unwrap();
        let mut members = vec![
            ("song/base.bms", BASE),
            ("song/kit.wav", if scenario == "conflicting-http" { b"other" } else { b"base" }),
            ("song/new.bms", DIFF),
        ];
        if mixed {
            members.extend([
                ("song/moon.bms", MOON),
                ("song/bell.wav", b"moon"),
                ("song/moon_h.bms", b"#TITLE Moon [H]\n#WAV01 bell.wav\n#00214:01\n"),
                ("song/lost.bms", LOST),
                ("song/lost.wav", b"lost"),
                ("song/preview.ogg", b"unknown"),
                ("song/readme.txt", b"credits"),
            ]);
            if scenario == "held-http" {
                members.push(("song/unreadable.bmson", b"invalid JSON"));
            }
        }
        let full = archive(&members);
        let append = archive(&[("cid/new.bms", DIFF)]);
        let calls = Arc::new(std::sync::Mutex::new(Vec::new()));
        let captured = calls.clone();
        let server = HttpFixture::with_handler(
            move |path| {
                let mut calls = captured.lock().unwrap();
                calls.push(path.to_string());
                let data = if path.ends_with(APPEND_CID) {
                    if scenario == "invalid-append" && calls.len() == 1 {
                        archive(&[("bad.bms", BASE)])
                    } else if scenario == "raw-append" {
                        archive(&[(APPEND_CID, DIFF)])
                    } else {
                        append.clone()
                    }
                } else if scenario == "incomplete-http" {
                    append.clone()
                } else {
                    full.clone()
                };
                (200, "application/octet-stream".into(), data)
            },
            Duration::ZERO,
        );
        let mut req = identified_request(
            &root,
            &format!("{}/{{md5}}", server.url),
            if scenario == "held-http" { LOST } else { DIFF },
            1,
        );
        req.keep_archive = scenario == "keep-archive";
        if scenario != "disabled" {
            req.merge.database = Some(db_path);
        }
        if scenario == "incomplete-http" {
            req.merge.org_md5 =
                vec![crate::storage::common::hash_to_hex(&chart_identity(MOON).md5.unwrap())];
        }
        if scenario == "preferred-append" {
            req.merge.prefer_roots = vec![root.join("unused"), base.clone()];
        }
        if scenario.ends_with("append") {
            req.merge.mode = Some("9K".into());
            req.merge.org_md5 =
                vec![crate::storage::common::hash_to_hex(&chart_identity(BASE).md5.unwrap())];
            req.merge.append_ipfs = APPEND_CID.into();
            req.action = MissingChartAction::Ipfs {
                api_url: format!("{}/{{cid}}", server.url),
                cids: vec![BASE_CID.into(), APPEND_CID.into()],
            };
        }
        let runtime = tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap();
        if scenario == "publish-failure" {
            db.conn()
                .execute_batch(
                    "CREATE TRIGGER fail_route BEFORE INSERT ON chart_files
                BEGIN SELECT RAISE(ABORT, 'injected failure'); END;",
                )
                .unwrap();
            let err = runtime.block_on(download_chart(req.clone())).unwrap_err();
            assert!(format!("{err:#}").contains("publishing chart routes"));
            assert_eq!(std::fs::read_dir(&req.save_dir).unwrap().count(), 0);
            db.conn().execute_batch("DROP TRIGGER fail_route").unwrap();
        }
        let result = runtime.block_on(download_chart(req));
        if scenario == "incomplete-http" {
            assert!(
                format!("{:#}", result.unwrap_err()).contains("used sound resources are missing")
            );
            assert_eq!(std::fs::read_dir(root.join("songs/http")).unwrap().count(), 0);
            continue;
        }
        let result = result.unwrap();
        if mixed {
            let kept = result.residual_path.as_ref().unwrap();
            for name in ["lost.bms", "lost.wav", "readme.txt", "preview.ogg"] {
                assert!(kept.join(name).is_file());
                assert!(!base.join(name).exists() && !moon.join(name).exists());
            }
            if scenario == "held-http" {
                // Unreadable charts can reference any of the original assets.
                for name in ["unreadable.bmson", "kit.wav", "bell.wav"] {
                    assert!(kept.join(name).is_file());
                }
            } else {
                assert_eq!(std::fs::read_dir(kept).unwrap().count(), 4);
            }
            assert!(base.join("new.bms").is_file() && moon.join("moon_h.bms").is_file());
            assert_eq!(
                result.scan_path.canonicalize().unwrap(),
                if scenario == "held-http" { kept.canonicalize().unwrap() } else { base.clone() }
            );
            continue;
        }
        let paths = calls.lock().unwrap();
        match scenario {
            "append" | "raw-append" | "preferred-append" => {
                assert_eq!(paths.as_slice(), [format!("/{APPEND_CID}")])
            }
            "invalid-append" => assert_eq!(
                paths.as_slice(),
                [format!("/{APPEND_CID}"), format!("/{BASE_CID}"), format!("/{APPEND_CID}")]
            ),
            _ => assert_eq!(paths.len(), 1),
        }
        let merged = matches!(
            scenario,
            "append" | "raw-append" | "invalid-append" | "full-http" | "preferred-append"
        );
        assert!(!sibling.join("new.bms").exists());
        assert_eq!(result.scan_path.canonicalize().unwrap() == base, merged, "{scenario}");
        if scenario == "raw-append" {
            let name = format!(
                "{}.pms",
                crate::storage::common::hash_to_hex(&chart_identity(DIFF).sha256.unwrap())
            );
            assert_eq!(std::fs::read(base.join(name)).unwrap(), DIFF);
        } else {
            assert_eq!(base.join("new.bms").is_file(), merged, "{scenario}");
        }
        assert_eq!(std::fs::read(base.join("kit.wav")).unwrap(), b"base");
        assert_eq!(result.scan_path.is_file(), scenario == "keep-archive");
    }
}

#[test]
fn full_song_download_with_merge_enabled_keeps_ordinary_packages() {
    use crate::storage::migration::migrate_library_db;
    const BASE: &[u8] = b"#TITLE New song\n#WAV01 kick.wav\n#WAV02 missing.wav\n#00111:0102\n#BMP01 missing.mpg\n#00104:01\n#PREVIEW missing.ogg\n#STAGEFILE missing.png\n#BANNER missing.png\n#BACKBMP missing.png\n";
    const EXTERNAL: &[u8] =
        b"#TITLE External\n#WAV01 ../shared/x.wav\n#WAV02 C:/shared/y.wav\n#00111:0102\n";
    let runtime = tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap();
    for (chart, name, marked, include_kick) in [
        (BASE, "new.bms", false, false),
        (BASE, "new.bms", true, true),
        (EXTERNAL, "new.bms", true, false),
        (BASE, "append/new.bms", true, false),
        (BASE, "song/append/new.bms", true, false),
    ] {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().canonicalize().unwrap();
        let db = root.join("library.db");
        migrate_library_db(&db).unwrap();
        let mut files = vec![(name, chart)];
        if name == "append/new.bms" {
            files.push(("another.bms", b"#TITLE Another\n"));
        }
        if include_kick {
            files.push(("kick.ogg", b"same-stem audio"));
        }
        let body = archive(&files);
        let server = HttpFixture::with_handler(
            move |_| (200, "application/octet-stream".into(), body.clone()),
            Duration::ZERO,
        );
        let mut request = identified_request(&root, &format!("{}/{{md5}}", server.url), chart, 1);
        request.merge.database = Some(db);
        if marked {
            request.merge.org_md5 = vec!["ab".repeat(16)];
        }
        let result = runtime.block_on(download_chart(request)).unwrap();
        assert_eq!(std::fs::read(result.scan_path.join(name)).unwrap(), chart);
        assert!(result.residual_path.is_none());
    }
}
