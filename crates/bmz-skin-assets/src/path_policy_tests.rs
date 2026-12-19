use super::*;

#[test]
fn directory_context_preserves_the_supplied_root_alias() {
    let temp = tempfile::tempdir().unwrap();
    let directory = temp.path().join("skin");
    fs::create_dir(&directory).unwrap();
    fs::write(directory.join("page.png"), b"image").unwrap();
    fs::write(temp.path().join("outside.png"), b"private").unwrap();
    let real = canonicalize_skin_path(&directory).unwrap();
    // Exercise an alias on Linux too; macOS and Windows may already use an
    // alias in the temporary directory returned by the OS.
    #[cfg(unix)]
    let directory = {
        let alias = temp.path().join("alias");
        std::os::unix::fs::symlink(&directory, &alias).unwrap();
        alias
    };
    let context = SkinPathContext::for_directory(&directory).unwrap();
    assert_eq!(context.library_roots(), std::slice::from_ref(&real));
    assert_eq!(context.policy().resolve(&directory).unwrap(), real);
    assert_eq!(
        context.resolve_file(&directory.join("page.png").to_string_lossy()).unwrap(),
        real.join("page.png")
    );
    assert_eq!(
        context.resolve_path_or_missing(&directory.join("new/page.png").to_string_lossy()).unwrap(),
        real.join("new/page.png")
    );
    assert!(context.resolve_file(&temp.path().join("outside.png").to_string_lossy()).is_err());
    assert!(context.resolve_path_or_missing("../outside-missing.png").is_err());
}

#[test]
fn entry_context_preserves_the_supplied_parent_alias() {
    let temp = tempfile::tempdir().unwrap();
    let directory = temp.path().join("skin");
    fs::create_dir(&directory).unwrap();
    fs::write(directory.join("skin.json"), b"{}").unwrap();
    fs::write(directory.join("font.ttf"), b"font").unwrap();
    fs::write(temp.path().join("outside.png"), b"private").unwrap();
    let real = canonicalize_skin_path(&directory).unwrap();
    // Same alias shape as macOS /var -> /private/var, reproducible on Linux.
    #[cfg(unix)]
    let directory = {
        let alias = temp.path().join("alias");
        std::os::unix::fs::symlink(&directory, &alias).unwrap();
        alias
    };
    let context = SkinPathContext::for_entry(&directory.join("skin.json")).unwrap();
    assert_eq!(context.library_roots(), std::slice::from_ref(&real));
    assert_eq!(context.entry_file(), real.join("skin.json"));
    assert_eq!(
        context.resolve_asset(&directory.join("font.ttf").to_string_lossy()).unwrap(),
        real.join("font.ttf")
    );
    // Handing the roots to another loader keeps the alias usable.
    let forwarded =
        SkinPathContext::new(&directory.join("skin.json"), context.policy().root_paths()).unwrap();
    assert_eq!(forwarded.entry_file(), real.join("skin.json"));
    assert!(context.resolve_file(&temp.path().join("outside.png").to_string_lossy()).is_err());
}

#[cfg(unix)]
#[test]
fn linked_entry_file_authorizes_only_its_real_parent() {
    let temp = tempfile::tempdir().unwrap();
    let real_dir = temp.path().join("real");
    let link_dir = temp.path().join("links");
    fs::create_dir_all(&real_dir).unwrap();
    fs::create_dir_all(&link_dir).unwrap();
    fs::write(real_dir.join("skin.json"), b"{}").unwrap();
    fs::write(link_dir.join("private.png"), b"private").unwrap();
    std::os::unix::fs::symlink(real_dir.join("skin.json"), link_dir.join("skin.json")).unwrap();

    let context = SkinPathContext::for_entry(&link_dir.join("skin.json")).unwrap();
    assert_eq!(context.library_roots(), &[canonicalize_skin_path(&real_dir).unwrap()]);
    assert!(context.resolve_file(&link_dir.join("private.png").to_string_lossy()).is_err());
}

#[test]
fn discovery_never_authorizes_an_external_entry() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().join("skins");
    let other = temp.path().join("skins-other");
    fs::create_dir_all(&root).unwrap();
    fs::create_dir_all(&other).unwrap();
    let entry = other.join("external.luaskin");
    fs::write(&entry, "return {}").unwrap();
    assert!(SkinPathContext::new(&entry, [root.clone()]).is_err());
    let explicit = SkinPathContext::for_entry(&entry).unwrap();
    assert_eq!(explicit.library_roots(), &[canonicalize_skin_path(&other).unwrap()]);
    assert!(SkinPathContext::new(&entry, []).is_err());
    assert!(explicit.resolve_path("").is_err());
    assert!(explicit.resolve_path("nul\0.txt").is_err());
    assert!(explicit.resolve_path("C:secret.txt").is_err());
    // Reject unknown UNC roots before any network filesystem lookup.
    assert!(explicit.resolve_path("//unapproved.invalid/share/secret.txt").is_err());
    assert!(explicit.resolve_path_or_missing("../secret.txt").is_err());
}

#[test]
fn explicit_shared_roots_are_available_without_parent_fallback() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().join("skins");
    let shared = temp.path().join("shared");
    fs::create_dir_all(&root).unwrap();
    fs::create_dir_all(&shared).unwrap();
    let entry = root.join("skin.json");
    fs::write(&entry, "{}").unwrap();
    fs::write(shared.join("page.png"), "image").unwrap();
    let context = SkinPathContext::new(&entry, [root.clone(), shared.clone()]).unwrap();
    assert_eq!(
        context.resolve_file("../shared/page.png").unwrap(),
        canonicalize_skin_path(&shared.join("page.png")).unwrap()
    );
    assert!(
        SkinPathContext::for_entry(&entry).unwrap().resolve_file("../shared/page.png").is_err()
    );
}

#[test]
fn resource_case_local_skin_directory_beats_a_folded_alias() {
    let root = tempfile::tempdir().unwrap();
    let theme = root.path().join("Theme");
    fs::create_dir_all(theme.join("Skin")).unwrap();
    fs::write(theme.join("main.json"), "{}").unwrap();
    fs::write(theme.join("Skin/page.png"), b"local").unwrap();
    fs::write(root.path().join("page.png"), b"alias").unwrap();
    let context = SkinPathContext::new(&theme.join("main.json"), [root.path().to_owned()]).unwrap();
    assert_eq!(fs::read(context.resolve_asset("Skin/page.png").unwrap()).unwrap(), b"local");
    for path in ["Skin/", "Skin\\"] {
        assert_eq!(context.resolve_directory(path).unwrap(), context.entry_dir().join("Skin"));
    }
    assert!(context.resolve_directory("skin/").is_err());
    assert_eq!(fs::read(context.resolve_file("skin/page.png").unwrap()).unwrap(), b"alias");
    assert_eq!(fs::read(context.resolve_file("SKIN/Theme/main.json").unwrap()).unwrap(), b"{}");
}

#[test]
fn resource_case_nested_wildcards_and_saved_paths() {
    let root = tempfile::tempdir().unwrap();
    let dir = root.path().join("Skins/音Blue/Sub.Dir");
    fs::create_dir_all(&dir).unwrap();
    fs::write(dir.join("Page.PnG"), "page").unwrap();
    let context = SkinPathContext::for_directory(root.path()).unwrap();
    let actual = canonicalize_skin_path(&dir.join("Page.PnG")).unwrap();
    let pattern = "skins/*/sub.dir/page.png";
    assert_eq!(
        context.wildcard_candidate_values("skins/音b*/sub.dir/page.png").unwrap(),
        ["skins/音blue/sub.dir/page.png"]
    );
    assert_eq!(
        context.wildcard_candidate_values(pattern).unwrap(),
        ["skins/音Blue/sub.dir/page.png"]
    );
    assert_eq!(
        context.resolve_selected_for_pattern(pattern, "SKINS/音blue/SUB.DIR/PAGE.PNG").unwrap(),
        actual
    );
    assert_eq!(context.resolve_asset(r"skins\音blue\sub.dir\page.png").unwrap(), actual);
    assert!(context.resolve_asset("../secret.png").is_err());
    assert!(!same_path_pattern("part/*|A|", "PART/*|a|"));
}

#[cfg(unix)]
#[test]
fn resource_case_rejects_outward_links_before_following_any_children() {
    use std::os::unix::fs::symlink;
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().join("Skin");
    let outside = temp.path().join("Outside");
    fs::create_dir(&root).unwrap();
    fs::create_dir(&outside).unwrap();
    fs::write(root.join("Good.Lua"), "return true").unwrap();
    symlink(&outside, root.join("Escape")).unwrap();
    symlink(&root, outside.join("Back")).unwrap();
    let context = SkinPathContext::for_directory(&root).unwrap();
    for bad in ["escape/back/good.lua", "Escape/Back/Good.Lua", "ESCAPE/missing.lua"] {
        assert!(context.resolve_file(bad).is_err());
        assert!(context.resolve_asset(bad).is_err());
        assert!(context.resolve_optional_asset(bad).is_err());
        assert!(context.resolve_path_or_missing(bad).is_err());
    }
    assert!(context.resolve_package_candidate("?.lua", "escape.back.good").is_err());
    assert!(context.wildcard_candidates("escape/back/*.lua").is_err());
}

#[test]
fn wildcard_choices_keep_case_insensitive_and_unicode_names() {
    let root = tempfile::tempdir().unwrap();
    fs::write(root.path().join("Prefix日本語.PNG"), "image").unwrap();
    let context = SkinPathContext::for_directory(root.path()).unwrap();
    assert_eq!(context.wildcard_candidate_values("prefix*.png").unwrap(), vec!["prefix日本語.png"]);
    assert!(context.resolve_selected_for_pattern("prefix*.png", "prefix日本語.png").is_some());
}

#[cfg(unix)]
#[test]
fn links_are_checked_for_existing_missing_wildcard_and_archive_paths() {
    use std::os::unix::fs::symlink;
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().join("skins");
    let outside = temp.path().join("outside");
    fs::create_dir_all(root.join("inside")).unwrap();
    fs::create_dir_all(&outside).unwrap();
    fs::write(root.join("skin.json"), "{}").unwrap();
    fs::write(root.join("inside/good.png"), "image").unwrap();
    fs::write(outside.join("secret.png"), "private").unwrap();
    fs::write(outside.join("private.dxa"), "must not parse").unwrap();
    symlink(&outside, root.join("escape")).unwrap();
    symlink(outside.join("secret.png"), root.join("bad.png")).unwrap();
    symlink(root.join("inside/good.png"), root.join("good.png")).unwrap();
    symlink(root.join("inside"), root.join("alias")).unwrap();
    symlink(temp.path().join("absent"), root.join("broken")).unwrap();
    symlink("loop", root.join("loop")).unwrap();
    symlink(&root, temp.path().join("linked-root")).unwrap();
    let context = SkinPathContext::new(
        &temp.path().join("linked-root/skin.json"),
        [temp.path().join("linked-root")],
    )
    .unwrap();
    assert!(context.resolve_file("good.png").is_ok());
    assert!(
        context
            .resolve_path_or_missing("alias/new/log.txt")
            .unwrap()
            .starts_with(canonicalize_skin_path(&root.join("inside")).unwrap())
    );
    for path in ["escape/secret.png", "bad.png", "broken", "loop"] {
        assert!(context.resolve_path(path).is_err(), "{path}");
        assert!(context.resolve_optional_asset(path).is_err(), "{path}");
    }
    for path in ["escape/new/log.txt", "broken/new", "loop/new"] {
        assert!(context.resolve_path_or_missing(path).is_err(), "{path}");
    }
    assert!(context.resolve_asset("escape/private/atlas.png").is_err());
    assert!(context.resolve_asset("escape/SECRET.PNG").is_err());
    for path in ["ESCAPE/missing.png", "escape/new/log.txt", "broken/new", "loop/new"] {
        assert!(context.resolve_optional_asset(path).is_err(), "{path}");
    }
    assert_eq!(
        context.wildcard_candidates("*.png").unwrap(),
        vec![canonicalize_skin_path(&root.join("inside/good.png")).unwrap()]
    );
}
