use crate::{
    canonicalize_skin_path,
    path_context::{lexical_normalize, simplify_verbatim_path},
};
use anyhow::{Context, Result, bail};
use std::fs;
use std::io::ErrorKind;
use std::path::{Path, PathBuf};

/// Host-supplied immutable authority shared by every skin format and traversal.
/// Resolving a child never adds a root.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SkinPathPolicy {
    roots: Vec<PathBuf>,
    aliases: Vec<(PathBuf, PathBuf)>,
}

impl SkinPathPolicy {
    pub fn new(roots: impl IntoIterator<Item = PathBuf>) -> Result<Self> {
        let mut policy = Self { roots: Vec::new(), aliases: Vec::new() };
        for root in roots {
            if root.as_os_str().is_empty() {
                bail!("empty skin root");
            }
            let logical = lexical_normalize(&simplify_verbatim_path(std::path::absolute(&root)?))?;
            let canonical = match canonicalize_skin_path(&root) {
                Ok(path) => path,
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => continue,
                Err(error) => {
                    return Err(error).with_context(|| {
                        format!("failed to resolve skin root: {}", root.display())
                    });
                }
            };
            if !canonical.is_dir() {
                bail!("skin root is not a directory: {}", root.display());
            }
            if !policy.roots.contains(&canonical) {
                policy.roots.push(canonical.clone());
            }
            policy.aliases.push((logical, canonical));
        }
        policy.aliases.sort_by_key(|(path, _)| std::cmp::Reverse(path.components().count()));
        Ok(policy)
    }

    pub fn roots(&self) -> &[PathBuf] {
        &self.roots
    }

    /// Preserve explicitly configured aliases when passing authority to a new
    /// loader. Canonical roots alone would lose valid root-link references.
    pub fn root_paths(&self) -> Vec<PathBuf> {
        let mut paths = self.roots.clone();
        for (alias, _) in &self.aliases {
            if !paths.contains(alias) {
                paths.push(alias.clone());
            }
        }
        paths
    }

    pub fn lexical_candidate(&self, path: &Path) -> Result<PathBuf> {
        if path.as_os_str().is_empty() || path.to_string_lossy().contains('\0') {
            bail!("empty or invalid skin path");
        }
        let path = lexical_normalize(&simplify_verbatim_path(std::path::absolute(path)?))?;
        for (alias, root) in &self.aliases {
            if let Ok(relative) = path.strip_prefix(alias) {
                return Ok(root.join(relative));
            }
        }
        if self.roots.iter().any(|root| path.starts_with(root)) {
            return Ok(path);
        }
        bail!(
            "skin path escapes skin root: {}; explicitly select this external skin or configure its allowed roots",
            path.display()
        )
    }

    pub fn resolve(&self, path: &Path) -> Result<PathBuf> {
        // Reject unknown absolute/network paths before touching them.
        let candidate = self.lexical_candidate(path)?;
        let canonical = canonicalize_skin_path(&candidate).with_context(|| {
            format!(
                "failed to resolve skin path (missing, broken or cyclic link): {}",
                candidate.display()
            )
        })?;
        if !self.roots.iter().any(|root| canonical.starts_with(root)) {
            bail!(
                "skin link escapes skin root: {} -> {}",
                candidate.display(),
                canonical.display()
            );
        }
        Ok(canonical)
    }

    /// Resolve one component at a time from an authorized root. Case fallback
    /// may list only a directory already validated by the policy.
    pub(crate) fn resolve_existing_components(
        &self,
        path: &Path,
        ascii_case_fallback: bool,
    ) -> Result<Option<PathBuf>> {
        self.walk(path, ascii_case_fallback, false)
    }

    fn walk(
        &self,
        path: &Path,
        ascii_case_fallback: bool,
        allow_missing: bool,
    ) -> Result<Option<PathBuf>> {
        let candidate = self.lexical_candidate(path)?;
        let root = self
            .roots
            .iter()
            .filter(|root| candidate.starts_with(root))
            .max_by_key(|root| root.components().count())
            .context("skin path has no authorized root")?;
        let mut directory = self.resolve(root)?;
        let mut parts = candidate.strip_prefix(root)?.components();
        while let Some(part) = parts.next() {
            let name = part.as_os_str();
            let exact = directory.join(name);
            let child = match fs::symlink_metadata(&exact) {
                Ok(_) => exact,
                Err(error) if error.kind() == ErrorKind::NotFound => {
                    if !ascii_case_fallback {
                        return Ok(None);
                    }
                    let Some(found) = crate::find_ascii_case_child(&directory, name) else {
                        return Ok(allow_missing.then(|| {
                            if parts.as_path().as_os_str().is_empty() {
                                exact
                            } else {
                                exact.join(parts.as_path())
                            }
                        }));
                    };
                    found
                }
                Err(error) if error.kind() == ErrorKind::NotADirectory => return Ok(None),
                Err(error) => return Err(error).with_context(|| exact.display().to_string()),
            };
            // Validate links before touching any of their children, even when
            // a later link could bring the final path back inside a root.
            directory = self.resolve(&child)?;
        }
        Ok(Some(directory))
    }

    /// Names for the memory overlay, never permission to create disk files.
    pub fn resolve_or_missing(&self, path: &Path) -> Result<PathBuf> {
        self.walk(path, true, true)?.context("skin path parent is not a directory")
    }
}
