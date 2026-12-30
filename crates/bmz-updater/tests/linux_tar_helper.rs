//! Linux tar.gz updates through the real helper binary and the real launcher, in separate
//! processes: the hand-off, SIGKILL at every step followed by a normal start, and the locks
//! between an update and other BMZ processes. The packaged app is a shell script that fails
//! like a dynamically linked binary when `lib/` is not its own version.
#![cfg(target_os = "linux")]

use bmz_updater::{
    linux_tar::{self, BuildManifest, Outcome, Report, Startup},
    process::{Request, RestartContext},
    progress::ApplyStage,
};
use sha2::{Digest, Sha256};
use std::{
    collections::BTreeMap,
    fs::{self, File},
    io::{BufRead, BufReader},
    os::unix::fs::{MetadataExt, PermissionsExt},
    path::{Path, PathBuf},
    process::Command,
    time::{Duration, Instant},
};

const HELPER: &str = env!("CARGO_BIN_EXE_bmz-updater");

fn launcher() -> Vec<u8> {
    fs::read(Path::new(env!("CARGO_MANIFEST_DIR")).join("../../installer/linux-tar/bmz-player"))
        .unwrap()
}

/// Exits like a binary that cannot load its library unless `lib/` has the same version, and
/// logs its arguments and working directory to `runs.log`. Like the player, it says on the
/// pipe from the helper that its window is up. A version that does not `start` fails even
/// to print its version.
fn app(version: &str, start: bool) -> Vec<u8> {
    let broken = if start {
        ""
    } else {
        r#"if [ -f "$here/../data/edited.md" ]; then
    cp "$here/../data/edited.md" "$here/../README.md"
fi
exit 1
"#
    };
    format!(
        r#"#!/bin/sh
here=$(dirname "$0")
{broken}if [ "$(cat "$here/../lib/libbmz.so.1" 2>/dev/null)" != "{version}" ]; then
    echo "libbmz.so.1: cannot open shared object file" >&2
    exit 127
fi
if [ "${{1:-}}" = --version ]; then
    echo "bmz-player {version} (test)"
    exit 0
fi
cwd=$(pwd -P 2>/dev/null)
echo "{version} $* (cwd ${{cwd:-gone}})" >> "$BMZ_DATA_DIR/runs.log"
# dash cannot name a descriptor above 9 in a redirection; the player inherits one above 9.
if [ -n "${{BMZ_UPDATE_READY_FD:-}}" ]; then
    echo READY > "/proc/self/fd/$BMZ_UPDATE_READY_FD"
fi
"#
    )
    .into_bytes()
}

fn files(version: &str, start: bool) -> Vec<(&'static str, Vec<u8>, bool)> {
    vec![
        ("bmz-player", launcher(), true),
        ("bin/bmz-player", app(version, start), true),
        ("bin/bmz-updater", fs::read(HELPER).unwrap(), true),
        ("lib/libbmz.so.1", version.as_bytes().to_vec(), false),
        ("resources/skins/default/skin.json", format!("skin {version}").into_bytes(), false),
        ("README.md", format!("readme {version}").into_bytes(), false),
    ]
}

fn write_package(root: &Path, version: &str) {
    write_package_starting(root, version, true);
}

fn write_package_starting(root: &Path, version: &str, start: bool) {
    let mut runtime = serde_json::Map::new();
    for (path, bytes, executable) in files(version, start) {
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
    tarball_starting(dir, version, true)
}

/// A release whose new version cannot start when `start` is false.
fn tarball_starting(dir: &Path, version: &str, start: bool) -> PathBuf {
    let top = linux_tar::package_dir_name(version);
    let source = dir.join("source");
    write_package_starting(&source.join(&top), version, start);
    let output = dir.join(format!("{top}.tar.gz"));
    let mut builder = tar::Builder::new(flate2::write::GzEncoder::new(
        File::create(&output).unwrap(),
        flate2::Compression::fast(),
    ));
    builder.follow_symlinks(false);
    builder.sparse(false);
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

    /// The canonical path of `relative` in the package, as BMZ sees it as its working directory.
    fn cwd(&self, relative: &str) -> String {
        let root = self.root.canonicalize().unwrap();
        let dir = if relative.is_empty() { root } else { root.join(relative) };
        dir.to_str().unwrap().to_owned()
    }

    /// Starts the package as a user does, from `cwd` in the package. Returns the output and the
    /// working directory BMZ should have.
    fn launch_from(&self, cwd: &str) -> (std::process::Output, String) {
        let output = Command::new(self.root.join("bmz-player"))
            .arg("--launch")
            .current_dir(self.root.join(cwd))
            .env_remove("BMZ_DATA_DIR")
            .env_remove(linux_tar::RECOVERED_ENV)
            .output()
            .unwrap();
        (output, self.cwd(cwd))
    }

    fn version(&self) -> String {
        BuildManifest::read(&self.root).unwrap().version
    }
}

fn helper_command(kill_at: Option<usize>) -> impl FnOnce(&Path) -> Command {
    helper_command_from(kill_at, None)
}

/// The helper as the player starts it: in the player's working directory, `cwd` when given.
fn helper_command_from(
    kill_at: Option<usize>,
    cwd: Option<PathBuf>,
) -> impl FnOnce(&Path) -> Command {
    move |helper| {
        let mut command = Command::new(helper);
        if let Some(cwd) = cwd {
            command.current_dir(cwd);
        }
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
    // Not only by closing the file: a process that another test starts at this moment shares
    // it, and the lock, until it runs its program.
    lock.unlock().unwrap();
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
    assert_eq!(fs::read(fixture.root.join("bin/bmz-player")).unwrap(), app("1.0.1", true));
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

/// Everything the helper writes after `APPLY`, until every writer closed the pipe.
fn reports(output: std::process::ChildStdout) -> Vec<Report> {
    let (sender, receiver) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let lines: Vec<String> = BufReader::new(output).lines().map_while(Result::ok).collect();
        let _ = sender.send(lines);
    });
    let lines = receiver.recv_timeout(Duration::from_secs(60)).expect("the helper output ended");
    lines.iter().map(|line| Report::parse(line).unwrap_or_else(|| panic!("{line}"))).collect()
}

/// The stages in the order they come, then the outcome, the restart and the new player.
fn assert_reports(reports: &[Report], outcome: Outcome) {
    let order = |stage| {
        [
            ApplyStage::Waiting,
            ApplyStage::Verifying,
            ApplyStage::Replacing,
            ApplyStage::Checking,
            ApplyStage::Cleaning,
        ]
        .iter()
        .position(|known| *known == stage)
    };
    let Some((Report::Ready, rest)) = reports.split_last() else { panic!("{reports:?}") };
    let [work @ .., Report::Outcome(reported), Report::Progress(starting)] = rest else {
        panic!("{reports:?}");
    };
    assert_eq!(*reported, outcome, "{reports:?}");
    assert_eq!(starting.stage, ApplyStage::Starting, "{reports:?}");
    let Some(Report::Progress(first)) = work.first() else { panic!("{reports:?}") };
    assert_eq!(first.stage, ApplyStage::Waiting, "{reports:?}");
    let mut last = (0, 0);
    for report in work {
        let Report::Progress(progress) = report else { panic!("{reports:?}") };
        let position = (order(progress.stage).expect("a working stage"), progress.done);
        assert!(position >= last, "{reports:?}");
        assert!(progress.done <= progress.total, "{reports:?}");
        last = position;
    }
}

#[test]
fn the_helper_reports_its_progress_and_the_restarted_player_says_when_it_is_up() {
    let fixture = fixture();
    let archive = tarball(&fixture.temp.path().join("download"), "1.0.1");
    let work = fixture.prepare(&archive);
    let mut handoff = linux_tar::start(&fixture.request(&work.path), helper_command(None)).unwrap();
    let output = handoff.take_output().unwrap();
    handoff.commit().unwrap();
    let reports = reports(output);
    assert_reports(&reports, Outcome::Updated);
    assert!(fixture.runs().contains("1.0.1 --profile p1"));
    // Each stage makes it through, even though only the newest progress of a stage is sent.
    for stage in [ApplyStage::Verifying, ApplyStage::Replacing] {
        assert!(
            reports.iter().any(|report| matches!(report,
                Report::Progress(progress) if progress.stage == stage)),
            "{stage:?}: {reports:?}"
        );
    }
}

#[test]
fn a_failed_update_reports_it_and_the_previous_version_says_when_it_is_up() {
    let fixture = fixture();
    let archive = tarball_starting(&fixture.temp.path().join("download"), "1.0.1", false);
    let work = fixture.prepare(&archive);
    let mut handoff = linux_tar::start(&fixture.request(&work.path), helper_command(None)).unwrap();
    let output = handoff.take_output().unwrap();
    handoff.commit().unwrap();
    assert_reports(&reports(output), Outcome::Failed);
    assert_eq!(fixture.version(), "1.0.0");
    assert!(fixture.runs().contains("1.0.0 --profile p1"));
}

#[test]
fn a_file_restored_before_or_after_ready_stays_in_the_live_package() {
    for before_ready in [true, false] {
        let fixture = fixture();
        let archive = tarball(&fixture.temp.path().join("download"), "1.0.1");
        let work = fixture.prepare(&archive);
        let file = fixture.root.join("README.md");
        let request = fixture.request(&work.path);
        if before_ready {
            // Missing at player preflight, restored before helper preflight.
            fs::remove_file(&file).unwrap();
            let Err(error) = linux_tar::start(&request, |helper| {
                fs::write(&file, b"restored by sync").unwrap();
                helper_command(None)(helper)
            }) else {
                panic!("helper accepted a restored file");
            };
            assert!(format!("{error:#}").contains("README.md"));
        } else {
            // Missing only at helper preflight, restored between READY and APPLY.
            let mut handoff = linux_tar::start(&request, |helper| {
                fs::remove_file(&file).unwrap();
                helper_command(None)(helper)
            })
            .unwrap();
            let output = handoff.take_output().unwrap();
            fs::write(&file, b"restored by sync").unwrap();
            handoff.commit().unwrap();
            assert_reports(&reports(output), Outcome::Failed);
            let log = fs::read_to_string(fixture.root.join("updater/update.log")).unwrap();
            assert!(log.contains("README.md"), "{log}");
            assert!(fixture.runs().contains("1.0.0 --profile p1"));
        }
        assert_eq!(fs::read(&file).unwrap(), b"restored by sync");
        assert_eq!(fixture.version(), "1.0.0");
        assert!(!linux_tar::pending_update(&fixture.root).unwrap());
    }
}

#[test]
fn rollback_keeps_the_helper_error_log_after_the_job_is_removed() {
    let fixture = fixture();
    // Simulate a file edited while the new app tries to start.
    fs::write(fixture.root.join("data/edited.md"), "edited during startup").unwrap();
    let archive = tarball_starting(&fixture.temp.path().join("download"), "1.0.1", false);
    let work = fixture.prepare(&archive);
    let mut handoff = linux_tar::start(&fixture.request(&work.path), helper_command(None)).unwrap();
    let output = handoff.take_output().unwrap();
    handoff.commit().unwrap();
    assert_reports(&reports(output), Outcome::Failed);
    assert!(!work.path.exists());
    linux_tar::prune_stale_jobs(&fixture.root).unwrap();
    let log = fs::read_to_string(fixture.root.join("updater/update.log")).unwrap();
    assert!(log.contains("1.0.0") && log.contains("1.0.1"), "{log}");
    assert!(log.contains("previous version was restored"), "{log}");
    let kept = fixture
        .root
        .join("updater")
        .join(format!("recovered-{}", work.path.file_name().unwrap().to_string_lossy()));
    assert_eq!(fs::read_to_string(kept.join("README.md")).unwrap(), "edited during startup");
    let Startup::Running { notice: Some(notice), .. } =
        linux_tar::startup(&fixture.root, "1.0.0", false).unwrap()
    else {
        panic!("missing rollback notice");
    };
    for message in [&notice.message, &log] {
        assert!(message.contains(&kept.display().to_string()), "{message}");
        assert!(message.contains("failed to start"), "{message}");
    }
}

#[test]
fn restart_failure_is_logged_after_a_clean_update() {
    check_failed_restart(Outcome::Updated, false);
}

#[test]
fn restart_failure_is_also_logged_alongside_a_kept_backup() {
    check_failed_restart(Outcome::Updated, true);
}

#[test]
fn restart_failure_is_logged_after_rollback() {
    check_failed_restart(Outcome::Failed, false);
}

fn check_failed_restart(outcome: Outcome, keep_backup: bool) {
    let fixture = fixture();
    let archive = tarball_starting(
        &fixture.temp.path().join("download"),
        "1.0.1",
        outcome == Outcome::Updated,
    );
    let work = fixture.prepare(&archive);
    if keep_backup {
        fs::write(fixture.root.join("resources/skins/default/skin.json"), "customized").unwrap();
    }
    let mut request = fixture.request(&work.path);
    // Only the final exec exports this path. A NUL in its environment makes exec fail
    // deterministically without interfering with the new version's --version check.
    request.restart.logs_dir.push("invalid\0path");
    let mut handoff = linux_tar::start(&request, helper_command(None)).unwrap();
    let output = handoff.take_output().unwrap();
    handoff.commit().unwrap();
    let reports = reports(output);
    assert!(
        matches!(reports.as_slice(),
            [.., Report::Outcome(result), Report::Progress(progress)]
            if *result == outcome && progress.stage == ApplyStage::Starting
        ),
        "{reports:?}"
    );
    let version = if outcome == Outcome::Updated { "1.0.1" } else { "1.0.0" };
    assert_eq!(fixture.version(), version);
    assert_eq!(work.path.exists(), keep_backup);
    assert!(fixture.runs().is_empty());
    let log = fs::read_to_string(fixture.root.join("updater/update.log")).unwrap();
    let restart = log.lines().last().unwrap();
    assert!(
        restart.starts_with("BMZ Player did not restart:") && restart.contains(version),
        "{log}"
    );
    assert_eq!(log.contains("previous version was restored"), outcome == Outcome::Failed);
    if keep_backup {
        let job = fs::read_to_string(work.path.join("update.log")).unwrap();
        assert!(job.contains("Updated 1.0.0 to 1.0.1") && job.contains(restart), "{job}");
    }
}

#[test]
fn an_update_without_a_reader_goes_on() {
    let fixture = fixture();
    let archive = tarball(&fixture.temp.path().join("download"), "1.0.1");
    let work = fixture.prepare(&archive);
    let mut handoff = linux_tar::start(&fixture.request(&work.path), helper_command(None)).unwrap();
    drop(handoff.take_output());
    handoff.commit().unwrap();
    wait_until("the restart", || fixture.runs().contains("1.0.1 --profile p1"));
    assert_eq!(fixture.version(), "1.0.1");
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
        // From a directory that the recovery moves, while the interrupted update left one.
        let cwd = match fixture.root.join("resources/skins/default").is_dir() {
            true => "resources/skins/default",
            false => "",
        };
        let (output, cwd) = fixture.launch_from(cwd);
        assert!(output.status.success(), "step {step}: {output:?}");
        let last = fixture.runs().lines().last().unwrap_or_default().to_owned();
        assert!(!linux_tar::pending_update(&fixture.root).unwrap(), "step {step}");
        if fixture.version() == "1.0.0" {
            assert_eq!(last, format!("1.0.0 --launch (cwd {cwd})"), "step {step}");
            assert_eq!(snapshot(&fixture.root), before, "step {step}");
            rolled_back += 1;
        } else {
            assert_eq!(last, format!("1.0.1 --launch (cwd {cwd})"), "step {step}");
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
fn recovery_preserves_both_user_copies_until_the_conflict_is_resolved() {
    let download = tempfile::tempdir().unwrap();
    let archive = tarball(download.path(), "1.0.1");
    let fixture = fixture();
    let work = fixture.prepare(&archive);
    let handoff = linux_tar::start(&fixture.request(&work.path), helper_command(Some(1))).unwrap();
    handoff.commit().unwrap();
    wait_for_helper(&fixture.root);

    let live = fixture.root.join("resources/skins/mine");
    let staged = work.path.join("stage/bmz-player-v1.0.1-linux-x64/resources/skins/mine");
    assert!(!live.exists());
    fs::create_dir(&live).unwrap();
    fs::write(live.join("new.txt"), b"synced").unwrap();
    for _ in 0..2 {
        let (output, _) = fixture.launch_from("");
        assert!(!output.status.success(), "{output:?}");
        assert!(linux_tar::pending_update(&fixture.root).unwrap());
        assert_eq!(fs::read(staged.join("skin.json")).unwrap(), b"user skin");
        assert_eq!(fs::read(live.join("new.txt")).unwrap(), b"synced");
    }

    fs::rename(&live, fixture.root.join("synced")).unwrap();
    let (output, _) = fixture.launch_from("");
    assert!(output.status.success(), "{output:?}");
    assert!(!linux_tar::pending_update(&fixture.root).unwrap());
    assert_eq!(fs::read(live.join("skin.json")).unwrap(), b"user skin");
    assert_eq!(fs::read(fixture.root.join("synced/new.txt")).unwrap(), b"synced");
}

#[test]
fn the_restarted_player_starts_where_the_player_was_even_when_that_was_replaced() {
    let fixture = fixture();
    let archive = tarball(&fixture.temp.path().join("download"), "1.0.1");
    let work = fixture.prepare(&archive);
    // The player runs in a directory of the package that the update replaces.
    let old_cwd = fixture.root.join("resources/skins/default");
    let old_inode = fs::metadata(&old_cwd).unwrap().ino();
    let handoff = linux_tar::start(
        &fixture.request(&work.path),
        helper_command_from(None, Some(old_cwd.clone())),
    )
    .unwrap();
    handoff.commit().unwrap();
    wait_until("the restart", || fixture.runs().contains("1.0.1 --profile p1"));
    // The old directory went into the backup, which the cleanup removed with the job.
    assert!(!work.path.exists());
    assert_ne!(fs::metadata(&old_cwd).unwrap().ino(), old_inode);
    let cwd = fixture.cwd("resources/skins/default");
    assert_eq!(fixture.runs().trim_end(), format!("1.0.1 --profile p1 (cwd {cwd})"));
    assert_eq!(fs::read(old_cwd.join("skin.json")).unwrap(), b"skin 1.0.1");
}

#[test]
fn the_restart_falls_back_to_the_package_when_its_directory_is_gone() {
    let fixture = fixture();
    let inside = fixture.root.join("resources/skins/mine");
    assert_eq!(linux_tar::restart_dir(&fixture.root, Some(&inside)), inside);
    let gone = fixture.root.join("resources/skins/removed");
    assert_eq!(linux_tar::restart_dir(&fixture.root, Some(&gone)), fixture.root);
    assert_eq!(linux_tar::restart_dir(&fixture.root, Some(Path::new("resources"))), fixture.root);
    assert_eq!(linux_tar::restart_dir(&fixture.root, None), fixture.root);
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
