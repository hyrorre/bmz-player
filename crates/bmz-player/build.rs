use std::collections::{BTreeSet, VecDeque};
use std::path::{Component, Path, PathBuf};

fn main() {
    // A missing watched path makes Cargo rerun this script on every build.
    // Source archives provide this file before the first build.
    if std::path::Path::new("../../BUILD-COMMIT").exists() {
        println!("cargo:rerun-if-changed=../../BUILD-COMMIT");
    }
    println!("cargo:rerun-if-env-changed=BMZ_BUILD_COMMIT_OVERRIDE");
    // Only crates in bmz-player's dependency graph affect its build identity.
    // Derive the watched inputs from the path dependencies of
    // crates/bmz-player/Cargo.toml so added or removed dependencies stay in
    // sync without a manual list. Unrelated workspace crates such as
    // bmz-skin-convert and the arena crates are intentionally excluded.
    let build_inputs = build_inputs();
    for path in &build_inputs {
        println!("cargo:rerun-if-changed={path}");
    }
    let git = |args: &[&str]| {
        std::process::Command::new("git")
            .args(args)
            .output()
            .ok()
            .filter(|output| output.status.success())
            .and_then(|output| String::from_utf8(output.stdout).ok())
            .map(|output| output.trim().to_owned())
    };
    // Resolve metadata through Git: a linked worktree's .git is a file, and
    // HEAD and shared refs can live in different directories. `logs/HEAD` is
    // written for every commit and checkout in this worktree without tracking
    // other branches.
    for name in ["HEAD", "packed-refs", "logs/HEAD"] {
        if let Some(path) = git(&["rev-parse", "--git-path", name])
            && std::path::Path::new(&path).exists()
        {
            println!("cargo:rerun-if-changed={path}");
        }
    }
    if let Some(reference) = git(&["symbolic-ref", "-q", "HEAD"])
        && let Some(path) = git(&["rev-parse", "--git-path", &reference])
    {
        let path = std::path::Path::new(&path);
        if path.exists() {
            println!("cargo:rerun-if-changed={}", path.display());
        } else {
            // A packed branch creates a loose ref at its next commit. The
            // shared branch reflog is updated when this worktree or another
            // one moves the ref, without tracking unrelated branches.
            let reflog = format!("logs/{reference}");
            if let Some(reflog) = git(&["rev-parse", "--git-path", &reflog])
                && std::path::Path::new(&reflog).exists()
            {
                println!("cargo:rerun-if-changed={reflog}");
            } else if let Some(path) = path.ancestors().find(|path| path.exists())
            // With reflogs disabled, watch the nearest existing parent
            // until the next commit creates the loose ref.
            {
                println!("cargo:rerun-if-changed={}", path.display());
            }
        }
    }
    let commit = std::env::var("BMZ_BUILD_COMMIT_OVERRIDE")
        .ok()
        .or_else(|| {
            git(&["rev-parse", "HEAD"]).map(|mut hash| {
                let mut args = vec![
                    "status",
                    "--porcelain",
                    "--untracked-files=normal",
                    "--ignore-submodules=all",
                    "--",
                ];
                args.extend(build_inputs.iter().map(String::as_str));
                if git(&args).is_some_and(|changes| !changes.is_empty()) {
                    hash.push_str("-dirty");
                }
                hash
            })
        })
        .or_else(|| std::fs::read_to_string("../../BUILD-COMMIT").ok())
        .unwrap_or_else(|| "unknown".into());
    println!("cargo:rustc-env=BMZ_BUILD_COMMIT={}", commit.trim());
    let mut features: Vec<_> = std::env::vars()
        .filter_map(|(key, _)| key.strip_prefix("CARGO_FEATURE_").map(str::to_owned))
        .collect();
    features.sort();
    println!("cargo:rustc-env=BMZ_BUILD_FEATURES={}", features.join(","));
    println!("cargo:rustc-check-cfg=cfg(bmz_sparkle)");
    println!("cargo:rerun-if-changed=../../assets/app-icon/bmz-player.ico");
    for key in ["BMZ_SPARKLE_DIR", "BMZ_UPDATE_PUBLIC_KEY"] {
        println!("cargo:rerun-if-env-changed={key}");
    }

    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows") {
        let mut resources = winres::WindowsResource::new();
        resources.set_icon("../../assets/app-icon/bmz-player.ico");
        resources.compile().expect("failed to embed the Windows executable icon");
        println!("cargo:rerun-if-changed=native/nvenc");
        cc::Build::new().cpp(true).file("native/nvenc/dx12.cpp").compile("bmz_dx12_nvenc");
    }

    println!("cargo:rerun-if-changed=native/sparkle.m");
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() != Ok("macos") {
        return;
    }
    println!("cargo:rerun-if-changed=native/input_common.c");
    cc::Build::new()
        .file("native/input_common.c")
        .flag("-Wno-deprecated-declarations")
        .compile("bmz_input_common");
    for framework in ["CoreFoundation", "Carbon"] {
        println!("cargo:rustc-link-lib=framework={framework}");
    }
    if std::env::var_os("CARGO_FEATURE_MACOS_IOHID").is_some() {
        println!("cargo:rerun-if-changed=native/keyboard.c");
        cc::Build::new().file("native/keyboard.c").compile("bmz_keyboard");
        println!("cargo:rustc-link-lib=framework=IOKit");
    }
    println!("cargo:rerun-if-changed=native/gamecontroller.m");
    cc::Build::new()
        .file("native/gamecontroller.m")
        .flag("-fobjc-arc")
        .flag("-fblocks")
        .compile("bmz_gamecontroller");
    for framework in ["GameController", "Foundation"] {
        println!("cargo:rustc-link-lib=framework={framework}");
    }
    let Some(directory) = std::env::var_os("BMZ_SPARKLE_DIR") else {
        return;
    };
    let directory =
        std::path::PathBuf::from(directory).canonicalize().expect("invalid BMZ_SPARKLE_DIR");
    assert!(directory.join("Sparkle.framework").is_dir(), "Sparkle.framework missing");
    cc::Build::new()
        .file("native/sparkle.m")
        .flag("-fobjc-arc")
        .flag("-fblocks")
        .flag(format!("-F{}", directory.display()))
        .compile("bmz_sparkle_bridge");
    println!("cargo:rustc-link-search=framework={}", directory.display());
    println!("cargo:rustc-link-lib=framework=Sparkle");
    println!("cargo:rustc-link-lib=framework=AppKit");
    println!("cargo:rustc-link-arg=-Wl,-rpath,@executable_path/../Frameworks");
    println!("cargo:rustc-cfg=bmz_sparkle");
}

fn build_inputs() -> Vec<String> {
    let manifest_dir = std::env::var_os("CARGO_MANIFEST_DIR")
        .map(PathBuf::from)
        .expect("Cargo sets CARGO_MANIFEST_DIR for build scripts");
    let manifest_dir = normalize_path(&manifest_dir);
    let workspace_root = normalize_path(&manifest_dir.join("../.."));
    let workspace_manifest = read_manifest(&workspace_root.join("Cargo.toml"));
    let workspace_dependencies = workspace_manifest
        .as_ref()
        .and_then(|manifest| manifest.get("workspace"))
        .and_then(|workspace| workspace.get("dependencies"))
        .and_then(toml::Value::as_table);

    let mut inputs = BTreeSet::new();
    inputs.insert(manifest_dir.clone());
    inputs.insert(workspace_root.join("Cargo.toml"));
    inputs.insert(workspace_root.join("Cargo.lock"));

    let mut pending = VecDeque::from([normalize_path(&manifest_dir.join("Cargo.toml"))]);
    while let Some(manifest_path) = pending.pop_front() {
        let Some(manifest) = read_manifest(&manifest_path) else {
            continue;
        };
        let Some(crate_dir) = manifest_path.parent() else {
            continue;
        };
        let mut dependency_tables = Vec::new();
        for key in ["dependencies", "build-dependencies"] {
            if let Some(table) = manifest.get(key).and_then(toml::Value::as_table) {
                dependency_tables.push(table);
            }
        }
        if let Some(targets) = manifest.get("target").and_then(toml::Value::as_table) {
            for target in targets.values() {
                for key in ["dependencies", "build-dependencies"] {
                    if let Some(table) = target.get(key).and_then(toml::Value::as_table) {
                        dependency_tables.push(table);
                    }
                }
            }
        }
        for table in dependency_tables {
            for (name, spec) in table {
                let Some(path) =
                    dependency_dir(name, spec, crate_dir, &workspace_root, workspace_dependencies)
                else {
                    continue;
                };
                let path = normalize_path(&path);
                if !path.is_dir() || !inputs.insert(path.clone()) {
                    continue;
                }
                let manifest = path.join("Cargo.toml");
                if manifest.is_file() {
                    pending.push_back(normalize_path(&manifest));
                }
            }
        }
    }

    inputs
        .into_iter()
        .filter(|path| path.exists())
        .map(|path| {
            let relative = relative_path(&workspace_root, &path);
            display_path(&Path::new("../..").join(relative))
        })
        .collect()
}

fn dependency_dir(
    name: &str,
    spec: &toml::Value,
    crate_dir: &Path,
    workspace_root: &Path,
    workspace_dependencies: Option<&toml::value::Table>,
) -> Option<PathBuf> {
    let spec = spec.as_table()?;
    if let Some(path) = spec.get("path").and_then(toml::Value::as_str) {
        return Some(crate_dir.join(path));
    }
    if spec.get("workspace").and_then(toml::Value::as_bool) != Some(true) {
        return None;
    }
    let path = workspace_dependencies?.get(name)?.as_table()?.get("path")?.as_str()?;
    Some(workspace_root.join(path))
}

fn normalize_path(path: &Path) -> PathBuf {
    let mut normalized = PathBuf::new();
    for component in path.components() {
        match component {
            Component::CurDir => {}
            Component::ParentDir => {
                if !normalized.pop() {
                    normalized.push(component.as_os_str());
                }
            }
            Component::Prefix(_) | Component::RootDir | Component::Normal(_) => {
                normalized.push(component.as_os_str());
            }
        }
    }
    normalized
}

fn read_manifest(path: &Path) -> Option<toml::Value> {
    let source = std::fs::read_to_string(path).ok()?;
    Some(
        toml::from_str(&source)
            .unwrap_or_else(|error| panic!("failed to parse {}: {error}", path.display())),
    )
}

fn relative_path(from: &Path, to: &Path) -> PathBuf {
    let from_components: Vec<_> = from.components().collect();
    let to_components: Vec<_> = to.components().collect();
    let common = from_components.iter().zip(&to_components).take_while(|(a, b)| a == b).count();
    let mut relative = PathBuf::new();
    for _ in common..from_components.len() {
        relative.push("..");
    }
    for component in &to_components[common..] {
        relative.push(component.as_os_str());
    }
    relative
}

fn display_path(path: &Path) -> String {
    path.components()
        .map(|component| component.as_os_str().to_string_lossy())
        .collect::<Vec<_>>()
        .join("/")
}
