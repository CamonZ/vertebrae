//! The production model and installer against a local server and a temporary
//! folder.
//!
//! `installs_agree_with_the_reference` compares random sequences with a naive
//! reference after every step: the page's state, every byte on disk and every
//! request. Hegel shrinks a failure and saves it under `.hegel/`. Add its
//! sequence to `REGRESSIONS`.
//!
//! The `records_*` tests write traces for
//! `verification/parakeet-install/check.py --conform`.

use std::path::Path;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{LazyLock, Mutex as StdMutex, mpsc};
use std::time::{Duration, Instant};

use hegel::{TestCase, generators as gs};
use serde_json::json;
use tokio::runtime::{Builder, Runtime};
use url::Url;
use vertebrae_code_scoring::pinned::ModelFile;

use super::installer::{BeforeStep, Disk, Step};
use super::*;
use crate::vertebrae_model::disk::sha256_hex;
use crate::vertebrae_model::fetch;
use crate::vertebrae_model::fetch::tests::{Answer, Server};

const NAMES: [&str; 2] = ["tokens.txt", "model.onnx"];
const SIZES: [u64; 2] = [40, 3_000];
const TOTAL: u64 = SIZES[0] + SIZES[1];
/// What the server sends of a held answer.
const HELD: u64 = 97;

/// The same names and sizes in both releases, and no byte in common.
fn contents(release: usize, file: usize) -> Vec<u8> {
    (0..SIZES[file])
        .map(|at| (at as u8 & 0x3f) | [0x40, 0x80][release])
        .collect()
}

static RELEASES: LazyLock<[&'static ParakeetRelease; 2]> = LazyLock::new(|| {
    [0, 1].map(|release| {
        let files: Vec<ModelFile> = (0..NAMES.len())
            .map(|file| ModelFile {
                name: NAMES[file],
                size: SIZES[file],
                sha256: sha256_hex(&contents(release, file)).leak(),
            })
            .collect();
        &*Box::leak(Box::new(ParakeetRelease {
            name: "Test model",
            version: "v1",
            repository: "test/model",
            revision: ["rev-1", "rev-2"][release],
            files: files.leak(),
            attribution: "Test",
            license: License {
                name: "Test license",
                url: "https://example.com/license",
                text: "terms",
                digest: "license-1",
            },
        }))
    })
});

fn path_of(release: usize, file: usize) -> String {
    format!(
        "/test/model/resolve/{}/{}",
        RELEASES[release].revision, NAMES[file]
    )
}

/// The machine: a disk and a network that outlive every run of the app.
struct Machine {
    root: tempfile::TempDir,
    server: Server,
    free: Arc<AtomicU64>,
    /// Steps from this one on fail.
    fault: Arc<StdMutex<Option<Step>>>,
    _network: Runtime,
}

/// One run of the app. Dropping its runtime ends it as a crash would.
struct App {
    model: ParakeetModel,
    runtime: Runtime,
}

impl Machine {
    fn new() -> Self {
        let network = Builder::new_multi_thread()
            .worker_threads(1)
            .enable_all()
            .build()
            .unwrap();
        let served = (0..2)
            .flat_map(|release| {
                (0..2).map(move |file| (path_of(release, file), contents(release, file)))
            })
            .collect();
        Self {
            root: tempfile::tempdir().unwrap(),
            server: network.block_on(Server::serving(served)),
            free: Arc::new(AtomicU64::new(u64::MAX)),
            fault: Arc::default(),
            _network: network,
        }
    }

    fn open(&self, release: usize) -> App {
        let fault = Arc::clone(&self.fault);
        self.open_with(
            release,
            self.server.origin.clone(),
            Box::new(move |step| match *fault.lock().unwrap() {
                Some(from) if step >= from => Err(io::Error::other("injected")),
                _ => Ok(()),
            }),
        )
    }

    fn open_with(&self, release: usize, origin: Url, before: BeforeStep) -> App {
        self.open_release(RELEASES[release], origin, before)
    }

    fn open_release(
        &self,
        release: &'static ParakeetRelease,
        origin: Url,
        before: BeforeStep,
    ) -> App {
        let runtime = Builder::new_multi_thread()
            .worker_threads(2)
            .enable_all()
            .build()
            .unwrap();
        let free = Arc::clone(&self.free);
        let installer = NativeInstaller {
            origin,
            free_space: Box::new(move |_| Ok(free.load(Ordering::SeqCst))),
            client: fetch::client().unwrap(),
            disk: Arc::new(Disk {
                root: self.root.path().to_owned(),
                before,
            }),
        };
        let model = ParakeetModel::new(Config {
            root: self.root.path().to_owned(),
            release,
            installer: Arc::new(installer),
            publish: Box::new(|_| {}),
            runtime: runtime.handle().clone(),
        });
        let app = App { model, runtime };
        app.settled();
        app
    }

    /// Release, file and offset of every request so far.
    fn requests(&self) -> Vec<(usize, usize, u64)> {
        let opened = self.server.opened.lock().unwrap();
        opened
            .iter()
            .map(|(path, offset)| {
                let (release, file) = [(0, 0), (0, 1), (1, 0), (1, 1)]
                    .into_iter()
                    .find(|(release, file)| *path == path_of(*release, *file))
                    .unwrap_or_else(|| panic!("requested {path}"));
                (release, file, *offset)
            })
            .collect()
    }

    fn installed(&self, release: usize) -> Installed {
        let directory = self
            .root
            .path()
            .join("revisions")
            .join(RELEASES[release].revision);
        if !directory.exists() {
            return Installed::No;
        }
        let whole = (0..2).all(|file| {
            std::fs::read(directory.join(NAMES[file])).is_ok_and(|b| b == contents(release, file))
        });
        if whole {
            Installed::Whole
        } else {
            Installed::Damaged
        }
    }

    /// Bytes of each file staged for `release`, all of them the right ones.
    fn staged(&self, release: usize) -> [u64; 2] {
        let directory = self
            .root
            .path()
            .join("staging")
            .join(RELEASES[release].revision);
        [0, 1].map(|file| {
            let bytes = std::fs::read(directory.join(NAMES[file]))
                .or_else(|_| std::fs::read(directory.join(format!("{}.part", NAMES[file]))))
                .unwrap_or_default();
            assert!(contents(release, file).starts_with(&bytes));
            bytes.len() as u64
        })
    }

    fn damage(&self, path: &Path) {
        std::fs::write(self.root.path().join(path), "{").unwrap();
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Installed {
    No,
    Whole,
    Damaged,
}

impl App {
    fn status(&self) -> ParakeetStatus {
        self.runtime.block_on(self.model.snapshot()).status
    }

    fn settled(&self) -> ParakeetStatus {
        self.wait_for("the install to settle", |status| {
            !matches!(
                status,
                ParakeetStatus::Checking
                    | ParakeetStatus::Downloading { .. }
                    | ParakeetStatus::Verifying
            )
        })
    }

    fn wait_for(&self, what: &str, done: impl Fn(&ParakeetStatus) -> bool) -> ParakeetStatus {
        let mut status = self.status();
        wait_until(what, || {
            status = self.status();
            done(&status)
        });
        status
    }

    fn accept(&self, release: usize) -> Result<(), ParakeetError> {
        let terms = RELEASES[release].terms();
        self.runtime.block_on(self.model.accept_license(&terms))
    }

    fn download(&self, release: usize) -> Result<(), ParakeetError> {
        let terms = RELEASES[release].terms();
        self.runtime.block_on(self.model.download(&terms))
    }

    fn cancel(&self) {
        self.runtime.block_on(self.model.cancel()).unwrap();
    }
}

fn wait_until(what: &str, mut done: impl FnMut() -> bool) {
    let deadline = Instant::now() + Duration::from_secs(20);
    while !done() {
        assert!(Instant::now() < deadline, "timed out waiting for {what}");
        std::thread::sleep(Duration::from_millis(1));
    }
}

/// What the server does to the first request of a download, or to the second
/// when the first is answered in full.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Network {
    Works,
    /// The whole file, whatever range was asked for.
    IgnoresRange(usize),
    Refuses(usize),
    Drops(usize, usize),
    Corrupts(usize),
}

/// How a transfer that stalls ends.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Stalled {
    Cancelled,
    /// The app restarts, perhaps as a version that pins another release.
    Crashed(usize),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Op {
    Accept,
    LoseConsent,
    /// With this much too little space, when that is not zero.
    Download(Network, u64),
    /// Installs with every step from this one on failing.
    Fail(Step),
    /// The request with this number stalls. A second download call changes
    /// nothing.
    Stall(usize, Stalled),
    /// Cancel with nothing running.
    Cancel,
    Restart(usize),
    /// Damages an installed file of the current release and restarts.
    Damage,
}

use Network::{Corrupts, Drops, IgnoresRange, Refuses, Works};
use Op::{Accept, Cancel, Damage, Download, Fail, LoseConsent, Restart, Stall};
use Stalled::{Cancelled, Crashed};

/// What an install is specified to do, on two numbers per release.
struct Reference {
    current: usize,
    accepted: Option<usize>,
    installed: [Installed; 2],
    staged: [[u64; 2]; 2],
    failed: bool,
    requests: Vec<(usize, usize, u64)>,
}

impl Reference {
    fn may_download(&self) -> bool {
        self.accepted == Some(self.current) && !self.is_installed()
    }

    fn is_installed(&self) -> bool {
        self.installed[self.current] == Installed::Whole
    }

    /// Fetch what is missing. `answer` gives, for each request, how many of the
    /// file's bytes are staged afterwards. Whether every file arrived.
    fn fetch(&mut self, answer: impl Fn(usize, u64, u64) -> u64) -> bool {
        self.staged[1 - self.current] = [0; 2];
        let mut number = 0;
        for (file, size) in SIZES.into_iter().enumerate() {
            let have = &mut self.staged[self.current][file];
            if *have == size {
                continue;
            }
            self.requests.push((self.current, file, *have));
            *have = answer(number, *have, size);
            if *have != size {
                return false;
            }
            number += 1;
        }
        true
    }

    /// Steps before `fault` happen.
    fn activate(&mut self, fault: Option<Step>) {
        let reaches = |step| fault.is_none_or(|fault| step < fault);
        self.failed = !reaches(Step::Activate);
        if !self.failed {
            self.staged[self.current] = [0; 2];
            self.installed[self.current] = Installed::Whole;
            if reaches(Step::Tidy) {
                self.installed[1 - self.current] = Installed::No;
            }
        }
    }

    fn restart(&mut self, release: usize) {
        self.current = release;
        self.failed = false;
        if self.is_installed() {
            self.installed[1 - release] = Installed::No;
            self.staged = [[0; 2]; 2];
        }
    }
}

struct Run {
    // Dropped first, while its folder still exists.
    app: Option<App>,
    machine: Machine,
    reference: Reference,
}

impl Run {
    fn new() -> Self {
        let machine = Machine::new();
        Self {
            app: Some(machine.open(0)),
            machine,
            reference: Reference {
                current: 0,
                accepted: None,
                installed: [Installed::No; 2],
                staged: [[0; 2]; 2],
                failed: false,
                requests: Vec::new(),
            },
        }
    }

    fn app(&self) -> &App {
        self.app.as_ref().unwrap()
    }

    fn restart(&mut self, release: usize) {
        self.app = None;
        // An answer scripted for a request that never came.
        self.machine.server.script.lock().unwrap().clear();
        self.app = Some(self.machine.open(release));
        self.reference.restart(release);
    }

    /// Whether the download started, which must be when the reference allows.
    fn start(&self) -> bool {
        let started = self.app().download(self.reference.current).is_ok();
        assert_eq!(started, self.reference.may_download());
        started
    }

    fn apply(&mut self, op: Op) {
        let current = self.reference.current;
        match op {
            Accept => {
                self.app().accept(current).unwrap();
                self.reference.accepted = Some(current);
            }
            LoseConsent => {
                self.machine.damage(Path::new("license-acceptance.json"));
                self.reference.accepted = None;
            }
            Download(network, missing) => self.download(network, missing),
            Fail(step) => {
                self.machine.free.store(TOTAL, Ordering::SeqCst);
                *self.machine.fault.lock().unwrap() = Some(step);
                if self.start() {
                    self.app().settled();
                    assert!(self.reference.fetch(|_, _, size| size));
                    self.reference.activate(Some(step));
                }
                *self.machine.fault.lock().unwrap() = None;
            }
            Stall(request, end) => self.stall(request, end),
            Cancel => self.app().cancel(),
            Restart(release) => self.restart(release),
            Damage => {
                if self.reference.is_installed() {
                    let revision = RELEASES[current].revision;
                    self.machine
                        .damage(&Path::new("revisions").join(revision).join(NAMES[1]));
                    self.reference.installed[current] = Installed::Damaged;
                    self.restart(current);
                }
            }
        }
        self.compare();
    }

    fn download(&mut self, network: Network, missing: u64) {
        let (request, answer) = match network {
            Works => (0, Answer::Resume),
            IgnoresRange(request) => (request, Answer::Restart),
            Refuses(request) => (request, Answer::Unavailable),
            Drops(request, after) => (request, Answer::Drop(after)),
            Corrupts(request) => (request, Answer::Corrupt),
        };
        let before = self.reference.staged[self.reference.current];
        let needed = TOTAL - before[0] - before[1];
        let enough = missing == 0 || needed == 0;
        self.machine
            .free
            .store(needed.saturating_sub(missing), Ordering::SeqCst);
        self.machine.server.script(&vec![Answer::Resume; request]);
        self.machine.server.script(&[answer]);
        if self.start() {
            self.app().settled();
            if enough {
                let whole = self.reference.fetch(|number, have, size| {
                    if number != request {
                        return size;
                    }
                    match network {
                        Refuses(_) => have,
                        Drops(_, after) => size.min(have + after as u64),
                        Corrupts(_) => 0,
                        Works | IgnoresRange(_) => size,
                    }
                });
                if whole {
                    self.reference.activate(None);
                } else {
                    self.reference.failed = true;
                }
            } else {
                self.reference.staged[1 - self.reference.current] = [0; 2];
                self.reference.failed = true;
            }
        }
        self.machine.server.script.lock().unwrap().clear();
    }

    fn stall(&mut self, request: usize, end: Stalled) {
        self.machine.free.store(TOTAL, Ordering::SeqCst);
        self.machine.server.script(&vec![Answer::Resume; request]);
        self.machine.server.script(&[Answer::Hold]);
        if self.start() {
            let whole = self.reference.fetch(|number, have, size| {
                if number == request {
                    have + HELD.min(size - have - 1)
                } else {
                    size
                }
            });
            if whole {
                // It finished in fewer requests.
                self.app().settled();
                self.reference.activate(None);
            } else {
                let current = self.reference.current;
                wait_until("the stalled request", || {
                    self.machine.requests() == self.reference.requests
                        && self.machine.staged(current) == self.reference.staged[current]
                });
                assert_eq!(self.app().download(current).ok(), Some(()));
                match end {
                    Cancelled => {
                        self.app().cancel();
                        self.reference.staged = [[0; 2]; 2];
                        self.reference.failed = false;
                    }
                    Crashed(release) => self.restart(release),
                }
            }
        }
        self.machine.server.script.lock().unwrap().clear();
    }

    fn compare(&self) {
        let snapshot = self.app().runtime.block_on(self.app().model.snapshot());
        let expected = &self.reference;
        assert_eq!(
            snapshot.license_accepted,
            expected.accepted == Some(expected.current)
        );
        let as_expected = match snapshot.status {
            ParakeetStatus::Installed => expected.is_installed(),
            ParakeetStatus::Failed { .. } => expected.failed && !expected.is_installed(),
            ParakeetStatus::NotInstalled => !expected.failed && !expected.is_installed(),
            _ => false,
        };
        assert!(as_expected, "unexpected {:?}", snapshot.status);
        assert_eq!(
            installed_directory(self.machine.root.path(), RELEASES[expected.current]).is_some(),
            expected.is_installed()
        );
        for release in 0..2 {
            assert_eq!(self.machine.installed(release), expected.installed[release]);
            assert_eq!(self.machine.staged(release), expected.staged[release]);
        }
        assert_eq!(self.machine.requests(), expected.requests);
    }
}

fn draw_step(tc: &TestCase) -> Step {
    tc.draw(gs::sampled_from(vec![
        Step::Verify,
        Step::SyncStaged,
        Step::Activate,
        Step::SyncActivated,
        Step::Tidy,
    ]))
}

fn draw_op(tc: &TestCase) -> Op {
    let below = |bound: usize| tc.draw(gs::integers::<usize>().max_value(bound - 1));
    match below(20) {
        0..=3 => Accept,
        4 => LoseConsent,
        5..=7 => Download(Works, 0),
        8 => Download(Works, 1 + below(TOTAL as usize) as u64),
        9 => Download(IgnoresRange(below(2)), 0),
        10 => Download(Refuses(below(2)), 0),
        11 => Download(Drops(below(2), below(3_200)), 0),
        12 => Download(Corrupts(below(2)), 0),
        13 | 14 => Fail(draw_step(tc)),
        15 => Stall(below(2), Cancelled),
        16 => Stall(below(2), Crashed(below(2))),
        17 | 18 => Restart(below(2)),
        _ if tc.draw(gs::booleans()) => Damage,
        _ => Cancel,
    }
}

#[hegel::test(test_cases = 150)]
fn installs_agree_with_the_reference(tc: TestCase) {
    let steps = tc.draw(gs::integers::<usize>().max_value(14));
    let mut run = Run::new();
    for _ in 0..steps {
        let op = draw_op(&tc);
        tc.note(&format!("{op:?}"));
        run.apply(op);
    }
}

/// Each fails with one fault put into the installer on purpose.
const REGRESSIONS: &[&[Op]] = &[
    // Shrunk: an error after the rename was reported as a failed install.
    &[Accept, Fail(Step::SyncActivated)],
    // Shrunk: files were not compared with their checksums.
    &[Accept, Download(Corrupts(0), 0)],
    // Shrunk: a cancelled download stayed on disk.
    &[Accept, Stall(0, Cancelled)],
    // The old revision went before the new one was in place.
    &[
        Accept,
        Download(Works, 0),
        Restart(1),
        Accept,
        Download(Refuses(0), 0),
        Fail(Step::Activate),
    ],
    // Shrunk: a damaged installation blocked the rename.
    &[Accept, Download(Works, 0), Damage, Download(Works, 0)],
    // Startup did not finish the cleanup after a crash.
    &[
        Accept,
        Download(Works, 0),
        Restart(1),
        Accept,
        Fail(Step::SyncActivated),
        Restart(1),
    ],
];

#[test]
fn kept_sequences_agree_with_the_reference() {
    for sequence in REGRESSIONS {
        let mut run = Run::new();
        for op in *sequence {
            run.apply(*op);
        }
    }
}

#[test]
fn an_installed_model_is_reused_without_a_network() {
    let machine = Machine::new();
    let app = machine.open(0);
    app.accept(0).unwrap();
    app.download(0).unwrap();
    assert_eq!(app.settled(), ParakeetStatus::Installed);
    drop(app);

    // Nothing listens there, so any request would fail.
    let nowhere = Url::parse("http://127.0.0.1:1").unwrap();
    let offline = |release| machine.open_with(release, nowhere.clone(), Box::new(|_| Ok(())));
    let app = offline(0);
    assert_eq!(app.status(), ParakeetStatus::Installed);
    assert!(installed_directory(machine.root.path(), RELEASES[0]).is_some());
    drop(app);

    // An update that cannot be downloaded leaves the old model in place.
    let app = offline(1);
    app.accept(1).unwrap();
    app.download(1).unwrap();
    assert!(matches!(app.settled(), ParakeetStatus::Failed { .. }));
    assert_eq!(machine.installed(0), Installed::Whole);
    assert_eq!(machine.installed(1), Installed::No);
}

/// The server's own record decides what was requested, not the page's state.
#[test]
fn a_changed_license_stops_an_interrupted_download_until_it_is_accepted() {
    let machine = Machine::new();
    let app = machine.open(0);
    assert!(app.download(0).is_err());
    assert!(machine.requests().is_empty(), "a fresh setup");

    app.accept(0).unwrap();
    machine.server.script(&[Answer::Resume, Answer::Drop(500)]);
    app.download(0).unwrap();
    assert!(matches!(app.settled(), ParakeetStatus::Failed { .. }));
    let interrupted = machine.requests();
    assert_eq!(interrupted.len(), 2);
    drop(app);

    // The same files, offered by the next version under other terms.
    let changed: &'static ParakeetRelease = Box::leak(Box::new(ParakeetRelease {
        name: RELEASES[0].name,
        version: RELEASES[0].version,
        repository: RELEASES[0].repository,
        revision: RELEASES[0].revision,
        files: RELEASES[0].files,
        attribution: RELEASES[0].attribution,
        license: License {
            name: "Test license",
            url: "https://example.com/license",
            text: "other terms",
            digest: "license-2",
        },
    }));
    let origin = machine.server.origin.clone();
    let app = machine.open_release(changed, origin, Box::new(|_| Ok(())));
    let run = |terms: ParakeetTerms| app.runtime.block_on(app.model.download(&terms));
    let old = run(RELEASES[0].terms());
    assert!(matches!(old, Err(ParakeetError::TermsChanged)));
    let new = run(changed.terms());
    assert!(matches!(new, Err(ParakeetError::LicenseNotAccepted)));
    assert_eq!(machine.requests(), interrupted);

    let terms = changed.terms();
    app.runtime
        .block_on(app.model.accept_license(&terms))
        .unwrap();
    run(changed.terms()).unwrap();
    assert_eq!(app.settled(), ParakeetStatus::Installed);
    let resumed = machine.requests()[interrupted.len()..].to_vec();
    assert_eq!(resumed, [(0, 1, 500)], "only the missing bytes");
}

#[test]
fn a_full_disk_is_explained_before_any_request() {
    let machine = Machine::new();
    machine.free.store(TOTAL - 1, Ordering::SeqCst);
    let app = machine.open(0);
    app.accept(0).unwrap();
    app.download(0).unwrap();
    let ParakeetStatus::Failed { reason } = app.settled() else {
        panic!("installed without space");
    };
    assert!(reason.contains("free disk space"), "{reason}");
    assert!(machine.requests().is_empty());
}

/// An app whose installs wait before `step` until the returned sender is used.
fn paused_at(machine: &Machine, step: Step) -> (App, mpsc::Receiver<()>, mpsc::Sender<()>) {
    let (reached, arrivals) = mpsc::channel();
    let (go_on, permits) = mpsc::channel();
    let permits = StdMutex::new(permits);
    let before: BeforeStep = Box::new(move |at| {
        if at == step {
            reached.send(()).unwrap();
            permits.lock().unwrap().recv().map_err(io::Error::other)?;
        }
        Ok(())
    });
    let app = machine.open_with(0, machine.server.origin.clone(), before);
    app.accept(0).unwrap();
    app.download(0).unwrap();
    (app, arrivals, go_on)
}

/// Cancel while the files are checked installs nothing. Cancel after the
/// decision to activate reports the installed model. Neither returns while the
/// install still runs.
#[test]
fn a_cancel_around_the_activation_reports_what_happened() {
    for (step, expected) in [
        (Step::Verify, ParakeetStatus::NotInstalled),
        (Step::Activate, ParakeetStatus::Installed),
    ] {
        let machine = Machine::new();
        let (app, arrivals, go_on) = paused_at(&machine, step);
        arrivals.recv().unwrap();
        app.wait_for("the check", |status| *status == ParakeetStatus::Verifying);
        app.runtime.block_on(async {
            let mut cancel = Box::pin(app.model.cancel());
            assert!(futures::poll!(&mut cancel).is_pending());
            go_on.send(()).unwrap();
            cancel.await.unwrap();
        });
        assert_eq!(app.status(), expected);
        let installed = expected == ParakeetStatus::Installed;
        assert_eq!(machine.installed(0) == Installed::Whole, installed);
        assert_eq!(machine.staged(0), [0; 2]);
    }
}

#[test]
fn two_copies_of_the_app_do_not_install_at_once() {
    let machine = Machine::new();
    let (first, arrivals, go_on) = paused_at(&machine, Step::Activate);
    arrivals.recv().unwrap();
    let requests = machine.requests();

    let second = machine.open(0);
    second.download(0).unwrap();
    let ParakeetStatus::Failed { reason } = second.settled() else {
        panic!("installed twice");
    };
    assert!(reason.contains("Another copy"), "{reason}");
    assert_eq!(machine.staged(0), SIZES);
    assert_eq!(machine.requests(), requests);

    go_on.send(()).unwrap();
    assert_eq!(first.settled(), ParakeetStatus::Installed);
    // The retry finds the other copy's installation.
    second.download(0).unwrap();
    assert_eq!(second.settled(), ParakeetStatus::Installed);
    assert_eq!(machine.requests(), requests);
}

/// Observes production runs in the terms of `ParakeetInstall.tla`.
struct Recorder {
    app: Option<App>,
    seen: Arc<Seen>,
}

struct Seen {
    machine: Machine,
    log: StdMutex<Log>,
}

#[derive(Default)]
struct Log {
    current: usize,
    attempting: bool,
    /// Requests before the latest attempt, until it made one of its own.
    waiting_from: Option<usize>,
    downloads: usize,
    /// What the decision covered when the latest attempt started.
    grant: Option<String>,
    lines: Vec<String>,
}

impl Seen {
    /// The revision that the decision on disk covers.
    fn accepted(&self) -> String {
        std::fs::read(self.machine.root.path().join("license-acceptance.json"))
            .ok()
            .and_then(|bytes| serde_json::from_slice::<ParakeetTerms>(&bytes).ok())
            .map_or("none".to_owned(), |terms| terms.revision)
    }

    /// `job` is the running attempt's phase in the model.
    fn observe(&self, job: &str) {
        let machine = &self.machine;
        let mut log = self.log.lock().unwrap();
        if log
            .waiting_from
            .is_some_and(|from| machine.requests().len() > from)
        {
            log.waiting_from = None;
            log.downloads += 1;
        }
        let staged = |release: usize| match machine.staged(release) {
            [0, 0] => "none",
            SIZES => RELEASES[release].revision,
            _ => "partial",
        };
        let installed = |release: usize| match machine.installed(release) {
            Installed::No => "none",
            Installed::Whole => RELEASES[release].revision,
            Installed::Damaged => "partial",
        };
        let state = json!({
            "current": RELEASES[log.current].revision,
            "accepted": self.accepted(),
            "grant": {"a1": log.grant.as_deref().unwrap_or("none"), "a2": "none"},
            "job": {"a1": job, "a2": "idle"},
            "staged": {"rev-1": staged(0), "rev-2": staged(1)},
            "installed": {"rev-1": installed(0), "rev-2": installed(1)},
            "downloads": log.downloads,
        });
        log.lines.push(json!({ "state": state }).to_string());
    }
}

impl Recorder {
    fn new() -> Self {
        let seen = Arc::new(Seen {
            machine: Machine::new(),
            log: StdMutex::default(),
        });
        let mut recorder = Self { app: None, seen };
        recorder.restart(0);
        recorder
    }

    fn app(&self) -> &App {
        self.app.as_ref().unwrap()
    }

    fn restart(&mut self, release: usize) {
        self.app = None;
        let machine = &self.seen.machine;
        machine.server.script.lock().unwrap().clear();
        {
            let mut log = self.seen.log.lock().unwrap();
            log.current = release;
            log.attempting = false;
        }
        let (seen, fault) = (Arc::downgrade(&self.seen), Arc::clone(&machine.fault));
        let before: BeforeStep = Box::new(move |step| {
            // Startup cleans up too, without an attempt.
            if let Some(seen) = seen.upgrade()
                && seen.log.lock().unwrap().attempting
            {
                match step {
                    Step::Verify => seen.observe("verifying"),
                    Step::Activate => seen.observe("activating"),
                    Step::SyncActivated => seen.observe("settling"),
                    Step::SyncStaged | Step::Tidy => {}
                }
            }
            match *fault.lock().unwrap() {
                Some(from) if step >= from => Err(io::Error::other("injected")),
                _ => Ok(()),
            }
        });
        let app = machine.open_with(release, machine.server.origin.clone(), before);
        self.app = Some(app);
        self.seen.observe("idle");
    }
    fn accept(&self) {
        let current = self.seen.log.lock().unwrap().current;
        self.app().accept(current).unwrap();
        self.seen.observe("idle");
    }

    fn lose_consent(&self) {
        let record = Path::new("license-acceptance.json");
        self.seen.machine.damage(record);
        self.seen.observe("idle");
    }

    /// Call download. The answers are for its requests.
    fn start(&self, answers: &[Answer]) -> Result<(), ParakeetError> {
        let machine = &self.seen.machine;
        machine.server.script(answers);
        let (current, previous) = {
            let mut log = self.seen.log.lock().unwrap();
            log.attempting = true;
            log.waiting_from = Some(machine.requests().len());
            (log.current, log.grant.replace(self.seen.accepted()))
        };
        let started = self.app().download(current);
        if started.is_err() {
            self.seen.log.lock().unwrap().grant = previous;
        }
        started
    }

    fn download(&self, answers: &[Answer]) {
        // A refusal is recorded too: nothing may have changed.
        let _ = self.start(answers);
        self.app().settled();
        self.seen.log.lock().unwrap().attempting = false;
        self.seen.machine.server.script.lock().unwrap().clear();
        self.seen.observe("idle");
    }

    fn fail_from(&self, step: Step) {
        let fault = &self.seen.machine.fault;
        *fault.lock().unwrap() = Some(step);
        self.download(&[]);
        *fault.lock().unwrap() = None;
    }

    /// Download until the second file stalls, and press download again.
    fn stall(&self) {
        let release = self.seen.log.lock().unwrap().current;
        let [first, second] = self.seen.machine.staged(release);
        let before = usize::from(first == 0);
        self.start(&[Answer::Resume, Answer::Hold][1 - before..])
            .unwrap();
        wait_until("the stalled file", || {
            self.seen.machine.staged(release) == [SIZES[0], second + HELD]
        });
        self.seen.observe("fetching");
        self.app().download(release).unwrap();
        self.seen.observe("fetching");
    }

    fn cancel(&self) {
        self.app().cancel();
        self.seen.log.lock().unwrap().attempting = false;
        self.seen.observe("idle");
    }

    fn save(self, name: &str) {
        let Some(directory) = std::env::var_os("VTB_PARAKEET_TRACES") else {
            return;
        };
        let lines = self.seen.log.lock().unwrap().lines.join("\n");
        std::fs::write(Path::new(&directory).join(format!("{name}.jsonl")), lines).unwrap();
    }

    fn installed(&self, release: usize) -> Installed {
        self.seen.machine.installed(release)
    }
}

#[test]
fn records_a_declined_license() {
    let mut run = Recorder::new();
    run.download(&[]);
    run.restart(0);
    run.download(&[]);
    let requests = run.seen.machine.requests();
    let installed = run.installed(0);
    // Saved first, so that a run without the check can be compared too.
    run.save("declined");
    assert!(requests.is_empty());
    assert_eq!(installed, Installed::No);
}

#[test]
fn records_consent_retries_and_a_cancel() {
    let mut run = Recorder::new();
    run.download(&[]);
    run.accept();
    run.download(&[Answer::Resume, Answer::Drop(500)]);
    run.lose_consent();
    run.download(&[]);
    run.accept();
    run.stall();
    run.cancel();
    run.download(&[Answer::Resume, Answer::Corrupt]);
    run.download(&[]);
    assert_eq!(run.installed(0), Installed::Whole);
    run.download(&[]);
    run.restart(0);
    run.save("retries");
}

#[test]
fn records_an_update_that_fails_before_it_replaces_the_old_model() {
    let mut run = Recorder::new();
    run.accept();
    run.download(&[]);
    run.restart(1);
    run.download(&[]);
    run.accept();
    run.download(&[Answer::Resume, Answer::Unavailable]);
    run.stall();
    run.restart(1);
    run.fail_from(Step::Verify);
    run.fail_from(Step::Activate);
    assert_eq!(run.installed(0), Installed::Whole);
    run.fail_from(Step::SyncActivated);
    assert_eq!(
        [run.installed(0), run.installed(1)],
        [Installed::Whole; 2],
        "a crash before the cleanup"
    );
    run.restart(1);
    assert_eq!(run.installed(0), Installed::No);
    run.save("update");
}

#[test]
fn records_a_downgrade_during_a_download() {
    let mut run = Recorder::new();
    run.accept();
    run.stall();
    run.restart(1);
    run.accept();
    run.stall();
    run.restart(0);
    run.accept();
    run.download(&[]);
    assert_eq!(run.installed(0), Installed::Whole);
    run.save("downgrade");
}
