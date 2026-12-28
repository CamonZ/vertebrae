//! Tauri-free filesystem subscriptions for worktree delta recorders and
//! views of a checkout.
use std::{
    path::{Path, PathBuf},
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc,
    },
    time::Duration,
};

use notify::{EventKind, RecommendedWatcher, RecursiveMode, Watcher};
use tokio::sync::mpsc;

pub struct Subscription {
    _watcher: RecommendedWatcher,
    worker: Option<tokio::task::JoinHandle<()>>,
}

impl Drop for Subscription {
    fn drop(&mut self) {
        if let Some(worker) = &self.worker {
            worker.abort();
        }
    }
}

impl Subscription {
    pub async fn stop(mut self) {
        if let Some(worker) = self.worker.take() {
            worker.abort();
            if let Err(error) = worker.await {
                if !error.is_cancelled() {
                    log::warn!("worktree watch worker failed: {error}");
                }
            }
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

/// Git supplies repository, global and info/exclude rules, including negation
/// and tracked-file exceptions. Deleted paths are deliberately retained.
async fn has_visible_path(root: &Path, paths: &[PathBuf]) -> std::io::Result<bool> {
    let root = root.to_owned();
    let paths = paths.to_vec();

    tokio::task::spawn_blocking(move || {
        let repo = vertebrae_worktree_changes::git::repository(&root)
            .map_err(|error| std::io::Error::other(error.to_string()))?;
        let index = repo.index().map_err(std::io::Error::other)?;

        for path in paths {
            if (0..=3).any(|stage| index.get_path(&path, stage).is_some())
                || !repo.is_path_ignored(&path).map_err(std::io::Error::other)?
            {
                return Ok(true);
            }
        }

        Ok(false)
    })
    .await
    .map_err(std::io::Error::other)?
}

/// Own a native watcher independently of any GUI view. The recorder uses a
/// shorter batch window so external edits are absorbed before the next tool.
pub async fn subscribe(
    worktree: &Path,
    debounce: Duration,
    changed: impl Fn() + Send + 'static,
) -> Result<Subscription, String> {
    let handle = tokio::runtime::Handle::current();
    subscribe_on(&handle, worktree, debounce, changed).await
}

/// Same as [`subscribe`], spawning the debounce worker onto the explicit
/// Tokio runtime `handle` rather than relying on ambient runtime context.
pub async fn subscribe_on(
    handle: &tokio::runtime::Handle,
    worktree: &Path,
    debounce: Duration,
    changed: impl Fn() + Send + 'static,
) -> Result<Subscription, String> {
    let root = tokio::fs::canonicalize(worktree)
        .await
        .map_err(|error| error.to_string())?;
    let (send, receive) = mpsc::channel(256);
    // Full queue coalesces into a conservative invalidation; no durable data
    // travels here. Errors likewise request a refresh and are logged.
    let overflow = Arc::new(AtomicBool::new(false));
    let callback_overflow = overflow.clone();
    let callback_root = root.clone();
    let watch_root = root.clone();
    let watcher = tokio::task::spawn_blocking(move || {
        let mut watcher =
            notify::recommended_watcher(move |mut event: notify::Result<notify::Event>| {
                if matches!(&event, Ok(event) if matches!(event.kind, EventKind::Access(_))) {
                    return;
                }
                if let Ok(event) = &mut event {
                    let had_paths = !event.paths.is_empty();
                    event
                        .paths
                        .retain(|path| relevant_path(&callback_root, path).is_some());
                    if had_paths && event.paths.is_empty() && !event.need_rescan() {
                        return;
                    }
                }
                if send.try_send(event).is_err() {
                    callback_overflow.store(true, Ordering::Release);
                }
            })
            .map_err(|error| error.to_string())?;
        watcher
            .watch(&watch_root, RecursiveMode::Recursive)
            .map_err(|error| error.to_string())?;
        Ok::<_, String>(watcher)
    })
    .await
    .map_err(|error| error.to_string())??;
    let worker = spawn_worker_on(
        handle,
        WorkerConfig {
            root,
            overflow,
            debounce,
        },
        receive,
        changed,
    );
    Ok(Subscription {
        _watcher: watcher,
        worker: Some(worker),
    })
}

struct WorkerConfig {
    root: PathBuf,
    overflow: Arc<AtomicBool>,
    debounce: Duration,
}

fn spawn_worker_on(
    handle: &tokio::runtime::Handle,
    config: WorkerConfig,
    mut receive: mpsc::Receiver<notify::Result<notify::Event>>,
    changed: impl Fn() + Send + 'static,
) -> tokio::task::JoinHandle<()> {
    let WorkerConfig {
        root,
        overflow,
        debounce,
    } = config;
    handle.spawn(async move {
        while let Some(first) = receive.recv().await {
            let mut batch = vec![first];
            // Fixed window also emits during sustained writes.
            let deadline = tokio::time::Instant::now() + debounce;
            let mut saturated = false;
            loop {
                tokio::select! {
                    biased;
                    () = tokio::time::sleep_until(deadline) => break,
                    next = receive.recv() => match next {
                        Some(event) if batch.len() < 256 => batch.push(event),
                        Some(_) => saturated = true,
                        None => break,
                    }
                }
            }
            let mut uncertain = saturated | overflow.swap(false, Ordering::AcqRel);
            let mut paths = Vec::new();
            for event in batch {
                match event {
                    Ok(event) => {
                        uncertain |= event.need_rescan();
                        paths.extend(
                            event
                                .paths
                                .iter()
                                .filter_map(|path| relevant_path(&root, path)),
                        );
                    }
                    Err(error) => {
                        log::warn!("worktree watch failed: {error}");
                        uncertain = true;
                    }
                }
            }
            paths.sort();
            paths.dedup();
            let visible = if paths.is_empty() {
                false
            } else {
                match has_visible_path(&root, &paths).await {
                    Ok(visible) => visible,
                    Err(error) => {
                        log::warn!("worktree ignore filtering failed: {error}");
                        true
                    }
                }
            };
            if uncertain || visible {
                changed();
            }
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn isolated_git() -> std::process::Command {
        let mut command = std::process::Command::new("git");
        for var in [
            "GIT_ALTERNATE_OBJECT_DIRECTORIES",
            "GIT_COMMON_DIR",
            "GIT_CONFIG",
            "GIT_CONFIG_COUNT",
            "GIT_CONFIG_PARAMETERS",
            "GIT_DIR",
            "GIT_GRAFT_FILE",
            "GIT_IMPLICIT_WORK_TREE",
            "GIT_INDEX_FILE",
            "GIT_NO_REPLACE_OBJECTS",
            "GIT_OBJECT_DIRECTORY",
            "GIT_PREFIX",
            "GIT_REPLACE_REF_BASE",
            "GIT_SHALLOW_FILE",
            "GIT_WORK_TREE",
        ] {
            command.env_remove(var);
        }
        command
    }

    #[tokio::test]
    async fn native_writes_rename_and_delete_invalidate_but_ignored_paths_do_not() {
        let dir = tempfile::tempdir().unwrap();
        let root = std::fs::canonicalize(dir.path()).unwrap();
        assert!(isolated_git()
            .args(["init", "-q"])
            .current_dir(&root)
            .status()
            .unwrap()
            .success());
        std::fs::write(root.join(".gitignore"), "*.log\n").unwrap();
        let (send, receive) = mpsc::channel(256);
        let mut watcher =
            notify::recommended_watcher(move |event: notify::Result<notify::Event>| {
                if matches!(&event, Ok(event) if matches!(event.kind, EventKind::Access(_))) {
                    return;
                }
                let _ = send.try_send(event);
            })
            .unwrap();
        watcher.watch(&root, RecursiveMode::Recursive).unwrap();
        let (changed, mut changes) = mpsc::channel(32);
        let worker = spawn_worker_on(
            &tokio::runtime::Handle::current(),
            WorkerConfig {
                root: root.clone(),
                overflow: Default::default(),
                debounce: Duration::from_millis(150),
            },
            receive,
            move || {
                let _ = changed.try_send(());
            },
        );
        for operation in 0..3 {
            match operation {
                0 => std::fs::write(root.join("source.rs"), "new").unwrap(),
                1 => std::fs::rename(root.join("source.rs"), root.join("renamed.rs")).unwrap(),
                _ => std::fs::remove_file(root.join("renamed.rs")).unwrap(),
            }
            tokio::time::timeout(Duration::from_secs(5), changes.recv())
                .await
                .unwrap()
                .unwrap();
        }
        // Drain delayed native batches before checking ignored-only activity.
        while matches!(
            tokio::time::timeout(Duration::from_millis(400), changes.recv()).await,
            Ok(Some(()))
        ) {}
        std::fs::write(root.join("ignored.log"), "ignored").unwrap();
        std::fs::write(root.join(".git/test-internal"), "internal").unwrap();
        assert!(
            tokio::time::timeout(Duration::from_millis(500), changes.recv())
                .await
                .is_err()
        );
        drop(watcher);
        tokio::time::timeout(Duration::from_secs(2), worker)
            .await
            .unwrap()
            .unwrap();
    }

    #[tokio::test]
    async fn bursts_coalesce_and_closed_channel_terminates_worker() {
        let dir = tempfile::tempdir().unwrap();
        assert!(isolated_git()
            .args(["init", "-q"])
            .current_dir(dir.path())
            .status()
            .unwrap()
            .success());
        let (send, receive) = mpsc::channel(256);
        let (changed, mut changes) = mpsc::channel(32);
        let worker = spawn_worker_on(
            &tokio::runtime::Handle::current(),
            WorkerConfig {
                root: dir.path().to_owned(),
                overflow: Default::default(),
                debounce: Duration::from_millis(150),
            },
            receive,
            move || {
                let _ = changed.try_send(());
            },
        );
        for _ in 0..50 {
            send.send(Ok(
                notify::Event::new(EventKind::Any).add_path(dir.path().join("source.rs"))
            ))
            .await
            .unwrap();
        }
        tokio::time::timeout(Duration::from_secs(3), changes.recv())
            .await
            .unwrap()
            .unwrap();
        assert!(changes.try_recv().is_err());
        drop(send);
        tokio::time::timeout(Duration::from_secs(2), worker)
            .await
            .unwrap()
            .unwrap();
    }

    #[tokio::test]
    async fn filters_git_and_ignored_paths_including_deleted_files() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        assert!(isolated_git()
            .args(["init", "-q"])
            .current_dir(root)
            .status()
            .unwrap()
            .success());
        std::fs::write(root.join(".gitignore"), "ignored/\n*.log\n!keep.log\n").unwrap();
        assert_eq!(relevant_path(root, &root.join(".git/index")), None);
        assert_eq!(relevant_path(root, &root.join("nested/.git/config")), None);
        assert!(
            !has_visible_path(root, &["ignored/deleted".into(), "gone.log".into()])
                .await
                .unwrap()
        );
        assert!(has_visible_path(root, &["keep.log".into()]).await.unwrap());
        assert!(
            has_visible_path(root, &["gone.log".into(), "source.rs".into()])
                .await
                .unwrap()
        );
        std::fs::write(root.join("tracked.log"), "tracked").unwrap();
        assert!(isolated_git()
            .args(["add", "-f", "tracked.log"])
            .current_dir(root)
            .status()
            .unwrap()
            .success());
        assert!(has_visible_path(root, &["tracked.log".into()])
            .await
            .unwrap());
    }

    #[test]
    fn spawn_worker_on_works_from_non_tokio_os_thread() {
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        let handle = runtime.handle().clone();
        let (send, receive) = mpsc::channel(4);
        let worker = std::thread::spawn(move || {
            spawn_worker_on(
                &handle,
                WorkerConfig {
                    root: PathBuf::from("/tmp"),
                    overflow: Default::default(),
                    debounce: Duration::from_millis(10),
                },
                receive,
                || {},
            )
        })
        .join()
        .unwrap();
        drop(send);
        runtime.block_on(worker).unwrap();
    }
}
