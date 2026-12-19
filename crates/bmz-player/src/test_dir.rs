use std::path::{Path, PathBuf};

/// Resolve linked temp roots (macOS /var) before creating fixtures that reject
/// linked ancestors. The skin path helper also simplifies Windows verbatim paths.
pub(crate) fn canonical_tempdir(prefix: &str) -> tempfile::TempDir {
    let root = bmz_skin_assets::canonicalize_skin_path(&std::env::temp_dir()).unwrap();
    tempfile::Builder::new().prefix(prefix).tempdir_in(root).unwrap()
}

/// A not-yet-created path inside a private `TempDir`. Drop removes the directory even when
/// the test fails, so nothing is left in the shared temp root.
pub(crate) struct TestDir {
    path: PathBuf,
    _parent: tempfile::TempDir,
}

impl TestDir {
    pub(crate) fn new(name: &str) -> Self {
        let parent = tempfile::Builder::new().prefix(&format!("{name}-")).tempdir().unwrap();
        Self { path: parent.path().join(name), _parent: parent }
    }
}

impl std::ops::Deref for TestDir {
    type Target = Path;

    fn deref(&self) -> &Path {
        &self.path
    }
}

impl AsRef<Path> for TestDir {
    fn as_ref(&self) -> &Path {
        &self.path
    }
}
