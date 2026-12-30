//! Keep subprocess startup out of the lock tests' process. Between fork and
//! exec a child can still hold a lease that another test just dropped.
#![cfg(target_os = "linux")]

use bmz_updater::linux_tar::check_version;
use std::{fs, os::unix::fs::PermissionsExt, path::Path};

fn script(dir: &Path, body: &str) -> std::process::Command {
    let path = dir.join("bmz-player");
    fs::write(&path, format!("#!/bin/sh\n{body}\n")).unwrap();
    fs::set_permissions(&path, fs::Permissions::from_mode(0o755)).unwrap();
    std::process::Command::new(path)
}

#[test]
fn the_new_version_must_start_and_report_its_version() {
    use std::time::{Duration, Instant};
    let temp = tempfile::tempdir().unwrap();
    let timeout = Duration::from_secs(10);
    let ok = script(temp.path(), r#"echo "bmz-player 1.2.0 (abcdef0)""#);
    check_version(ok, "1.2.0", timeout).unwrap();

    let old = script(temp.path(), r#"echo "bmz-player 1.1.0 (abcdef0)""#);
    assert!(check_version(old, "1.2.0", timeout).is_err());

    let broken = script(temp.path(), "echo 'libavcodec.so.62: cannot open' >&2; exit 127");
    let error = check_version(broken, "1.2.0", timeout).unwrap_err();
    assert!(format!("{error:#}").contains("libavcodec.so.62"), "{error:#}");

    let hung = script(temp.path(), "exec sleep 30");
    let started = Instant::now();
    assert!(check_version(hung, "1.2.0", Duration::from_millis(300)).is_err());
    assert!(started.elapsed() < Duration::from_secs(10));
}
