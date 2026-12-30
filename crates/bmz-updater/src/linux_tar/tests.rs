use super::*;
use sha2::{Digest, Sha256};
use std::{
    collections::BTreeMap,
    os::unix::fs::PermissionsExt,
    path::{Path, PathBuf},
};

#[derive(Clone, Copy)]
enum Item<'a> {
    File(&'a [u8]),
    Exec(&'a [u8]),
    Link(&'a str),
}

fn manifest_json(version: &str, files: &[(&str, Item<'_>)]) -> serde_json::Value {
    let runtime: serde_json::Map<String, serde_json::Value> = files
        .iter()
        .map(|(path, item)| {
            let entry = match item {
                Item::File(bytes) | Item::Exec(bytes) => serde_json::json!({
                    "sha256": format!("{:x}", Sha256::digest(bytes)),
                    "size": bytes.len(),
                    "executable": matches!(item, Item::Exec(_)),
                }),
                Item::Link(target) => serde_json::json!({ "symlink": target }),
            };
            ((*path).to_owned(), entry)
        })
        .collect();
    serde_json::json!({
        "schema": 2,
        "version": version,
        "commit": "0".repeat(40),
        "target": TARGET,
        "files": { "runtime": runtime, "sources": {} },
    })
}

/// Writes a package directory the way `installer/linux-tar/build.sh` lays it out.
fn write_package(root: &Path, version: &str, files: &[(&str, Item<'_>)]) {
    fs::create_dir_all(root).unwrap();
    for (path, item) in files {
        let target = root.join(path);
        fs::create_dir_all(target.parent().unwrap()).unwrap();
        match item {
            Item::File(bytes) | Item::Exec(bytes) => {
                fs::write(&target, bytes).unwrap();
                let mode = if matches!(item, Item::Exec(_)) { 0o755 } else { 0o644 };
                fs::set_permissions(&target, fs::Permissions::from_mode(mode)).unwrap();
            }
            Item::Link(link) => std::os::unix::fs::symlink(link, &target).unwrap(),
        }
    }
    let manifest = manifest_json(version, files);
    fs::write(root.join(MANIFEST), serde_json::to_vec_pretty(&manifest).unwrap()).unwrap();
}

fn tarball(dir: &Path, version: &str, files: &[(&str, Item<'_>)]) -> PathBuf {
    let source = dir.join("source");
    let top = package_dir_name(version);
    write_package(&source.join(&top), version, files);
    archive(&source, &top, &dir.join(format!("{top}.tar.gz")))
}

fn archive(source: &Path, top: &str, output: &Path) -> PathBuf {
    let file = File::create(output).unwrap();
    let mut builder =
        tar::Builder::new(flate2::write::GzEncoder::new(file, flate2::Compression::fast()));
    builder.follow_symlinks(false);
    // Match the release tarball even on file systems that delay block allocation.
    builder.sparse(false);
    builder.append_dir_all(top, source.join(top)).unwrap();
    builder.into_inner().unwrap().finish().unwrap();
    output.to_path_buf()
}

const OLD: &[(&str, Item<'static>)] = &[
    ("bmz-player", Item::Exec(b"#!/bin/sh\nold launcher\n")),
    ("bin/bmz-player", Item::Exec(b"old app")),
    ("lib/libfoo.so.1", Item::File(b"old lib")),
    ("lib/libfoo.so", Item::Link("libfoo.so.1")),
    ("resources/skins/default/skin.json", Item::File(b"old skin")),
    ("resources/skins/default/old.png", Item::File(b"retired")),
    ("resources/fonts/font.ttf", Item::File(b"font")),
    ("README.md", Item::File(b"old readme")),
];

const NEW: &[(&str, Item<'static>)] = &[
    ("bmz-player", Item::Exec(b"#!/bin/sh\nnew launcher\n")),
    ("bin/bmz-player", Item::Exec(b"new app")),
    ("lib/libfoo.so.2", Item::File(b"new lib")),
    ("lib/libfoo.so", Item::Link("libfoo.so.2")),
    ("resources/skins/default/skin.json", Item::File(b"new skin")),
    ("resources/skins/default/new.png", Item::File(b"added")),
    ("resources/fonts/font.ttf", Item::File(b"font")),
    ("share/doc.txt", Item::File(b"new top-level directory")),
    ("README.md", Item::File(b"new readme")),
];

#[derive(Debug, PartialEq, Eq)]
enum Node {
    Dir,
    File(Vec<u8>, bool),
    Link(PathBuf),
}

/// Everything in the package directory except the update work directory.
fn snapshot(root: &Path) -> BTreeMap<String, Node> {
    fn walk(root: &Path, dir: &Path, out: &mut BTreeMap<String, Node>) {
        for item in fs::read_dir(dir).unwrap() {
            let path = item.unwrap().path();
            let relative = path.strip_prefix(root).unwrap().to_str().unwrap().to_owned();
            if relative == crate::WORK_DIR {
                continue;
            }
            let meta = fs::symlink_metadata(&path).unwrap();
            if meta.file_type().is_symlink() {
                out.insert(relative, Node::Link(fs::read_link(&path).unwrap()));
            } else if meta.is_dir() {
                out.insert(relative, Node::Dir);
                walk(root, &path, out);
            } else {
                let executable = meta.permissions().mode() & 0o111 != 0;
                out.insert(relative, Node::File(fs::read(&path).unwrap(), executable));
            }
        }
    }
    let mut out = BTreeMap::new();
    walk(root, root, &mut out);
    out
}

struct Fixture {
    _temp: tempfile::TempDir,
    root: PathBuf,
    archive: PathBuf,
}

/// An installed 1.0.0 package with user data, a user-added skin and an edited bundled file,
/// and a downloaded 1.1.0 archive.
fn fixture() -> Fixture {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().join("bmz-player-v1.0.0-linux-x64");
    write_package(&root, "1.0.0", OLD);
    fs::create_dir_all(root.join("data/profiles")).unwrap();
    fs::write(root.join("data/profiles/score.db"), b"scores").unwrap();
    fs::create_dir_all(root.join("resources/skins/mine")).unwrap();
    fs::write(root.join("resources/skins/mine/skin.json"), b"user skin").unwrap();
    fs::write(root.join("resources/fonts/font.ttf"), b"edited font").unwrap();
    fs::write(root.join("notes.txt"), b"user notes").unwrap();
    let archive = tarball(&temp.path().join("download"), "1.1.0", NEW);
    Fixture { _temp: temp, root, archive }
}

fn prepared(fixture: &Fixture) -> WorkDir {
    let work = new_work_dir(&fixture.root).unwrap();
    prepare(&fixture.root, &fixture.archive, &work.path, "1.1.0", || Ok(())).unwrap();
    work
}

fn ok_check(_: &Path, _: &str) -> Result<()> {
    Ok(())
}

fn interrupt_during_check(fixture: &Fixture) -> WorkDir {
    let root = &fixture.root;
    let work = prepared(fixture);
    let result = std::panic::catch_unwind(|| {
        apply(root, &work.path, |_, _| panic!("simulated crash"), |_| Ok(()))
    });
    assert!(result.is_err());
    assert_eq!(apply::pending_complete(root).unwrap(), Some(false));
    work
}

fn recovery_dir(work: &Path) -> PathBuf {
    work.with_file_name(format!("recovered-{}", work.file_name().unwrap().to_str().unwrap()))
}

#[test]
fn rollback_restores_files_added_after_the_new_package_was_installed() {
    let fixture = fixture();
    let root = &fixture.root;
    let work = interrupt_during_check(&fixture);
    let extra = "resources/skins/after-crash.json";
    fs::write(root.join(extra), b"added while stopped").unwrap();
    fs::write(root.join("share/notes.txt"), b"notes").unwrap();
    fs::write(root.join("resources/skins/mine/skin.json"), b"edited user skin").unwrap();

    assert_eq!(recover(root).unwrap(), Some(Recovered::RolledBack));
    assert_eq!(read(root, extra), b"added while stopped");
    assert_eq!(read(root, "resources/skins/mine/skin.json"), b"edited user skin");
    assert_eq!(read(root, "share/notes.txt"), b"notes");
    assert!(!root.join("share/doc.txt").exists());
    assert!(!work.path.exists());
}

#[test]
fn rollback_saves_an_extra_file_if_the_old_directory_is_read_only() {
    let fixture = fixture();
    let root = &fixture.root;
    let parent = root.join("resources/skins/default");
    let permissions = fs::metadata(&parent).unwrap().permissions();
    fs::set_permissions(&parent, fs::Permissions::from_mode(0o555)).unwrap();
    if writable(&parent) {
        // A privileged process can still write here.
        fs::set_permissions(&parent, permissions).unwrap();
        return;
    }
    let work = interrupt_during_check(&fixture);
    let extra = "resources/skins/default/extra.txt";
    fs::write(root.join(extra), b"created by the new version").unwrap();

    let result = recover(root);
    fs::set_permissions(&parent, permissions).unwrap();
    assert_eq!(result.unwrap(), Some(Recovered::RolledBack));
    assert!(!pending_update(root).unwrap());
    assert!(!work.path.exists());
    assert!(!root.join(extra).exists());
    assert_eq!(read(&recovery_dir(&work.path), extra), b"created by the new version");
    assert_eq!(recover(root).unwrap(), None);
}

#[test]
fn rollback_saves_an_extra_file_when_the_old_parent_cannot_be_opened_for_sync() {
    let fixture = fixture();
    let root = &fixture.root;
    let work = interrupt_during_check(&fixture);
    let extra = "resources/skins/default/extra.txt";
    fs::write(root.join(extra), b"added during the update").unwrap();
    let dir = "resources/skins/default";
    let backup = work.path.join("backup").join(dir);
    let permissions = fs::metadata(&backup).unwrap().permissions();
    fs::set_permissions(&backup, fs::Permissions::from_mode(0o333)).unwrap();
    if fs::File::open(&backup).is_ok() {
        // A privileged process may still be able to open the directory for sync.
        fs::set_permissions(&backup, permissions).unwrap();
        return;
    }
    assert!(writable(&backup));

    let result = recover(root);
    fs::set_permissions(root.join(dir), permissions).unwrap();
    assert_eq!(result.unwrap(), Some(Recovered::RolledBack));
    assert!(!pending_update(root).unwrap());
    assert!(!work.path.exists());
    assert!(!root.join(extra).exists());
    assert_eq!(read(&recovery_dir(&work.path), extra), b"added during the update");
    assert_eq!(recover(root).unwrap(), None);
}

#[test]
fn rollback_preserves_saves_through_open_descriptors_even_after_the_tree_was_checked() {
    use std::io::Write;
    use std::os::fd::AsRawFd;

    let fixture = fixture();
    let root = &fixture.root;
    let work = interrupt_during_check(&fixture);
    let resources = fs::File::open(root.join("resources")).unwrap();
    let notes = fs::File::options().write(true).open(root.join("README.md")).unwrap();
    let held = PathBuf::from(format!("/proc/self/fd/{}", resources.as_raw_fd()));
    let journal = root.join("updater/active.json");
    let original = fs::read(&journal).unwrap();
    fs::write(root.join("share/my-notes.txt"), b"new directory").unwrap();
    assert_eq!(recover(root).unwrap(), Some(Recovered::RolledBack));
    assert_eq!(read(root, "share/my-notes.txt"), b"new directory");
    // Recreate a stop after saving the tree and before clearing the journal.
    fs::create_dir_all(&work.path).unwrap();
    fs::write(&journal, original).unwrap();
    assert_eq!(recover(root).unwrap(), Some(Recovered::RolledBack));
    assert_eq!(read(root, "share/my-notes.txt"), b"new directory");
    drop(work.lease);
    prune_stale_jobs(root).unwrap();

    // A program can keep the directory as its working directory or keep
    // editing the same file even after the helper finishes recovery.
    fs::write(held.join("new-notes.txt"), b"late addition").unwrap();
    notes.set_len(0).unwrap();
    (&notes).write_all(b"late edit").unwrap();
    notes.sync_all().unwrap();
    let kept = recovery_dir(&work.path).join("remaining").join(package_dir_name("1.1.0"));
    assert_eq!(read(&kept, "resources/new-notes.txt"), b"late addition");
    assert_eq!(read(&kept, "README.md"), b"late edit");
    assert_eq!(read(root, "README.md"), b"old readme");
}

#[test]
fn rollback_resumes_on_either_side_of_an_atomic_file_exchange() {
    use std::os::unix::fs::MetadataExt;
    for step in 0..=2 {
        let fixture = fixture();
        let root = &fixture.root;
        let work = interrupt_during_check(&fixture);
        let live = root.join("README.md");
        let saved = work.path.join("backup/README.md");
        let staged = work.path.join("stage").join(package_dir_name("1.1.0")).join("README.md");
        let editor = File::options().write(true).open(&live).unwrap();
        let marker = serde_json::json!({
            "name": "README.md", "installing": false, "inode": fs::metadata(&saved).unwrap().ino()
        });
        fs::write(work.path.join("exchange.json"), marker.to_string()).unwrap();
        if step >= 1 {
            fs::rename(&live, &staged).unwrap();
            fs::rename(&saved, &live).unwrap();
            if step == 1 {
                fs::rename(&staged, &saved).unwrap();
            }
            // Another atomic editor save after the exchange must not cause
            // recovery to swap the live path a second time.
            fs::write(root.join("temp"), b"after restore").unwrap();
            fs::rename(root.join("temp"), &live).unwrap();
        }
        assert_eq!(recover(root).unwrap(), Some(Recovered::RolledBack));
        let expected: &[u8] = if step == 0 { b"old readme" } else { b"after restore" };
        assert_eq!(read(root, "README.md"), expected);
        let kept = recovery_dir(&work.path).join("remaining").join(package_dir_name("1.1.0"));
        assert_eq!(
            editor.metadata().unwrap().ino(),
            fs::metadata(kept.join("README.md")).unwrap().ino()
        );
        assert!(!pending_update(root).unwrap());
    }
}

#[test]
fn rollback_retains_both_saves_if_a_displaced_file_is_replaced_before_retry() {
    use std::io::Write;
    for directory in [false, true] {
        let fixture = fixture();
        let root = &fixture.root;
        let work = interrupt_during_check(&fixture);
        let live = root.join("README.md");
        let mut editor = File::options().write(true).open(&live).unwrap();
        // Recovery used to link the file here before replacing it with the backup.
        fs::create_dir(work.path.join("displaced")).unwrap();
        fs::hard_link(&live, work.path.join("displaced/README.md")).unwrap();
        if directory {
            fs::remove_file(&live).unwrap();
            fs::create_dir(&live).unwrap();
            fs::write(live.join("mine"), b"second save").unwrap();
        } else {
            fs::write(root.join("temp"), b"second save").unwrap();
            fs::rename(root.join("temp"), &live).unwrap();
        }
        assert_eq!(recover(root).unwrap(), Some(Recovered::RolledBack));
        editor.set_len(0).unwrap();
        editor.write_all(b"late save").unwrap();
        let kept = recovery_dir(&work.path);
        assert_eq!(read(root, "README.md"), b"old readme");
        assert_eq!(read(&kept, "displaced/README.md"), b"late save");
        let name = if directory { "README.md/mine" } else { "README.md" };
        assert_eq!(read(&kept, name), b"second save");
        assert!(!pending_update(root).unwrap());
    }
}

#[test]
fn rollback_keeps_unreadable_package_branches_without_blocking_startup() {
    let fixture = fixture();
    let root = &fixture.root;
    let work = interrupt_during_check(&fixture);
    let parent = "resources/skins/default";
    fs::write(root.join(parent).join("mine"), b"inside").unwrap();
    fs::write(root.join("resources/skins/extra"), b"outside").unwrap();
    fs::set_permissions(root.join(parent), fs::Permissions::from_mode(0o111)).unwrap();
    let readable = fs::read_dir(root.join(parent)).is_ok();
    let result = recover(root);
    let kept =
        recovery_dir(&work.path).join("remaining").join(package_dir_name("1.1.0")).join(parent);
    if kept.exists() {
        fs::set_permissions(&kept, fs::Permissions::from_mode(0o755)).unwrap();
    }
    assert_eq!(result.unwrap(), Some(Recovered::RolledBack));
    assert_eq!(read(root, "resources/skins/extra"), b"outside");
    assert_eq!(read(root, "resources/skins/default/skin.json"), b"old skin");
    assert_eq!(read(&if readable { root.join(parent) } else { kept }, "mine"), b"inside");
    assert!(!pending_update(root).unwrap());
}

#[test]
fn rollback_identifies_a_read_only_directory_blocking_the_restore_of_a_file() {
    let fixture = fixture();
    let root = &fixture.root;
    let work = interrupt_during_check(&fixture);
    let readme = root.join("README.md");
    fs::remove_file(&readme).unwrap();
    fs::create_dir(&readme).unwrap();
    fs::write(readme.join("mine"), b"notes").unwrap();
    fs::set_permissions(&readme, fs::Permissions::from_mode(0o555)).unwrap();
    if !writable(&readme) {
        let error = recover(root).unwrap_err();
        assert!(pending_update(root).unwrap());
        assert!(format!("{error:#}").contains(&readme.display().to_string()), "{error:#}");
        assert!(format!("{error:#}").contains("retry"), "{error:#}");
    }
    fs::set_permissions(&readme, fs::Permissions::from_mode(0o755)).unwrap();
    assert_eq!(recover(root).unwrap(), Some(Recovered::RolledBack));
    assert_eq!(read(&recovery_dir(&work.path), "README.md/mine"), b"notes");
    assert_eq!(read(root, "README.md"), b"old readme");
}

#[test]
fn rollback_restores_names_that_cannot_occur_in_the_utf8_manifest() {
    use std::os::unix::ffi::OsStrExt;
    let fixture = fixture();
    let root = &fixture.root;
    let _work = interrupt_during_check(&fixture);
    let skin = root.join("resources/skins").join(std::ffi::OsStr::from_bytes(b"\x95\x88\x96\xca"));
    fs::create_dir(&skin).unwrap();
    fs::write(skin.join("skin.json"), b"cp932").unwrap();
    assert_eq!(recover(root).unwrap(), Some(Recovered::RolledBack));
    assert_eq!(read(&skin, "skin.json"), b"cp932");
}

#[test]
fn rollback_saves_a_recreated_top_level_file_retired_by_the_new_release() {
    let fixture = fixture();
    let root = &fixture.root;
    let mut old = OLD.to_vec();
    old.push(("LICENSE", Item::File(b"old license")));
    fs::write(root.join("LICENSE"), b"old license").unwrap();
    fs::write(root.join(MANIFEST), manifest_json("1.0.0", &old).to_string()).unwrap();
    let work = interrupt_during_check(&fixture);
    assert!(!root.join("LICENSE").exists());
    fs::write(root.join("LICENSE"), b"user addition").unwrap();

    assert_eq!(recover(root).unwrap(), Some(Recovered::RolledBack));
    assert_eq!(read(root, "LICENSE"), b"old license");
    assert_eq!(read(&recovery_dir(&work.path), "LICENSE"), b"user addition");
    assert!(!pending_update(root).unwrap());
}

#[test]
fn failed_restoration_does_not_leave_empty_package_parents_blocking_retry() {
    for parent in ["share", "resources/skins/modern/preset"] {
        let mut fixture = fixture();
        let root = &fixture.root;
        let mut files = NEW.to_vec();
        files.push(("resources/skins/modern/preset/default.json", Item::File(b"bundled")));
        fixture.archive = tarball(&fixture._temp.path().join("with-preset"), "1.1.0", &files);
        let work = interrupt_during_check(&fixture);
        let extra = Path::new(parent).join("mine");
        let skin = root.join(&extra);
        fs::create_dir(&skin).unwrap();
        fs::write(skin.join("skin.json"), b"saved").unwrap();
        fs::set_permissions(&skin, fs::Permissions::from_mode(0o555)).unwrap();
        let privileged = writable(&skin);
        assert_eq!(recover(root).unwrap(), Some(Recovered::RolledBack));
        if privileged {
            fs::set_permissions(&skin, fs::Permissions::from_mode(0o755)).unwrap();
            continue;
        }
        let rescued =
            recovery_dir(&work.path).join("remaining").join(package_dir_name("1.1.0")).join(&extra);
        fs::set_permissions(&rescued, fs::Permissions::from_mode(0o755)).unwrap();
        assert_eq!(read(&rescued, "skin.json"), b"saved");
        assert!(!root.join(parent).exists(), "left an empty {parent}");
        assert!(root.join("resources/skins").is_dir());
        let retry = prepared(&fixture);
        apply(root, &retry.path, ok_check, |_| Ok(())).unwrap();
        assert_eq!(BuildManifest::read(root).unwrap().version, "1.1.0");
        assert_eq!(read(&rescued, "skin.json"), b"saved");
    }
}

#[test]
fn rollback_keeps_read_only_additions_with_their_original_permissions() {
    let fixture = fixture();
    let root = &fixture.root;
    let work = interrupt_during_check(&fixture);
    let extra = "resources/skins/readonly";
    let skin = root.join(extra);
    fs::create_dir(&skin).unwrap();
    fs::write(skin.join("skin.json"), b"read only skin").unwrap();
    fs::set_permissions(&skin, fs::Permissions::from_mode(0o555)).unwrap();
    let privileged = writable(&skin);

    assert_eq!(recover(root).unwrap(), Some(Recovered::RolledBack));
    assert!(!pending_update(root).unwrap());
    assert_eq!(read(root, "resources/skins/mine/skin.json"), b"user skin");
    let kept = if privileged {
        skin
    } else {
        recovery_dir(&work.path).join("remaining").join(package_dir_name("1.1.0")).join(extra)
    };
    assert_eq!(fs::metadata(&kept).unwrap().permissions().mode() & 0o777, 0o555);
    assert_eq!(read(&kept, "skin.json"), b"read only skin");
    fs::set_permissions(&kept, fs::Permissions::from_mode(0o755)).unwrap();
    assert_eq!(recover(root).unwrap(), None);
}

#[test]
fn rollback_preserves_a_carried_skin_renamed_during_the_interruption() {
    let fixture = fixture();
    let root = &fixture.root;
    let work = interrupt_during_check(&fixture);
    let old = root.join("resources/skins/mine");
    fs::rename(&old, root.join("resources/skins/renamed")).unwrap();
    assert_eq!(recover(root).unwrap(), Some(Recovered::RolledBack));
    assert!(!old.exists());
    assert_eq!(read(root, "resources/skins/renamed/skin.json"), b"user skin");
    assert!(!work.path.exists());
    assert!(!pending_update(root).unwrap());
    assert_eq!(recover(root).unwrap(), None);
    let Startup::Running { notice: Some(notice), .. } = startup(root, "1.0.0", false).unwrap()
    else {
        panic!("expected a rollback notice");
    };
    assert!(notice.message.contains("renamed or removed: resources/skins/mine"));
}

#[test]
fn the_recovery_notice_survives_a_second_stop_when_the_journal_is_removed() {
    let fixture = fixture();
    let root = &fixture.root;
    let work = interrupt_during_check(&fixture);
    let recovered = recovery_dir(&work.path);
    fs::write(root.join("README.md"), b"edited while stopped").unwrap();
    fs::rename(root.join("resources/skins/mine"), root.join("resources/skins/renamed")).unwrap();
    let interrupted = std::panic::catch_unwind(|| {
        apply::recover_with_details(root, &mut String::new(), |journal| {
            fs::remove_file(journal)?;
            panic!("stopped immediately after clearing active.json")
        })
    });
    assert!(interrupted.is_err());
    assert!(!pending_update(root).unwrap());
    drop(work.lease);
    assert_eq!(recover(root).unwrap(), None);
    let Startup::Running { notice: Some(notice), .. } = startup(root, "1.0.0", false).unwrap()
    else {
        panic!("missing recovery notice after a second stop");
    };
    assert_eq!(notice.kind, NoticeKind::Failed);
    assert!(notice.message.contains(&recovered.display().to_string()));
    assert!(notice.message.contains("resources/skins/mine"));
    assert_eq!(read(&recovered, "README.md"), b"edited while stopped");
    assert_eq!(read(root, "resources/skins/renamed/skin.json"), b"user skin");
}

#[test]
fn rollback_keeps_the_rescue_notice_when_the_usual_notice_cannot_be_written() {
    let fixture = fixture();
    let root = &fixture.root;
    let work = interrupt_during_check(&fixture);
    fs::write(root.join("README.md"), b"edited while stopped").unwrap();
    fs::rename(root.join("resources/skins/mine"), root.join("resources/skins/renamed")).unwrap();
    fs::create_dir(root.join("updater/notice.new")).unwrap();
    assert_eq!(recover(root).unwrap(), Some(Recovered::RolledBack));
    drop(work.lease);
    assert!(!pending_update(root).unwrap());
    let Startup::Running { notice: Some(notice), .. } = startup(root, "1.0.0", false).unwrap()
    else {
        panic!("recovery finished without saving the rescue location");
    };
    let recovered = recovery_dir(&work.path);
    assert!(notice.message.contains(&recovered.display().to_string()));
    assert!(notice.message.contains("resources/skins/mine"));
    assert_eq!(read(&recovered, "README.md"), b"edited while stopped");
    assert!(root.join("updater/notice.new").is_dir());
    assert!(matches!(
        startup(root, "1.0.0", false).unwrap(),
        Startup::Running { notice: None, .. }
    ));
}

#[test]
fn rollback_reports_all_renamed_entries_and_keeps_large_lists_readable() {
    for count in [2, 360] {
        let fixture = fixture();
        let root = &fixture.root;
        let names: Vec<_> =
            (0..count).map(|i| format!("resources/skins/{i:03}-{}", "譜".repeat(63))).collect();
        for name in &names {
            fs::write(root.join(name), b"skin").unwrap();
        }
        let work = interrupt_during_check(&fixture);
        for (i, name) in names.iter().enumerate() {
            fs::rename(root.join(name), root.join(format!("resources/skins/new{i}"))).unwrap();
        }
        let recovered = recovery_dir(&work.path);
        fs::create_dir_all(&recovered).unwrap();
        fs::write(recovered.join("missing-entries.json"), b"previous report").unwrap();
        assert_eq!(recover(root).unwrap(), Some(Recovered::RolledBack));
        assert!(!pending_update(root).unwrap());
        let Startup::Running { notice: Some(notice), .. } = startup(root, "1.0.0", false).unwrap()
        else {
            panic!("expected a readable rollback notice")
        };
        assert!(
            notice.message.contains(&format!("{count} user entries renamed or removed")),
            "{}",
            notice.message
        );
        assert!(notice.message.contains(&names[0]));
        assert_eq!(read(&recovered, "missing-entries.json"), b"previous report");
        if count == 2 {
            assert!(notice.message.contains(&names[1]));
        } else {
            assert!(serde_json::to_vec(&names).unwrap().len() > 64 * 1024);
            assert!(notice.message.contains("missing-entries-1.json"));
            let list: Vec<String> =
                serde_json::from_slice(&read(&recovered, "missing-entries-1.json")).unwrap();
            assert_eq!(list, names);
        }
        for i in 0..count {
            assert_eq!(read(root, &format!("resources/skins/new{i}")), b"skin");
        }
    }
}

#[test]
fn rollback_rescues_a_directory_in_place_of_a_top_level_file_even_after_retry() {
    for interrupted in [false, true] {
        let fixture = fixture();
        let root = &fixture.root;
        let work = interrupt_during_check(&fixture);
        let readme = root.join("README.md");
        fs::remove_file(&readme).unwrap();
        fs::create_dir(&readme).unwrap();
        fs::write(readme.join("mine.txt"), b"my notes").unwrap();
        if interrupted {
            fs::create_dir(work.path.join("displaced")).unwrap();
            fs::rename(&readme, work.path.join("displaced/README.md")).unwrap();
        }
        assert_eq!(recover(root).unwrap(), Some(Recovered::RolledBack));
        assert_eq!(read(root, "README.md"), b"old readme");
        assert_eq!(read(&recovery_dir(&work.path), "README.md/mine.txt"), b"my notes");
        assert!(!pending_update(root).unwrap());
        assert_eq!(recover(root).unwrap(), None);
    }
}

#[test]
fn rollback_keeps_edits_and_collisions_outside_the_disposable_stage() {
    let fixture = fixture();
    let root = &fixture.root;
    let before = snapshot(root);
    let work = interrupt_during_check(&fixture);
    let edited = "resources/skins/default/skin.json";
    let collision = "resources/skins/default/old.png";
    fs::write(root.join(edited), b"my edits").unwrap();
    fs::write(root.join(collision), b"my replacement").unwrap();
    fs::write(root.join("README.md"), b"updated notes").unwrap();

    assert_eq!(recover(root).unwrap(), Some(Recovered::RolledBack));
    assert_eq!(snapshot(root), before);
    drop(work.lease);
    let kept = recovery_dir(&work.path);
    assert!(!work.path.exists());
    age(&kept);
    prune_stale_jobs(root).unwrap();
    assert_eq!(read(&kept, edited), b"my edits");
    assert_eq!(read(&kept, collision), b"my replacement");
    assert_eq!(read(&kept, "README.md"), b"updated notes");
    assert!(!kept.join("bin/bmz-player").exists());
    assert_eq!(recover(root).unwrap(), None);
}

#[test]
fn rollback_keeps_unverifiable_files_when_the_new_manifest_was_modified() {
    let fixture = fixture();
    let root = &fixture.root;
    let before = snapshot(root);
    let work = interrupt_during_check(&fixture);
    let extra = "resources/skins/after-crash.json";
    fs::write(root.join(extra), b"my skin").unwrap();
    fs::write(root.join(MANIFEST), b"modified").unwrap();
    assert_eq!(recover(root).unwrap(), Some(Recovered::RolledBack));
    assert_eq!(snapshot(root), before);
    let kept = recovery_dir(&work.path);
    assert_eq!(read(&kept, extra), b"my skin");
    assert_eq!(read(&kept, MANIFEST), b"modified");
}

#[test]
fn rollback_never_moves_carried_files_through_a_replaced_parent() {
    let fixture = fixture();
    let root = &fixture.root;
    let work = interrupt_during_check(&fixture);
    let external = fixture._temp.path().join("external");
    fs::create_dir_all(external.join("mine")).unwrap();
    fs::write(external.join("mine/skin.json"), b"other copy").unwrap();
    let skins = root.join("resources/skins");
    fs::rename(&skins, root.join("resources/saved-skins")).unwrap();
    std::os::unix::fs::symlink(&external, &skins).unwrap();

    let error = recover(root).unwrap_err();
    assert!(error.to_string().contains("parent directory"), "{error:#}");
    assert!(pending_update(root).unwrap());
    assert_eq!(read(&external, "mine/skin.json"), b"other copy");
    let staged = work.path.join("stage").join(package_dir_name("1.1.0")).join("resources");
    assert!(error.to_string().contains(&staged.join("skins").display().to_string()));
    assert_eq!(read(&staged, "saved-skins/mine/skin.json"), b"user skin");
    fs::remove_file(staged.join("skins")).unwrap();
    fs::rename(staged.join("saved-skins"), staged.join("skins")).unwrap();

    let saved = root.join("resources/saved-skins");
    fs::rename(&skins, &saved).unwrap();
    std::os::unix::fs::symlink(&external, &skins).unwrap();
    let error = recover(root).unwrap_err();
    assert!(error.to_string().contains(&skins.display().to_string()), "{error:#}");
    assert!(pending_update(root).unwrap());
    assert_eq!(read(&external, "mine/skin.json"), b"other copy");
    fs::remove_file(&skins).unwrap();
    fs::rename(saved, &skins).unwrap();
    assert_eq!(recover(root).unwrap(), Some(Recovered::RolledBack));
    assert_eq!(read(root, "resources/skins/mine/skin.json"), b"user skin");
}

#[test]
fn rollback_can_resume_after_restoring_the_old_top_level_files() {
    let fixture = fixture();
    let root = &fixture.root;
    let work = interrupt_during_check(&fixture);
    // Simulate a second interruption after the old manifest was put back.
    fs::create_dir(work.path.join("displaced")).unwrap();
    fs::rename(root.join(MANIFEST), work.path.join("displaced").join(MANIFEST)).unwrap();
    fs::rename(work.path.join("backup").join(MANIFEST), root.join(MANIFEST)).unwrap();
    let extra = "resources/skins/after-crash.json";
    fs::write(root.join(extra), b"added while stopped").unwrap();

    assert_eq!(recover(root).unwrap(), Some(Recovered::RolledBack));
    assert_eq!(read(root, extra), b"added while stopped");
    assert_eq!(BuildManifest::read(root).unwrap().version, "1.0.0");
    assert!(!work.path.exists());
}

fn read(root: &Path, path: &str) -> Vec<u8> {
    fs::read(root.join(path)).unwrap()
}

#[test]
fn manifest_rejects_paths_outside_the_package_files() {
    let check = |files: &[(&str, Item<'_>)]| {
        serde_json::from_value::<BuildManifest>(manifest_json("1.0.0", files)).unwrap().validate()
    };
    assert!(check(OLD).is_ok());
    for path in ["data/config.toml", "updater/job", "build-manifest.json", "a/../b", "/abs", "a//b"]
    {
        assert!(check(&[(path, Item::File(b"x"))]).is_err(), "{path}");
    }
    assert!(check(&[("lib/a", Item::Link("/usr/lib/a"))]).is_err());
    assert!(check(&[("lib/a", Item::Link("../../a"))]).is_err());
    assert!(check(&[("lib/a", Item::Link("../bin/a"))]).is_ok());
    assert!(check(&[("a", Item::File(b"x")), ("a/b", Item::File(b"y"))]).is_err());
    let mut manifest =
        serde_json::from_value::<BuildManifest>(manifest_json("1.0.0", OLD)).unwrap();
    manifest.target = "aarch64-unknown-linux-gnu".into();
    assert!(manifest.validate().is_err());
}

#[test]
fn extract_checks_every_entry_against_the_manifest() {
    let temp = tempfile::tempdir().unwrap();
    let archive = tarball(temp.path(), "1.1.0", NEW);
    let extracted = extract(&archive, &temp.path().join("stage"), "1.1.0", || Ok(())).unwrap();
    assert_eq!(extracted.manifest.version, "1.1.0");
    assert_eq!(read(&extracted.root, "bin/bmz-player"), b"new app");
    let mode = fs::metadata(extracted.root.join("bin/bmz-player")).unwrap().permissions().mode();
    assert_eq!(mode & 0o7777, 0o755);
    let mode = fs::metadata(extracted.root.join("README.md")).unwrap().permissions().mode();
    assert_eq!(mode & 0o7777, 0o644);
    assert_eq!(
        fs::read_link(extracted.root.join("lib/libfoo.so")).unwrap(),
        Path::new("libfoo.so.2")
    );

    // The version names the directory inside the archive.
    assert!(extract(&archive, &temp.path().join("other"), "1.2.0", || Ok(())).is_err());

    // A file that the manifest does not list.
    let source = temp.path().join("source").join(package_dir_name("1.1.0"));
    fs::write(source.join("resources/extra.txt"), b"extra").unwrap();
    let extra = archive_from(temp.path(), "extra");
    let error = extract(&extra, &temp.path().join("stage-extra"), "1.1.0", || Ok(())).unwrap_err();
    assert!(format!("{error:#}").contains("resources/extra.txt"), "{error:#}");
    fs::remove_file(source.join("resources/extra.txt")).unwrap();

    // An empty directory that the manifest does not imply.
    fs::create_dir(source.join("resources/empty")).unwrap();
    let empty = archive_from(temp.path(), "empty");
    let error = extract(&empty, &temp.path().join("stage-empty"), "1.1.0", || Ok(())).unwrap_err();
    assert!(format!("{error:#}").contains("resources/empty"), "{error:#}");
    fs::remove_dir(source.join("resources/empty")).unwrap();

    // Changed content and a lost executable bit.
    fs::write(source.join("README.md"), b"tampered").unwrap();
    let tampered = archive_from(temp.path(), "tampered");
    assert!(extract(&tampered, &temp.path().join("stage-tampered"), "1.1.0", || Ok(())).is_err());
    fs::write(source.join("README.md"), b"new readme").unwrap();
    fs::set_permissions(source.join("bin/bmz-player"), fs::Permissions::from_mode(0o644)).unwrap();
    let mode = archive_from(temp.path(), "mode");
    assert!(extract(&mode, &temp.path().join("stage-mode"), "1.1.0", || Ok(())).is_err());
}

fn archive_from(dir: &Path, name: &str) -> PathBuf {
    archive(&dir.join("source"), &package_dir_name("1.1.0"), &dir.join(format!("{name}.tar.gz")))
}

#[test]
fn extract_rejects_unsafe_entries() {
    let temp = tempfile::tempdir().unwrap();
    let top = package_dir_name("1.1.0");
    let build = |name: &str, add: &dyn Fn(&mut tar::Builder<Vec<u8>>)| {
        let mut builder = tar::Builder::new(Vec::new());
        add(&mut builder);
        let bytes = builder.into_inner().unwrap();
        let path = temp.path().join(format!("{name}.tar.gz"));
        let mut gzip = flate2::write::GzEncoder::new(
            File::create(&path).unwrap(),
            flate2::Compression::fast(),
        );
        std::io::Write::write_all(&mut gzip, &bytes).unwrap();
        gzip.finish().unwrap();
        path
    };
    let header = |kind: tar::EntryType, size: u64| {
        let mut header = tar::Header::new_gnu();
        header.set_entry_type(kind);
        header.set_size(size);
        header.set_mode(0o644);
        header
    };
    let outside = build("outside", &|builder| {
        let mut file = header(tar::EntryType::Regular, 1);
        builder.append_data(&mut file, "elsewhere/file", &b"x"[..]).unwrap();
    });
    let through_link = build("through-link", &|builder| {
        let mut link = header(tar::EntryType::Symlink, 0);
        builder.append_link(&mut link, format!("{top}/lib/escape"), "../bin").unwrap();
        let mut file = header(tar::EntryType::Regular, 1);
        builder.append_data(&mut file, format!("{top}/lib/escape/file"), &b"x"[..]).unwrap();
    });
    let fifo = build("fifo", &|builder| {
        let mut fifo = header(tar::EntryType::Fifo, 0);
        builder.append_data(&mut fifo, format!("{top}/lib/pipe"), &b""[..]).unwrap();
    });
    let reserved = build("reserved", &|builder| {
        let mut file = header(tar::EntryType::Regular, 1);
        builder.append_data(&mut file, format!("{top}/data/config.toml"), &b"x"[..]).unwrap();
    });
    for (name, path) in
        [("outside", outside), ("link", through_link), ("fifo", fifo), ("reserved", reserved)]
    {
        let stage = temp.path().join(format!("stage-{name}"));
        assert!(extract(&path, &stage, "1.1.0", || Ok(())).is_err(), "{name}");
        assert!(!stage.join(&top).join("bin/file").exists());
    }
}

#[test]
fn extract_copies_hard_links() {
    let temp = tempfile::tempdir().unwrap();
    let source = temp.path().join("source");
    let top = package_dir_name("1.1.0");
    let files = [("lib/a.so", Item::File(b"shared")), ("lib/b.so", Item::File(b"shared"))];
    write_package(&source.join(&top), "1.1.0", &files);
    fs::remove_file(source.join(&top).join("lib/b.so")).unwrap();
    fs::hard_link(source.join(&top).join("lib/a.so"), source.join(&top).join("lib/b.so")).unwrap();
    let mut builder = tar::Builder::new(flate2::write::GzEncoder::new(
        File::create(temp.path().join("links.tar.gz")).unwrap(),
        flate2::Compression::fast(),
    ));
    builder.sparse(false);
    let mut directory = tar::Header::new_gnu();
    directory.set_entry_type(tar::EntryType::Directory);
    directory.set_mode(0o755);
    directory.set_size(0);
    builder.append_data(&mut directory, format!("{top}/"), &b""[..]).unwrap();
    for name in [MANIFEST, "lib/a.so"] {
        builder
            .append_path_with_name(source.join(&top).join(name), format!("{top}/{name}"))
            .unwrap();
    }
    let mut link = tar::Header::new_gnu();
    link.set_entry_type(tar::EntryType::Link);
    link.set_size(0);
    link.set_mode(0o644);
    builder.append_link(&mut link, format!("{top}/lib/b.so"), format!("{top}/lib/a.so")).unwrap();
    builder.into_inner().unwrap().finish().unwrap();
    let extracted =
        extract(&temp.path().join("links.tar.gz"), &temp.path().join("stage"), "1.1.0", || Ok(()))
            .unwrap();
    assert_eq!(read(&extracted.root, "lib/b.so"), b"shared");
}

#[test]
fn update_replaces_package_files_and_keeps_user_files() {
    let fixture = fixture();
    let work = prepared(&fixture);
    let mut checked = None;
    let applied = apply(
        &fixture.root,
        &work.path,
        |root, version| {
            checked = Some((read(root, "bin/bmz-player"), version.to_owned()));
            Ok(())
        },
        |_| Ok(()),
    )
    .unwrap();
    assert_eq!(checked, Some((b"new app".to_vec(), "1.1.0".to_owned())));
    let root = &fixture.root;
    assert_eq!(BuildManifest::read(root).unwrap().version, "1.1.0");
    assert_eq!(read(root, "bin/bmz-player"), b"new app");
    assert_eq!(read(root, "bmz-player"), b"#!/bin/sh\nnew launcher\n");
    assert_eq!(fs::read_link(root.join("lib/libfoo.so")).unwrap(), Path::new("libfoo.so.2"));
    assert_eq!(read(root, "lib/libfoo.so"), b"new lib");
    assert!(!root.join("lib/libfoo.so.1").exists());
    assert!(!root.join("resources/skins/default/old.png").exists());
    assert_eq!(read(root, "resources/skins/default/new.png"), b"added");
    assert_eq!(read(root, "share/doc.txt"), b"new top-level directory");
    // The update replaces the edited bundled font, and keeps the edited copy.
    assert_eq!(read(root, "resources/fonts/font.ttf"), b"font");
    // User data, the user's skin and other files the package does not ship stay in place.
    assert_eq!(read(root, "data/profiles/score.db"), b"scores");
    assert_eq!(read(root, "resources/skins/mine/skin.json"), b"user skin");
    assert_eq!(read(root, "notes.txt"), b"user notes");

    assert_eq!(applied.from, "1.0.0");
    assert_eq!(applied.to, "1.1.0");
    assert_eq!(applied.kept, ["resources/fonts/font.ttf"]);
    let job = applied.job.unwrap();
    assert_eq!(read(&job, "backup/resources/fonts/font.ttf"), b"edited font");
    assert!(job.join("result.json").is_file());
    assert!(!job.join("stage").exists());
    assert!(!job.join("backup/bin").exists());
    assert!(!pending_update(root).unwrap());
    // A finished job keeps its result and is not pruned.
    prune_stale_jobs(root).unwrap();
    assert!(job.exists());
}

#[test]
fn an_unchanged_package_leaves_no_work_directory() {
    let fixture = fixture();
    fs::write(fixture.root.join("resources/fonts/font.ttf"), b"font").unwrap();
    let work = prepared(&fixture);
    let applied = apply(&fixture.root, &work.path, ok_check, |_| Ok(())).unwrap();
    assert!(applied.kept.is_empty());
    assert_eq!(applied.job, None);
    assert!(!work.path.exists());
}

#[test]
fn applying_keeps_a_file_restored_after_the_download() {
    let fixture = fixture();
    let root = &fixture.root;
    let file = root.join("README.md");
    fs::remove_file(&file).unwrap();
    let work = prepared(&fixture);
    fs::write(&file, b"restored after preparation").unwrap();
    let error = apply(root, &work.path, ok_check, |_| Ok(())).unwrap_err();
    assert!(format!("{error:#}").contains("README.md"));
    assert_eq!(fs::read(&file).unwrap(), b"restored after preparation");
    assert_eq!(BuildManifest::read(root).unwrap().version, "1.0.0");
    assert!(!pending_update(root).unwrap());
}

#[test]
fn applying_keeps_new_and_missing_top_level_files_restored_during_verification() {
    for name in ["README.md", "NEWS.md"] {
        let mut fixture = fixture();
        if name == "NEWS.md" {
            let mut new = NEW.to_vec();
            new.push((name, Item::File(b"distribution")));
            fixture.archive = tarball(&fixture._temp.path().join("extended"), "1.1.0", &new);
        } else {
            fs::remove_file(fixture.root.join(name)).unwrap();
        }
        let root = &fixture.root;
        let work = prepared(&fixture);
        let mut restored = false;
        let result =
            apply::apply_reporting(root, &work.path, ok_check, |_| Ok(()), &mut |progress| {
                if !restored && progress.stage == crate::progress::ApplyStage::Verifying {
                    fs::write(root.join(name), b"restored by sync").unwrap();
                    restored = true;
                }
            });
        assert!(restored);
        assert_eq!(read(root, name), b"restored by sync", "{name}");
        assert!(format!("{:#}", result.unwrap_err()).contains(name));
        assert_eq!(BuildManifest::read(root).unwrap().version, "1.0.0");
        assert!(!pending_update(root).unwrap());
    }
}

#[test]
fn applying_rechecks_the_directory_layout_after_verification() {
    let fixture = fixture();
    let root = &fixture.root;
    let work = prepared(&fixture);
    let mut moved = false;
    let result = apply::apply_reporting(root, &work.path, ok_check, |_| Ok(()), &mut |progress| {
        if !moved && progress.stage == crate::progress::ApplyStage::Verifying {
            let resources = root.join("resources");
            fs::rename(&resources, root.join("saved-resources")).unwrap();
            std::os::unix::fs::symlink("saved-resources", &resources).unwrap();
            moved = true;
        }
    });
    assert!(moved);
    assert!(format!("{:#}", result.unwrap_err()).contains("resources"));
    assert!(root.join("resources").is_symlink());
    assert_eq!(read(root, "saved-resources/skins/mine/skin.json"), b"user skin");
    assert_eq!(BuildManifest::read(root).unwrap().version, "1.0.0");
    assert!(!pending_update(root).unwrap());
    assert!(!work.path.join("backup").exists());
}

#[test]
fn a_synced_folder_replacement_during_verification_keeps_both_copies() {
    check_folder_replacement(crate::progress::ApplyStage::Verifying, "resources");
}

#[test]
fn a_synced_parent_replacement_before_the_first_move_keeps_both_copies() {
    check_folder_replacement(crate::progress::ApplyStage::Replacing, "resources/skins");
}

fn check_folder_replacement(when: crate::progress::ApplyStage, name: &str) {
    let fixture = fixture();
    let root = &fixture.root;
    let work = prepared(&fixture);
    let folder = root.join(name);
    let previous = root.join("previous");
    let skin = Path::new("resources/skins/mine/skin.json").strip_prefix(name).unwrap();
    let mut restored = false;
    let result = apply::apply_reporting(root, &work.path, ok_check, |_| Ok(()), &mut |progress| {
        if !restored && progress.stage == when {
            fs::rename(&folder, &previous).unwrap();
            let copy = folder.join(skin);
            fs::create_dir_all(copy.parent().unwrap()).unwrap();
            fs::write(copy, b"synced copy").unwrap();
            restored = true;
        }
    });
    assert!(restored);
    assert_eq!(fs::read(previous.join(skin)).unwrap(), b"user skin");
    assert_eq!(fs::read(folder.join(skin)).unwrap(), b"synced copy");
    assert!(format!("{:#}", result.unwrap_err()).contains(name));
    assert_eq!(BuildManifest::read(root).unwrap().version, "1.0.0");
    assert!(!pending_update(root).unwrap());
}

#[test]
fn deleted_and_recreated_folders_cannot_reuse_the_planned_inode() {
    use crate::progress::ApplyStage;
    use std::os::unix::fs::MetadataExt;
    for (stage, name) in
        [(ApplyStage::Verifying, "resources"), (ApplyStage::Replacing, "resources/skins")]
    {
        let fixture = fixture();
        let root = &fixture.root;
        let work = prepared(&fixture);
        let folder = root.join(name);
        let previous = root.join("previous");
        fs::create_dir(&previous).unwrap();
        let skin = Path::new("resources/skins/mine/skin.json").strip_prefix(name).unwrap();
        let mut restored = false;
        let result =
            apply::apply_reporting(root, &work.path, ok_check, |_| Ok(()), &mut |progress| {
                if restored || progress.stage != stage {
                    return;
                }
                let inode = fs::metadata(&folder).unwrap().ino();
                for entry in fs::read_dir(&folder).unwrap() {
                    let entry = entry.unwrap();
                    fs::rename(entry.path(), previous.join(entry.file_name())).unwrap();
                }
                fs::remove_dir(&folder).unwrap();
                fs::create_dir(&folder).unwrap();
                let copy = folder.join(skin);
                fs::create_dir_all(copy.parent().unwrap()).unwrap();
                fs::write(copy, b"synced").unwrap();
                fs::write(folder.join("extra.json"), b"new").unwrap();
                assert_ne!(fs::metadata(&folder).unwrap().ino(), inode, "{name}");
                restored = true;
            });
        assert!(restored);
        assert!(format!("{:#}", result.unwrap_err()).contains(name));
        assert_eq!(fs::read(previous.join(skin)).unwrap(), b"user skin");
        assert_eq!(fs::read(folder.join(skin)).unwrap(), b"synced");
        assert_eq!(read(&folder, "extra.json"), b"new");
        assert_eq!(BuildManifest::read(root).unwrap().version, "1.0.0");
        assert!(!pending_update(root).unwrap());
    }
}

#[test]
fn a_folder_replaced_after_the_last_carry_stays_in_the_live_package() {
    let fixture = fixture();
    let root = &fixture.root;
    let work = prepared(&fixture);
    let skins = root.join("resources/skins");
    let mut replaced = false;
    let result = apply(root, &work.path, ok_check, |_| {
        if !replaced && !skins.join("mine").exists() {
            fs::rename(&skins, root.join("previous"))?;
            fs::create_dir(&skins)?;
            fs::write(skins.join("extra.json"), b"new")?;
            replaced = true;
        }
        Ok(())
    });
    assert!(replaced);
    assert!(format!("{:#}", result.unwrap_err()).contains("resources/skins"));
    assert_eq!(read(&skins, "extra.json"), b"new");
    assert_eq!(read(&skins, "mine/skin.json"), b"user skin");
    assert_eq!(read(root, "previous/default/skin.json"), b"old skin");
    assert_eq!(BuildManifest::read(root).unwrap().version, "1.0.0");
    assert!(!pending_update(root).unwrap());
}

#[test]
fn a_save_after_the_last_carry_preserves_both_copies_for_recovery() {
    let fixture = fixture();
    let root = &fixture.root;
    let work = prepared(&fixture);
    let name = "resources/skins/mine";
    let live = root.join(name);
    let mut edited = false;
    let result = apply(root, &work.path, ok_check, |_| {
        if !edited && !live.exists() {
            fs::create_dir(&live)?;
            fs::write(live.join("skin.json"), b"saved again")?;
            edited = true;
        }
        Ok(())
    });
    assert!(edited && result.is_err());
    assert!(pending_update(root).unwrap());
    assert_eq!(read(&live, "skin.json"), b"saved again");
    assert_eq!(
        read(&work.path.join("stage").join(package_dir_name("1.1.0")).join(name), "skin.json"),
        b"user skin"
    );
    fs::rename(&live, root.join("latest")).unwrap();
    assert_eq!(recover(root).unwrap(), Some(Recovered::RolledBack));
    assert_eq!(read(&live, "skin.json"), b"user skin");
    assert_eq!(read(root, "latest/skin.json"), b"saved again");
    assert!(!pending_update(root).unwrap());
}

#[test]
fn a_new_file_in_a_different_branch_is_not_swallowed_by_the_backup() {
    let fixture = fixture();
    let root = &fixture.root;
    let work = prepared(&fixture);
    let extra = "resources/fonts/extra.ttf";
    let mut added = false;
    let result = apply(root, &work.path, ok_check, |_| {
        if !added && !root.join("resources/skins/mine").exists() {
            fs::write(root.join(extra), b"new font")?;
            added = true;
        }
        Ok(())
    });
    assert!(added);
    assert!(format!("{:#}", result.unwrap_err()).contains(extra));
    assert_eq!(read(root, extra), b"new font");
    assert_eq!(read(root, "resources/skins/mine/skin.json"), b"user skin");
    assert_eq!(BuildManifest::read(root).unwrap().version, "1.0.0");
    assert!(!pending_update(root).unwrap());
}

#[test]
fn saves_through_a_displaced_directory_are_detected_until_commit() {
    use std::os::fd::AsRawFd;

    for after_version in [false, true] {
        let fixture = fixture();
        let root = &fixture.root;
        let work = prepared(&fixture);
        // Like a terminal whose current directory predates the swap.
        let skins = File::open(root.join("resources/skins")).unwrap();
        let held = PathBuf::from(format!("/proc/self/fd/{}", skins.as_raw_fd()));
        let checked = std::cell::Cell::new(false);
        let mut saved = false;
        let result = apply(
            root,
            &work.path,
            |_, _| {
                checked.set(true);
                Ok(())
            },
            |_| {
                if !saved
                    && checked.get() == after_version
                    && work.path.join("backup/resources").exists()
                    && root.join("resources").exists()
                {
                    fs::write(held.join("extra.json"), b"new skin")?;
                    saved = true;
                }
                Ok(())
            },
        );
        assert!(saved);
        assert!(format!("{:#}", result.unwrap_err()).contains("resources/skins/extra.json"));
        assert_eq!(read(root, "resources/skins/extra.json"), b"new skin");
        assert_eq!(read(root, "resources/skins/mine/skin.json"), b"user skin");
        assert_eq!(BuildManifest::read(root).unwrap().version, "1.0.0");
        assert!(!pending_update(root).unwrap());
        assert_eq!(recover(root).unwrap(), None);
    }
}

#[test]
fn applying_never_replaces_a_top_level_file_restored_after_planning() {
    for name in ["NEWS.md", "README.md"] {
        let mut fixture = fixture();
        let root = &fixture.root;
        if name == "NEWS.md" {
            let mut new = NEW.to_vec();
            new.push((name, Item::File(b"distribution")));
            fixture.archive = tarball(&fixture._temp.path().join("extended"), "1.1.0", &new);
        } else {
            fs::remove_file(root.join(name)).unwrap();
        }
        let work = prepared(&fixture);
        let mut restored = false;
        let result = apply(root, &work.path, ok_check, |_| {
            if !restored && root.join("resources/skins/default/new.png").exists() {
                fs::write(root.join(name), b"restored by sync")?;
                restored = true;
            }
            Ok(())
        });
        assert!(restored);
        assert_eq!(read(root, name), b"restored by sync", "{name}");
        let error = result.unwrap_err();
        assert!(format!("{error:#}").contains(name), "{error:#}");
        assert_eq!(BuildManifest::read(root).unwrap().version, "1.0.0");
        assert!(!pending_update(root).unwrap());
    }
}

#[test]
fn applying_keeps_a_directory_recreated_before_its_replacement() {
    let fixture = fixture();
    let root = &fixture.root;
    let work = prepared(&fixture);
    let mut restored = false;
    let result = apply(root, &work.path, ok_check, |_| {
        if !restored && !root.join("resources").exists() {
            fs::create_dir(root.join("resources"))?;
            fs::write(root.join("resources/new.txt"), b"restored by sync")?;
            restored = true;
        }
        Ok(())
    });
    assert!(restored && result.is_err());
    assert!(!pending_update(root).unwrap());
    assert_eq!(read(root, "resources/skins/default/skin.json"), b"old skin");
    assert_eq!(read(root, "resources/skins/mine/skin.json"), b"user skin");
    assert_eq!(read(&recovery_dir(&work.path), "resources/new.txt"), b"restored by sync");
}

#[test]
fn a_user_file_where_the_new_version_adds_one_stops_before_any_change() {
    let fixture = fixture();
    fs::write(fixture.root.join("resources/skins/default/new.png"), b"user image").unwrap();
    let before = snapshot(&fixture.root);
    let work = new_work_dir(&fixture.root).unwrap();
    let error =
        prepare(&fixture.root, &fixture.archive, &work.path, "1.1.0", || Ok(())).unwrap_err();
    assert!(format!("{error:#}").contains("resources/skins/default/new.png"), "{error:#}");
    assert_eq!(snapshot(&fixture.root), before);

    let fixture = fixture_with_top_level_clash();
    let work = new_work_dir(&fixture.root).unwrap();
    assert!(prepare(&fixture.root, &fixture.archive, &work.path, "1.1.0", || Ok(())).is_err());
}

fn fixture_with_top_level_clash() -> Fixture {
    let fixture = fixture();
    fs::create_dir(fixture.root.join("share")).unwrap();
    fixture
}

#[test]
fn update_refuses_older_versions_and_symlinked_package_directories() {
    let fixture = fixture();
    let work = new_work_dir(&fixture.root).unwrap();
    assert!(prepare(&fixture.root, &fixture.archive, &work.path, "0.9.0", || Ok(())).is_err());

    let fixture = self::fixture();
    let resources = fixture.root.join("resources");
    let elsewhere = fixture._temp.path().join("resources-elsewhere");
    fs::rename(&resources, &elsewhere).unwrap();
    std::os::unix::fs::symlink(&elsewhere, &resources).unwrap();
    let work = new_work_dir(&fixture.root).unwrap();
    let error =
        prepare(&fixture.root, &fixture.archive, &work.path, "1.1.0", || Ok(())).unwrap_err();
    assert!(format!("{error:#}").contains("resources"), "{error:#}");
}

#[test]
fn unsupported_no_replace_is_reported_without_leaving_probe_files() {
    let work = tempfile::tempdir().unwrap();
    for code in [libc::ENOSYS, libc::EINVAL, libc::EOPNOTSUPP] {
        let error = apply::check_restore_support(work.path(), |from, to| {
            assert!(from.is_dir() && !to.exists());
            Err(std::io::Error::from_raw_os_error(code))
        })
        .unwrap_err();
        assert!(error.to_string().contains("update manually"));
        assert_eq!(error.downcast_ref::<std::io::Error>().unwrap().raw_os_error(), Some(code));
        assert_eq!(fs::read_dir(work.path()).unwrap().count(), 0);
    }
}

#[test]
fn rollback_support_is_required_even_without_user_files_at_planning_time() {
    let fixture = fixture();
    let root = &fixture.root;
    fs::remove_dir_all(root.join("resources/skins/mine")).unwrap();
    let before = snapshot(root);
    for during_prepare in [true, false] {
        let work = if during_prepare { new_work_dir(root).unwrap() } else { prepared(&fixture) };
        // Simulate a failed no-replace probe. A file could be edited during
        // the startup check even though no user entries need carrying now.
        fs::create_dir(work.path.join("restore-probe-moved")).unwrap();
        let error = if during_prepare {
            prepare(root, &fixture.archive, &work.path, "1.1.0", || Ok(())).unwrap_err()
        } else {
            apply(root, &work.path, ok_check, |_| panic!("started moving files")).unwrap_err()
        };
        assert!(format!("{error:#}").contains("RENAME_NOREPLACE"), "{error:#}");
        assert!(!work.path.join("backup").exists());
        assert!(!pending_update(root).unwrap());
        assert_eq!(snapshot(root), before);
    }
}

#[test]
fn failed_restore_probe_stops_before_the_journal_or_the_first_move() {
    let fixture = fixture();
    let root = &fixture.root;
    let before = snapshot(root);
    let work = prepared(&fixture);
    // The destination of a no-replace rename is already occupied.
    let occupied = work.path.join("restore-probe-moved");
    fs::create_dir(&occupied).unwrap();
    let error = apply(root, &work.path, ok_check, |_| panic!("started moving files")).unwrap_err();
    assert!(format!("{error:#}").contains("RENAME_NOREPLACE"), "{error:#}");
    assert!(occupied.is_dir());
    assert!(!work.path.join("restore-probe").exists());
    assert!(!work.path.join("backup").exists());
    assert!(!pending_update(root).unwrap());
    assert_eq!(snapshot(root), before);
}

#[test]
fn every_failure_before_commit_restores_the_previous_version() {
    for step in 0..32 {
        let fixture = fixture();
        let before = snapshot(&fixture.root);
        let work = prepared(&fixture);
        let result = apply(&fixture.root, &work.path, ok_check, |current| {
            if current == step {
                anyhow::bail!("simulated failure");
            }
            Ok(())
        });
        let Err(error) = result else {
            // Past the last step, the update completes.
            assert!(step > 10, "{step}");
            return;
        };
        assert!(format!("{error:#}").contains("previous version was restored"), "{error:#}");
        assert_eq!(snapshot(&fixture.root), before, "step {step}");
        assert!(!pending_update(&fixture.root).unwrap());
        assert!(!work.path.exists());
    }
    panic!("the update never completed");
}

#[test]
fn a_failed_check_of_the_new_version_restores_the_previous_version() {
    let fixture = fixture();
    let before = snapshot(&fixture.root);
    let work = prepared(&fixture);
    let error = apply(&fixture.root, &work.path, |_, _| anyhow::bail!("loader error"), |_| Ok(()))
        .unwrap_err();
    assert!(format!("{error:#}").contains("loader error"), "{error:#}");
    assert_eq!(snapshot(&fixture.root), before);
}

#[test]
fn recovery_after_an_interruption_restores_one_version_at_every_step() {
    let mut rolled_back = 0;
    let mut completed = 0;
    for step in 0.. {
        let fixture = fixture();
        let before = snapshot(&fixture.root);
        let work = prepared(&fixture);
        let outcome = std::panic::catch_unwind(|| {
            apply(&fixture.root, &work.path, ok_check, |current| {
                assert!(current != step, "simulated termination");
                Ok(())
            })
        });
        if outcome.is_ok() {
            break;
        }
        assert!(pending_update(&fixture.root).unwrap());
        if apply::pending_complete(&fixture.root).unwrap() == Some(true) {
            // Committed: only the cleanup is left, and the new version stays.
            let recovered = recover(&fixture.root).unwrap();
            assert_eq!(recovered, Some(Recovered::Completed { warning: None }), "step {step}");
            assert_eq!(BuildManifest::read(&fixture.root).unwrap().version, "1.1.0");
            assert_eq!(read(&fixture.root, "resources/skins/mine/skin.json"), b"user skin");
            completed += 1;
        } else {
            assert_eq!(recover(&fixture.root).unwrap(), Some(Recovered::RolledBack));
            assert_eq!(snapshot(&fixture.root), before, "step {step}");
            rolled_back += 1;
        }
        assert_eq!(recover(&fixture.root).unwrap(), None);
    }
    assert!(rolled_back > 10, "{rolled_back}");
    assert!(completed >= 3, "{completed}");
}

#[test]
fn files_changed_after_the_download_stay_in_the_backup() {
    let fixture = fixture();
    let work = prepared(&fixture);
    let root = &fixture.root;
    // Edits made while the update dialog was open: the same size, another symlink target,
    // another mode.
    fs::write(root.join("resources/skins/default/skin.json"), b"OLD SKIN").unwrap();
    fs::remove_file(root.join("lib/libfoo.so")).unwrap();
    std::os::unix::fs::symlink("libfoo.so.0", root.join("lib/libfoo.so")).unwrap();
    fs::set_permissions(root.join("README.md"), fs::Permissions::from_mode(0o755)).unwrap();
    let applied = apply(root, &work.path, ok_check, |_| Ok(())).unwrap();
    assert_eq!(applied.warning, None);
    assert_eq!(
        applied.kept,
        [
            "README.md",
            "lib/libfoo.so",
            "resources/fonts/font.ttf",
            "resources/skins/default/skin.json"
        ]
    );
    let job = applied.job.unwrap();
    assert_eq!(read(&job, "backup/resources/skins/default/skin.json"), b"OLD SKIN");
    assert_eq!(fs::read_link(job.join("backup/lib/libfoo.so")).unwrap(), Path::new("libfoo.so.0"));
    assert!(!job.join("backup/lib/libfoo.so.1").exists());
    assert!(job.join("backup").join(MANIFEST).is_file());
}

#[test]
fn a_staged_tree_changed_after_the_download_is_not_applied() {
    type Tamper<'a> = (&'a str, &'a dyn Fn(&Path));
    let top = package_dir_name("1.1.0");
    let tamper: [Tamper<'_>; 4] = [
        ("same size", &|stage| fs::write(stage.join("bin/bmz-player"), b"bad app").unwrap()),
        ("extra file", &|stage| fs::write(stage.join("resources/extra.lua"), b"x").unwrap()),
        ("extra directory", &|stage| fs::create_dir(stage.join("resources/empty")).unwrap()),
        ("manifest", &|stage| {
            // A manifest rewritten to match a changed file.
            let mut files = NEW.to_vec();
            files[1] = ("bin/bmz-player", Item::Exec(b"bad app"));
            fs::write(stage.join("bin/bmz-player"), b"bad app").unwrap();
            let manifest = manifest_json("1.1.0", &files);
            fs::write(stage.join(MANIFEST), serde_json::to_vec(&manifest).unwrap()).unwrap();
        }),
    ];
    for (name, change) in tamper {
        let fixture = fixture();
        let before = snapshot(&fixture.root);
        let work = prepared(&fixture);
        change(&work.path.join("stage").join(&top));
        let error = apply(&fixture.root, &work.path, ok_check, |_| Ok(())).unwrap_err();
        assert!(!format!("{error:#}").contains("restored"), "{name}: {error:#}");
        assert_eq!(snapshot(&fixture.root), before, "{name}");
        assert!(!pending_update(&fixture.root).unwrap(), "{name}");
    }
}

#[test]
fn interrupted_cleanup_removes_empty_backup_without_a_false_warning() {
    let fixture = fixture();
    let root = &fixture.root;
    fs::write(root.join("resources/fonts/font.ttf"), b"font").unwrap();
    let work = prepared(&fixture);
    let backup = work.path.join("backup");
    let stopped = std::panic::catch_unwind(|| {
        apply(root, &work.path, ok_check, |_| {
            if apply::pending_complete(root)? == Some(true)
                && backup.is_dir()
                && !backup.join(MANIFEST).exists()
            {
                panic!("stopped after removing the last backup file");
            }
            Ok(())
        })
    });
    assert!(stopped.is_err());
    assert!(backup.join("resources/skins").is_dir());
    assert_eq!(recover(root).unwrap(), Some(Recovered::Completed { warning: None }));
    assert!(!pending_update(root).unwrap());
    assert!(!work.path.exists());
    assert_eq!(take_notice(root), None);
    assert_eq!(read(root, "resources/skins/mine/skin.json"), b"user skin");
    assert_eq!(BuildManifest::read(root).unwrap().version, "1.1.0");
}

#[test]
fn successful_cleanup_retry_retires_only_the_warning_for_that_update() {
    for (fallback, other_kind, other_version) in
        [(false, NoticeKind::Failed, "1.1.0"), (true, NoticeKind::Cleanup, "1.2.0")]
    {
        let fixture = fixture();
        let root = &fixture.root;
        let work = prepared(&fixture);
        // Keep the edited font. Until the job can record it, the player or
        // a second --recover invocation will retry this cleanup.
        if fallback {
            fs::create_dir(root.join("updater/notice.new")).unwrap();
        }
        let applied = apply(root, &work.path, ok_check, |_| {
            if apply::pending_complete(root)? == Some(true) {
                fs::create_dir_all(work.path.join("result.new")).unwrap();
                fs::create_dir_all(work.path.join("journal.new")).unwrap();
            }
            Ok(())
        })
        .unwrap();
        assert!(applied.warning.unwrap().contains("journal stays"));
        assert!(pending_update(root).unwrap());
        let normal = root.join("updater/notice.json");
        let spare = root.join("updater/notice-fallback.json");
        let (warning, unrelated) = if fallback { (spare, normal) } else { (normal, spare) };
        let pending: Notice = serde_json::from_slice(&fs::read(&warning).unwrap()).unwrap();
        assert_eq!(pending.kind, NoticeKind::Cleanup);
        let other = Notice { kind: other_kind, to: other_version.into(), ..pending };
        fs::write(&unrelated, serde_json::to_vec(&other).unwrap()).unwrap();

        fs::remove_dir(work.path.join("result.new")).unwrap();
        fs::remove_dir(work.path.join("journal.new")).unwrap();
        assert_eq!(recover(root).unwrap(), Some(Recovered::Completed { warning: None }));
        assert!(!pending_update(root).unwrap());
        assert!(!warning.exists());
        assert_eq!(take_notice(root), Some(other));
        assert_eq!(take_notice(root), None);
        assert_eq!(read(&work.path, "backup/resources/fonts/font.ttf"), b"edited font");
    }
}

#[test]
fn interrupted_cleanup_reports_its_warning_on_the_next_graphical_start() {
    let fixture = fixture();
    let root = &fixture.root;
    let work = prepared(&fixture);
    let stopped = std::panic::catch_unwind(|| {
        apply(root, &work.path, ok_check, |_| {
            if apply::pending_complete(root)? == Some(true) {
                fs::remove_file(work.path.join("backup").join(MANIFEST))?;
                panic!("stopped after commit");
            }
            Ok(())
        })
    });
    assert!(stopped.is_err());
    assert!(matches!(recover(root).unwrap(), Some(Recovered::Completed { warning: Some(_) })));
    assert!(!pending_update(root).unwrap());
    drop(startup_deferred(root, "1.1.0", false).unwrap());
    let notice = take_notice(root).expect("missing cleanup notice");
    assert_eq!(notice.kind, NoticeKind::Cleanup);
    assert!(notice.message.contains("old build manifest"));
    assert_eq!(take_notice(root), None);
}

#[test]
fn a_large_cleanup_warning_fits_the_notice_and_preserves_every_error() {
    let fixture = fixture();
    let root = &fixture.root;
    let names: Vec<_> =
        (0..800).map(|i| format!("resources/skins/default/image-{i:04}.png")).collect();
    let files: Vec<_> = OLD
        .iter()
        .copied()
        .chain(names.iter().map(|name| (name.as_str(), Item::File(b"old"))))
        .collect();
    fs::remove_file(root.join("lib/libfoo.so")).unwrap();
    write_package(root, "1.0.0", &files);
    let dir = root.join("resources/skins/default");
    let work = prepared(&fixture);
    fs::set_permissions(&dir, fs::Permissions::from_mode(0o555)).unwrap();
    if writable(&dir) {
        fs::set_permissions(&dir, fs::Permissions::from_mode(0o755)).unwrap();
        return;
    }
    fs::create_dir(root.join("updater/notice.new")).unwrap();
    let applied = apply(root, &work.path, ok_check, |_| Ok(())).unwrap();
    let saved = work.path.join("backup/resources/skins/default");
    fs::set_permissions(saved, fs::Permissions::from_mode(0o755)).unwrap();
    assert!(applied.warning.unwrap().len() > 64 * 1024);
    let details: serde_json::Value =
        serde_json::from_slice(&read(&work.path, "result.json")).unwrap();
    let count = details["cleanup_errors"].as_array().unwrap().len();
    assert!(count >= names.len());
    let notice = take_notice(root).expect("missing or oversized cleanup notice");
    assert_eq!(notice.kind, NoticeKind::Cleanup);
    assert!(notice.message.contains(&count.to_string()), "{}", notice.message);
    assert!(notice.message.contains("result.json"));
    assert!(notice.message.contains(work.path.file_name().unwrap().to_str().unwrap()));
    assert_eq!(take_notice(root), None);
}

#[test]
fn a_failed_cleanup_keeps_the_new_version_and_the_journal() {
    let fixture = fixture();
    let work = prepared(&fixture);
    let backup = work.path.join("backup");
    let mut first = true;
    let applied = apply(&fixture.root, &work.path, ok_check, |_| {
        // The first step after the commit: lose the old manifest, so nothing in the backup
        // can be shown to be unchanged.
        if first && apply::pending_complete(&fixture.root).unwrap() == Some(true) {
            first = false;
            fs::remove_file(backup.join(MANIFEST)).unwrap();
        }
        Ok(())
    })
    .unwrap();
    let warning = applied.warning.expect("a warning");
    assert!(warning.contains("old build manifest"), "{warning}");
    assert_eq!(BuildManifest::read(&fixture.root).unwrap().version, "1.1.0");
    assert!(!pending_update(&fixture.root).unwrap());
    let job = applied.job.unwrap();
    assert_eq!(read(&job, "backup/bin/bmz-player"), b"old app");
    assert!(job.join("journal.json").is_file());
    let result: serde_json::Value =
        serde_json::from_slice(&fs::read(job.join("result.json")).unwrap()).unwrap();
    assert!(!result["cleanup_errors"].as_array().unwrap().is_empty());
    // Starting the new version is not held up by it.
    let started = startup(&fixture.root, "1.1.0", false).unwrap();
    assert!(matches!(started, Startup::Running { lock: Some(_), .. }), "{started:?}");
}

/// Makes a work directory look like one left behind long ago, without a lease.
fn age(job: &Path) {
    let old = std::time::SystemTime::now() - std::time::Duration::from_secs(3 * 24 * 60 * 60);
    File::open(job).unwrap().set_modified(old).unwrap();
}

#[test]
fn a_backup_without_its_record_is_never_pruned() {
    // result.json cannot be written; the kept journal is.
    let fixture = fixture();
    let work = prepared(&fixture);
    let root = &fixture.root;
    fs::write(root.join("resources/skins/default/skin.json"), b"OLD SKIN").unwrap();
    let mut first = true;
    let applied = apply(root, &work.path, ok_check, |_| {
        if first && apply::pending_complete(root).unwrap() == Some(true) {
            first = false;
            // atomic_json writes through `result.new`.
            fs::create_dir(work.path.join("result.new")).unwrap();
        }
        Ok(())
    })
    .unwrap();
    assert!(applied.warning.unwrap().contains("write result.json"));
    let job = applied.job.unwrap();
    assert!(!job.join("result.json").exists());
    assert!(job.join("journal.json").is_file());
    assert!(!pending_update(root).unwrap());
    // The lease is gone with the player; the grace period for new downloads has passed.
    drop(work.lease);
    age(&job);
    prune_stale_jobs(root).unwrap();
    assert_eq!(read(&job, "backup/resources/skins/default/skin.json"), b"OLD SKIN");
    // Neither record: the backup itself keeps the job.
    fs::remove_file(job.join("journal.json")).unwrap();
    age(&job);
    prune_stale_jobs(root).unwrap();
    assert_eq!(read(&job, "backup/resources/skins/default/skin.json"), b"OLD SKIN");

    // Neither record can be written: the update journal stays, so nothing is pruned, and the
    // next start records the result.
    let fixture = self::fixture();
    let work = prepared(&fixture);
    let root = &fixture.root;
    fs::write(root.join("resources/skins/default/skin.json"), b"OLD SKIN").unwrap();
    let mut first = true;
    let applied = apply(root, &work.path, ok_check, |_| {
        if first && apply::pending_complete(root).unwrap() == Some(true) {
            first = false;
            fs::create_dir(work.path.join("result.new")).unwrap();
            fs::create_dir(work.path.join("journal.new")).unwrap();
        }
        Ok(())
    })
    .unwrap();
    assert!(applied.warning.unwrap().contains("journal stays"));
    assert_eq!(BuildManifest::read(root).unwrap().version, "1.1.0");
    assert!(pending_update(root).unwrap());
    drop(work.lease);
    age(&work.path);
    prune_stale_jobs(root).unwrap();
    assert_eq!(read(&work.path, "backup/resources/skins/default/skin.json"), b"OLD SKIN");
    // The new version starts; once the record can be written, the next start finishes.
    let started = startup(root, "1.1.0", false).unwrap();
    assert!(matches!(started, Startup::Running { .. }), "{started:?}");
    drop(started);
    fs::remove_dir(work.path.join("result.new")).unwrap();
    fs::remove_dir(work.path.join("journal.new")).unwrap();
    let Startup::Running { .. } = startup(root, "1.1.0", false).unwrap() else {
        panic!("not running");
    };
    assert!(!pending_update(root).unwrap());
    assert!(work.path.join("result.json").is_file());
    age(&work.path);
    prune_stale_jobs(root).unwrap();
    assert_eq!(read(&work.path, "backup/resources/skins/default/skin.json"), b"OLD SKIN");
}

#[test]
fn pruning_does_not_claim_a_lease_before_its_creator_locks_it() {
    let fixture = fixture();
    let root = &fixture.root;
    let work = apply::new_work_dir_with(root, |path| {
        assert!(path.join(apply::LEASE).is_file());
        // Even a creator paused beyond the unleased grace period still owns the job.
        age(path);
        let started = startup(root, "1.0.0", false).unwrap();
        assert!(matches!(started, Startup::Running { warning: None, .. }));
        assert!(path.join(apply::LEASE).is_file(), "startup removed the new job");
    })
    .unwrap();
    prune_stale_jobs(root).unwrap();
    assert!(work.path.is_dir());
    drop(work.lease);
    prune_stale_jobs(root).unwrap();
    assert!(!work.path.exists());
}

#[test]
fn pruning_holds_the_lease_through_removal_and_skips_a_second_cleaner() {
    let fixture = fixture();
    let root = &fixture.root;
    let work = new_work_dir(root).unwrap();
    drop(work.lease);
    apply::prune_stale_jobs_with(root, |path| {
        let lease = File::open(path.join(apply::LEASE))?;
        assert!(matches!(lease.try_lock(), Err(std::fs::TryLockError::WouldBlock)));
        // A second startup can encounter an incomplete removal with no lease file.
        fs::remove_file(path.join(apply::LEASE))?;
        age(path);
        prune_stale_jobs(root).unwrap();
        assert!(path.is_dir());
        fs::remove_dir_all(path)
    })
    .unwrap();
    assert!(!work.path.exists());
}

#[test]
fn pruning_tolerates_a_job_that_has_already_disappeared() {
    let fixture = fixture();
    let root = &fixture.root;
    let work = new_work_dir(root).unwrap();
    drop(work.lease);
    apply::prune_stale_jobs_with(root, |path| {
        fs::remove_dir_all(path)?;
        fs::remove_dir_all(path)
    })
    .unwrap();
    assert!(!work.path.exists());
}

#[test]
fn pruning_reports_removal_errors_and_releases_its_locks() {
    let fixture = fixture();
    let root = &fixture.root;
    let work = new_work_dir(root).unwrap();
    drop(work.lease);
    let error =
        apply::prune_stale_jobs_with(root, |_| Err(std::io::ErrorKind::PermissionDenied.into()))
            .unwrap_err();
    assert_eq!(
        error.downcast_ref::<std::io::Error>().unwrap().kind(),
        std::io::ErrorKind::PermissionDenied
    );
    assert!(work.path.is_dir());
    prune_stale_jobs(root).unwrap();
    assert!(!work.path.exists());
}

#[test]
fn stale_downloads_are_pruned_unless_leased() {
    let fixture = fixture();
    let held = prepared(&fixture);
    let dropped = prepared(&fixture);
    drop(dropped.lease);
    prune_stale_jobs(&fixture.root).unwrap();
    assert!(held.path.exists());
    assert!(!dropped.path.exists());
    // A directory without a lease may still be in creation.
    let creating = fixture.root.join(crate::WORK_DIR).join("job-0-0");
    fs::create_dir(&creating).unwrap();
    prune_stale_jobs(&fixture.root).unwrap();
    assert!(creating.exists());
    age(&creating);
    prune_stale_jobs(&fixture.root).unwrap();
    assert!(!creating.exists());
}

#[test]
fn startup_waits_for_no_update_and_restarts_an_outdated_process() {
    let fixture = fixture();
    let root = &fixture.root;
    let Startup::Running { lock: Some(lock), notice: None, warning: None } =
        startup(root, "1.0.0", false).unwrap()
    else {
        panic!("not running");
    };
    assert!(root.join(crate::INSTANCE_LOCK).is_file());
    // A second process runs too, and an update cannot start while either does.
    let Startup::Running { lock: Some(_other), .. } = startup(root, "1.0.0", false).unwrap() else {
        panic!("not running");
    };
    let update = super::open_lock(root, crate::UPDATE_LOCK).unwrap().unwrap();
    let instance = super::open_lock(root, crate::INSTANCE_LOCK).unwrap().unwrap();
    assert!(instance.try_lock().is_err());
    drop(lock);

    // While an update holds its lock, nothing starts.
    update.try_lock().unwrap();
    let error = startup(root, "1.0.0", false).unwrap_err();
    assert!(format!("{error:#}").contains("being updated"), "{error:#}");
    update.unlock().unwrap();

    // A process of another version starts the launcher again, once.
    assert!(matches!(startup(root, "0.9.0", false).unwrap(), Startup::Restart));
    assert!(matches!(startup(root, "0.9.0", true).unwrap(), Startup::Running { .. }));
}

#[test]
fn non_graphical_startup_keeps_the_rescue_notice_for_the_player() {
    let fixture = fixture();
    let root = &fixture.root;
    let work = interrupt_during_check(&fixture);
    fs::rename(root.join("resources/skins/mine"), root.join("resources/skins/custom")).unwrap();
    assert_eq!(recover(root).unwrap(), Some(Recovered::RolledBack));
    drop(work.lease);

    // CLI, viewer, then a process that exits before it can display the dialog.
    for _ in 0..3 {
        let status = startup_deferred(root, "1.0.0", false).unwrap();
        assert!(matches!(status, Startup::Running { lock: Some(_), notice: None, .. }));
    }
    let gui = startup_deferred(root, "1.0.0", false).unwrap();
    assert!(matches!(gui, Startup::Running { lock: Some(_), notice: None, .. }));
    let notice = take_notice(root).expect("the GUI did not receive the recovery notice");
    assert!(notice.message.contains("resources/skins/mine"));
    assert!(notice.message.contains(&recovery_dir(&work.path).display().to_string()));
    assert!(matches!(
        startup(root, "1.0.0", false).unwrap(),
        Startup::Running { notice: None, .. }
    ));
}

#[test]
fn startup_undoes_an_interrupted_update_and_shows_why() {
    let fixture = fixture();
    let before = snapshot(&fixture.root);
    let work = prepared(&fixture);
    let outcome = std::panic::catch_unwind(|| {
        apply(&fixture.root, &work.path, ok_check, |step| {
            assert!(step != 6, "simulated termination");
            Ok(())
        })
    });
    assert!(outcome.is_err());
    assert!(pending_update(&fixture.root).unwrap());
    // Another process of the package still runs: nothing is undone under it.
    let other = super::open_lock(&fixture.root, crate::INSTANCE_LOCK).unwrap().unwrap();
    other.try_lock_shared().unwrap();
    assert!(startup(&fixture.root, "1.0.0", false).is_err());
    assert!(pending_update(&fixture.root).unwrap());
    drop(other);

    assert!(matches!(startup(&fixture.root, "1.1.0", false).unwrap(), Startup::Restart));
    assert_eq!(snapshot(&fixture.root), before);
    let Startup::Running { notice: Some(notice), .. } =
        startup(&fixture.root, "1.0.0", false).unwrap()
    else {
        panic!("no notice");
    };
    assert_eq!(notice.kind, NoticeKind::Failed);
    assert_eq!((notice.from.as_str(), notice.to.as_str()), ("1.0.0", "1.1.0"));
    // The notice is shown once.
    let Startup::Running { notice: None, .. } = startup(&fixture.root, "1.0.0", false).unwrap()
    else {
        panic!("notice shown twice");
    };
}

#[test]
fn package_writability_covers_the_replaced_directories() {
    let fixture = fixture();
    assert!(package_writable(&fixture.root));
    assert!(available_space(&fixture.root).unwrap() > 0);
}

#[test]
fn the_restarted_player_keeps_storage_and_profile() {
    use crate::process::RestartContext;
    use std::ffi::OsStr;
    let root = Path::new("/opt/bmz-player-v1.2.0-linux-x64");
    let mut context = RestartContext {
        data_dir: "/opt/bmz-player-v1.2.0-linux-x64/data".into(),
        cache_dir: "/home/u/.cache/bmz-player".into(),
        logs_dir: "/home/u/.local/state/bmz-player/logs".into(),
        resource_dir: "/opt/bmz-player-v1.2.0-linux-x64/resources".into(),
        profile: "main-2".into(),
    };
    let command = restart_command(root, &context);
    assert_eq!(command.get_program(), "/opt/bmz-player-v1.2.0-linux-x64/bmz-player");
    assert_eq!(command.get_args().collect::<Vec<_>>(), ["--profile", "main-2"]);
    let env: BTreeMap<_, _> = command.get_envs().collect();
    assert_eq!(
        env.get(OsStr::new("BMZ_DATA_DIR")).copied().flatten(),
        Some(OsStr::new("/opt/bmz-player-v1.2.0-linux-x64/data"))
    );
    assert_eq!(
        env.get(OsStr::new("BMZ_LOGS_DIR")).copied().flatten(),
        Some(OsStr::new("/home/u/.local/state/bmz-player/logs"))
    );
    // The restarted launcher runs its own startup checks.
    assert_eq!(env.get(OsStr::new(RECOVERED_ENV)), Some(&None));
    assert_eq!(env.get(OsStr::new(RESTARTED_ENV)), Some(&None));

    // A profile name that is not a profile directory name is left out.
    context.profile = "../other".into();
    assert_eq!(restart_command(root, &context).get_args().count(), 0);
}
