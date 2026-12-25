use super::*;
use crate::config::profile_config::{SkinAccessGrant, SkinConfig};

#[cfg(test)]
#[path = "skin_access_tests.rs"]
mod tests;

impl AppPaths {
    /// 画面でのスキン切り替えと保存パスの付け替えで同じ履歴キーを使う。
    pub(crate) fn skin_history_path<'a>(
        &self,
        path: &str,
        grant_entry: impl FnOnce(&Path) -> Option<&'a str>,
    ) -> String {
        let path = path.trim();
        let Some(resolved) = self.resolve_optional_path_ref(path).ok().flatten() else {
            return path.to_owned();
        };
        let (entry, fallback) = if let Some(grant) = grant_entry(&resolved) {
            // Keep the identity pinned to the approved file even when the link is unavailable.
            let entry = Path::new(grant);
            if !entry.is_absolute() {
                return path.to_owned();
            }
            (entry, grant)
        } else {
            (resolved.as_path(), path)
        };
        let reference = if path.starts_with(RESOURCE_PATH_PREFIX) {
            self.resource_path_ref(entry).or_else(|| self.data_path_ref(entry))
        } else if path.starts_with(DATA_PATH_PREFIX) {
            self.data_path_ref(entry).or_else(|| self.resource_path_ref(entry))
        } else {
            let data = self.data_path_ref(entry);
            let resource = self.resource_path_ref(entry);
            match (data, resource) {
                (Some(data), Some(resource)) => {
                    let data_relative = data.strip_prefix(DATA_PATH_PREFIX).unwrap_or_default();
                    let resource_relative =
                        resource.strip_prefix(RESOURCE_PATH_PREFIX).unwrap_or_default();
                    // A shared root is listed as bundled. A nested resource root may
                    // also be the only one that lists the skin in its catalog.
                    if data_relative == resource_relative
                        || (resource_relative.starts_with("skins/")
                            && !data_relative.starts_with("skins/"))
                    {
                        Some(resource)
                    } else {
                        Some(data)
                    }
                }
                (data, resource) => data.or(resource),
            }
        };
        reference.unwrap_or_else(|| fallback.to_owned())
    }

    pub fn skin_access_key(&self, path: &Path) -> Result<String> {
        Ok(normalize_library_path(&std::path::absolute(path)?.to_string_lossy()))
    }

    /// Called for a selected profile entry, never for automatic discovery.
    pub fn skin_path_context(
        &self,
        skin: &SkinConfig,
        path: &Path,
    ) -> Result<bmz_skin::SkinPathContext> {
        self.skin_path_context_with_access(&skin.external_access, path)
    }

    pub fn skin_path_context_with_access(
        &self,
        access: &std::collections::BTreeMap<String, SkinAccessGrant>,
        path: &Path,
    ) -> Result<bmz_skin::SkinPathContext> {
        let mut roots = self.skin_library_roots();
        if let Some(grant) = access.get(&self.skin_access_key(path)?) {
            let real = bmz_skin_assets::canonicalize_skin_path(path)?;
            anyhow::ensure!(
                normalize_library_path(&real.to_string_lossy()) == grant.entry,
                "external skin link target changed; update its skin.external_access grant in profile.toml: {}",
                path.display()
            );
            roots.extend(grant.roots.iter().map(PathBuf::from));
            return bmz_skin::SkinPathContext::new(&real, roots);
        }
        bmz_skin::SkinPathContext::new(path, roots)
            .context("skin access denied; place the skin in a skin library or add an explicit per-entry skin.external_access grant to profile.toml")
    }

    /// No header read or Lua evaluation occurs during authorization.
    pub fn approve_skin_path(&self, skin: &mut SkinConfig, path: &Path) -> Result<()> {
        let entry = bmz_skin_assets::canonicalize_skin_path(path)?;
        anyhow::ensure!(entry.is_file(), "select a skin file");
        let parent = entry.parent().context("skin entry has no parent")?;
        check_skin_access_root(parent, &self.protected_skin_dirs())?;
        skin.external_access.insert(
            self.skin_access_key(path)?,
            SkinAccessGrant {
                entry: normalize_library_path(&entry.to_string_lossy()),
                roots: vec![normalize_library_path(&parent.to_string_lossy())],
            },
        );
        Ok(())
    }

    pub(super) fn protected_skin_dirs(&self) -> Vec<PathBuf> {
        let mut broad = vec![self.resource_dir.clone(), self.data_dir.clone()];
        broad
            .extend(["HOME", "USERPROFILE"].into_iter().filter_map(env::var_os).map(PathBuf::from));
        broad.extend(
            [&self.resource_dir, &self.data_dir]
                .into_iter()
                .filter_map(|path| path.parent().map(Path::to_path_buf)),
        );
        if let Some(exe_dir) =
            env::current_exe().ok().and_then(|path| path.parent().map(Path::to_path_buf))
        {
            broad.push(exe_dir);
        }
        broad
    }
}

/// The destination of a migration may not exist yet. Resolve only the existing
/// prefix of the directory, never a new link inside an approved skin tree.
pub(super) fn planned_skin_dir(path: &Path) -> std::io::Result<PathBuf> {
    let mut parent = path;
    loop {
        match bmz_skin_assets::canonicalize_skin_path(parent) {
            Ok(mut real) => {
                if parent != path {
                    real.push(path.strip_prefix(parent).expect("ancestor of the destination"));
                }
                return Ok(real);
            }
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                // A dangling link is not an uncreated directory.
                if parent.symlink_metadata().is_ok() {
                    return Err(error);
                }
                parent = parent.parent().ok_or(error)?;
            }
            Err(error) => return Err(error),
        }
    }
}

/// 新しい許可と保存パスの付け替えで同じ広さの制限を使う。
pub(super) fn check_skin_access_root(root: &Path, protected: &[PathBuf]) -> Result<()> {
    let real = match bmz_skin_assets::canonicalize_skin_path(root) {
        Ok(path) => path,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => root.to_path_buf(),
        Err(error) => return Err(error.into()),
    };
    anyhow::ensure!(
        real.parent().is_some()
            && !protected
                .iter()
                .any(|dir| planned_skin_dir(dir).is_ok_and(|dir| dir.starts_with(&real))),
        "skin access root is too broad: {}. Choose a dedicated skin folder",
        root.display()
    );
    Ok(())
}
