use std::ops::Deref;
use std::path::{Path, PathBuf};

/// A fresh, empty folder under the temp directory. Drop deletes it, also when the test panics.
pub struct Scratch(PathBuf);

impl Scratch {
    pub fn new(module: &str, name: &str) -> Self {
        let dir = std::env::temp_dir().join(format!("watchd-{module}-{}-{name}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        Self(dir.canonicalize().unwrap())
    }
}

impl Deref for Scratch {
    type Target = Path;

    fn deref(&self) -> &Path {
        &self.0
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}
