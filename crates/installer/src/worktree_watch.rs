//! Tauri-free debounced filesystem watcher for views of a checkout.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, mpsc};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use notify::{EventKind, RecommendedWatcher, RecursiveMode, Watcher};

/// Active filesystem watch handle; stopping or dropping ends the worker thread.
pub struct Subscription {
    _watcher: RecommendedWatcher,
    stop: Arc<AtomicBool>,
    worker: Option<JoinHandle<()>>,
}

impl Drop for Subscription {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Release);
    }
}

impl Subscription {
    /// Stop watching and wait for the debounce worker thread to exit.
    pub fn stop(mut self) {
        self.stop.store(true, Ordering::Release);
        if let Some(worker) = self.worker.take() {
            let _ = worker.join();
        }
    }
}

fn relevant_path(root: &Path, path: &Path) -> Option<PathBuf> {
    let relative = path.strip_prefix(root).ok()?;
    if relative.components().any(|part| part.as_os_str() == ".git") {
        return None;
    }
    Some(relative.to_owned())
}

fn spawn_debounce_worker(
    receive: mpsc::Receiver<()>,
    stop: Arc<AtomicBool>,
    debounce: Duration,
    changed: impl Fn() + Send + 'static,
) -> Result<JoinHandle<()>, String> {
    std::thread::Builder::new()
        .name("worktree-watch".to_owned())
        .spawn(move || {
            let poll = Duration::from_millis(50);
            while !stop.load(Ordering::Acquire) {
                match receive.recv_timeout(poll) {
                    Ok(()) => {
                        let deadline = Instant::now() + debounce;
                        while !stop.load(Ordering::Acquire) {
                            let remaining = deadline.saturating_duration_since(Instant::now());
                            if remaining.is_zero() {
                                break;
                            }
                            match receive.recv_timeout(remaining.min(poll)) {
                                Ok(()) | Err(mpsc::RecvTimeoutError::Timeout) => {}
                                Err(mpsc::RecvTimeoutError::Disconnected) => return,
                            }
                        }
                        if !stop.load(Ordering::Acquire) {
                            changed();
                        }
                    }
                    Err(mpsc::RecvTimeoutError::Timeout) => {}
                    Err(mpsc::RecvTimeoutError::Disconnected) => return,
                }
            }
        })
        .map_err(|error| error.to_string())
}

/// Watch `worktree` recursively, coalescing non-`.git` events over `debounce`
/// before invoking `changed`.
pub fn subscribe(
    worktree: &Path,
    debounce: Duration,
    changed: impl Fn() + Send + 'static,
) -> Result<Subscription, String> {
    let root = std::fs::canonicalize(worktree).map_err(|error| error.to_string())?;
    let (send, receive) = mpsc::sync_channel::<()>(64);
    let stop = Arc::new(AtomicBool::new(false));
    let callback_root = root.clone();

    let mut watcher = notify::recommended_watcher(move |event: notify::Result<notify::Event>| {
        if let Ok(event) = event
            && (matches!(event.kind, EventKind::Access(_))
                || (!event.paths.is_empty()
                    && !event.need_rescan()
                    && event
                        .paths
                        .iter()
                        .all(|path| relevant_path(&callback_root, path).is_none())))
        {
            return;
        }
        let _ = send.try_send(());
    })
    .map_err(|error| error.to_string())?;

    watcher
        .watch(&root, RecursiveMode::Recursive)
        .map_err(|error| error.to_string())?;

    let worker = spawn_debounce_worker(receive, Arc::clone(&stop), debounce, changed)?;
    Ok(Subscription {
        _watcher: watcher,
        stop,
        worker: Some(worker),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn relevant_path_ignores_git_directory() {
        let root = Path::new("/tmp/repo");
        assert_eq!(relevant_path(root, Path::new("/tmp/repo/.git/HEAD")), None);
        assert_eq!(
            relevant_path(root, Path::new("/tmp/repo/src/main.rs")),
            Some(PathBuf::from("src/main.rs"))
        );
        assert_eq!(relevant_path(root, Path::new("/other/file.rs")), None);
    }
}
