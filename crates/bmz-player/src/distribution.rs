//! How this binary was distributed, for the storage and update information in the settings UI.
//!
//! This only describes the package. Path resolution stays in `paths` and update
//! selection stays in `update`; neither depends on this module.
use std::path::{Path, PathBuf};
use std::sync::OnceLock;

use bmz_updater::manifest::PackageKind;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DistributionKind {
    WindowsPortable,
    WindowsInstaller,
    MacosApp,
    LinuxFlatpak,
    LinuxTar,
    /// Development builds, `cargo install`, and packages without known markers.
    Other,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum UpdateMethod {
    /// Checked, downloaded and applied from the Select screen.
    InApp,
    /// Reinstall a newer `.flatpak` bundle, or `flatpak update` when installed from a remote.
    /// The release bundle carries no `--repo-url`, so it is not always updatable by Flatpak.
    Flatpak,
    /// Extract the new tar.gz into a new directory. Linux tar.gz packages that cannot update
    /// themselves: builds without the update key, or a package directory the user cannot change.
    ManualArchive,
    /// No supported update path; download from the release page or rebuild.
    Manual,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Distribution {
    pub kind: DistributionKind,
    pub update: UpdateMethod,
    /// The extracted package directory that contains the launcher (Linux tar.gz only).
    pub package_root: Option<PathBuf>,
}

/// Where Linux tar.gz user data lives relative to the extracted package.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PackageDataLocation {
    /// XDG, an explicit directory outside the package, or not a tar.gz package.
    Outside,
    /// `<package>/data`, chosen by the launcher (portable layout).
    PortableDefault,
    /// Another directory inside the package, e.g. `BMZ_DATA_DIR=./custom-data` run from it.
    InsidePackage,
    /// The package directory itself or a distributed entry such as `resources/`, e.g.
    /// `BMZ_DATA_DIR=.` run from it. User data and package files are mixed, so the
    /// directory must never be moved as a whole.
    OverlapsPackageFiles,
}

/// Top-level entries of the runtime archive (`installer/linux-tar/verify.py`).
const LINUX_TAR_PACKAGE_ENTRIES: &[&str] =
    &["bmz-player", "bin", "lib", "resources", "README.md", "build-manifest.json"];

impl Distribution {
    /// Relative data directories are resolved from the process working directory, as the
    /// app resolves them.
    pub fn package_data_location(&self, data_dir: &Path) -> PackageDataLocation {
        let cwd = std::env::current_dir().unwrap_or_default();
        self.package_data_location_from(data_dir, &cwd)
    }

    pub(crate) fn package_data_location_from(
        &self,
        data_dir: &Path,
        cwd: &Path,
    ) -> PackageDataLocation {
        let Some(root) =
            self.package_root.as_deref().filter(|_| self.kind == DistributionKind::LinuxTar)
        else {
            return PackageDataLocation::Outside;
        };
        let data_dir = resolve(&cwd.join(data_dir));
        let root = resolve(root);
        if data_dir == resolve(&root.join(LINUX_TAR_PORTABLE_DATA_DIR)) {
            PackageDataLocation::PortableDefault
        } else if data_dir == root
            || LINUX_TAR_PACKAGE_ENTRIES.iter().any(|entry| data_dir.starts_with(root.join(entry)))
        {
            PackageDataLocation::OverlapsPackageFiles
        } else if data_dir.starts_with(&root) {
            PackageDataLocation::InsidePackage
        } else {
            PackageDataLocation::Outside
        }
    }
}

/// Directory next to the tar.gz launcher that switches the launcher to portable storage.
pub const LINUX_TAR_PORTABLE_DATA_DIR: &str = "data";

/// Detects the distribution once. Call from the main thread: on macOS this asks Sparkle.
pub fn current() -> &'static Distribution {
    static CURRENT: OnceLock<Distribution> = OnceLock::new();
    CURRENT.get_or_init(|| {
        let exe = std::env::current_exe().ok().map(|path| path.canonicalize().unwrap_or(path));
        let windows_kind = crate::update::installed_package().map(|(_, manifest)| manifest.kind);
        let detected = detect(DetectInput {
            exe: exe.as_deref(),
            windows_package: windows_kind,
            flatpak: Path::new("/.flatpak-info").exists(),
            sparkle: crate::update::sparkle::available(),
        });
        #[cfg(target_os = "linux")]
        let detected = {
            let mut detected = detected;
            if detected
                .package_root
                .as_deref()
                .is_some_and(crate::update::linux_tar::in_app_available)
            {
                detected.update = UpdateMethod::InApp;
            }
            detected
        };
        detected
    })
}

struct DetectInput<'a> {
    exe: Option<&'a Path>,
    windows_package: Option<PackageKind>,
    flatpak: bool,
    sparkle: bool,
}

fn detect(input: DetectInput<'_>) -> Distribution {
    let plain = |kind, update| Distribution { kind, update, package_root: None };
    match input.windows_package {
        Some(PackageKind::Portable) => {
            return plain(DistributionKind::WindowsPortable, UpdateMethod::InApp);
        }
        Some(PackageKind::Installer) => {
            return plain(DistributionKind::WindowsInstaller, UpdateMethod::InApp);
        }
        None => {}
    }
    if input.flatpak {
        return plain(DistributionKind::LinuxFlatpak, UpdateMethod::Flatpak);
    }
    let Some(exe) = input.exe else {
        return plain(DistributionKind::Other, UpdateMethod::Manual);
    };
    if let Some(root) = linux_tar_root(exe) {
        return Distribution {
            kind: DistributionKind::LinuxTar,
            update: UpdateMethod::ManualArchive,
            package_root: Some(root),
        };
    }
    if is_in_macos_app_bundle(exe) {
        let update = if input.sparkle { UpdateMethod::InApp } else { UpdateMethod::Manual };
        return plain(DistributionKind::MacosApp, update);
    }
    plain(DistributionKind::Other, UpdateMethod::Manual)
}

/// `<root>/bin/bmz-player` with the launcher and the build manifest beside `bin`.
/// The layout comes from `installer/linux-tar/build.sh`.
fn linux_tar_root(exe: &Path) -> Option<PathBuf> {
    if !cfg!(target_os = "linux") {
        return None;
    }
    let bin = exe.parent()?;
    if bin.file_name()? != "bin" {
        return None;
    }
    let root = bin.parent()?;
    (root.join("bmz-player").is_file() && root.join("build-manifest.json").is_file())
        .then(|| root.to_path_buf())
}

fn is_in_macos_app_bundle(exe: &Path) -> bool {
    let Some(macos) = exe.parent() else { return false };
    let Some(contents) = macos.parent() else { return false };
    let Some(bundle) = contents.parent() else { return false };
    macos.file_name().is_some_and(|name| name == "MacOS")
        && contents.file_name().is_some_and(|name| name == "Contents")
        && bundle.extension().is_some_and(|ext| ext.eq_ignore_ascii_case("app"))
}

/// Follows symlinks for the longest existing ancestor, so a data directory that does not
/// exist yet still compares with a canonical package root (e.g. `/var` -> `/private/var`).
fn resolve(path: &Path) -> PathBuf {
    if let Ok(path) = path.canonicalize() {
        return path;
    }
    let lexical: PathBuf = path.components().collect();
    let mut missing = Vec::new();
    let mut ancestor = lexical.as_path();
    while let (Some(parent), Some(name)) = (ancestor.parent(), ancestor.file_name()) {
        missing.push(name);
        if let Ok(existing) = parent.canonicalize() {
            return missing.iter().rev().fold(existing, |path, name| path.join(name));
        }
        ancestor = parent;
    }
    lexical
}

#[cfg(test)]
mod tests {
    use super::*;

    fn input(exe: Option<&Path>) -> DetectInput<'_> {
        DetectInput { exe, windows_package: None, flatpak: false, sparkle: false }
    }

    #[test]
    fn windows_package_manifest_decides_windows_kinds() {
        let portable =
            detect(DetectInput { windows_package: Some(PackageKind::Portable), ..input(None) });
        assert_eq!(portable.kind, DistributionKind::WindowsPortable);
        assert_eq!(portable.update, UpdateMethod::InApp);
        let installer =
            detect(DetectInput { windows_package: Some(PackageKind::Installer), ..input(None) });
        assert_eq!(installer.kind, DistributionKind::WindowsInstaller);
    }

    #[test]
    fn flatpak_is_updated_by_flatpak() {
        let detected =
            detect(DetectInput { flatpak: true, ..input(Some(Path::new("/app/bin/bmz-player"))) });
        assert_eq!(detected.kind, DistributionKind::LinuxFlatpak);
        assert_eq!(detected.update, UpdateMethod::Flatpak);
        assert_eq!(detected.package_root, None);
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn linux_tar_needs_launcher_and_build_manifest_beside_bin() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().join("bmz-player-v1.0.0-linux-x64");
        std::fs::create_dir_all(root.join("bin")).unwrap();
        let exe = root.join("bin/bmz-player");
        std::fs::write(&exe, b"").unwrap();
        assert_eq!(detect(input(Some(&exe))).kind, DistributionKind::Other);

        std::fs::write(root.join("bmz-player"), b"#!/bin/sh\n").unwrap();
        assert_eq!(detect(input(Some(&exe))).kind, DistributionKind::Other);

        std::fs::write(root.join("build-manifest.json"), b"{}").unwrap();
        let detected = detect(input(Some(&exe)));
        assert_eq!(detected.kind, DistributionKind::LinuxTar);
        assert_eq!(detected.update, UpdateMethod::ManualArchive);
        assert_eq!(detected.package_root.as_deref(), Some(root.as_path()));

        let outside = temp.path().join("xdg/bmz-player");
        let location = |data: &Path, cwd: &Path| detected.package_data_location_from(data, cwd);
        assert_eq!(location(&outside, &root), PackageDataLocation::Outside);
        std::fs::create_dir(root.join("data")).unwrap();
        assert_eq!(location(&root.join("data"), temp.path()), PackageDataLocation::PortableDefault);
        assert_eq!(location(Path::new("./data"), &root), PackageDataLocation::PortableDefault);
        // BMZ_DATA_DIR=./custom-data started from the package directory.
        assert_eq!(location(Path::new("./custom-data"), &root), PackageDataLocation::InsidePackage);
        std::fs::create_dir(root.join("custom-data")).unwrap();
        assert_eq!(location(Path::new("./custom-data"), &root), PackageDataLocation::InsidePackage);
        assert_eq!(location(Path::new("custom-data"), temp.path()), PackageDataLocation::Outside);
        // BMZ_DATA_DIR=. or a distributed directory mixes user data with package files.
        for overlapping in [".", "./", "./resources", "resources/user", "./bin", "lib"] {
            assert_eq!(
                location(Path::new(overlapping), &root),
                PackageDataLocation::OverlapsPackageFiles,
                "{overlapping}"
            );
        }
        assert_eq!(location(&root, temp.path()), PackageDataLocation::OverlapsPackageFiles);
        assert_eq!(
            location(Path::new("./resources-copy"), &root),
            PackageDataLocation::InsidePackage
        );
        // A data directory that does not exist yet, reached through a symlinked parent.
        let linked = temp.path().join("linked");
        std::os::unix::fs::symlink(temp.path(), &linked).unwrap();
        let linked_root = linked.join(root.file_name().unwrap());
        assert_eq!(
            location(Path::new("./not-yet"), &linked_root),
            PackageDataLocation::InsidePackage
        );
        // A data/ symlink that points outside still counts as the portable layout.
        std::fs::remove_dir(root.join("data")).unwrap();
        std::fs::create_dir_all(&outside).unwrap();
        std::os::unix::fs::symlink(&outside, root.join("data")).unwrap();
        assert_eq!(location(&root.join("data"), temp.path()), PackageDataLocation::PortableDefault);
    }

    #[test]
    fn macos_bundle_uses_sparkle_only_when_available() {
        let exe = Path::new("/Applications/BMZ Player.app/Contents/MacOS/bmz-player");
        let manual = detect(input(Some(exe)));
        assert_eq!(manual.kind, DistributionKind::MacosApp);
        assert_eq!(manual.update, UpdateMethod::Manual);
        let sparkle = detect(DetectInput { sparkle: true, ..input(Some(exe)) });
        assert_eq!(sparkle.update, UpdateMethod::InApp);
    }

    #[test]
    fn development_builds_are_other() {
        let detected = detect(input(Some(Path::new("/work/target/debug/bmz-player"))));
        assert_eq!(detected.kind, DistributionKind::Other);
        assert_eq!(detected.update, UpdateMethod::Manual);
        assert_eq!(
            detected.package_data_location(Path::new("/work/data")),
            PackageDataLocation::Outside
        );
    }
}
