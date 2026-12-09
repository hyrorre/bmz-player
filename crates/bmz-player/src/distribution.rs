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
    /// Updated by Flatpak (`flatpak update` or the software center).
    Flatpak,
    /// Extract the new tar.gz into a new directory.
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

impl Distribution {
    /// True when a Linux tar.gz package keeps user data in `<package>/data`.
    pub fn uses_package_data_dir(&self, data_dir: &Path) -> bool {
        self.kind == DistributionKind::LinuxTar
            && self
                .package_root
                .as_deref()
                .is_some_and(|root| same_path(&root.join(LINUX_TAR_PORTABLE_DATA_DIR), data_dir))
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
        detect(DetectInput {
            exe: exe.as_deref(),
            windows_package: windows_kind,
            flatpak: Path::new("/.flatpak-info").exists(),
            sparkle: crate::update::sparkle::available(),
        })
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

fn same_path(a: &Path, b: &Path) -> bool {
    match (a.canonicalize(), b.canonicalize()) {
        (Ok(a), Ok(b)) => a == b,
        _ => a == b,
    }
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

        std::fs::create_dir(root.join("data")).unwrap();
        assert!(detected.uses_package_data_dir(&root.join("data")));
        assert!(!detected.uses_package_data_dir(&temp.path().join("xdg/bmz-player")));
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
        assert!(!detected.uses_package_data_dir(Path::new("/work/data")));
    }
}
