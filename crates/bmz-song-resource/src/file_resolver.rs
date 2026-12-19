use std::collections::HashMap;
use std::ffi::{OsStr, OsString};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, OnceLock};

/// One load's filesystem snapshot. Share by reference with decode workers.
/// Virtual paths must never fall through to host directory enumeration.
#[derive(Default)]
pub struct FileResolver {
    archive: Option<(crate::SongPath, Option<u64>)>,
    #[cfg(test)]
    listings: std::sync::atomic::AtomicUsize,
    directories: Mutex<HashMap<PathBuf, Arc<OnceLock<Directory>>>>,
}

#[derive(Default)]
struct Directory(HashMap<OsString, Vec<OsString>>);

impl Directory {
    fn insert(&mut self, name: OsString) {
        self.0.entry(name.to_ascii_lowercase()).or_default().push(name);
    }

    fn find(&self, name: &OsStr, matches: impl Fn(&OsStr) -> bool) -> Option<&OsString> {
        self.0.get(&name.to_ascii_lowercase())?.iter().filter(|n| matches(n)).min()
    }
}

impl FileResolver {
    /// Import validates the complete archive manifest after normalization.
    /// Until then an absolute declaration must not probe the host filesystem.
    pub fn for_chart(source: &Path) -> Self {
        let parsed = crate::parse_path(source);
        Self {
            archive: (!matches!(parsed.0, crate::SongPath::File)).then_some(parsed),
            ..Self::default()
        }
    }

    pub fn resolve(&self, path: &Path) -> Option<PathBuf> {
        if self.archive.is_some() || path.as_os_str().as_encoded_bytes().contains(&b'!') {
            let (parsed, id) = crate::parse_path(path);
            match parsed {
                crate::SongPath::File if self.archive.is_none() => {}
                crate::SongPath::Archive { container, entry } => {
                    if let Some((source, source_id)) = &self.archive
                        && (!matches!(source, crate::SongPath::Archive { container: expected, .. }
                            if expected == &container)
                            || *source_id != id)
                    {
                        return None;
                    }
                    // The decoder keys its cache by path. Preserve the binding
                    // while giving aliases of a single entry the same key.
                    let set = crate::resolve(&container, id).ok()?;
                    let name = set.entry_name(&entry)?;
                    return Some(if id.is_some() {
                        set.path(name)
                    } else {
                        PathBuf::from(format!("{}!/{name}", container.display()))
                    });
                }
                _ => return None,
            }
        }
        if path.is_file() {
            return Some(path.to_owned());
        }
        // Start at the nearest existing directory. Keep relative paths relative,
        // including a bare filename whose Path::parent() is the empty path.
        let parent = path.parent()?;
        let mut directory =
            parent.ancestors().find(|p| p.as_os_str().is_empty() || p.is_dir())?.to_owned();
        let suffix = parent.strip_prefix(&directory).ok()?;
        for part in suffix.components() {
            let exact = directory.join(part);
            directory = if exact.is_dir() {
                exact
            } else {
                self.child(&directory, part.as_os_str(), Path::is_dir)?
            };
        }
        let name = path.file_name()?;
        if directory != parent {
            let exact = directory.join(name);
            if exact.is_file() {
                return Some(exact);
            }
        }
        self.child(&directory, name, Path::is_file)
    }

    fn child(&self, parent: &Path, name: &OsStr, kind: fn(&Path) -> bool) -> Option<PathBuf> {
        let dir = if parent.as_os_str().is_empty() { Path::new(".") } else { parent };
        let cell = {
            let mut directories = self.directories.lock().unwrap_or_else(|e| e.into_inner());
            directories
                .get(dir)
                .cloned()
                .unwrap_or_else(|| directories.entry(dir.to_owned()).or_default().clone())
        };
        // The map lock is released before I/O. Cache empty and unreadable
        // directories too, so missing fallback extensions cost no more listings.
        let index = cell.get_or_init(|| {
            #[cfg(test)]
            self.listings.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            let mut index = Directory::default();
            if let Ok(entries) = std::fs::read_dir(dir) {
                for entry in entries.flatten() {
                    index.insert(entry.file_name());
                }
            }
            index
        });
        Some(parent.join(index.find(name, |n| kind(&parent.join(n)))?))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn relative_names_share_the_current_directory_index() {
        let resolver = FileResolver::default();
        for path in ["bmz-missing-a.wav", "./bmz-missing-b.wav"] {
            assert!(resolver.resolve(Path::new(path)).is_none());
        }
        assert_eq!(resolver.listings.load(std::sync::atomic::Ordering::Relaxed), 1);
    }

    #[test]
    fn workers_list_one_directory_at_most_once_per_load() {
        let root = std::env::temp_dir().join(format!(
            "bmz-case-{}-{}",
            std::process::id(),
            std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos()
        ));
        std::fs::create_dir(&root).unwrap();
        let resolver = FileResolver::default();
        let listings = || resolver.listings.load(std::sync::atomic::Ordering::Relaxed);
        for n in 0..1000 {
            let path = root.join(format!("Kick{n}.WaV"));
            std::fs::write(&path, []).unwrap();
            assert_eq!(resolver.resolve(&path), Some(path));
        }
        assert_eq!(listings(), 0);
        let archived = FileResolver::for_chart(Path::new("pack.zip!/song.bms"));
        assert!(archived.resolve(&root.join("Kick0.WaV")).is_none());
        assert_eq!(archived.listings.load(std::sync::atomic::Ordering::Relaxed), 0);
        let sensitive = !root.join("kick0.wav").exists();
        std::thread::scope(|scope| {
            for worker in 0..8 {
                let (root, resolver) = (&root, &resolver);
                scope.spawn(move || {
                    for n in (worker..1000).step_by(8) {
                        assert!(resolver.resolve(&root.join(format!("kick{n}.wav"))).is_some());
                    }
                });
            }
        });
        assert_eq!(listings(), usize::from(sensitive));
        for n in 0..1000 {
            assert!(resolver.resolve(&root.join(format!("kick{n}.ogg"))).is_none());
        }
        assert_eq!(listings(), 1);
        std::fs::write(root.join("Kick0.OGG"), []).unwrap();
        std::fs::remove_file(root.join("Kick0.WaV")).unwrap();
        let next = FileResolver::default();
        assert!(next.resolve(&root.join("kick0.ogg")).is_some());
        assert!(next.resolve(&root.join("kick0.wav")).is_none());
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn index_is_ascii_only_and_independent_of_enumeration_order() {
        for names in [["音Kick.WaV", "音KICK.WAV"], ["音KICK.WAV", "音Kick.WaV"]] {
            let mut dir = Directory::default();
            for name in names {
                dir.insert(name.into());
            }
            dir.insert("Ä.wav".into());
            let name = OsStr::new("音kick.wav");
            assert_eq!(dir.find(name, |_| true).unwrap(), "音KICK.WAV");
            assert_eq!(dir.find(name, |n| n != "音KICK.WAV").unwrap(), "音Kick.WaV");
            assert!(dir.find(OsStr::new("ä.wav"), |_| true).is_none());
        }
    }
}
