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
    assert_eq!(mode & 0o777, 0o755);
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

    let fixture = super::tests::fixture();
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
fn recovery_after_an_interruption_restores_the_previous_version_at_every_step() {
    let mut steps = 0;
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
        assert_eq!(recover(&fixture.root).unwrap(), Some(Recovered::RolledBack));
        assert_eq!(snapshot(&fixture.root), before, "step {step}");
        assert_eq!(recover(&fixture.root).unwrap(), None);
        steps += 1;
    }
    assert!(steps > 10, "{steps}");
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
}

#[test]
fn instance_lock_is_created_in_the_work_directory() {
    let fixture = fixture();
    let lock = open_instance_lock(&fixture.root).unwrap().unwrap();
    lock.try_lock_shared().unwrap();
    let other = open_instance_lock(&fixture.root).unwrap().unwrap();
    other.try_lock_shared().unwrap();
    assert!(lock.try_lock().is_err());
    assert!(fixture.root.join(crate::INSTANCE_LOCK).is_file());
}

#[test]
fn package_writability_covers_the_replaced_directories() {
    let fixture = fixture();
    assert!(package_writable(&fixture.root));
    assert!(available_space(&fixture.root).unwrap() > 0);
}
