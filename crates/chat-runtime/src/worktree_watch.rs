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

pub(crate) struct WorkerConfig {
    pub(crate) root: PathBuf,
    pub(crate) overflow: Arc<AtomicBool>,
    pub(crate) debounce: Duration,
}

/// Call `changed` once per window in which a visible path was reported. Ends
/// when `receive` closes, after the reports it still held.
pub(crate) fn spawn_worker_on(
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

    /// Ends a test that hangs; nothing else depends on it.
    const WATCHDOG: Duration = Duration::from_secs(20);

    fn repository() -> (tempfile::TempDir, PathBuf) {
        let dir = tempfile::tempdir().unwrap();
        let root = std::fs::canonicalize(dir.path()).unwrap();
        assert!(isolated_git()
            .args(["init", "-q"])
            .current_dir(&root)
            .status()
            .unwrap()
            .success());
        std::fs::write(root.join(".gitignore"), "*.log\n").unwrap();
        (dir, root)
    }

    fn reported(root: &Path, path: &str) -> notify::Result<notify::Event> {
        Ok(notify::Event::new(EventKind::Any).add_path(root.join(path)))
    }

    /// How often a worker announces a change for `events`, which all arrive in
    /// one window. Closing the channel ends the window, then the worker.
    async fn announced(root: &Path, events: Vec<notify::Result<notify::Event>>) -> usize {
        let (send, receive) = mpsc::channel(256);
        let (changed, mut changes) = mpsc::unbounded_channel();
        let worker = spawn_worker_on(
            &tokio::runtime::Handle::current(),
            WorkerConfig {
                root: root.to_owned(),
                overflow: Default::default(),
                debounce: 10 * WATCHDOG,
            },
            receive,
            move || changed.send(()).unwrap(),
        );
        for event in events {
            send.send(event).await.unwrap();
        }
        drop(send);

        tokio::time::timeout(WATCHDOG, worker)
            .await
            .expect("the worker did not end")
            .unwrap();
        std::iter::from_fn(|| changes.try_recv().ok()).count()
    }

    /// The system can merge reports, and send them late or never. So each
    /// operation is repeated until it is reported, and what its report leads to
    /// is checked on its own.
    #[tokio::test]
    async fn native_writes_rename_and_delete_invalidate_but_ignored_paths_do_not() {
        let (_dir, root) = repository();
        let (send, mut events) = mpsc::unbounded_channel();
        let mut watcher =
            notify::recommended_watcher(move |event: notify::Result<notify::Event>| {
                let _ = send.send(event.unwrap());
            })
            .unwrap();
        watcher.watch(&root, RecursiveMode::Recursive).unwrap();

        let at = |path: &str| root.join(path);
        let write = |path: &str, count: usize| std::fs::write(at(path), count.to_string()).unwrap();
        let rename = |count: usize| {
            write("before.rs", count);
            std::fs::rename(at("before.rs"), at("renamed.rs")).unwrap();
        };
        let delete = |count: usize| {
            write("deleted.rs", count);
            std::fs::remove_file(at("deleted.rs")).unwrap();
        };
        type Operation<'a> = &'a dyn Fn(usize);
        let operations: [(&str, usize, Operation); 5] = [
            ("source.rs", 1, &|count| write("source.rs", count)),
            ("renamed.rs", 1, &rename),
            ("deleted.rs", 1, &delete),
            ("ignored.log", 0, &|count| write("ignored.log", count)),
            (".git/internal", 0, &|count| write(".git/internal", count)),
        ];

        for (path, changes, operation) in operations {
            let report = async {
                let mut repeat = tokio::time::interval(Duration::from_millis(250));
                let mut count = 0;
                loop {
                    tokio::select! {
                        event = events.recv() => {
                            let mut event = event.unwrap();
                            event.paths.retain(|reported| *reported == at(path));
                            if !event.paths.is_empty() && !event.kind.is_access() {
                                return event;
                            }
                        }
                        _ = repeat.tick() => {
                            operation(count);
                            count += 1;
                        }
                    }
                }
            };
            let report = tokio::time::timeout(WATCHDOG, report)
                .await
                .unwrap_or_else(|_| panic!("{path} was never reported"));
            assert_eq!(announced(&root, vec![Ok(report)]).await, changes, "{path}");
        }
    }

    #[tokio::test]
    async fn a_window_announces_once_if_any_path_is_visible_or_a_report_failed() {
        let (_dir, root) = repository();
        let ignored = || reported(&root, "ignored.log");
        let visible = || reported(&root, "source.rs");
        let failed = || Err(notify::Error::generic("lost"));

        assert_eq!(announced(&root, vec![]).await, 0);
        assert_eq!(announced(&root, vec![ignored(), ignored()]).await, 0);
        assert_eq!(announced(&root, vec![ignored(), visible()]).await, 1);
        assert_eq!(announced(&root, vec![visible(), ignored()]).await, 1);
        assert_eq!(announced(&root, vec![ignored(), failed()]).await, 1);
    }

    /// On a paused clock, sending takes no time, and the clock stands still
    /// while Git decides what is ignored.
    #[tokio::test(start_paused = true)]
    async fn bursts_coalesce_and_closed_channel_terminates_worker() {
        let (_dir, root) = repository();
        let debounce = Duration::from_millis(150);
        let (send, receive) = mpsc::channel(256);
        let (changed, mut changes) = mpsc::channel(32);
        let worker = spawn_worker_on(
            &tokio::runtime::Handle::current(),
            WorkerConfig {
                root: root.clone(),
                overflow: Default::default(),
                debounce,
            },
            receive,
            move || changed.try_send(()).unwrap(),
        );

        for _ in 0..2 {
            let start = tokio::time::Instant::now();
            for _ in 0..50 {
                send.send(reported(&root, "source.rs")).await.unwrap();
            }
            tokio::time::timeout(WATCHDOG, changes.recv())
                .await
                .unwrap()
                .unwrap();
            assert!(start.elapsed() >= debounce);

            tokio::time::sleep(100 * debounce).await;
            assert!(changes.try_recv().is_err());
        }

        drop(send);
        tokio::time::timeout(WATCHDOG, worker)
            .await
            .unwrap()
            .unwrap();
        assert!(changes.recv().await.is_none());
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
