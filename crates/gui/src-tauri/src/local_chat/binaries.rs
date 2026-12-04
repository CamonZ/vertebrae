//! The executables local chat runs, found once instead of on every use.

use std::{
    path::PathBuf,
    sync::{Mutex, PoisonError},
};

use crate::helpers::{
    find_claude_binary_with_shell_environment, find_codex_binary_with_shell_environment,
    find_vtb_gate_binary_with_shell_environment,
};
use crate::shell_environment::ShellEnvironment;

/// The Claude, Codex and `vtb-gate` executables for one shell environment,
/// shared by session startup and title inference.
#[derive(Debug)]
pub(crate) struct ProviderBinaries {
    shell_environment: ShellEnvironment,
    claude: BinarySlot,
    codex: BinarySlot,
    gate: BinarySlot,
}

impl ProviderBinaries {
    pub(crate) fn new(shell_environment: ShellEnvironment) -> Self {
        Self {
            shell_environment,
            claude: BinarySlot::default(),
            codex: BinarySlot::default(),
            gate: BinarySlot::default(),
        }
    }

    pub(crate) fn shell_environment(&self) -> &ShellEnvironment {
        &self.shell_environment
    }

    pub(crate) async fn claude(&self) -> Result<PathBuf, String> {
        let environment = self.shell_environment.clone();
        self.claude
            .get(move || find_claude_binary_with_shell_environment(&environment))
            .await
    }

    pub(crate) async fn codex(&self) -> Result<PathBuf, String> {
        let environment = self.shell_environment.clone();
        self.codex
            .get(move || find_codex_binary_with_shell_environment(&environment))
            .await
    }

    pub(crate) async fn gate(&self) -> Result<PathBuf, String> {
        let environment = self.shell_environment.clone();
        self.gate
            .get(move || find_vtb_gate_binary_with_shell_environment(&environment))
            .await
    }
}

/// One executable's path, reused for as long as a file is still there. A
/// failed search is not remembered, so the next use searches again.
#[derive(Debug, Default)]
struct BinarySlot {
    found: Mutex<Option<PathBuf>>,
}

impl BinarySlot {
    /// The remembered path while it still names a file, else what `find`
    /// reports. The filesystem is only touched off the async runtime, and
    /// the slot is never locked while it is.
    async fn get(
        &self,
        find: impl FnOnce() -> Result<PathBuf, String> + Send + 'static,
    ) -> Result<PathBuf, String> {
        let remembered = self.lock().clone();
        let from = remembered.clone();
        let found = tokio::task::spawn_blocking(move || match from {
            Some(binary) if binary.is_file() => Ok(binary),
            _ => find(),
        })
        .await
        .map_err(|error| format!("Executable lookup did not finish: {error}"))?;
        match &found {
            Ok(binary) => *self.lock() = Some(binary.clone()),
            // Only what this search started from is forgotten: a search
            // that succeeded meanwhile keeps its answer.
            Err(_) => {
                let mut current = self.lock();
                if *current == remembered {
                    *current = None;
                }
            }
        }
        found
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, Option<PathBuf>> {
        self.found.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

#[cfg(test)]
mod tests {
    use std::sync::{
        atomic::{AtomicUsize, Ordering},
        Arc,
    };

    use hegel::{generators as gs, TestCase};

    use super::*;

    /**
     * The slot against a model, over generated histories of lookups while
     * the executable is installed at one of two places, moved between them,
     * or uninstalled. With `remembered` = where the last successful lookup
     * found it:
     * - the search runs exactly when nothing is remembered or no file is
     *   left there, and never otherwise;
     * - a lookup returns a path that names a file, or the search's failure;
     * - a failed search is not remembered, and neither is what it replaced.
     */
    #[hegel::test(test_cases = 200)]
    fn searches_only_when_the_remembered_executable_is_gone(tc: TestCase) {
        let runtime = tokio::runtime::Builder::new_current_thread()
            .build()
            .unwrap();
        let directory = tempfile::tempdir().unwrap();
        let places = [directory.path().join("a"), directory.path().join("b")];
        let slot = BinarySlot::default();
        let searches = Arc::new(AtomicUsize::new(0));
        let mut installed: Option<usize> = None;
        let mut remembered: Option<usize> = None;
        let mut expected_searches = 0;

        for _ in 0..tc.draw(gs::integers::<usize>().max_value(30)) {
            match tc.draw(gs::integers::<u8>().max_value(3)) {
                0 => {
                    for place in &places {
                        let _ = std::fs::remove_file(place);
                    }
                    installed = tc.draw(gs::optional(gs::integers::<usize>().max_value(1)));
                    if let Some(place) = installed {
                        std::fs::write(&places[place], b"").unwrap();
                    }
                }
                _ => {
                    let must_search = remembered != installed || installed.is_none();
                    let found = runtime.block_on(slot.get({
                        let searches = Arc::clone(&searches);
                        let installed = installed.map(|place| places[place].clone());
                        move || {
                            searches.fetch_add(1, Ordering::SeqCst);
                            installed.ok_or_else(|| "not installed".to_string())
                        }
                    }));
                    expected_searches += usize::from(must_search);
                    remembered = installed;
                    assert_eq!(
                        found,
                        installed
                            .map(|place| places[place].clone())
                            .ok_or_else(|| "not installed".to_string())
                    );
                }
            }
            assert_eq!(searches.load(Ordering::SeqCst), expected_searches);
        }
    }

    /// A search that fails does not make the slot forget what a search
    /// that succeeded while it ran has found.
    #[tokio::test]
    async fn a_failed_search_keeps_what_another_found_meanwhile() {
        let directory = tempfile::tempdir().unwrap();
        let binary = directory.path().join("binary");
        std::fs::write(&binary, b"").unwrap();
        let slot = Arc::new(BinarySlot::default());
        let (began, has_begun) = std::sync::mpsc::channel();
        let (let_on, may_go_on) = std::sync::mpsc::channel::<()>();
        let failing = tokio::spawn({
            let slot = Arc::clone(&slot);
            async move {
                slot.get(move || {
                    began.send(()).unwrap();
                    may_go_on.recv().unwrap();
                    Err("not installed".to_string())
                })
                .await
            }
        });
        tokio::task::spawn_blocking(move || has_begun.recv().unwrap())
            .await
            .unwrap();
        let found = slot.get({
            let binary = binary.clone();
            move || Ok(binary)
        });
        assert_eq!(found.await, Ok(binary.clone()));

        let_on.send(()).unwrap();
        assert!(failing.await.unwrap().is_err());

        let remembered = slot.get(|| Err("searched again".to_string()));
        assert_eq!(remembered.await, Ok(binary));
    }
}
