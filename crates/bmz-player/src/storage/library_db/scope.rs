use super::*;
use crate::config::app_config::PathEntry;
use crate::storage::scan::{REMOVAL_CONFIRMATION_LIMIT, RemovalCandidates, ScanReport};

#[derive(Debug, Clone, Serialize, Deserialize)]
struct SongRootPath {
    #[serde(flatten)]
    entry: PathEntry,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    canonical_path: Option<String>,
    /// Explicit scan targets stay usable until a successful full reconciliation.
    #[serde(default)]
    partial_scan: bool,
}

/// Persisted lookup scope. Reading it never accesses song disks.
#[derive(Debug, Clone)]
pub(crate) struct SongRootScope {
    roots: Option<Vec<SongRootPath>>,
}

impl SongRootScope {
    pub(crate) fn load(conn: &Connection) -> Result<Self> {
        let roots =
            configured_scope_json(conn)?.map(|json| serde_json::from_str(&json)).transpose()?;
        Ok(Self { roots })
    }

    fn retained_roots(&self, entries: &[PathEntry]) -> Vec<SongRootPath> {
        entries
            .iter()
            .map(|entry| {
                let key = normalize_library_path(&entry.path);
                let canonical_path = self
                    .roots
                    .iter()
                    .flatten()
                    .find(|previous| normalize_library_path(&previous.entry.path) == key)
                    .and_then(|previous| previous.canonical_path.clone());
                SongRootPath { entry: entry.clone(), canonical_path, partial_scan: false }
            })
            .collect()
    }

    pub(crate) fn is_unrestricted(&self) -> bool {
        self.roots.is_none()
    }

    pub(crate) fn contains_file(&self, path: &str) -> bool {
        self.roots.as_ref().is_some_and(|roots| {
            roots.iter().any(|root| !root.partial_scan && root.contains_file(path))
        })
    }

    pub(crate) fn contains_file_in_enabled_root(&self, path: &str) -> bool {
        self.roots.as_ref().is_some_and(|roots| {
            roots
                .iter()
                .any(|root| !root.partial_scan && root.entry.enabled && root.contains_file(path))
        })
    }

    pub(crate) fn contains_file_in_partial_scan(&self, path: &str) -> bool {
        self.roots.as_ref().is_some_and(|roots| {
            roots.iter().any(|root| root.partial_scan && root.contains_file(path))
        })
    }
}

impl SongRootPath {
    fn refresh_canonical_path(&mut self) {
        if let Ok(path) = Path::new(&self.entry.path).canonicalize() {
            self.canonical_path = Some(normalize_library_path(&path.to_string_lossy()));
        }
    }

    fn covers_root(&self, other: &Self) -> bool {
        if !self.entry.recursive && other.entry.recursive {
            return false;
        }
        let paths = |root: &Self| {
            [Some(root.entry.path.as_str()), root.canonical_path.as_deref()]
                .into_iter()
                .flatten()
                .map(|path| {
                    let path = normalize_library_path(path).trim_end_matches('/').to_string();
                    #[cfg(windows)]
                    let path = path.to_lowercase();
                    path
                })
                .collect::<Vec<_>>()
        };
        let own_paths = paths(self);
        paths(other).iter().any(|path| {
            own_paths.contains(path) || (self.entry.recursive && self.contains_file(path))
        })
    }

    fn contains_file(&self, path: &str) -> bool {
        song_root_contains_file(&self.entry, path)
            || self.canonical_path.as_deref().is_some_and(|canonical_path| {
                song_root_path_contains_file(canonical_path, self.entry.recursive, path)
            })
    }
}

/// A lexical membership check also works for disconnected or removed roots.
pub(crate) fn song_root_contains_file(root: &PathEntry, path: &str) -> bool {
    song_root_path_contains_file(&root.path, root.recursive, path)
}

fn song_root_path_contains_file(root_path: &str, recursive: bool, path: &str) -> bool {
    RootScope::new(root_path, recursive).contains_key(&scope_key(path))
}

/// The spelling [`RootScope`] compares: the archive container for a virtual entry,
/// normalized, and case-folded on Windows. Compute it once per registered path.
pub(crate) fn scope_key(path: &str) -> String {
    if !path.contains(['!', '\\']) && !path.starts_with("//?/") {
        #[cfg(windows)]
        return path.to_lowercase();
        #[cfg(not(windows))]
        return path.to_owned();
    }
    let path = crate::chart_source::ChartLocator::parse(Path::new(path))
        .map(|locator| normalize_library_path(&locator.container_path().to_string_lossy()))
        .unwrap_or_else(|_| normalize_library_path(path));
    #[cfg(windows)]
    let path = path.to_lowercase();
    path
}

/// A root's lexical scope, normalized once for many membership checks.
pub(crate) struct RootScope {
    /// Normalized root, case-folded on Windows and without a trailing separator.
    key: String,
    prefix: String,
    recursive: bool,
    archive: bool,
}

impl RootScope {
    pub(crate) fn new(root_path: &str, recursive: bool) -> Self {
        let root_path = normalize_library_path(root_path);
        #[cfg(windows)]
        let root_path = root_path.to_lowercase();
        let archive = crate::chart_source::is_archive_file(Path::new(&root_path));
        let key = root_path.trim_end_matches('/').to_string();
        Self { prefix: format!("{key}/"), key, recursive, archive }
    }

    pub(crate) fn of(root: &PathEntry) -> Self {
        Self::new(&root.path, root.recursive)
    }

    /// Whether the registered path with this [`scope_key`] lies in the scope.
    pub(crate) fn contains_key(&self, key: &str) -> bool {
        if self.archive && self.key == key {
            return true;
        }
        key.strip_prefix(&self.prefix).is_some_and(|relative| {
            !relative.is_empty() && (self.recursive || !relative.contains('/'))
        })
    }

    /// Whether `key` names this root itself (an archive root's own entries).
    pub(crate) fn is_root_key(&self, key: &str) -> bool {
        self.key == key.trim_end_matches('/')
    }
}

impl LibraryDatabase {
    /// Configured and partial scopes that a different scan must not invalidate.
    pub(crate) fn retained_song_root_entries(&self) -> Result<Vec<PathEntry>> {
        Ok(SongRootScope::load(&self.conn)?
            .roots
            .unwrap_or_default()
            .into_iter()
            .flat_map(|root| {
                let canonical =
                    root.canonical_path.map(|path| PathEntry { path, ..root.entry.clone() });
                std::iter::once(root.entry).chain(canonical)
            })
            .collect())
    }

    pub fn configured_song_roots(&self) -> Result<Option<Vec<PathEntry>>> {
        configured_song_roots(&self.conn)
    }

    /// Publish the session's lookup scope without deleting charts. Full cleanup
    /// separately requires saved settings and an unchanged scan snapshot.
    pub fn set_configured_song_roots(&self, roots: &[PathEntry]) -> Result<()> {
        // Resolve aliases only when publishing configuration, retaining the last
        // successful resolution while a configured root is offline.
        let tx = rusqlite::Transaction::new_unchecked(
            &self.conn,
            rusqlite::TransactionBehavior::Immediate,
        )?;
        let previous = SongRootScope::load(&tx)?;
        let mut resolved = previous.retained_roots(roots);
        for root in &mut resolved {
            root.refresh_canonical_path();
        }
        // Publishing settings (including at startup) must not erase partial scans.
        // Once a target becomes configured, it follows that setting from now on.
        let partial: Vec<_> = previous
            .roots
            .into_iter()
            .flatten()
            .filter(|root| {
                root.partial_scan && !resolved.iter().any(|configured| configured.covers_root(root))
            })
            .collect();
        resolved.extend(partial);
        store_scope_roots(&tx, &resolved)?;
        tx.commit()?;
        Ok(())
    }

    pub(crate) fn register_partial_song_roots(&self, roots: &[PathEntry]) -> Result<()> {
        let tx = rusqlite::Transaction::new_unchecked(
            &self.conn,
            rusqlite::TransactionBehavior::Immediate,
        )?;
        let previous = SongRootScope::load(&tx)?;
        let mut targets = previous.retained_roots(roots);
        let Some(mut stored) = previous.roots else {
            // Legacy databases already allow all registrations.
            return Ok(());
        };
        for target in &mut targets {
            if !target.entry.enabled {
                continue;
            }
            target.refresh_canonical_path();
            for root in &mut stored {
                if root.partial_scan
                    && normalize_library_path(&root.entry.path)
                        == normalize_library_path(&target.entry.path)
                {
                    root.canonical_path = target.canonical_path.clone();
                }
            }
            if stored.iter().any(|root| root.covers_root(target)) {
                continue;
            }
            target.partial_scan = true;
            stored.retain(|root| !root.partial_scan || !target.covers_root(root));
            stored.push(target.clone());
        }
        store_scope_roots(&tx, &stored)?;
        tx.commit()?;
        Ok(())
    }

    /// Disabled/offline roots and rootless CLI/Viewer imports retain their records.
    /// Returns an error if cleanup requires a bulk removal review in Select.
    pub fn reconcile_configured_song_roots(&mut self, roots: &[PathEntry]) -> Result<usize> {
        let mut report = ScanReport::default();
        self.apply_scan_cleanup(&mut report, Some(roots), None, false)?;
        Ok(report.into_completed_summary()?.removed_files)
    }

    /// Full scans combine omissions and registrations outside the configured roots.
    /// A confirmation is valid only for the exact registrations found again on rescan.
    pub(crate) fn finish_song_scan(
        &mut self,
        report: &mut ScanReport,
        roots: Option<&[PathEntry]>,
        approved: Option<&RemovalCandidates>,
    ) -> Result<()> {
        self.apply_scan_cleanup(report, roots, approved, true)
    }

    fn apply_scan_cleanup(
        &mut self,
        report: &mut ScanReport,
        roots: Option<&[PathEntry]>,
        approved: Option<&RemovalCandidates>,
        require_published_scope: bool,
    ) -> Result<()> {
        let started = std::time::Instant::now();
        let tx = self.conn.transaction()?;
        if let Some(roots) = roots {
            let previous = SongRootScope::load(&tx)?;
            let configured = if require_published_scope {
                // Settings can be published between Select's reply and this transaction.
                // Preserve IR-only edits, which don't change the scan scope.
                let published: Vec<_> =
                    previous.roots.into_iter().flatten().filter(|r| !r.partial_scan).collect();
                anyhow::ensure!(
                    published.len() == roots.len()
                        && published.iter().zip(roots).all(|(r, expected)| {
                            r.entry.path == expected.path
                                && r.entry.enabled == expected.enabled
                                && r.entry.recursive == expected.recursive
                        }),
                    "published song roots changed before cleanup"
                );
                published
            } else {
                previous.retained_roots(roots)
            };
            store_scope_roots(&tx, &configured)?;
            Self::collect_outside_scope(&tx, configured, &mut report.removals)?;
        }
        let removed = &report.removals;
        if (removed.len() >= REMOVAL_CONFIRMATION_LIMIT || approved.is_some())
            && !removed.is_empty()
            && approved != Some(removed)
        {
            tracing::warn!(
                registrations = removed.len(),
                "retaining library registrations pending confirmation"
            );
            // Roll back the retirement of partial roots as well.
            return Ok(());
        }
        let ids: Vec<_> = removed.keys().copied().collect();
        if !ids.is_empty() {
            let mut check = tx.prepare("SELECT path FROM chart_files WHERE id=?1")?;
            for (id, path) in removed {
                let current: Option<String> = check.query_row([id], |row| row.get(0)).optional()?;
                anyhow::ensure!(
                    current.as_deref() == Some(path.as_str()),
                    "registration changed during scan; rescan required"
                );
            }
            super::database_write::inherit_first_seen_at(&tx, &ids)?;
            super::database_write::delete_chart_files(&tx, &ids)?;
        }
        if roots.is_some() {
            tx.execute("DELETE FROM roots WHERE NOT EXISTS (SELECT 1 FROM chart_files WHERE root_id = roots.id)", [])?;
        }
        tx.commit()?;
        report.summary.removed_files += ids.len();
        report.removals.clear();
        let elapsed = started.elapsed().as_millis();
        report.timing.total_ms += elapsed;
        report.timing.prune_ms += elapsed;
        Ok(())
    }

    fn collect_outside_scope(
        tx: &Connection,
        configured: Vec<SongRootPath>,
        removed: &mut RemovalCandidates,
    ) -> Result<()> {
        let scope = SongRootScope { roots: Some(configured) };
        // Same membership as `scope.contains_file`, with each root normalized once.
        let scopes: Vec<RootScope> = scope
            .roots
            .iter()
            .flatten()
            .filter(|root| !root.partial_scan)
            .flat_map(|root| {
                let canonical = root
                    .canonical_path
                    .as_deref()
                    .map(|path| RootScope::new(path, root.entry.recursive));
                std::iter::once(RootScope::of(&root.entry)).chain(canonical)
            })
            .collect();
        {
            let mut stmt =
                tx.prepare("SELECT id, path FROM chart_files WHERE root_id IS NOT NULL")?;
            let mut rows = stmt.query([])?;
            while let Some(row) = rows.next()? {
                let key = scope_key(row.get_ref(1)?.as_str()?);
                if !scopes.iter().any(|scope| scope.contains_key(&key)) {
                    removed.insert(row.get(0)?, row.get(1)?);
                }
            }
        }
        Ok(())
    }
}

pub(crate) fn configured_song_roots(conn: &Connection) -> Result<Option<Vec<PathEntry>>> {
    Ok(SongRootScope::load(conn)?.roots.map(|roots| {
        roots.into_iter().filter(|root| !root.partial_scan).map(|root| root.entry).collect()
    }))
}

fn store_scope_roots(conn: &Connection, roots: &[SongRootPath]) -> Result<()> {
    conn.execute(
        "INSERT INTO library_song_scope (id, roots_json) VALUES (1, ?1)
         ON CONFLICT(id) DO UPDATE SET roots_json = excluded.roots_json
         WHERE library_song_scope.roots_json <> excluded.roots_json",
        [serde_json::to_string(roots)?],
    )?;
    Ok(())
}

fn configured_scope_json(conn: &Connection) -> Result<Option<String>> {
    // Course repair also runs during migrations preceding the scope table.
    let has_scope: bool = conn.query_row("SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE type = 'table' AND name = 'library_song_scope')", [], |row| row.get(0))?;
    if !has_scope {
        return Ok(None);
    }
    let json: Option<String> = conn
        .query_row("SELECT roots_json FROM library_song_scope WHERE id = 1", [], |row| row.get(0))
        .optional()?;
    Ok(json)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::app_config::ScanConfig;
    use crate::storage::migration::{LIBRARY_MIGRATIONS, run_migrations};
    use crate::storage::scan::scan_song_roots;
    #[cfg(unix)]
    use std::time::{SystemTime, UNIX_EPOCH};

    #[test]
    fn rebasing_preserves_partial_scan_membership_at_the_new_location() {
        use crate::paths::rebase::{PathRebaser, RebaseReport, SkinRefs, rebase_library_db};
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("library.db");
        let mut conn = Connection::open(&path).unwrap();
        configure_connection(&conn).unwrap();
        run_migrations(&mut conn, LIBRARY_MIGRATIONS).unwrap();
        let db = LibraryDatabase::from_connection(conn);
        let root = PathEntry {
            path: "/old/partial".into(),
            enabled: true,
            recursive: true,
            disable_ir: false,
        };
        db.set_configured_song_roots(&[]).unwrap();
        db.register_partial_song_roots(&[root]).unwrap();
        drop(db);
        let rebaser =
            PathRebaser::new(Path::new("/old"), Path::new("/new"), SkinRefs::DataRelative);
        rebase_library_db(&path, &rebaser, &mut RebaseReport::default(), true).unwrap();
        let scope = SongRootScope::load(&Connection::open(&path).unwrap()).unwrap();
        assert!(scope.contains_file_in_partial_scan("/new/partial/song.bms"));
        assert!(!scope.contains_file_in_partial_scan("/old/partial/song.bms"));
        assert!(!scope.contains_file("/new/partial/song.bms"));
    }

    #[test]
    fn scope_membership_respects_boundaries_recursion_and_windows_paths() {
        let mut root = PathEntry {
            path: "C:/BMS/".into(),
            enabled: false,
            recursive: false,
            disable_ir: false,
        };
        assert!(song_root_contains_file(&root, "C:/BMS/song.bms"));
        assert!(!song_root_contains_file(&root, "C:/BMS-old/song.bms"));
        assert!(!song_root_contains_file(&root, "C:/BMS/sub/song.bms"));
        assert!(!song_root_contains_file(&root, "C:/BMS/"));
        root.recursive = true;
        assert!(song_root_contains_file(&root, r"\\?\C:\BMS\sub\song.bms"));
        assert!(song_root_contains_file(&root, "C:/BMS/曲.TAR.GZ!/song/a.bms"));
        assert!(!song_root_contains_file(&root, "C:/other/曲.ZIP!/C:/BMS/a.bms"));
        assert!(song_root_contains_file(&root, "C:/BMS/non!archive/song.bms"));
        #[cfg(windows)]
        assert!(song_root_contains_file(&root, "c:/bms/sub/song.bms"));
    }

    #[cfg(unix)]
    #[test]
    fn scope_membership_matches_canonical_aliases_and_retains_lexical_offline_roots() {
        let stamp = SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_nanos();
        let temp =
            std::env::temp_dir().join(format!("bmz-scope-alias-{}-{stamp}", std::process::id()));
        let actual_root = temp.join("actual");
        let alias_root = temp.join("alias");
        std::fs::create_dir_all(&actual_root).unwrap();
        std::os::unix::fs::symlink(&actual_root, &alias_root).unwrap();

        let db_path = temp.join("library.db");
        crate::storage::migration::migrate_library_db(&db_path).unwrap();
        let mut db = LibraryDatabase::open(&db_path).unwrap();
        let roots = vec![PathEntry {
            path: alias_root.to_string_lossy().into_owned(),
            enabled: false,
            recursive: true,
            disable_ir: false,
        }];
        db.set_configured_song_roots(&roots).unwrap();
        let scope = SongRootScope::load(&db.conn).unwrap();
        let file_path = actual_root
            .canonicalize()
            .unwrap()
            .join("nested/song.bms")
            .to_string_lossy()
            .into_owned();
        assert!(scope.contains_file(&file_path));
        assert!(!scope.contains_file_in_enabled_root(&file_path));

        let chart_path = actual_root.canonicalize().unwrap().join("song.bms");
        std::fs::write(&chart_path, "#TITLE Alias\n#BPM 120\n#00011:01\n").unwrap();
        let id = crate::storage::import::import_chart_file(&mut db, &chart_path, None, None, 1)
            .unwrap()
            .chart_id;
        let chart = db.verified_chart_source(id).unwrap().chart;
        assert!(db.available_chart_source(id).unwrap().is_none());
        assert!(db.registered_chart_sources(&[&chart]).unwrap().is_empty());

        // A new connection and scope publication must retain the alias after it
        // disappears. The canonical chart remains readable for explicit play.
        std::fs::remove_file(&alias_root).unwrap();
        drop(db);
        let db = LibraryDatabase::open(&db_path).unwrap();
        assert!(db.registered_chart_sources(&[&chart]).unwrap().is_empty());
        db.set_configured_song_roots(&roots).unwrap();
        assert!(db.available_chart_source(id).unwrap().is_none());
        assert!(db.registered_chart_sources(&[&chart]).unwrap().is_empty());
        assert!(db.verified_chart_source(id).is_ok());
        assert_eq!(db.configured_song_roots().unwrap(), Some(roots));

        let offline_root = alias_root.join("offline").to_string_lossy().into_owned();
        db.set_configured_song_roots(&[PathEntry {
            path: offline_root.clone(),
            enabled: false,
            recursive: true,
            disable_ir: false,
        }])
        .unwrap();
        let offline_scope = SongRootScope::load(&db.conn).unwrap();
        assert!(offline_scope.contains_file(&format!("{offline_root}/song.bms")));

        drop(db);
        std::fs::remove_dir_all(temp).unwrap();
    }

    #[test]
    fn scope_loads_legacy_json_without_canonical_paths() {
        let mut conn = Connection::open_in_memory().unwrap();
        run_migrations(&mut conn, LIBRARY_MIGRATIONS).unwrap();
        let roots = vec![PathEntry {
            path: "/offline/songs".into(),
            enabled: false,
            recursive: true,
            disable_ir: false,
        }];
        conn.execute(
            "INSERT INTO library_song_scope (id, roots_json) VALUES (1, ?1)",
            [serde_json::to_string(&roots).unwrap()],
        )
        .unwrap();
        assert_eq!(configured_song_roots(&conn).unwrap(), Some(roots));
        let scope = SongRootScope::load(&conn).unwrap();
        assert!(scope.contains_file("/offline/songs/song.bms"));
        assert!(!scope.contains_file_in_enabled_root("/offline/songs/song.bms"));
    }

    #[test]
    fn full_sync_retains_disabled_offline_and_standalone_imports_and_rolls_back_failures() {
        let stamp =
            std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos();
        let dir = std::env::temp_dir().join(format!("bmz-scope-{}-{stamp}", std::process::id()));
        let mut roots = Vec::new();
        for name in ["old", "new", "disabled", "offline", "standalone"] {
            let path = dir.join(name);
            std::fs::create_dir_all(&path).unwrap();
            std::fs::write(path.join("song.bms"), "#TITLE Same\n#BPM 120\n#00011:01\n").unwrap();
            roots.push(PathEntry {
                path: path.to_string_lossy().into_owned(),
                enabled: true,
                recursive: true,
                disable_ir: false,
            });
        }
        let mut conn = Connection::open_in_memory().unwrap();
        configure_connection(&conn).unwrap();
        run_migrations(&mut conn, LIBRARY_MIGRATIONS).unwrap();
        let mut db = LibraryDatabase::from_connection(conn);
        let config = ScanConfig {
            use_everything: false,
            ..crate::config::app_config::AppConfig::default().scan
        };
        scan_song_roots(&mut db, &roots, &config, 1, false).unwrap();
        let standalone = library_path_key(&dir.join("standalone/song.bms"));
        db.conn
            .execute("UPDATE chart_files SET root_id = NULL WHERE path = ?1", [&standalone])
            .unwrap();
        roots[2].enabled = false;
        std::fs::remove_file(dir.join("offline/song.bms")).unwrap();
        std::fs::remove_dir(dir.join("offline")).unwrap();
        let retained = roots[1..4].to_vec();
        db.set_configured_song_roots(&retained).unwrap();
        assert_eq!(db.configured_song_roots().unwrap(), Some(retained.clone()));
        // Partial scan cannot remove the other configured or old roots.
        scan_song_roots(&mut db, &retained, &config, 2, false).unwrap();
        assert_eq!(db.list_charts(20, 0).unwrap().len(), 5);
        db.register_partial_song_roots(&roots[..1]).unwrap();
        let partial_file = library_path_key(&dir.join("old/song.bms"));
        assert!(
            SongRootScope::load(&db.conn).unwrap().contains_file_in_partial_scan(&partial_file)
        );
        db.conn.execute_batch("CREATE TRIGGER fail_cleanup BEFORE DELETE ON charts BEGIN SELECT RAISE(ABORT, 'test failure'); END;").unwrap();
        assert!(db.reconcile_configured_song_roots(&retained).is_err());
        assert_eq!(db.list_charts(20, 0).unwrap().len(), 5);
        assert!(
            SongRootScope::load(&db.conn).unwrap().contains_file_in_partial_scan(&partial_file)
        );
        let files: i64 =
            db.conn.query_row("SELECT COUNT(*) FROM chart_files", [], |r| r.get(0)).unwrap();
        assert_eq!(files, 5);
        db.conn.execute_batch("DROP TRIGGER fail_cleanup;").unwrap();
        assert_eq!(db.reconcile_configured_song_roots(&retained).unwrap(), 1);
        assert!(
            !SongRootScope::load(&db.conn).unwrap().contains_file_in_partial_scan(&partial_file)
        );
        assert!(dir.join("old/song.bms").is_file());
        assert_eq!(db.list_charts(20, 0).unwrap().len(), 4);
        // Explicit empty configuration removes scan-owned registrations, not direct imports.
        assert_eq!(db.reconcile_configured_song_roots(&[]).unwrap(), 3);
        assert_eq!(db.list_charts(20, 0).unwrap().len(), 1);
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
