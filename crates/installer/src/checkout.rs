//! Finds the development checkout a process was launched from, so that
//! checkout's app data stays apart from the installed app's.
//!
//! Layout inside a checkout, shared with `scripts/gui-macos.sh`:
//! - `test-output/macos-gui-home` stands in for the user's home.
//! - `test-output/macos-gui-home/daemon` holds the daemon, its data and IPC.
//!
//! Only macOS runs checkouts natively. Linux checkouts run in containers,
//! which bring their own home.

use std::path::{Path, PathBuf};

/// Names the checkout for a daemon staged outside it. Set by
/// `scripts/worktree-daemon.py`; a process inside a checkout ignores it.
const CHECKOUT_ENV: &str = "VTB_WORKTREE_ROOT";
const MARKER: &str = "scripts/worktree-daemon.py";
const APP_HOME: &str = "test-output/macos-gui-home";

/// The checkout this process belongs to, or `None` for an installed app.
pub(crate) fn root() -> Option<PathBuf> {
    if !cfg!(target_os = "macos") {
        return None;
    }
    let exe = std::env::current_exe().ok()?;
    // Cargo's own test executables choose their directories themselves.
    if exe.parent().is_some_and(|parent| parent.ends_with("deps")) {
        return None;
    }
    containing(&exe).or_else(|| {
        std::env::var_os(CHECKOUT_ENV)
            .map(PathBuf::from)
            .filter(|root| is_checkout(root))
    })
}

/// The home directory for app data of the checkout at `root`. A `home` already
/// inside the checkout is kept, since the launcher reaches it by a short link.
pub(crate) fn app_home(root: &Path, home: Option<PathBuf>) -> PathBuf {
    home.filter(|home| {
        home.canonicalize()
            .is_ok_and(|resolved| resolved.starts_with(root))
    })
    .unwrap_or_else(|| root.join(APP_HOME))
}

/// The default directory of the daemon belonging to the checkout at `root`.
pub(crate) fn daemon_directory(root: &Path) -> PathBuf {
    root.join(APP_HOME).join("daemon")
}

/// The nearest checkout holding `exe`, resolved so every process of a checkout
/// derives the same paths however it was launched.
fn containing(exe: &Path) -> Option<PathBuf> {
    let resolved = exe.canonicalize().ok();
    [Some(exe), resolved.as_deref()]
        .into_iter()
        .flatten()
        .flat_map(Path::ancestors)
        .find(|directory| is_checkout(directory))
        .and_then(|root| root.canonicalize().ok())
}

/// `.git` is a directory in the main checkout and a file in a linked worktree.
fn is_checkout(directory: &Path) -> bool {
    directory.join(".git").exists() && directory.join(MARKER).is_file()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn checkout(root: &Path) -> PathBuf {
        std::fs::create_dir_all(root.join("scripts")).unwrap();
        std::fs::write(root.join(MARKER), "").unwrap();
        std::fs::write(root.join(".git"), "gitdir: elsewhere").unwrap();
        root.canonicalize().unwrap()
    }

    fn executable(path: PathBuf) -> PathBuf {
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(&path, "").unwrap();
        path
    }

    #[test]
    fn an_executable_belongs_to_its_nearest_checkout() {
        let temp = tempfile::tempdir().unwrap();
        let outer = checkout(&temp.path().join("main checkout"));
        let inner = checkout(&outer.join("worktrees/nested"));

        for (root, path) in [
            (&outer, "target/debug/gui"),
            (
                &outer,
                "target/release/bundle/macos/Vertebrae.app/Contents/MacOS/gui",
            ),
            (&inner, "target/debug/gui"),
            (&inner, "test-output/macos-gui-home/daemon/vtb-daemon"),
        ] {
            let exe = executable(root.join(path));
            assert_eq!(containing(&exe).as_ref(), Some(root), "{path}");
        }

        let installed = executable(
            temp.path()
                .join("Library/Application Support/Vertebrae/bin/vtb-daemon"),
        );
        assert_eq!(containing(&installed), None);
    }

    #[cfg(unix)]
    #[test]
    fn links_to_and_from_a_checkout_resolve_to_the_same_root() {
        let temp = tempfile::tempdir().unwrap();
        let root = checkout(&temp.path().join("checkout"));
        let exe = executable(root.join("target/debug/vtb-daemon"));

        let alias = temp.path().join("alias");
        std::os::unix::fs::symlink(&root, &alias).unwrap();
        assert_eq!(
            containing(&alias.join("target/debug/vtb-daemon")).as_ref(),
            Some(&root)
        );

        let link = temp.path().join("vtb-daemon");
        std::os::unix::fs::symlink(&exe, &link).unwrap();
        assert_eq!(containing(&link), Some(root));
    }

    #[cfg(unix)]
    #[test]
    fn only_a_home_inside_the_checkout_is_kept() {
        let temp = tempfile::tempdir().unwrap();
        let root = checkout(&temp.path().join("checkout"));
        let app = root.join(APP_HOME);
        std::fs::create_dir_all(&app).unwrap();
        let short = temp.path().join("short");
        std::os::unix::fs::symlink(&app, &short).unwrap();

        assert_eq!(app_home(&root, Some(short.clone())), short);
        assert_eq!(app_home(&root, Some(temp.path().to_path_buf())), app);
        assert_eq!(app_home(&root, None), app);
    }
}
