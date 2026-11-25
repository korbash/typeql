//! A temporary project directory. Dropping it stops the workspace owner that
//! a command started there, also when the test fails, and removes the files
//! unless the test is panicking (they are then retained for inspection).
use std::path::{Path, PathBuf};

pub(crate) struct TempProject(PathBuf);

impl TempProject {
    pub(crate) fn new(prefix: &str) -> Self {
        let root = std::env::temp_dir().join(format!("{prefix}-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&root).unwrap();
        Self(root)
    }
}

impl std::ops::Deref for TempProject {
    type Target = Path;
    fn deref(&self) -> &Path {
        &self.0
    }
}

impl AsRef<Path> for TempProject {
    fn as_ref(&self) -> &Path {
        &self.0
    }
}

impl Drop for TempProject {
    fn drop(&mut self) {
        if self.0.join(".typeql").exists() {
            match typeql_lsp::workspace::Workspace::load(&self.0)
                .map_err(|error| error.to_string())
                .and_then(|workspace| typeql_lsp::workspace_owner::stop(&workspace))
            {
                Ok(()) => {}
                Err(error) => eprintln!("cannot stop the owner of {}: {error}", self.0.display()),
            }
        }
        if std::thread::panicking() {
            eprintln!("retained {}", self.0.display());
        } else {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }
}
