use super::*;
use crate::config::app_config::PathEntry;
use crate::paths::normalize_library_path;

#[derive(Debug, Serialize, Clone)]
pub(crate) struct Candidate {
    #[serde(serialize_with = "serialize_path")]
    pub first: PathBuf,
    #[serde(serialize_with = "serialize_path")]
    pub second: PathBuf,
    pub shared: usize,
    pub first_only: usize,
    pub second_only: usize,
}

pub(crate) fn within(folder: &Path, roots: &[PathEntry]) -> bool {
    let folder = key(folder);
    roots.iter().any(|r| {
        r.enabled
            && (folder == key(Path::new(&r.path))
                || (r.recursive && folder.starts_with(key(Path::new(&r.path)))))
    })
}
pub(crate) fn key(p: &Path) -> PathBuf {
    let s = normalize_library_path(&p.to_string_lossy());
    #[cfg(windows)]
    let s = s.to_lowercase();
    s.into()
}

pub(crate) fn eligible(folder: &Path, roots: &[PathEntry]) -> Result<()> {
    ensure!(within(folder, roots), "outside enabled song roots: {}", display_path(folder));
    ensure!(
        !roots.iter().any(|r| key(Path::new(&r.path)).starts_with(key(folder))),
        "folder is or contains a configured song root"
    );
    ensure!(!folder.components().any(|c| c.as_os_str() == BACKUPS), "backup directory");
    Ok(())
}

pub(crate) fn list(
    db: &LibraryDatabase,
    roots: &[PathEntry],
    filter: Option<&Path>,
) -> Result<Vec<Candidate>> {
    let mut sql = db
        .conn()
        .prepare("SELECT DISTINCT sha256, folder_path FROM charts WHERE total_notes > 0 ORDER BY sha256, folder_path")?;
    let filter = filter.map(key);
    let mut counts = BTreeMap::new();
    let mut pairs = BTreeMap::new();
    let mut prev = String::new();
    let mut group = Vec::<PathBuf>::new();
    let mut rows = sql.query([])?;
    while let Some(row) = rows.next()? {
        let hash: String = row.get(0)?;
        if hash != prev {
            group.clear();
            prev = hash;
        }
        let path = PathBuf::from(row.get::<_, String>(1)?);
        if !matches!(
            crate::chart_source::ChartLocator::parse(&path),
            Ok(crate::chart_source::ChartLocator::File(_))
        ) || !within(&path, roots)
        {
            continue;
        }
        *counts.entry(path.clone()).or_insert(0usize) += 1;
        for other in &group {
            if filter
                .as_ref()
                .is_none_or(|f| key(other).starts_with(f) || key(&path).starts_with(f))
            {
                *pairs.entry((other.clone(), path.clone())).or_insert(0) += 1;
            }
        }
        group.push(path);
    }
    Ok(pairs
        .into_iter()
        .map(|((first, second), shared)| Candidate {
            first_only: counts[&first] - shared,
            second_only: counts[&second] - shared,
            first,
            second,
            shared,
        })
        .collect())
}

/// Anchor on actual chart bytes, even if the last scan is stale.
pub(crate) fn destinations(
    db: &LibraryDatabase,
    roots: &[PathEntry],
    md5s: &[String],
    sha256s: &[[u8; 32]],
) -> Result<BTreeSet<PathBuf>> {
    scoped_destinations(db, roots, md5s, sha256s, None)
}

pub(super) fn scoped_destinations(
    db: &LibraryDatabase,
    roots: &[PathEntry],
    md5s: &[String],
    sha256s: &[[u8; 32]],
    scope: Option<&Path>,
) -> Result<BTreeSet<PathBuf>> {
    let scope_key = scope.map(key);
    let mut folders = BTreeSet::new();
    for (column, hashes) in [
        ("md5", md5s.to_vec()),
        ("sha256", sha256s.iter().map(|h| crate::storage::common::hash_to_hex(h)).collect()),
    ] {
        if hashes.is_empty() {
            continue;
        }
        let mut stmt = db.conn().prepare(&format!(
            "SELECT f.path, f.sha256 FROM chart_files f
             JOIN chart_file_links l ON l.chart_file_id = f.id
             JOIN charts c ON c.id = l.chart_id
             WHERE c.total_notes > 0 AND f.{column} IN (SELECT value FROM json_each(?1))"
        ))?;
        let mut rows = stmt.query([serde_json::to_string(&hashes)?])?;
        while let Some(row) = rows.next()? {
            let path = PathBuf::from(row.get::<_, String>(0)?);
            let Some(parent) = path.parent() else { continue };
            if !matches!(
                crate::chart_source::ChartLocator::parse(&path),
                Ok(crate::chart_source::ChartLocator::File(_))
            ) || scope_key.as_ref().is_some_and(|root| !key(parent).starts_with(root))
                || !within(parent, roots)
                || !path.try_exists()?
            {
                continue;
            }
            if parent
                .file_name()
                .and_then(|n| n.to_str())
                .and_then(|n| n.strip_prefix("bmz-unassigned-"))
                .is_some_and(|s| s.len() == 64 && s.bytes().all(|b| b.is_ascii_hexdigit()))
            {
                continue;
            }
            let parent = directory(parent)?;
            if scope.is_some_and(|root| !parent.starts_with(root)) {
                continue;
            }
            plain(&path)?;
            let bytes = fs::read(path)?;
            let hash = format!("{:x}", Sha256::digest(bytes));
            if hash == row.get::<_, String>(1)? {
                folders.insert(parent);
            }
        }
    }
    Ok(folders)
}
