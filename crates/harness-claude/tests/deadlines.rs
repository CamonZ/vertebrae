#![cfg(unix)]
//! Persistent-session deadlines at their shipped default budgets, under
//! Tokio's controlled clock and against a real provider process.
//!
//! Each scenario brings a session to the point where it waits on Claude,
//! using explicit signals (the provider announcing what it read, the event
//! sink, turn outcomes) to know the deadline is armed. It then moves the
//! clock and lets the provider respond.

use std::{
    fs,
    os::unix::fs::PermissionsExt,
    path::{Path, PathBuf},
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    time::Duration,
};

use hegel::{TestCase, generators as gs};
use tempfile::TempDir;
use tokio::{sync::watch, task::JoinHandle, time::Instant};
use vertebrae_core::session::{
    CompletionStatus, ControlRequestEnvelope, ControlResolution, ControlSink, EventSink,
    HarnessError, HarnessEventPayloadV1, HarnessEventV1, HarnessRuntime, ProviderResumeId,
    RequestConfig, SendTurnRequest, SessionCloseStatus, SessionHandle, SessionId, SessionMode,
    StartSessionRequest, StreamId, TurnHandle, TurnId, TurnSettings,
};
use vertebrae_harness_claude::{ClaudeProviderConfig, ClaudeRuntime};

/// The budgets the defaults must provide, restated as the contract.
const STARTUP_BUDGET: Duration = Duration::from_secs(60);
const ACKNOWLEDGEMENT_BUDGET: Duration = Duration::from_secs(10);
/// Real-time bound for each scenario; a paused clock cannot bound a hang.
const WALL_LIMIT: Duration = Duration::from_secs(30);
const STARTUP_STDERR: &str = "loading MCP servers";

/// Announces each stdin line the session waits on by appending its pid to
/// `received`, and responds only once the test creates the matching gate:
/// `release` (init), `ack` (control responses), `echo` (steering echo).
/// `finish` makes user turns complete. Gates give up once the test's
/// directory is gone, so a failed test never leaves the fixture running.
const PROVIDER: &str = r#"#!/bin/sh
announce() { printf '%s\n' "$$" >> "$FIXTURE/received"; }
gate() {
  waited=0
  while [ ! -e "$FIXTURE/$1" ]; do
    { [ -d "$FIXTURE" ] && [ "$waited" -lt 3000 ]; } || exit 0
    waited=$((waited + 1))
    sleep 0.01
  done
}
result() { printf '%s\n' '{"type":"result","subtype":"success","result":"done"}'; }
while IFS= read -r line; do
  case "$line" in
    *'"type":"control_request"'*)
      announce
      id=$(printf '%s' "$line" | sed -n 's/.*"request_id":"\([^"]*\)".*/\1/p')
      gate ack
      printf '{"type":"control_response","response":{"subtype":"success","request_id":"%s","response":{}}}\n' "$id"
      case "$line" in
        *'"interrupt"'*) printf '%s\n' '{"type":"result","subtype":"error_during_execution","is_error":true}' ;;
      esac
      ;;
    *'"uuid"'*)
      announce
      uuid=$(printf '%s' "$line" | sed -n 's/.*"uuid":"\([^"]*\)".*/\1/p')
      result
      gate echo
      printf '{"type":"user","uuid":"%s","message":{"role":"user","content":"steer"}}\n' "$uuid"
      result
      ;;
    *'"type":"user"'*)
      if [ ! -e "$FIXTURE/initialized" ]; then
        printf '%s\n' 'loading MCP servers' >&2
        announce
        gate release
        touch "$FIXTURE/initialized"
        printf '%s\n' '{"type":"system","subtype":"init","session_id":"conversation","model":"sonnet","transcript_path":"opaque://fixture"}'
      else
        announce
      fi
      if [ -e "$FIXTURE/finish" ]; then result; fi
      ;;
  esac
done
"#;

/// Counts the provider stderr lines the session has reported.
struct Sink {
    stderr: watch::Sender<usize>,
}

#[async_trait::async_trait]
impl EventSink for Sink {
    async fn emit(&self, event: HarnessEventV1) -> Result<(), HarnessError> {
        if let HarnessEventPayloadV1::Warning(diagnostic) = &event.payload
            && diagnostic.code.as_deref() == Some("claude_stderr")
        {
            self.stderr.send_modify(|lines| *lines += 1);
        }
        Ok(())
    }
}

#[async_trait::async_trait]
impl ControlSink for Sink {
    async fn request(&self, _: ControlRequestEnvelope) -> Result<ControlResolution, HarnessError> {
        panic!("fixture does not request permissions")
    }
}

/// While a blocking task is in flight, a paused current-thread runtime never
/// auto-advances, so only `tokio::time::advance` moves time even while the
/// test waits on real process I/O. The task also bounds the scenario in real
/// time, which a paused clock cannot.
struct ManualClock {
    released: Arc<AtomicBool>,
    guard: JoinHandle<()>,
}

impl ManualClock {
    fn hold() -> Self {
        let released = Arc::new(AtomicBool::new(false));
        let flag = released.clone();
        let guard = tokio::task::spawn_blocking(move || {
            let started = std::time::Instant::now();
            while !flag.load(Ordering::Acquire) && started.elapsed() < WALL_LIMIT {
                std::thread::sleep(Duration::from_millis(5));
            }
        });
        Self { released, guard }
    }

    async fn bounded<F: Future>(&mut self, future: F) -> F::Output {
        tokio::select! {
            output = future => output,
            _ = &mut self.guard => panic!("exceeded the {WALL_LIMIT:?} wall-clock limit"),
        }
    }

    /// Advances virtual time until `task` finishes, for work whose timers are
    /// registered only after earlier work completes (process cleanup grace
    /// periods). Virtual time runs at most fifty times faster than real time,
    /// so a signalled process gets real time to exit before its grace ends.
    async fn drive<T>(&mut self, task: JoinHandle<T>) -> T {
        while !task.is_finished() {
            assert!(!self.guard.is_finished(), "exceeded the wall-clock limit");
            tokio::task::spawn_blocking(|| std::thread::sleep(Duration::from_millis(1)))
                .await
                .unwrap();
            tokio::time::advance(Duration::from_millis(50)).await;
        }
        task.await.unwrap()
    }
}

impl Drop for ManualClock {
    fn drop(&mut self) {
        self.released.store(true, Ordering::Release);
    }
}

struct Provider {
    temp: TempDir,
    session: Arc<dyn SessionHandle>,
    stderr: watch::Receiver<usize>,
}

impl Provider {
    /// Uses the shipped default budgets; only the executable is replaced.
    async fn start(mode: SessionMode, config: RequestConfig) -> Self {
        let temp = TempDir::new().unwrap();
        let executable = temp.path().join("claude");
        fs::write(&executable, PROVIDER).unwrap();
        fs::set_permissions(&executable, fs::Permissions::from_mode(0o755)).unwrap();
        let mut provider = ClaudeProviderConfig {
            executable: Some(executable),
            ..ClaudeProviderConfig::default()
        };
        assert_eq!(provider.initialization_timeout, STARTUP_BUDGET);
        assert_eq!(provider.acknowledgement_timeout, ACKNOWLEDGEMENT_BUDGET);
        provider
            .environment
            .insert("FIXTURE".into(), temp.path().to_string_lossy().into_owned());
        let (stderr_tx, stderr) = watch::channel(0);
        let sink = Arc::new(Sink { stderr: stderr_tx });
        let session = ClaudeRuntime::new(provider)
            .start_session(
                StartSessionRequest {
                    session_id: SessionId::new("session"),
                    stream_id: StreamId::new("stream"),
                    mode,
                    config,
                },
                sink.clone(),
                sink,
            )
            .await
            .unwrap();
        Self {
            temp,
            session,
            stderr,
        }
    }

    fn open(&self, gate: &str) {
        fs::write(self.temp.path().join(gate), "").unwrap();
    }

    fn send(
        &self,
        id: &str,
        settings: TurnSettings,
    ) -> JoinHandle<Result<Arc<dyn TurnHandle>, HarnessError>> {
        let session = self.session.clone();
        let request = SendTurnRequest {
            turn_id: TurnId::new(id),
            content: "hello".into(),
            output_schema: None,
            settings,
        };
        tokio::spawn(async move { session.send(request).await })
    }

    /// Waits in real time until the provider has announced `count` reads,
    /// and returns the provider's pid.
    async fn received(&self, count: usize) -> u32 {
        let path = self.temp.path().join("received");
        let found = {
            let path = path.clone();
            tokio::task::spawn_blocking(move || wait_for_lines(&path, count))
                .await
                .unwrap()
        };
        assert!(found, "the provider never read the session's input");
        let announced = fs::read_to_string(path).unwrap();
        announced.lines().next().unwrap().parse().unwrap()
    }
}

fn wait_for_lines(path: &Path, count: usize) -> bool {
    let started = std::time::Instant::now();
    while fs::read_to_string(path).map_or(0, |text| text.lines().count()) < count {
        if started.elapsed() > WALL_LIMIT {
            return false;
        }
        std::thread::sleep(Duration::from_millis(5));
    }
    true
}

fn process_exists(pid: u32) -> bool {
    std::process::Command::new("kill")
        .args(["-0", &pid.to_string()])
        .stderr(std::process::Stdio::null())
        .status()
        .unwrap()
        .success()
}

fn paused_runtime() -> tokio::runtime::Runtime {
    tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .start_paused(true)
        .build()
        .unwrap()
}

/// How a session's first turn reaches Claude.
#[derive(Debug, Clone, Copy)]
enum Start {
    New,
    Resume,
    Fork,
}

impl Start {
    fn mode(self) -> SessionMode {
        match self {
            Self::New => SessionMode::New,
            Self::Resume => SessionMode::Resume(ProviderResumeId::new("conversation")),
            Self::Fork => SessionMode::Fork(ProviderResumeId::new("source")),
        }
    }
}

fn haiku() -> RequestConfig {
    RequestConfig {
        model: Some("haiku".into()),
        ..RequestConfig::default()
    }
}

fn sonnet() -> TurnSettings {
    TurnSettings {
        model: Some("sonnet".into()),
        ..TurnSettings::default()
    }
}

/// Something a persistent session waits on Claude to do.
#[derive(Debug, Clone, Copy)]
enum Wait {
    /// Declare the conversation after a session's first turn.
    Startup(Start),
    /// Acknowledge a settings change requested before initialization.
    SettingsBeforeInit,
    /// Acknowledge a settings change on an initialized session.
    SettingsAfterInit,
    /// Echo steering input after the turn it was sent into ended.
    Steering,
    /// Acknowledge an interrupt and finish the interrupted turn.
    Interrupt,
}

const WAITS: [Wait; 7] = [
    Wait::Startup(Start::New),
    Wait::Startup(Start::Resume),
    Wait::Startup(Start::Fork),
    Wait::SettingsBeforeInit,
    Wait::SettingsAfterInit,
    Wait::Steering,
    Wait::Interrupt,
];

impl Wait {
    /// Oracle: a cold start, and anything waiting on it, gets the startup
    /// budget; handshakes with an initialized Claude get the shorter one.
    fn budget(self) -> Duration {
        match self {
            Self::Startup(_) | Self::SettingsBeforeInit => STARTUP_BUDGET,
            Self::SettingsAfterInit | Self::Steering | Self::Interrupt => ACKNOWLEDGEMENT_BUDGET,
        }
    }

    fn failure(self) -> &'static str {
        match self {
            Self::Startup(_) => "initialization timed out after 60000 ms waiting for system/init",
            Self::SettingsBeforeInit | Self::SettingsAfterInit => {
                "settings acknowledgement timed out"
            }
            Self::Steering => "ended the turn without confirming steering delivery",
            Self::Interrupt => "did not finish the interrupt handshake",
        }
    }

    fn gate(self) -> &'static str {
        match self {
            Self::Startup(_) => "release",
            Self::SettingsBeforeInit | Self::SettingsAfterInit | Self::Interrupt => "ack",
            Self::Steering => "echo",
        }
    }
}

/// Brings `wait` to the point where its deadline is armed, then lets Claude
/// respond `respond_after` later. Returns whether the waiting operation
/// succeeded, after checking every outcome in detail and that the provider
/// is reaped once the session closes.
async fn respond_after(wait: Wait, respond_after: Duration) -> bool {
    let (mode, config) = match wait {
        Wait::Startup(start) => (start.mode(), RequestConfig::default()),
        Wait::SettingsBeforeInit | Wait::SettingsAfterInit => (Start::Resume.mode(), haiku()),
        Wait::Steering | Wait::Interrupt => (SessionMode::New, RequestConfig::default()),
    };
    let mut provider = Provider::start(mode, config).await;
    // Hold the clock only after spawning, so spawn retries can still sleep.
    let mut clock = ManualClock::hold();

    let (pending, pid): (JoinHandle<Result<(), HarnessError>>, u32) = match wait {
        Wait::Startup(_) => {
            provider.open("finish");
            let send = provider.send("turn", TurnSettings::default());
            let pid = provider.received(1).await;
            // The session reports stderr only after recording it for errors.
            clock
                .bounded(provider.stderr.wait_for(|lines| *lines >= 1))
                .await
                .unwrap();
            let pending = tokio::spawn(async move {
                let turn = send.await.unwrap()?;
                let outcome = turn.await_outcome().await?;
                assert_eq!(outcome.status, CompletionStatus::Completed);
                Ok(())
            });
            (pending, pid)
        }
        Wait::SettingsBeforeInit | Wait::SettingsAfterInit => {
            provider.open("finish");
            provider.open("release");
            let mut announced = 1;
            if let Wait::SettingsAfterInit = wait {
                let first = clock
                    .bounded(provider.send("first", TurnSettings::default()))
                    .await
                    .unwrap()
                    .expect("the first turn initializes the session");
                let outcome = clock.bounded(first.await_outcome()).await.unwrap();
                assert_eq!(outcome.status, CompletionStatus::Completed);
                announced = 2;
            }
            let send = provider.send("changed", sonnet());
            let pid = provider.received(announced).await;
            let pending = tokio::spawn(async move {
                let turn = send.await.unwrap()?;
                let outcome = turn.await_outcome().await?;
                assert_eq!(outcome.status, CompletionStatus::Completed);
                Ok(())
            });
            (pending, pid)
        }
        Wait::Steering => {
            provider.open("release");
            let turn = clock
                .bounded(provider.send("turn", TurnSettings::default()))
                .await
                .unwrap()
                .expect("init confirms the turn");
            let session = provider.session.clone();
            let steer = tokio::spawn(async move {
                session
                    .steer(&TurnId::new("turn"), "steer".into())
                    .await
                    .map(drop)
            });
            let pid = provider.received(2).await;
            // The steering deadline is armed before the turn settles.
            let outcome = clock.bounded(turn.await_outcome()).await.unwrap();
            assert_eq!(outcome.status, CompletionStatus::Completed);
            (steer, pid)
        }
        Wait::Interrupt => {
            provider.open("release");
            let turn = clock
                .bounded(provider.send("turn", TurnSettings::default()))
                .await
                .unwrap()
                .expect("init confirms the turn");
            let pending = tokio::spawn(async move {
                turn.interrupt().await?;
                let outcome = turn.await_outcome().await?;
                assert_eq!(outcome.status, CompletionStatus::Interrupted);
                Ok(())
            });
            (pending, provider.received(2).await)
        }
    };

    let armed_at = Instant::now();
    tokio::time::advance(respond_after).await;
    provider.open(wait.gate());
    let result = clock.bounded(pending).await.unwrap();
    let succeeded = match result {
        Ok(()) => true,
        Err(error) => {
            let error = error.to_string();
            assert!(error.contains(wait.failure()), "{wait:?}: {error}");
            if let Wait::Startup(_) = wait {
                assert!(
                    error.contains(&format!("recent stderr: {STARTUP_STDERR}")),
                    "{error}"
                );
            }
            false
        }
    };
    assert_eq!(armed_at.elapsed(), respond_after);

    // A failed session holds the provider through its cleanup grace before
    // signalling it, so closing needs time to pass.
    let session = provider.session.clone();
    let closed = clock
        .drive(tokio::spawn(async move { session.close().await }))
        .await;
    match closed {
        Ok(outcome) if succeeded => assert_eq!(outcome.status, SessionCloseStatus::Closed),
        Ok(outcome) => assert_eq!(outcome.status, SessionCloseStatus::Failed),
        Err(error) => panic!("{wait:?}: closing failed: {error}"),
    }
    assert!(
        !process_exists(pid),
        "{wait:?}: the provider must be reaped"
    );
    succeeded
}

/// Oracle: whatever the session waits on, it succeeds exactly when Claude
/// responds within that wait's budget, including responses arriving after
/// the budget, which must not revive the session.
#[hegel::test(test_cases = 60)]
fn claude_succeeds_exactly_when_it_responds_within_the_budget(tc: TestCase) {
    let wait = WAITS[tc.draw(gs::integers::<usize>().max_value(WAITS.len() - 1))];
    // Draws skew toward small values, so measure from both ends of the
    // budget: from zero, and from the edge in either direction.
    let budget = u64::try_from(wait.budget().as_millis()).unwrap();
    let offset = tc.draw(gs::integers::<u64>().max_value(budget));
    let delay = Duration::from_millis(match tc.draw(gs::integers::<u8>().max_value(2)) {
        0 => offset,
        1 => budget - offset,
        _ => budget + offset / 4,
    });
    tc.note(&format!("{wait:?} responds after {delay:?}"));
    let succeeded = paused_runtime().block_on(respond_after(wait, delay));
    assert_eq!(succeeded, delay < wait.budget(), "{wait:?} after {delay:?}");
}

/// Every wait at the exact edges of its budget, and a first turn whose
/// startup outlasts the old shared ten-second budget.
#[test]
fn budget_boundaries() {
    for wait in WAITS {
        for (delay, succeeds) in [
            (wait.budget() - Duration::from_millis(1), true),
            (wait.budget(), false),
        ] {
            let succeeded = paused_runtime().block_on(respond_after(wait, delay));
            assert_eq!(succeeded, succeeds, "{wait:?} after {delay:?}");
        }
    }
    let late_start = ACKNOWLEDGEMENT_BUDGET + Duration::from_millis(1);
    assert!(paused_runtime().block_on(respond_after(Wait::Startup(Start::New), late_start)));
}

/// A process that stops reading before it initializes is drained for its
/// reason on the cleanup budget, not the startup budget.
#[test]
fn a_process_that_stops_reading_is_drained_on_the_cleanup_budget() {
    paused_runtime().block_on(async {
        let temp = TempDir::new().unwrap();
        let executable: PathBuf = temp.path().join("claude");
        // Closes stdin at once, then lingers without output.
        fs::write(
            &executable,
            "#!/bin/sh\nexec 0<&-\nprintf '%s' \"$$\" > \"$FIXTURE/pid\"\nwhile [ -d \"$FIXTURE\" ]; do sleep 0.01; done\n",
        )
        .unwrap();
        fs::set_permissions(&executable, fs::Permissions::from_mode(0o755)).unwrap();
        let mut config = ClaudeProviderConfig {
            executable: Some(executable),
            ..ClaudeProviderConfig::default()
        };
        let cleanup = config.cleanup_timeout;
        config
            .environment
            .insert("FIXTURE".into(), temp.path().to_string_lossy().into_owned());
        let (stderr, _) = watch::channel(0);
        let sink = Arc::new(Sink { stderr });
        let session = ClaudeRuntime::new(config)
            .start_session(
                StartSessionRequest {
                    session_id: SessionId::new("session"),
                    stream_id: StreamId::new("stream"),
                    mode: SessionMode::New,
                    config: RequestConfig::default(),
                },
                sink.clone(),
                sink,
            )
            .await
            .unwrap();
        let pid_path = temp.path().join("pid");
        let found = {
            let path = pid_path.clone();
            tokio::task::spawn_blocking(move || {
                let started = std::time::Instant::now();
                while !path.exists() && started.elapsed() < WALL_LIMIT {
                    std::thread::sleep(Duration::from_millis(5));
                }
                path.exists()
            })
            .await
            .unwrap()
        };
        assert!(found);
        let pid: u32 = fs::read_to_string(&pid_path).unwrap().parse().unwrap();
        let mut clock = ManualClock::hold();
        let started = Instant::now();
        let request = SendTurnRequest {
            turn_id: TurnId::new("turn"),
            content: "hello".into(),
            output_schema: None,
            settings: TurnSettings::default(),
        };
        let sender = session.clone();
        let send = clock
            .drive(tokio::spawn(async move { sender.send(request).await }))
            .await;
        let error = send.err().expect("a process that stopped reading fails the turn");
        assert!(!error.to_string().contains("initialization timed out"), "{error}");
        assert!(started.elapsed() >= cleanup);
        assert!(started.elapsed() < ACKNOWLEDGEMENT_BUDGET, "{:?}", started.elapsed());
        let closed = clock
            .drive(tokio::spawn(async move { session.close().await }))
            .await
            .unwrap();
        assert_eq!(closed.status, SessionCloseStatus::Failed);
        assert!(!process_exists(pid));
    });
}
