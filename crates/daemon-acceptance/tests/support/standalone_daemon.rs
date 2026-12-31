//! One enrolled `vtb-daemon` process with a private home.

use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::time::{Duration, Instant};

use tokio::io::AsyncWriteExt;
use tokio::process::{Child, Command};
use vertebrae_chat_runtime::store::{LOCAL_CHAT_DB_FILENAME, LocalChatStore};

use super::local_api::{LocalApiEndpoint, LocalApiError};

/// A daemon home and the process running from it. Dropping it kills the
/// process and removes the home, so nothing outlives its scenario.
pub struct StandaloneDaemon {
    binary: PathBuf,
    home: PathBuf,
    log_path: Option<PathBuf>,
    child: Option<Child>,
}

impl StandaloneDaemon {
    /// Create a home holding `config` and run `vtb-daemon enroll` in it. A
    /// refused enrollment removes the home and returns what the command printed.
    /// `bind_location` binds the daemon to the location this home is.
    pub async fn enroll(
        binary: &Path,
        sacrum_url: &str,
        daemon_id: &str,
        enrollment_token: &str,
        bind_location: bool,
        config: &str,
    ) -> Result<Self, String> {
        let daemon = Self {
            binary: binary.to_path_buf(),
            home: PathBuf::from(format!(
                "/tmp/daemon-acc-standalone-home-{}",
                uuid::Uuid::new_v4().simple()
            )),
            log_path: None,
            child: None,
        };
        let cfg_dir = daemon.home.join(".config/vertebrae");
        std::fs::create_dir_all(&cfg_dir).expect("create standalone daemon home");
        std::fs::write(cfg_dir.join("config.toml"), config)
            .expect("write standalone daemon config");

        let installed_skill = daemon.data_dir().join("skills/acceptance-proof/SKILL.md");
        std::fs::create_dir_all(installed_skill.parent().expect("skill has parent"))
            .expect("create installed skill directory");
        std::fs::write(&installed_skill, "# Acceptance proof\n")
            .expect("write installed manifestless skill");

        let mut enroll = Command::new(&daemon.binary)
            .args([
                "enroll",
                "--endpoint",
                sacrum_url,
                "--daemon-id",
                daemon_id,
                "--token-stdin",
            ])
            .args(bind_location.then_some("--bind-location"))
            .env("HOME", &daemon.home)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .expect("spawn standalone enrollment");
        enroll
            .stdin
            .take()
            .expect("standalone enrollment stdin")
            .write_all(enrollment_token.as_bytes())
            .await
            .expect("write standalone enrollment token");
        let output = enroll
            .wait_with_output()
            .await
            .expect("wait for standalone enrollment");
        if output.status.success() {
            return Ok(daemon);
        }
        Err(format!(
            "stdout={} stderr={}",
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr)
        ))
    }

    pub fn home(&self) -> &Path {
        &self.home
    }

    /// The daemon's data directory inside its home (Linux layout).
    pub fn data_dir(&self) -> PathBuf {
        self.home.join(".local/share/vertebrae")
    }

    /// The installation ID in the daemon's chat store, once it has started.
    pub fn installation_id(&self) -> uuid::Uuid {
        LocalChatStore::open(self.data_dir().join(LOCAL_CHAT_DB_FILENAME))
            .and_then(|store| store.installation_id())
            .expect("read the installation ID")
    }

    pub fn log(&self) -> String {
        self.log_path
            .as_ref()
            .and_then(|path| std::fs::read_to_string(path).ok())
            .unwrap_or_default()
    }

    /// Start the daemon with a fresh log and wait until every `expected` log
    /// line appears. An empty list only waits for spawn.
    pub async fn launch(&mut self, configure: impl FnOnce(&mut Command), expected: &[String]) {
        assert!(self.child.is_none(), "daemon already running for scenario");
        let log_path = PathBuf::from(format!(
            "/tmp/daemon-acc-standalone-{}.log",
            uuid::Uuid::new_v4().simple()
        ));
        let stderr = std::fs::File::create(&log_path).expect("create standalone daemon log");
        let stdout = stderr.try_clone().expect("dup standalone daemon log");
        let mut command = Command::new(&self.binary);
        configure(&mut command);
        command
            .env("HOME", &self.home)
            .env("RUST_LOG", "info")
            .stdout(Stdio::from(stdout))
            .stderr(Stdio::from(stderr))
            .kill_on_drop(true);
        self.child = Some(command.spawn().expect("spawn standalone daemon"));
        self.log_path = Some(log_path);

        let deadline = Instant::now() + Duration::from_secs(30);
        loop {
            let log = self.log();
            if expected.iter().all(|entry| log.contains(entry)) {
                return;
            }
            if Instant::now() >= deadline {
                self.stop().await;
                panic!("daemon did not log {expected:?} within 30s. log:\n{log}");
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
    }

    /// Kill the process but keep its home and persisted enrollment.
    pub async fn stop(&mut self) {
        if let Some(mut child) = self.child.take() {
            let _ = child.kill().await;
            let _ = child.wait().await;
        }
    }

    pub fn is_running(&mut self) -> bool {
        self.child
            .as_mut()
            .is_some_and(|child| child.try_wait().expect("poll daemon").is_none())
    }

    /// Discover the local API of the process running now. A descriptor left
    /// behind by an earlier process of this home is never returned.
    pub async fn local_api_endpoint(&self) -> Result<LocalApiEndpoint, LocalApiError> {
        let pid = self
            .child
            .as_ref()
            .and_then(Child::id)
            .expect("daemon is running");
        LocalApiEndpoint::discover(&self.data_dir(), pid, Duration::from_secs(30)).await
    }
}

impl Drop for StandaloneDaemon {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.home);
    }
}
