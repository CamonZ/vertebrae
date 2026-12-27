//! Disposable Git checkouts for scenarios that work on real repositories.

use std::path::{Path, PathBuf};

use tokio::process::Command;

/// A project folder removed when dropped. It starts out as a plain folder; run
/// `git init` in it for a repository.
pub struct ProjectFolder(PathBuf);

impl ProjectFolder {
    pub fn create() -> Self {
        let path = PathBuf::from(format!(
            "/tmp/daemon-acc-project-{}",
            uuid::Uuid::new_v4().simple()
        ));
        std::fs::create_dir_all(&path).expect("create project folder");
        Self(path)
    }

    pub fn path(&self) -> &Path {
        &self.0
    }
}

impl Drop for ProjectFolder {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// Run `git` in `folder` and return its trimmed output. Panics if it fails.
pub async fn git(folder: &Path, args: &[&str]) -> String {
    let output = Command::new("git")
        .args(["-c", "user.name=Fixture"])
        .args(["-c", "user.email=fixture@example.test"])
        .args(args)
        .current_dir(folder)
        .output()
        .await
        .expect("run git");
    assert!(
        output.status.success(),
        "git {args:?}: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    String::from_utf8(output.stdout)
        .expect("git printed UTF-8")
        .trim()
        .to_owned()
}
