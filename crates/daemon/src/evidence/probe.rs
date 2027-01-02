//! The checks themselves. What they print is read here and goes no further.

use std::path::{Path, PathBuf};
use std::process::{ExitStatus, Stdio};
use std::time::Duration;

use serde::Deserialize;
use tokio::io::{AsyncBufReadExt, AsyncReadExt, BufReader};
use tokio::net::{TcpStream, ToSocketAddrs};
use tokio::process::Command;
use vertebrae_harness::runtime::signal_process_group;
use vertebrae_sacrum_client::CapabilityCheck;

use super::Finding;
use crate::capabilities::DaemonCapabilities;
use crate::host_platform::HostPlatform;

const TIME_LIMIT: Duration = Duration::from_secs(5);
/// Kept of what a command prints; the rest is read and dropped.
const OUTPUT_LIMIT: u64 = 4 * 1024;
const NATS_GREETING_LIMIT: u64 = 64 * 1024;

/// What the components of a version are, as far as Sacrum compares them.
const VERSION_COMPONENTS: usize = 4;
const VERSION_DIGITS: usize = 9;

const NATS_ADDRESS: (&str, u16) = ("localhost", 4222);

/// The release alone is only the major version.
const OTP_VERSION: &str = r#"Release = erlang:system_info(otp_release),
File = filename:join([code:root_dir(), "releases", Release, "OTP_VERSION"]),
io:put_chars(case file:read_file(File) of {ok, Version} -> Version; _ -> Release end),
halt()."#;

/// The extension only works in a server that loaded it at startup. Not every
/// user may see whether it did.
const TIMESCALEDB_QUERY: &str = "\
SELECT extension.default_version, CASE \
WHEN loaded.setting IS NULL THEN 'hidden' \
WHEN loaded.setting LIKE '%timescaledb%' THEN 'loaded' \
ELSE 'not loaded' END \
FROM pg_available_extensions extension \
LEFT JOIN pg_settings loaded ON loaded.name = 'shared_preload_libraries' \
WHERE extension.name = 'timescaledb'";

#[derive(Debug, PartialEq, Eq, Hash)]
pub(super) struct Tool {
    pub name: &'static str,
    program: &'static str,
    args: &'static [&'static str],
    /// Whether a checkout can select another version than the machine.
    pub can_be_overridden: bool,
}

const fn tool(
    name: &'static str,
    program: &'static str,
    args: &'static [&'static str],
    can_be_overridden: bool,
) -> Tool {
    Tool {
        name,
        program,
        args,
        can_be_overridden,
    }
}

pub(super) static TOOLS: [Tool; 16] = [
    tool("rust", "rustc", &["--version"], true),
    tool("cargo", "cargo", &["--version"], true),
    tool("forge", "forge", &["--version"], true),
    tool(
        "elixir",
        "elixir",
        &["-e", "IO.puts(System.version())"],
        true,
    ),
    tool("otp", "erl", &["-noinput", "-eval", OTP_VERSION], true),
    tool("node", "node", &["--version"], true),
    tool("bun", "bun", &["--version"], true),
    tool("python3", "python3", &["--version"], true),
    tool("git", "git", &["--version"], false),
    tool("gh", "gh", &["--version"], false),
    tool("xcode", "xcodebuild", &["-version"], false),
    tool("docker", "docker", &["--version"], false),
    tool("podman", "podman", &["--version"], false),
    tool("psql", "psql", &["--version"], false),
    tool("nats", "nats", &["--version"], false),
    tool("nats-server", "nats-server", &["--version"], false),
];

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(super) enum Service {
    Docker,
    Podman,
    Postgresql,
    Timescaledb,
    Nats,
}

impl Service {
    pub(super) const ALL: [Self; 5] = [
        Self::Docker,
        Self::Podman,
        Self::Postgresql,
        Self::Timescaledb,
        Self::Nats,
    ];

    pub(super) fn name(self) -> &'static str {
        match self {
            Self::Docker => "docker",
            Self::Podman => "podman",
            Self::Postgresql => "postgresql",
            Self::Timescaledb => "timescaledb",
            Self::Nats => "nats",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub(super) enum Probe {
    Tool(&'static Tool),
    Service(Service),
    Custom(CapabilityCheck),
}

impl Probe {
    /// Runs in `checkout`, or where no project can change the result.
    pub(super) async fn run(&self, host: &Host, checkout: Option<&Path>) -> Finding {
        let limit = match self {
            Self::Tool(_) | Self::Service(_) => TIME_LIMIT,
            Self::Custom(check) => Duration::from_secs(check.timeout_seconds),
        };
        let directory = checkout.unwrap_or(&host.home);

        let finding = async {
            // Starting a program in a directory that hangs would block a thread.
            tokio::fs::metadata(directory).await.ok()?;

            match self {
                Self::Tool(tool) => host.tool(tool, directory).await,
                Self::Service(service) => host.service(*service).await,
                Self::Custom(check) => host.custom(check, directory).await,
            }
        };
        tokio::time::timeout(limit, finding)
            .await
            .ok()
            .flatten()
            .unwrap_or(Finding::Unknown)
    }
}

/// Where checks run, with the programs that workflow steps get too.
#[derive(Debug, Clone)]
pub(crate) struct Host {
    platform: HostPlatform,
    search_path: String,
    home: PathBuf,
}

/// The output of a program that exited.
struct Finished {
    status: ExitStatus,
    stdout: String,
}

impl Host {
    pub(crate) fn new(capabilities: &DaemonCapabilities) -> Self {
        Self {
            platform: capabilities.platform.clone(),
            search_path: capabilities.shell_path.clone(),
            home: std::env::home_dir().unwrap_or_else(|| PathBuf::from("/")),
        }
    }

    #[cfg(test)]
    pub(super) fn for_tests(platform: HostPlatform, search_path: &str, home: &Path) -> Self {
        Self {
            platform,
            search_path: search_path.to_owned(),
            home: home.to_path_buf(),
        }
    }

    fn find(&self, program: &str) -> Option<PathBuf> {
        match program {
            "xcodebuild" => self.platform.developer_tool(program),
            _ => self.platform.executable(program, &self.search_path),
        }
    }

    // These answer `None` when nothing can be decided.

    async fn tool(&self, tool: &Tool, directory: &Path) -> Option<Finding> {
        let Some(program) = self.find(tool.program) else {
            return Some(Finding::Missing);
        };
        let finished = self.execute(&program, tool.args, directory).await?;

        Some(finished.verdict(printed_version))
    }

    async fn custom(&self, check: &CapabilityCheck, directory: &Path) -> Option<Finding> {
        let (program, args) = check.command.split_first()?;
        let program = if program.contains('/') {
            PathBuf::from(program)
        } else {
            self.find(program)?
        };
        let finished = self.execute(&program, args, directory).await?;

        // Anything else it prints may be private, also a number.
        Some(finished.verdict(|stdout| version(stdout.trim())))
    }

    async fn service(&self, service: Service) -> Option<Finding> {
        match service {
            Service::Docker => {
                let args = ["version", "--format", "{{.Server.Version}}"];
                self.container_runtime("docker", &args).await
            }
            // Connects to the virtual machine, or sets up containers directly.
            Service::Podman => {
                let args = ["info", "--format", "{{.Version.Version}}"];
                self.container_runtime("podman", &args).await
            }
            Service::Postgresql | Service::Timescaledb => self.postgres(service).await,
            Service::Nats => nats(NATS_ADDRESS).await,
        }
    }

    async fn container_runtime(&self, client: &str, args: &[&str]) -> Option<Finding> {
        let Some(program) = self.find(client) else {
            return Some(Finding::Missing);
        };
        let finished = self.execute(&program, args, &self.home).await?;

        Some(finished.verdict(printed_version))
    }

    async fn postgres(&self, service: Service) -> Option<Finding> {
        let accepts = self.postgres_accepts().await?;
        if accepts != Finding::Ready(None) {
            return Some(accepts);
        }

        if service == Service::Timescaledb {
            let extension = self.query_postgres(TIMESCALEDB_QUERY).await?;
            return timescaledb_finding(extension.trim());
        }
        let shown = self.query_postgres("SHOW server_version").await;
        Some(Finding::Ready(shown.as_deref().and_then(printed_version)))
    }

    /// Asks the server that `libpq` finds, without logging in.
    async fn postgres_accepts(&self) -> Option<Finding> {
        let Some(program) = self.find("pg_isready") else {
            return Some(Finding::Missing);
        };
        let finished = self.execute(&program, &["--quiet"], &self.home).await?;

        match finished.status.code()? {
            0 => Some(Finding::Ready(None)),
            // It refuses connections, or does not answer.
            1 | 2 => Some(Finding::Unavailable),
            _ => None,
        }
    }

    /// `None` unless this user can log in without being asked anything.
    async fn query_postgres(&self, query: &str) -> Option<String> {
        let args = [
            "--no-psqlrc",
            "--no-password",
            "--no-align",
            "--tuples-only",
            "--dbname=postgres",
            "--command",
            query,
        ];
        let program = self.find("psql")?;
        let finished = self.execute(&program, &args, &self.home).await?;

        finished.status.success().then_some(finished.stdout)
    }

    /// Runs until the program exits. Dropping this kills it, and whatever it
    /// started is killed in any case.
    async fn execute(
        &self,
        program: &Path,
        args: &[impl AsRef<str>],
        directory: &Path,
    ) -> Option<Finished> {
        let mut child = Command::new(program)
            .args(args.iter().map(AsRef::as_ref))
            .current_dir(directory)
            .env("PATH", &self.search_path)
            // A check installs and writes nothing.
            .env("RUSTUP_AUTO_INSTALL", "0")
            .env("ERL_CRASH_DUMP_BYTES", "0")
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .kill_on_drop(true)
            .process_group(0)
            .spawn()
            .ok()?;
        let group = ProcessGroup(child.id());
        let mut stdout = child.stdout.take()?;

        let exit = async {
            let status = child.wait().await;
            drop(group);
            status
        };
        let read = async {
            let mut kept = Vec::new();
            (&mut stdout)
                .take(OUTPUT_LIMIT)
                .read_to_end(&mut kept)
                .await?;
            tokio::io::copy(&mut stdout, &mut tokio::io::sink()).await?;
            Ok(kept)
        };
        let (status, kept) = tokio::try_join!(exit, read).ok()?;

        Some(Finished {
            status,
            stdout: String::from_utf8_lossy(&kept).into_owned(),
        })
    }
}

impl Finished {
    fn verdict(&self, version: impl Fn(&str) -> Option<String>) -> Finding {
        match self.status.code() {
            Some(0) => Finding::Ready(version(&self.stdout)),
            Some(_) => Finding::Unavailable,
            None => Finding::Unknown,
        }
    }
}

struct ProcessGroup(Option<u32>);

impl Drop for ProcessGroup {
    fn drop(&mut self) {
        signal_process_group(self.0, true);
    }
}

fn timescaledb_finding(extension: &str) -> Option<Finding> {
    match extension.split_once('|') {
        Some((available, "loaded")) => Some(Finding::Ready(version(available))),
        Some((_, "hidden")) => None,
        Some(_) | None => Some(Finding::Unavailable),
    }
}

/// A server introduces itself before it asks for credentials.
async fn nats(address: impl ToSocketAddrs) -> Option<Finding> {
    #[derive(Deserialize)]
    struct Info {
        version: String,
    }

    let Ok(stream) = TcpStream::connect(address).await else {
        return Some(Finding::Unavailable);
    };
    let mut greeting = String::new();
    let mut reader = BufReader::new(stream.take(NATS_GREETING_LIMIT));
    reader.read_line(&mut greeting).await.ok()?;

    let info = greeting
        .strip_prefix("INFO ")
        .and_then(|info| serde_json::from_str::<Info>(info).ok());
    Some(info.map_or(Finding::Unavailable, |info| {
        Finding::Ready(version(&info.version))
    }))
}

/// The version in a line such as `rustc 1.85.0 (4d91de4e4 2025-02-17)`.
fn printed_version(output: &str) -> Option<String> {
    output
        .split_whitespace()
        .map(|word| word.trim_end_matches(','))
        .find(|word| {
            let word = word.strip_prefix('v').unwrap_or(word);
            word.starts_with(|first: char| first.is_ascii_digit())
        })
        .and_then(version)
}

/// `text` as Sacrum compares versions. `None` for a pre-release, which is older
/// than its number says.
fn version(text: &str) -> Option<String> {
    let text = text.strip_prefix('v').unwrap_or(text);
    let (release, _build) = text.split_once('+').unwrap_or((text, ""));
    let components: Vec<&str> = release.split('.').collect();

    let is_number = |component: &&str| {
        (1..=VERSION_DIGITS).contains(&component.len())
            && component.bytes().all(|byte| byte.is_ascii_digit())
    };
    components.iter().all(is_number).then(|| {
        let compared = components.len().min(VERSION_COMPONENTS);
        components[..compared].join(".")
    })
}

#[cfg(all(test, unix))]
mod tests;
