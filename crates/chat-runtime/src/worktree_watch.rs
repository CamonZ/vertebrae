//! Tauri-free filesystem subscriptions for worktree delta recorders.
use std::{
    path::{Path, PathBuf},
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

async fn has_visible_path(root: &Path, paths: &[PathBuf]) -> std::io::Result<bool> {
    let root = root.to_owned();
    let paths = paths.to_vec();

    tokio::task::spawn_blocking(move || {
        let repo = vertebrae_worktree_changes::git::repository(&root)
            .map_err(|error| std::io::Error::other(error.to_string()))?;
        for path in &paths {
            let ignored = repo
                .status_should_ignore(path)
                .map_err(|error| std::io::Error::other(error.to_string()))?;
            if !ignored {
                return Ok(true);
            }
        }
        Ok(false)
    })
    .await
    .map_err(std::io::Error::other)?
}

pub async fn subscribe<F>(
    root: &Path,
    debounce: Duration,
    mut on_change: F,
) -> Result<Subscription, String>
where
    F: FnMut() + Send + 'static,
{
    let root = root.canonicalize().unwrap_or_else(|_| root.to_path_buf());
    let (tx, mut rx) = mpsc::unbounded_channel::<Vec<PathBuf>>();
    let watch_root = root.clone();

    let mut watcher = notify::recommended_watcher(move |result: notify::Result<notify::Event>| {
        let Ok(event) = result else {
            return;
        };
        if matches!(event.kind, EventKind::Access(_)) {
            return;
        }
        let relevant: Vec<PathBuf> = event
            .paths
            .into_iter()
            .filter_map(|path| relevant_path(&watch_root, &path))
            .collect();
        if !relevant.is_empty() {
            let _ = tx.send(relevant);
        }
    })
    .map_err(|error| format!("failed to start worktree watcher: {error}"))?;

    watcher
        .watch(&root, RecursiveMode::Recursive)
        .map_err(|error| format!("failed to watch worktree {}: {error}", root.display()))?;

    let worker = tokio::spawn(async move {
        while let Some(mut pending) = rx.recv().await {
            let sleep = tokio::time::sleep(debounce);
            tokio::pin!(sleep);
            loop {
                tokio::select! {
                    () = &mut sleep => break,
                    maybe_more = rx.recv() => match maybe_more {
                        Some(more) => pending.extend(more),
                        None => return,
                    }
                }
            }
            if has_visible_path(&root, &pending).await.unwrap_or(true) {
                on_change();
            }
        }
    });

    Ok(Subscription {
        _watcher: watcher,
        worker: Some(worker),
    })
}
