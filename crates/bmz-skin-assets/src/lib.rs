//! Read-only skin assets, including LR2's folder-shaped DX archives and Qwilight ZIPs.
//! No files are extracted. Callers enforce their roots with `resolve_with`.

use std::fs;
use std::path::{Component, Path, PathBuf};

use anyhow::{Context, Result, bail};

mod dxa;
mod zip_assets;
pub use zip_assets::zip_entry_names;
mod path_context;
mod path_policy;
#[cfg(test)]
#[path = "path_policy_tests.rs"]
mod path_policy_tests;
pub use path_context::{SkinPathContext, canonicalize_skin_path};
pub use path_policy::SkinPathPolicy;

/// LR2 can put a case-sensitive tag before the file extension.
pub fn same_path_pattern(left: &str, right: &str) -> bool {
    fn parts(s: &str) -> (&str, &str, &str) {
        let Some(start) = s.find('|') else { return (s, "", "") };
        let end = s.rfind('|').filter(|&pos| pos > start).map_or(s.len(), |pos| pos + 1);
        (&s[..start], &s[start..end], &s[end..])
    }
    let (a, a_tag, a_tail) = parts(left);
    let (b, b_tag, b_tail) = parts(right);
    a.eq_ignore_ascii_case(b) && a_tag == b_tag && a_tail.eq_ignore_ascii_case(b_tail)
}

/// Rank a wildcard definition for a child asset. Prefer the exact prefix,
/// while tags distinguishing e.g. 1P/2P stay case sensitive.
pub fn wildcard_prefix_rank(definition: &str, asset: &str) -> Option<u8> {
    let (prefix, _) = definition.split_once('*')?;
    let (requested, _) = asset.split_once('*')?;
    if definition.contains('|') || asset.contains('|') {
        let matched = asset.get(..definition.len())?;
        return (definition.contains('|') && same_path_pattern(definition, matched))
            .then_some(u8::from(definition != matched));
    }
    prefix.eq_ignore_ascii_case(requested).then_some(u8::from(prefix != requested))
}

pub fn strip_path_prefix<'a>(path: &'a str, prefix: &str) -> Option<&'a str> {
    let (head, rest) = path.split_at_checked(prefix.len())?;
    head.eq_ignore_ascii_case(prefix).then_some(rest)
}

pub fn strip_path_suffix<'a>(path: &'a str, suffix: &str) -> Option<&'a str> {
    let (rest, tail) = path.split_at_checked(path.len().checked_sub(suffix.len())?)?;
    tail.eq_ignore_ascii_case(suffix).then_some(rest)
}

/// A physical file or a file inside a DX/ZIP archive. The logical identity includes
/// the entry name; the backing file supplies metadata for cache invalidation.
#[derive(Debug, Clone)]
pub struct SkinAsset {
    logical: PathBuf,
    backing: PathBuf,
    entry: Option<ArchiveEntry>,
}

#[derive(Debug, Clone)]
enum ArchiveEntry {
    Dxa(dxa::Entry),
    Zip(String),
}

impl SkinAsset {
    pub fn resolve(path: &Path) -> Result<Self> {
        Self::resolve_with(path, |_| true)
    }

    /// Validate the canonical backing file before reading any archive bytes.
    /// Physical files take precedence over entries in same-named archives.
    pub fn resolve_with(path: &Path, mut allowed: impl FnMut(&Path) -> bool) -> Result<Self> {
        Self::resolve_using(path, None, |candidate| {
            let physical = case_insensitive_path(candidate, &mut allowed);
            if !physical.is_file() {
                return Ok(None);
            }
            let backing = fs::canonicalize(&physical)?;
            if !allowed(&backing) {
                bail!("skin asset escapes allowed roots: {}", backing.display());
            }
            Ok(Some(backing))
        })?
        .ok_or_else(|| {
            std::io::Error::new(
                std::io::ErrorKind::NotFound,
                format!("skin asset not found: {}", path.display()),
            )
            .into()
        })
    }

    /// The policy must approve each physical path before we probe an archive.
    fn resolve_in(path: &Path, policy: &SkinPathPolicy, fallback: bool) -> Result<Option<Self>> {
        let file = |candidate: &Path, correct_case: bool| {
            // DXA lookup can ascend past the root. Never probe such a sibling.
            if policy.lexical_candidate(candidate).is_err() {
                return Ok(None);
            }
            Ok(policy.resolve_existing_components(candidate, correct_case)?.filter(|p| p.is_file()))
        };
        let exact_pass = (!fallback).then_some(policy);
        let Some(asset) = Self::resolve_using(path, exact_pass, |p| file(p, fallback))? else {
            return Ok(None);
        };
        // Consumers reopen the logical name, which may have different spelling
        // or a different parent after resolving the archive's own links.
        if matches!(asset.entry, Some(ArchiveEntry::Dxa(_))) && asset.logical != path {
            // Mirror the consumer's full lookup, including folded physical
            // overrides at the link target, even on the first pass.
            let Some(reopened) = Self::resolve_using(&asset.logical, None, |p| file(p, true))?
            else {
                return Ok(None);
            };
            if reopened.is_archived() && reopened.logical != asset.logical {
                bail!("ambiguous skin archive path: {}", asset.logical.display());
            }
            return Ok(Some(reopened));
        }
        Ok(Some(asset))
    }

    fn resolve_using(
        path: &Path,
        exact_pass: Option<&SkinPathPolicy>,
        mut file: impl FnMut(&Path) -> Result<Option<PathBuf>>,
    ) -> Result<Option<Self>> {
        let normalized = ordinary_windows_path(path);
        let path = normalized.as_path();
        if let Some((archive, entry)) = zip_assets::split_path(path)? {
            let Some(backing) = file(&archive)? else { return Ok(None) };
            let Some(name) = archive_entry(zip_assets::find_entry(&backing, &entry))? else {
                return Ok(None);
            };
            let logical = PathBuf::from(format!("{}!skin/{name}", backing.display()));
            return Ok(Some(Self { logical, backing, entry: Some(ArchiveEntry::Zip(name)) }));
        }
        if let Some(backing) = file(path)? {
            return Ok(Some(Self { logical: backing.clone(), backing, entry: None }));
        }
        for (directory, archive) in dxa_candidates(path) {
            let Some(backing) = file(&archive)? else {
                continue;
            };
            // Readers try a physical file, then the nearest DXA, with case
            // correction. Check any overrides skipped by the exact pass
            // before parsing an outer DXA or handing out its logical path.
            if let Some(policy) = exact_pass {
                let nearer = dxa_candidates(path).take_while(|(dir, _)| *dir != directory);
                for candidate in std::iter::once(path.to_owned()).chain(nearer.map(|(_, p)| p)) {
                    if policy
                        .resolve_existing_components(&candidate, true)?
                        .is_some_and(|p| p.is_file())
                    {
                        return Ok(None);
                    }
                }
            }
            let relative = path.strip_prefix(directory)?;
            let requested = entry_name(relative)?;
            let Some(entry) = archive_entry(dxa::find_entry(&backing, &requested))
                .with_context(|| format!("failed to resolve DXA asset: {}", path.display()))?
            else {
                return Ok(None);
            };
            // The backing path was already matched component by component.
            // An authorized link can change its canonical name.
            if exact_pass.is_some() && entry.name != requested {
                return Ok(None);
            }
            let logical = backing.with_extension("").join(&entry.name);
            return Ok(Some(Self { logical, backing, entry: Some(ArchiveEntry::Dxa(entry)) }));
        }
        Ok(None)
    }

    pub fn logical_path(&self) -> &Path {
        &self.logical
    }

    pub fn backing_path(&self) -> &Path {
        &self.backing
    }

    pub fn is_archived(&self) -> bool {
        self.entry.is_some()
    }

    pub fn read(&self) -> Result<Vec<u8>> {
        match &self.entry {
            Some(ArchiveEntry::Dxa(entry)) => dxa::read_entry(&self.backing, entry),
            Some(ArchiveEntry::Zip(name)) => zip_assets::read_entry(&self.backing, name),
            None => fs::read(&self.backing)
                .with_context(|| format!("failed to read skin asset: {}", self.backing.display())),
        }
    }
}

// A virtual path may be built by joining a slash-separated font page to a
// canonical Windows path. Verbatim paths disable mixed-separator handling.
fn ordinary_windows_path(path: &Path) -> PathBuf {
    #[cfg(windows)]
    {
        let text = path.to_string_lossy();
        if let Some(rest) = text.strip_prefix(r"\\?\UNC\") {
            return PathBuf::from(format!(r"\\{rest}"));
        }
        if let Some(rest) = text.strip_prefix(r"\\?\")
            && rest.as_bytes().get(1) == Some(&b':')
        {
            return PathBuf::from(rest);
        }
    }
    path.to_path_buf()
}

// Only a missing member is optional. A NotFound error from walking the
// backing path (e.g. a dangling link) must still fail the policy check.
fn archive_entry<T>(result: Result<T>) -> Result<Option<T>> {
    match result {
        Err(error)
            if error
                .downcast_ref::<std::io::Error>()
                .is_some_and(|e| e.kind() == std::io::ErrorKind::NotFound) =>
        {
            Ok(None)
        }
        other => other.map(Some),
    }
}

pub fn read(path: &Path) -> Result<Vec<u8>> {
    SkinAsset::resolve(path)?.read()
}

pub fn is_file(path: &Path) -> bool {
    SkinAsset::resolve(path).is_ok()
}

fn dxa_candidates(path: &Path) -> impl Iterator<Item = (&Path, PathBuf)> {
    path.ancestors().skip(1).filter_map(|directory| {
        let mut name = directory.file_name()?.to_os_string();
        name.push(".dxa");
        Some((directory, directory.with_file_name(name)))
    })
}

fn entry_name(path: &Path) -> Result<String> {
    let mut parts = Vec::new();
    for part in path.components() {
        let Component::Normal(part) = part else {
            bail!("invalid DXA entry path: {}", path.display())
        };
        let part = part.to_str().context("non-Unicode DXA entry path")?;
        dxa::validate_name(part)?;
        parts.push(part);
    }
    if parts.is_empty() {
        bail!("empty DXA entry path");
    }
    Ok(parts.join("/"))
}

/// LR2 packages commonly differ in ASCII case between CSV and disk names.
fn case_insensitive_path(path: &Path, allowed: &mut impl FnMut(&Path) -> bool) -> PathBuf {
    if path.exists() {
        return path.to_path_buf();
    }
    let Some(parent) = path.parent() else { return path.to_path_buf() };
    let Some(name) = path.file_name().and_then(|name| name.to_str()) else {
        return path.to_path_buf();
    };
    let parent = case_insensitive_path(parent, allowed);
    let exact = parent.join(name);
    if exact.exists() {
        return exact;
    }
    let dir = if parent.as_os_str().is_empty() { Path::new(".") } else { &parent };
    let Ok(canonical_parent) = fs::canonicalize(dir) else { return exact };
    if !allowed(&canonical_parent) {
        return exact;
    }
    find_ascii_case_child(&canonical_parent, std::ffi::OsStr::new(name)).unwrap_or(exact)
}

fn find_ascii_case_child(directory: &Path, name: &std::ffi::OsStr) -> Option<PathBuf> {
    fs::read_dir(directory)
        .ok()?
        .flatten()
        .filter(|entry| {
            entry.file_name().as_encoded_bytes().eq_ignore_ascii_case(name.as_encoded_bytes())
        })
        .min_by_key(|entry| entry.file_name())
        .map(|entry| entry.path())
}

#[cfg(test)]
mod tests;
