//! Linux tar.gz updates through the real helper binary and the real launcher, in separate
//! processes: the hand-off, SIGKILL at every step followed by a normal start, and the locks
//! between an update and other BMZ processes. The packaged app is a shell script that fails
//! like a dynamically linked binary when `lib/` is not its own version.
#![cfg(target_os = "linux")]

use bmz_updater::{
    linux_tar::{self, BuildManifest, Startup},
    process::{Request, RestartContext},
};
use sha2::{Digest, Sha256};
use std::{
    collections::BTreeMap,
    fs::{self, File},
    os::unix::fs::PermissionsExt,
    path::{Path, PathBuf},
    process::Command,
    time::{Duration, Instant},
};

const HELPER: &str = env!("CARGO_BIN_EXE_bmz-updater");

fn launcher() -> Vec<u8> {
    fs::read(Path::new(env!("CARGO_MANIFEST_DIR")).join("../../installer/linux-tar/bmz-player"))
        .unwrap()
}

/// Exits like a binary that cannot load its library unless `lib/` has the same version.
fn app(version: &str) -> Vec<u8> {
    format!(
        r#"#!/bin/sh
here=$(dirname "$0")
if [ "$(cat "$here/../lib/libbmz.so.1" 2>/dev/null)" != "{version}" ]; then
    echo "libbmz.so.1: cannot open shared object file" >&2
    exit 127
fi
if [ "${{1:-}}" = --version ]; then
    echo "bmz-player {version} (test)"
    exit 0
fi
echo "{version} $*" >> "$BMZ_DATA_DIR/runs.log"
"#
    )
    .into_bytes()
}

fn files(version: &str) -> Vec<(&'static str, Vec<u8>, bool)> {
    vec![
        ("bmz-player", launcher(), true),
        ("bin/bmz-player", app(version), true),
        ("bin/bmz-updater", fs::read(HELPER).unwrap(), true),
        ("lib/libbmz.so.1", version.as_bytes().to_vec(), false),
        ("resources/skins/default/skin.json", format!("skin {version}").into_bytes(), false),
        ("README.md", format!("readme {version}").into_bytes(), false),
    ]
}

fn write_package(root: &Path, version: &str) {
    let mut runtime = serde_json::Map::new();
    for (path, bytes, executable) in files(version) {
        let target = root.join(path);
        fs::create_dir_all(target.parent().unwrap()).unwrap();
        fs::write(&target, &bytes).unwrap();
        let mode = if executable { 0o755 } else { 0o644 };
        fs::set_permissions(&target, fs::Permissions::from_mode(mode)).unwrap();
        runtime.insert(
            path.to_owned(),
            serde_json::json!({
                "sha256": format!("{:x}", Sha256::digest(&bytes)),
                "size": bytes.len(),
                "executable": executable,
            }),
        );
    }
    let manifest = serde_json::json!({
        "schema": 2,
        "version": version,
        "target": linux_tar::TARGET,
        "files": { "runtime": runtime },
    });
    fs::write(root.join(linux_tar::MANIFEST), serde_json::to_vec_pretty(&manifest).unwrap())
        .unwrap();
}

fn tarball(dir: &Path, version: &str) -> PathBuf {
    let top = linux_tar::package_dir_name(version);
    let source = dir.join("source");
    write_package(&source.join(&top), version);
    let output = dir.join(format!("{top}.tar.gz"));
    let mut builder = tar::Builder::new(flate2::write::GzEncoder::new(
        File::create(&output).unwrap(),
        flate2::Compression::fast(),
    ));
    builder.follow_symlinks(false);
    builder.append_dir_all(&top, source.join(&top)).unwrap();
    builder.into_inner().unwrap().finish().unwrap();
    output
}

struct Fixture {
    temp: tempfile::TempDir,
    root: PathBuf,
}

/// An installed portable 1.0.0 package with a user skin.
fn fixture() -> Fixture {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().join("bmz-player");
    write_package(&root, "1.0.0");
    fs::create_dir_all(root.join("data")).unwrap();
    fs::create_dir_all(root.join("resources/skins/mine")).unwrap();
    fs::write(root.join("resources/skins/mine/skin.json"), b"user skin").unwrap();
    Fixture { temp, root }
}

impl Fixture {
    fn prepare(&self, archive: &Path) -> linux_tar::WorkDir {
        let work = linux_tar::new_work_dir(&self.root).unwrap();
        linux_tar::prepare(&self.root, archive, &work.path, "1.0.1", || Ok(())).unwrap();
        work
    }

    fn request(&self, work: &Path) -> Request {
        Request {
            root: self.root.clone(),
            work: work.to_path_buf(),
            restart: RestartContext {
                data_dir: self.root.join("data"),
                cache_dir: self.temp.path().join("cache"),
                logs_dir: self.temp.path().join("logs"),
                resource_dir: self.root.join("resources"),
                profile: "p1".into(),
            },
            texts: Default::default(),
        }
    }

    fn runs(&self) -> String {
        fs::read_to_string(self.root.join("data/runs.log")).unwrap_or_default()
    }

    /// Starts the package as a user does.
    fn launch(&self) -> std::process::Output {
        Command::new(self.root.join("bmz-player"))
            .arg("--launch")
            .env_remove("BMZ_DATA_DIR")
            .env_remove(linux_tar::RECOVERED_ENV)
            .output()
            .unwrap()
    }

    fn version(&self) -> String {
        BuildManifest::read(&self.root).unwrap().version
    }
}

fn helper_command(kill_at: Option<usize>) -> impl FnOnce(&Path) -> Command {
    move |helper| {
        let mut command = Command::new(helper);
        command.env_remove("BMZ_DATA_DIR").env_remove(linux_tar::RECOVERED_ENV);
        if let Some(step) = kill_at {
            command.env("BMZ_UPDATE_TEST_KILL_AT", step.to_string());
        }
        command
    }
}

fn wait_until(what: &str, mut done: impl FnMut() -> bool) {
    let started = Instant::now();
    while !done() {
        assert!(started.elapsed() < Duration::from_secs(60), "timed out: {what}");
        std::thread::sleep(Duration::from_millis(20));
    }
}

/// Waits until no helper holds the update lock any more: it was killed, or it started BMZ.
fn wait_for_helper(root: &Path) {
    let lock = File::open(root.join("updater/update.lock")).unwrap();
    wait_until("the helper to finish", || lock.try_lock().is_ok());
}

/// Everything except the work directory and the portable data.
fn snapshot(root: &Path) -> BTreeMap<String, Vec<u8>> {
    let mut out = BTreeMap::new();
    let mut pending = vec![root.to_path_buf()];
    while let Some(dir) = pending.pop() {
        for item in fs::read_dir(dir).unwrap() {
            let path = item.unwrap().path();
            let relative = path.strip_prefix(root).unwrap().to_str().unwrap().to_owned();
            if relative == "updater" || relative == "data" {
                continue;
            }
            let meta = fs::symlink_metadata(&path).unwrap();
            if meta.is_dir() {
                pending.push(path);
            } else {
                let mut content = fs::read(&path).unwrap();
                content.push(u8::from(meta.permissions().mode() & 0o111 != 0));
                out.insert(relative, content);
            }
        }
    }
    out
}

#[test]
fn the_helper_applies_the_update_after_the_player_and_restarts_it() {
    let fixture = fixture();
    let archive = tarball(&fixture.temp.path().join("download"), "1.0.1");
    let work = fixture.prepare(&archive);
    let handoff = linux_tar::start(&fixture.request(&work.path), helper_command(None)).unwrap();
    // Until the player commits, nothing changes.
    assert_eq!(fixture.version(), "1.0.0");
    handoff.commit().unwrap();
    wait_until("the restart", || fixture.runs().contains("1.0.1 --profile p1"));
    assert_eq!(fixture.version(), "1.0.1");
    assert_eq!(fs::read(fixture.root.join("bin/bmz-player")).unwrap(), app("1.0.1"));
    assert_eq!(
        fs::read(fixture.root.join("resources/skins/mine/skin.json")).unwrap(),
        b"user skin"
    );
    assert!(!linux_tar::pending_update(&fixture.root).unwrap());
    // The helper copy stays for the launcher; the job left nothing behind.
    assert!(fixture.root.join("updater/bmz-updater").is_file());
    assert!(!work.path.exists());
    // A process of the old version that starts only now runs the launcher again.
    assert!(matches!(linux_tar::startup(&fixture.root, "1.0.0", false).unwrap(), Startup::Restart));
}

#[test]
fn a_normal_start_after_sigkill_at_every_step_runs_one_whole_version() {
    let download = tempfile::tempdir().unwrap();
    let archive = tarball(download.path(), "1.0.1");
    let (mut rolled_back, mut finished) = (0, 0);
    for step in 0.. {
        let fixture = fixture();
        let before = snapshot(&fixture.root);
        let work = fixture.prepare(&archive);
        let handoff =
            linux_tar::start(&fixture.request(&work.path), helper_command(Some(step))).unwrap();
        handoff.commit().unwrap();
        wait_for_helper(&fixture.root);
        let pending = linux_tar::pending_update(&fixture.root).unwrap();
        if !pending && fixture.version() == "1.0.1" {
            // Either the update ran to the end and started BMZ, or it was killed after its
            // journal was gone.
            let started = Instant::now();
            while !fixture.runs().contains("--profile p1")
                && started.elapsed() < Duration::from_secs(3)
            {
                std::thread::sleep(Duration::from_millis(20));
            }
            if fixture.runs().contains("1.0.1 --profile p1") {
                assert!(rolled_back > 10, "{step}: {rolled_back}");
                assert!(finished >= 3, "{step}: {finished}");
                return;
            }
        }
        let output = fixture.launch();
        assert!(output.status.success(), "step {step}: {output:?}");
        let last = fixture.runs().lines().last().unwrap_or_default().to_owned();
        assert!(!linux_tar::pending_update(&fixture.root).unwrap(), "step {step}");
        if fixture.version() == "1.0.0" {
            assert_eq!(last, "1.0.0 --launch", "step {step}");
            assert_eq!(snapshot(&fixture.root), before, "step {step}");
            rolled_back += 1;
        } else {
            assert_eq!(last, "1.0.1 --launch", "step {step}");
            assert_eq!(fs::read(fixture.root.join("README.md")).unwrap(), b"readme 1.0.1");
            finished += 1;
        }
        assert_eq!(
            fs::read(fixture.root.join("resources/skins/mine/skin.json")).unwrap(),
            b"user skin",
            "step {step}"
        );
    }
}

#[test]
fn one_update_at_a_time_and_no_start_while_it_runs() {
    let fixture = fixture();
    let archive = tarball(&fixture.temp.path().join("download"), "1.0.1");
    let first = fixture.prepare(&archive);
    let second = fixture.prepare(&archive);
    let handoff = linux_tar::start(&fixture.request(&first.path), helper_command(None)).unwrap();
    let Err(error) = linux_tar::start(&fixture.request(&second.path), helper_command(None)) else {
        panic!("a second update started");
    };
    assert!(format!("{error:#}").contains("being updated"), "{error:#}");
    let error = linux_tar::startup(&fixture.root, "1.0.0", false).unwrap_err();
    assert!(format!("{error:#}").contains("being updated"), "{error:#}");
    // A canceled hand-off ends the helper; nothing changed.
    drop(handoff);
    wait_for_helper(&fixture.root);
    assert!(matches!(
        linux_tar::startup(&fixture.root, "1.0.0", false).unwrap(),
        Startup::Running { .. }
    ));
    assert_eq!(fixture.version(), "1.0.0");
}

#[test]
fn the_helper_waits_until_every_process_of_the_package_has_exited() {
    let fixture = fixture();
    let archive = tarball(&fixture.temp.path().join("download"), "1.0.1");
    let work = fixture.prepare(&archive);
    let Startup::Running { lock: Some(running), .. } =
        linux_tar::startup(&fixture.root, "1.0.0", false).unwrap()
    else {
        panic!("not running");
    };
    let handoff = linux_tar::start(&fixture.request(&work.path), helper_command(None)).unwrap();
    handoff.commit().unwrap();
    std::thread::sleep(Duration::from_millis(1500));
    assert_eq!(fixture.version(), "1.0.0");
    assert!(!linux_tar::pending_update(&fixture.root).unwrap());
    drop(running);
    wait_until("the restart", || fixture.runs().contains("1.0.1 --profile p1"));
    assert_eq!(fixture.version(), "1.0.1");
}
