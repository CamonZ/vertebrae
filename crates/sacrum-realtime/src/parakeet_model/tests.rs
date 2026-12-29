use std::path::Path;
use std::sync::Mutex as StdMutex;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use hegel::{TestCase, generators as gs};
use tokio::sync::Notify;

use super::*;

const fn release(revision: &'static str, digest: &'static str) -> ParakeetRelease {
    ParakeetRelease {
        revision,
        license: License {
            digest,
            ..CURRENT_LICENSE
        },
        ..FIXTURE
    }
}

const CURRENT_LICENSE: License = License {
    name: "Test license",
    url: "https://example.com/license",
    text: "terms",
    digest: "",
};

const FIXTURE: ParakeetRelease = ParakeetRelease {
    name: "Test model",
    version: "v1",
    repository: "test/model",
    revision: "",
    files: &[vertebrae_code_scoring::pinned::ModelFile {
        name: "model.bin",
        size: 100,
        sha256: "",
    }],
    attribution: "Test",
    license: CURRENT_LICENSE,
};

/// The same model, a newer model, and the same model under new terms.
static RELEASES: [ParakeetRelease; 3] = [
    release("rev-1", "license-1"),
    release("rev-2", "license-1"),
    release("rev-1", "license-2"),
];

/// Stands in for the network and the disk: `requests` is every install the
/// model asked for, by the terms it was granted under.
#[derive(Default)]
struct FakeInstaller {
    requests: StdMutex<Vec<ParakeetTerms>>,
    installed: AtomicBool,
    /// Holds an install at half way until it is cancelled or let go.
    hold: AtomicBool,
    let_go: Notify,
    fails: AtomicBool,
}

impl FakeInstaller {
    fn requests(&self) -> Vec<ParakeetTerms> {
        self.requests.lock().unwrap().clone()
    }
}

impl ParakeetInstaller for FakeInstaller {
    fn is_installed<'a>(
        &'a self,
        _: &'static ParakeetRelease,
    ) -> BoxFuture<'a, Result<bool, String>> {
        Box::pin(async { Ok(self.installed.load(Ordering::SeqCst)) })
    }

    fn install<'a>(
        &'a self,
        grant: DownloadGrant,
        progress: watch::Sender<InstallProgress>,
        cancel: CancellationToken,
    ) -> BoxFuture<'a, Result<(), String>> {
        self.requests.lock().unwrap().push(grant.release().terms());
        Box::pin(async move {
            progress.send_replace(InstallProgress::Downloading(50));
            if self.hold.load(Ordering::SeqCst) {
                tokio::select! {
                    () = cancel.cancelled() => return Err("cancelled".to_owned()),
                    () = self.let_go.notified() => {}
                }
            }
            if self.fails.load(Ordering::SeqCst) {
                return Err("The connection was lost".to_owned());
            }
            progress.send_replace(InstallProgress::Verifying);
            self.installed.store(true, Ordering::SeqCst);
            Ok(())
        })
    }
}

fn open(
    root: &Path,
    release: &'static ParakeetRelease,
    installer: &Arc<FakeInstaller>,
    publish: Publish,
) -> ParakeetModel {
    ParakeetModel::new(Config {
        root: root.join("parakeet"),
        release,
        installer: Arc::clone(installer) as Arc<dyn ParakeetInstaller>,
        publish,
        runtime: tokio::runtime::Handle::current(),
    })
}

fn quiet() -> Publish {
    Box::new(|_| {})
}

async fn until(model: &ParakeetModel, done: impl Fn(&ParakeetStatus) -> bool) -> ParakeetSnapshot {
    for _ in 0..5_000 {
        let snapshot = model.snapshot().await;
        if done(&snapshot.status) {
            return snapshot;
        }
        tokio::time::sleep(Duration::from_millis(1)).await;
    }
    panic!("did not settle: {:?}", model.snapshot().await);
}

async fn settled(model: &ParakeetModel) -> ParakeetSnapshot {
    until(model, |status| {
        !matches!(
            status,
            ParakeetStatus::Checking
                | ParakeetStatus::Downloading { .. }
                | ParakeetStatus::Verifying
        )
    })
    .await
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn installs_with_progress_cancel_and_retry() {
    let root = tempfile::tempdir().unwrap();
    let installer = Arc::new(FakeInstaller::default());
    let published = Arc::new(StdMutex::new(Vec::new()));
    let log = Arc::clone(&published);
    let model = open(
        root.path(),
        &RELEASES[0],
        &installer,
        Box::new(move |snapshot| log.lock().unwrap().push(snapshot)),
    );
    let terms = RELEASES[0].terms();
    assert_eq!(
        settled(&model).await,
        ParakeetSnapshot {
            status: ParakeetStatus::NotInstalled,
            license_accepted: false,
            actions: vec![ParakeetAction::Download],
        }
    );
    model.accept_license(&terms).await.unwrap();
    assert!(model.snapshot().await.license_accepted);
    assert!(installer.requests().is_empty(), "accepting fetches nothing");

    installer.hold.store(true, Ordering::SeqCst);
    model.download(&terms).await.unwrap();
    let halfway = ParakeetStatus::Downloading {
        downloaded_bytes: 50.0,
        total_bytes: 100.0,
    };
    let running = until(&model, |status| *status == halfway).await;
    assert_eq!(running.actions, [ParakeetAction::Cancel]);
    model.download(&terms).await.unwrap();
    assert_eq!(installer.requests().len(), 1, "one install at a time");
    model.cancel().await.unwrap();
    assert_eq!(model.snapshot().await.status, ParakeetStatus::NotInstalled);

    installer.hold.store(false, Ordering::SeqCst);
    installer.fails.store(true, Ordering::SeqCst);
    model.download(&terms).await.unwrap();
    let failed = settled(&model).await;
    assert_eq!(
        failed.status,
        ParakeetStatus::Failed {
            reason: "The connection was lost".to_owned()
        }
    );
    assert_eq!(failed.actions, [ParakeetAction::Download]);

    installer.fails.store(false, Ordering::SeqCst);
    model.download(&terms).await.unwrap();
    let installed = settled(&model).await;
    assert_eq!(installed.status, ParakeetStatus::Installed);
    assert!(installed.actions.is_empty());
    assert!(model.download(&terms).await.is_err());
    model.cancel().await.unwrap();
    assert_eq!(installer.requests().len(), 3);
    assert_eq!(published.lock().unwrap().last(), Some(&installed));

    let reopened = open(root.path(), &RELEASES[0], &installer, quiet());
    assert_eq!(settled(&reopened).await, installed, "after a restart");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_retry_needs_the_license_decision_again() {
    let root = tempfile::tempdir().unwrap();
    let installer = Arc::new(FakeInstaller::default());
    installer.fails.store(true, Ordering::SeqCst);
    let model = open(root.path(), &RELEASES[0], &installer, quiet());
    let terms = RELEASES[0].terms();
    settled(&model).await;
    model.accept_license(&terms).await.unwrap();
    model.download(&terms).await.unwrap();
    settled(&model).await;

    std::fs::write(root.path().join("parakeet/license-acceptance.json"), "{").unwrap();
    assert!(matches!(
        model.download(&terms).await,
        Err(ParakeetError::LicenseNotAccepted)
    ));
    assert_eq!(installer.requests().len(), 1);
}

/// Cuts the record to the length `keep` picks, given the longest damaged one.
/// A record that is already empty stays empty.
fn truncate_record(record: &Path, keep: impl FnOnce(usize) -> usize) {
    let mut bytes = std::fs::read(record).unwrap();
    bytes.truncate(keep(bytes.len().saturating_sub(1)));
    std::fs::write(record, bytes).unwrap();
}

/// Any mix of decisions, damaged records, restarts into other releases and
/// direct download calls: the installer hears about a release only when the
/// last intact decision covers it and the caller names it.
#[hegel::test(test_cases = 100)]
fn only_accepted_terms_reach_the_installer(tc: TestCase) {
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .enable_all()
        .build()
        .unwrap();
    runtime.block_on(async {
        let root = tempfile::tempdir().unwrap();
        let record = root.path().join("parakeet/license-acceptance.json");
        let installer = Arc::new(FakeInstaller::default());
        installer.fails.store(true, Ordering::SeqCst);
        let mut current = 0;
        let mut model = open(root.path(), &RELEASES[current], &installer, quiet());
        let mut accepted: Option<usize> = None;
        let mut expected = Vec::new();
        for _ in 0..tc.draw(gs::integers::<usize>().max_value(12)) {
            settled(&model).await;
            let named = tc.draw(gs::integers::<usize>().max_value(RELEASES.len() - 1));
            match tc.draw(gs::integers::<u8>().max_value(4)) {
                0 => {
                    let result = model.accept_license(&RELEASES[named].terms()).await;
                    assert_eq!(result.is_ok(), named == current);
                    if named == current {
                        accepted = Some(named);
                    }
                }
                1 | 2 => {
                    let result = model.download(&RELEASES[named].terms()).await;
                    let allowed = named == current && accepted == Some(current);
                    assert_eq!(result.is_ok(), allowed);
                    if allowed {
                        expected.push(RELEASES[current].terms());
                    }
                }
                3 if record.exists() => {
                    accepted = None;
                    if tc.draw(gs::booleans()) {
                        std::fs::remove_file(&record).unwrap();
                    } else {
                        truncate_record(&record, |longest| {
                            tc.draw(gs::integers::<usize>().max_value(longest))
                        });
                    }
                }
                _ => {
                    current = named;
                    model = open(root.path(), &RELEASES[current], &installer, quiet());
                }
            }
            let snapshot = settled(&model).await;
            assert_eq!(snapshot.license_accepted, accepted == Some(current));
            assert_eq!(installer.requests(), expected);
        }
    });
}

/// Regression: the property above underflowed on a record it had already
/// truncated to nothing.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn only_accepted_terms_reach_the_installer_after_emptying_the_record_twice() {
    let root = tempfile::tempdir().unwrap();
    let record = root.path().join("parakeet/license-acceptance.json");
    let installer = Arc::new(FakeInstaller::default());
    let model = open(root.path(), &RELEASES[0], &installer, quiet());
    let terms = RELEASES[0].terms();
    settled(&model).await;
    model.accept_license(&terms).await.unwrap();

    for _ in 0..2 {
        truncate_record(&record, |_| 0);
        assert!(std::fs::read(&record).unwrap().is_empty());
        assert!(!settled(&model).await.license_accepted);
        assert!(matches!(
            model.download(&terms).await,
            Err(ParakeetError::LicenseNotAccepted)
        ));
    }
    assert!(installer.requests().is_empty());
}
