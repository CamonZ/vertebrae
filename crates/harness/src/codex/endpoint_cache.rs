//! What its owner remembers about a managed Codex App Server daemon.
//!
//! Probing the daemon (`codex app-server daemon version`, then `start` when
//! it is absent) spawns a CLI process, so its answer is kept until something
//! shows it is wrong: the socket file is gone, or a connection to it failed.

use std::future::Future;

use vertebrae_core::session::HarnessError;

use crate::codex::CodexAppServerEndpoint;

/// The last endpoint a probe reported for one daemon, or nothing when the
/// daemon has to be probed again. Probes are serialized: attaches racing on
/// an unprobed daemon wait for one probe instead of each spawning their own.
///
/// Whoever builds Codex runtimes for a daemon owns one of these and hands it
/// to each of them through [`crate::codex::CodexProviderConfig::endpoints`].
#[derive(Debug, Default)]
pub struct EndpointCache {
    probed: tokio::sync::Mutex<Option<CodexAppServerEndpoint>>,
}

impl EndpointCache {
    /// The remembered endpoint while it is still plausible, else the result
    /// of `probe`, remembered when it succeeds.
    pub(crate) async fn endpoint<Probe, Probing>(
        &self,
        probe: Probe,
    ) -> Result<CodexAppServerEndpoint, HarnessError>
    where
        Probe: FnOnce() -> Probing,
        Probing: Future<Output = Result<CodexAppServerEndpoint, HarnessError>>,
    {
        let mut probed = self.probed.lock().await;
        // Taken out so a failed or cancelled probe leaves nothing behind.
        if let Some(endpoint) = probed.take()
            && is_plausible(&endpoint).await
        {
            return Ok(probed.insert(endpoint).clone());
        }
        let endpoint = probe().await?;
        Ok(probed.insert(endpoint).clone())
    }

    /// Forgets `failed` so the next attach probes the daemon. A failure
    /// reported for an endpoint that has since been replaced is ignored.
    pub(crate) async fn forget(&self, failed: &CodexAppServerEndpoint) {
        let mut probed = self.probed.lock().await;
        if probed.as_ref() == Some(failed) {
            *probed = None;
        }
    }
}

/// A Unix socket that no longer exists cannot be connected to; anything else
/// is only disproved by trying.
async fn is_plausible(endpoint: &CodexAppServerEndpoint) -> bool {
    match endpoint {
        CodexAppServerEndpoint::UnixSocket(path) => {
            tokio::fs::try_exists(path).await.unwrap_or(false)
        }
        #[cfg(test)]
        CodexAppServerEndpoint::WebSocketUrl(_) => true,
    }
}

#[cfg(test)]
mod tests {
    use std::{
        path::PathBuf,
        sync::{
            Arc,
            atomic::{AtomicUsize, Ordering},
        },
        time::Duration,
    };

    use hegel::{TestCase, generators as gs};
    use tokio::{sync::oneshot, task::JoinHandle};

    use super::*;

    /// A stand-in daemon: probing it starts it when it is down, which puts
    /// its socket file in place.
    struct Daemon {
        socket: PathBuf,
        probes: AtomicUsize,
    }

    impl Daemon {
        async fn probe(&self, starts: bool) -> Result<CodexAppServerEndpoint, HarnessError> {
            self.probes.fetch_add(1, Ordering::SeqCst);
            if !starts {
                return Err(HarnessError::Unavailable("daemon did not start".into()));
            }
            std::fs::write(&self.socket, b"").unwrap();
            Ok(CodexAppServerEndpoint::UnixSocket(self.socket.clone()))
        }
    }

    /**
     * The cache against a model, over generated histories of attaches,
     * failed connections, and a daemon that exits (removing its socket),
     * crashes (leaving it), or cannot be started. With `remembered` = the
     * last probe succeeded and no failure was reported since:
     * - an attach probes exactly when nothing is remembered or the socket
     *   file is gone, and never otherwise;
     * - an attach returns the daemon's socket, or the probe's error;
     * - a reported connection failure always makes the next attach probe.
     */
    #[hegel::test(test_cases = 200)]
    fn probes_only_when_nothing_is_remembered_or_the_endpoint_failed(tc: TestCase) {
        let runtime = tokio::runtime::Builder::new_current_thread()
            .build()
            .unwrap();
        let directory = tempfile::tempdir().unwrap();
        let daemon = Daemon {
            socket: directory.path().join("control.sock"),
            probes: AtomicUsize::new(0),
        };
        let endpoint = CodexAppServerEndpoint::UnixSocket(daemon.socket.clone());
        let cache = EndpointCache::default();
        let mut remembered = false;
        let mut expected_probes = 0;

        for _ in 0..tc.draw(gs::integers::<usize>().max_value(30)) {
            match tc.draw(gs::integers::<u8>().max_value(4)) {
                0 | 1 => {
                    let starts = tc.draw(gs::weighted_booleans(0.85));
                    let must_probe = !remembered || !daemon.socket.exists();
                    let attached = runtime.block_on(cache.endpoint(|| daemon.probe(starts)));
                    if must_probe {
                        expected_probes += 1;
                        remembered = starts;
                        assert_eq!(attached.is_ok(), starts);
                    }
                    if let Ok(attached) = attached {
                        assert_eq!(attached, endpoint);
                    }
                }
                // A connection to the endpoint failed or was refused as
                // draining, as the attach loop reports it.
                2 => {
                    runtime.block_on(cache.forget(&endpoint));
                    remembered = false;
                }
                // The daemon exits and removes its socket.
                3 => {
                    let _ = std::fs::remove_file(&daemon.socket);
                }
                // A failure for an endpoint this cache never held is not
                // evidence against the one it holds.
                _ => runtime.block_on(cache.forget(&CodexAppServerEndpoint::UnixSocket(
                    directory.path().join("other.sock"),
                ))),
            }
            assert_eq!(daemon.probes.load(Ordering::SeqCst), expected_probes);
        }
    }

    /// Fails the test instead of hanging it when contention deadlocks.
    async fn within_bound<Output>(work: impl Future<Output = Output>) -> Output {
        tokio::time::timeout(Duration::from_secs(10), work)
            .await
            .expect("endpoint cache made no progress")
    }

    /// A daemon and a cache whose first probe is in flight: it has entered
    /// (so it holds the cache) and stays there until `finish` is used.
    struct ProbeInFlight {
        _directory: tempfile::TempDir,
        daemon: Arc<Daemon>,
        cache: Arc<EndpointCache>,
        first: JoinHandle<Result<CodexAppServerEndpoint, HarnessError>>,
        finish: oneshot::Sender<()>,
    }

    async fn probe_in_flight() -> ProbeInFlight {
        let directory = tempfile::tempdir().unwrap();
        let daemon = Arc::new(Daemon {
            socket: directory.path().join("control.sock"),
            probes: AtomicUsize::new(0),
        });
        let cache = Arc::new(EndpointCache::default());
        let (entered, has_entered) = oneshot::channel();
        let (finish, may_finish) = oneshot::channel::<()>();
        let first = tokio::spawn({
            let (daemon, cache) = (Arc::clone(&daemon), Arc::clone(&cache));
            async move {
                cache
                    .endpoint(|| async {
                        entered.send(()).unwrap();
                        let _ = may_finish.await;
                        daemon.probe(true).await
                    })
                    .await
            }
        });
        within_bound(has_entered).await.unwrap();
        ProbeInFlight {
            _directory: directory,
            daemon,
            cache,
            first,
            finish,
        }
    }

    fn attach(
        daemon: &Arc<Daemon>,
        cache: &Arc<EndpointCache>,
    ) -> JoinHandle<Result<CodexAppServerEndpoint, HarnessError>> {
        let (daemon, cache) = (Arc::clone(daemon), Arc::clone(cache));
        tokio::spawn(async move { cache.endpoint(|| daemon.probe(true)).await })
    }

    /// Attaches arriving while a probe is in flight wait for it and share
    /// its answer instead of probing again.
    #[tokio::test]
    async fn attaches_arriving_during_a_probe_share_it() {
        let ProbeInFlight {
            daemon,
            cache,
            first,
            finish,
            _directory,
        } = probe_in_flight().await;
        let others: Vec<_> = (0..16).map(|_| attach(&daemon, &cache)).collect();
        // Let every other attach reach the cache before the probe answers.
        for _ in 0..64 {
            tokio::task::yield_now().await;
        }
        assert!(others.iter().all(|attach| !attach.is_finished()));

        finish.send(()).unwrap();

        let endpoint = within_bound(first).await.unwrap().unwrap();
        for other in others {
            assert_eq!(within_bound(other).await.unwrap().unwrap(), endpoint);
        }
        assert_eq!(daemon.probes.load(Ordering::SeqCst), 1);
    }

    /// An attach cancelled mid-probe leaves nothing remembered and does not
    /// keep the next attach from probing.
    #[tokio::test]
    async fn an_attach_cancelled_during_its_probe_remembers_nothing() {
        let ProbeInFlight {
            daemon,
            cache,
            first,
            finish: _finish,
            _directory,
        } = probe_in_flight().await;

        first.abort();
        assert!(within_bound(first).await.unwrap_err().is_cancelled());
        assert_eq!(daemon.probes.load(Ordering::SeqCst), 0);

        within_bound(attach(&daemon, &cache))
            .await
            .unwrap()
            .unwrap();
        assert_eq!(daemon.probes.load(Ordering::SeqCst), 1);
    }

    /// A failure reported while a probe is in flight is about the endpoint
    /// that probe returns when it is the same one, so it is forgotten once
    /// the probe lands and the next attach probes again.
    #[tokio::test]
    async fn a_failure_reported_during_a_probe_applies_once_it_lands() {
        let ProbeInFlight {
            daemon,
            cache,
            first,
            finish,
            _directory,
        } = probe_in_flight().await;
        let endpoint = CodexAppServerEndpoint::UnixSocket(daemon.socket.clone());
        let forgetting = tokio::spawn({
            let (cache, endpoint) = (Arc::clone(&cache), endpoint.clone());
            async move { cache.forget(&endpoint).await }
        });
        for _ in 0..64 {
            tokio::task::yield_now().await;
        }
        assert!(!forgetting.is_finished());

        finish.send(()).unwrap();
        assert_eq!(within_bound(first).await.unwrap().unwrap(), endpoint);
        within_bound(forgetting).await.unwrap();

        within_bound(attach(&daemon, &cache))
            .await
            .unwrap()
            .unwrap();
        assert_eq!(daemon.probes.load(Ordering::SeqCst), 2);
    }
}
