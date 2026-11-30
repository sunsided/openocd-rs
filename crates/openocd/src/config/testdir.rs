//! Temporary directory tree for tests.

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};

/// Number of directories that this process made. It makes each directory name unique.
static COUNTER: AtomicUsize = AtomicUsize::new(0);

/// A directory below the temporary directory of the system.
///
/// The drop removes the directory and all that it contains.
#[derive(Debug)]
pub(crate) struct TestDir {
    /// The absolute path of the directory.
    root: PathBuf,
}

impl TestDir {
    /// Makes a new empty directory. The process ID and a counter make the name unique.
    pub(crate) fn new() -> Self {
        let number = COUNTER.fetch_add(1, Ordering::Relaxed);
        let name = format!("openocd-rs-config-{}-{number}", std::process::id());
        let root = std::env::temp_dir().join(name);

        fs::create_dir_all(&root).unwrap();

        Self { root }
    }

    /// Returns the path of the directory.
    pub(crate) fn path(&self) -> &Path {
        &self.root
    }

    /// Writes the file `relative` with `text` and makes its parent directories.
    ///
    /// `relative` uses forward slashes. Returns the path of the file.
    pub(crate) fn write(&self, relative: &str, text: &str) -> PathBuf {
        let path = self.root.join(relative);

        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(&path, text).unwrap();

        path
    }
}

impl Drop for TestDir {
    fn drop(&mut self) {
        // A failure to clean up must not hide the result of the test.
        drop(fs::remove_dir_all(&self.root));
    }
}
