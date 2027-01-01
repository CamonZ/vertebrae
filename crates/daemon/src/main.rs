//! vtb-daemon - Workflow execution daemon for Vertebrae.
//!
//! Connects to Sacrum via Phoenix WebSocket channels and monitors
//! registered projects for workflow execution events.
//!
//! Runs as a foreground process. Use OS service managers (systemd, launchd)
//! for background operation.

use clap::{Parser, Subcommand};
use std::{
    io::{IsTerminal, Read},
    path::{Path, PathBuf},
    process,
    sync::Arc,
    time::Duration,
};
use tracing_subscriber::EnvFilter;

use vertebrae_chat_runtime::store::LocalChatStore;
use vertebrae_daemon::helpers::{
    resolve_all_provider_binaries_with_diagnostics, resolve_shell_path,
};
use vertebrae_daemon::updates::Updates;
use vertebrae_daemon::{
    DaemonCapabilities, DaemonEnrollmentStorage, DaemonHost, LocalHost, ProjectEntry,
    WorkflowHostHooks, run_workflow_host,
};
use vertebrae_harness::HarnessFactoryConfig;
use vertebrae_installer::daemon_control::EnrollmentCheck;
use vertebrae_installer::{DaemonRelease, release_identity, release_version};
use vertebrae_project_registry::ProjectRegistry;

#[derive(Debug, Parser)]
#[command(
    name = "vtb-daemon",
    version = release_version!(),
    about = "Vertebrae local application and workflow execution daemon"
)]
struct DaemonCli {
    /// Keep this daemon's data, lock and IPC here instead of the default directory.
    #[arg(long)]
    data_dir: Option<PathBuf>,
    #[command(subcommand)]
    command: Option<DaemonCommand>,
}

#[derive(Debug, Subcommand)]
enum DaemonCommand {
    Enroll(EnrollArgs),
    /// Install the tools in this release package for the current user, and run this
    /// daemon as a service. Run it again to repair or replace the installation.
    Install,
    /// Finish the update that this installation's daemon recorded. The daemon runs
    /// this outside its own service, which the update restarts.
    #[command(hide = true, name = vertebrae_daemon::updates::APPLY_COMMAND)]
    ApplyUpdate,
    /// Print this machine's enrollment as JSON, without credentials.
    EnrollmentStatus,
    /// Enroll this machine with the configured account, reusing its daemon if it has one.
    Register(RegisterArgs),
    /// Print this build's release, chat protocol and storage schema as JSON.
    ReleaseInfo,
    /// Print as JSON whether a daemon ID is the configured account's daemon for this
    /// machine, and its display name.
    RegisteredName(RegisteredNameArgs),
}

#[derive(Debug, clap::Args)]
struct RegisterArgs {
    #[arg(long)]
    computer: String,
    #[arg(long)]
    replace_existing: bool,
}

#[derive(Debug, clap::Args)]
struct RegisteredNameArgs {
    #[arg(long)]
    daemon_id: String,
}

#[derive(Debug, clap::Args)]
struct EnrollArgs {
    #[arg(long)]
    endpoint: String,
    #[arg(long)]
    daemon_id: String,
    /// Read the bootstrap credential from a pipe or redirected file, never a terminal.
    #[arg(long, required = true)]
    token_stdin: bool,
    #[arg(long)]
    replace_existing: bool,
    /// Bind the daemon to this machine's location, so that it is recognised when it
    /// enrolls again. The backend never binds it to another location.
    #[arg(long)]
    bind_location: bool,
}

/// Initialize structured logging using tracing-subscriber.
///
/// Log level is controlled by the RUST_LOG env var (default: info).
fn init_logging() {
    let env_filter = EnvFilter::try_from_default_env().unwrap_or_else(|_| EnvFilter::new("info"));

    tracing_subscriber::fmt()
        .with_writer(std::io::stderr)
        .with_env_filter(env_filter)
        .with_target(true)
        .with_level(true)
        .init();
}

fn main() {
    vertebrae_harness::run_acp_mcp_bridge_if_requested();
    init_logging();

    let runtime = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
        .unwrap_or_else(|e| {
            eprintln!("error: {e}");
            process::exit(1);
        });

    if let Err(e) = runtime.block_on(run()) {
        eprintln!("error: {e}");
        process::exit(1);
    }
}

fn build_startup_capabilities(
    projects: &[ProjectEntry],
    typesafe_api_key: Option<String>,
    typesafe_api_key_secret: Option<String>,
    typesafe_url: Option<String>,
    provider_profiles: std::collections::BTreeMap<
        vertebrae_core::ProviderId,
        vertebrae_core::ProviderProfile,
    >,
) -> Arc<DaemonCapabilities> {
    let shell_path = resolve_shell_path();
    tracing::info!(shell_path = %shell_path, "Resolved user shell PATH");

    // Best-effort: resolve binaries for every known provider so each step
    // can pick the right one. A missing binary only fails the steps that
    // request that provider; the daemon stays up for the others.
    let (provider_binaries, provider_diagnostics) =
        resolve_all_provider_binaries_with_diagnostics(&shell_path);
    let typesafe_factory_config =
        HarnessFactoryConfig::from_environment_with_typesafe_configured_settings(
            typesafe_api_key,
            typesafe_url,
        );
    tracing::info!(
        anthropic_binary = ?provider_binaries.anthropic,
        openai_binary = ?provider_binaries.openai,
        "Resolved provider CLI binaries"
    );

    let compatibility_working_dir = projects
        .first()
        .map(|project| PathBuf::from(&project.path))
        .or_else(|| std::env::current_dir().ok())
        .unwrap_or_else(|| PathBuf::from("."));
    let capabilities = Arc::new(
        DaemonCapabilities::new(
            shell_path,
            provider_binaries,
            provider_diagnostics,
            &compatibility_working_dir,
        )
        .with_typesafe_settings(
            typesafe_factory_config
                .typesafe
                .credential
                .inline()
                .cloned(),
            typesafe_factory_config.typesafe.base_url,
            typesafe_factory_config.typesafe.url,
        )
        .with_provider_profiles(provider_profiles)
        .with_typesafe_api_key_secret(typesafe_api_key_secret)
        .with_provider_config_path(vertebrae_sacrum_client::config_path()),
    );
    capabilities.log_startup_diagnostics();
    capabilities
}

async fn handle_cli_command(
    command: DaemonCommand,
    data_dir: &Path,
) -> Result<(), Box<dyn std::error::Error>> {
    match command {
        DaemonCommand::Enroll(args) => enroll(args, data_dir).await,
        DaemonCommand::Install => install(data_dir),
        DaemonCommand::ApplyUpdate => {
            Ok(vertebrae_installer::bundle_update::apply_pending_update()?)
        }
        DaemonCommand::ReleaseInfo => {
            println!(
                "{}",
                serde_json::to_string(&DaemonRelease::current(release_identity!()))?
            );
            Ok(())
        }
        DaemonCommand::EnrollmentStatus => {
            println!(
                "{}",
                serde_json::to_string(&vertebrae_daemon::enrollment_status()?)?
            );
            Ok(())
        }
        DaemonCommand::Register(args) => {
            let registered = vertebrae_daemon::registration::register_local_daemon(
                data_dir,
                &args.computer,
                args.replace_existing,
            )
            .await?;
            println!("{}", serde_json::to_string(&registered)?);
            Ok(())
        }
        DaemonCommand::RegisteredName(args) => {
            let check = check_registered_daemon(&args.daemon_id, data_dir).await;
            println!("{}", serde_json::to_string(&check)?);
            Ok(())
        }
    }
}

fn install(data_dir: &Path) -> Result<(), Box<dyn std::error::Error>> {
    let installed_data_dir = vertebrae_installer::data_dir()?;
    if data_dir != installed_data_dir {
        return Err(format!(
            "nothing was installed: the service keeps its data in {}, not {}",
            installed_data_dir.display(),
            data_dir.display()
        )
        .into());
    }

    let executable = std::env::current_exe()?.canonicalize()?;
    let package = executable
        .parent()
        .ok_or("the release package was not found")?;
    let release = DaemonRelease::current(release_identity!());
    let installed = vertebrae_installer::install_bundle(package, &release)?;

    println!(
        "Installed Vertebrae {} ({}) in {}.",
        release.version,
        release.build,
        installed.bin_dir.display()
    );
    println!(
        "The daemon runs as a service. Its logs are in {}.",
        installed.log_dir.display()
    );
    if let Some(reason) = installed.stops_at_logout {
        eprintln!(
            "warning: the daemon stops when you log out, until an administrator runs \
             'loginctl enable-linger <user>' ({reason})"
        );
    }
    if !vertebrae_installer::is_on_path(vertebrae_installer::CLI_BIN) {
        eprintln!(
            "warning: add {} to your PATH to use vtb",
            installed.bin_dir.display()
        );
    }
    Ok(())
}

async fn check_registered_daemon(daemon_id: &str, data_dir: &Path) -> EnrollmentCheck {
    let Ok(config) = vertebrae_sacrum_client::SacrumConfig::load_account() else {
        return EnrollmentCheck::Unverified;
    };
    let location = match LocalChatStore::find_installation_id(data_dir) {
        Ok(location) => location,
        Err(error) => {
            tracing::warn!(%error, "Could not read this machine's location");
            return EnrollmentCheck::Unverified;
        }
    };

    vertebrae_daemon::registration::check_enrollment(config, daemon_id, location).await
}

async fn run() -> Result<(), Box<dyn std::error::Error>> {
    let cli = DaemonCli::parse();
    let data_dir = cli
        .data_dir
        .map_or_else(vertebrae_daemon::resolve_daemon_data_dir, Ok)?;
    if let Some(command) = cli.command {
        return handle_cli_command(command, &data_dir).await;
    }

    // Acquire the daemon-lifetime lock and boot LocalHost unconditionally,
    // even when unenrolled, offline, or retired.
    let daemon_host = Arc::new(DaemonHost::start_in(&data_dir)?);
    tracing::info!(
        lock_path = %daemon_host.lock_path().display(),
        "vtb-daemon LocalHost booted"
    );

    let projects = ProjectRegistry::in_data_dir(&data_dir);
    let capabilities = load_workflow_capabilities(&projects);

    #[cfg(unix)]
    let uds_server = bind_local_uds(&data_dir, daemon_host.local_host())?;

    let updates = Arc::new(Updates::new(
        Arc::clone(daemon_host.local_host()),
        DaemonRelease::current(release_identity!()),
    ));
    let (local_server, mut realtime_bridge) =
        bind_local_server(&data_dir, &daemon_host, &updates).await?;

    daemon_host.local_host().mark_ready(release_identity!());
    let update_service = updates.start(data_dir.clone());

    let (shutdown_tx, shutdown_rx) = tokio::sync::watch::channel(false);
    let workflow_host_handle = {
        let host = Arc::clone(&daemon_host);
        let hooks = WorkflowHostHooks::production(capabilities, projects);
        tokio::spawn(async move {
            if let Err(error) = run_workflow_host(host, hooks, shutdown_rx).await {
                tracing::error!(%error, "WorkflowHost stopped with error; LocalHost remains active");
            }
        })
    };

    wait_for_shutdown_signal().await;
    tracing::info!("Shutdown signal received; stopping WorkflowHost and LocalHost");
    let _ = shutdown_tx.send(true);

    // An update holds back chats and steps, which would keep them from ending.
    update_service.shutdown().await;
    local_server.shutdown().await;
    if let Some((mut rt_client, rt_task)) = realtime_bridge.take() {
        rt_client.shutdown().await;
        rt_task.abort();
    }

    #[cfg(unix)]
    uds_server.shutdown().await;

    let _ = tokio::time::timeout(Duration::from_secs(15), workflow_host_handle).await;
    shut_down(daemon_host).await;
    tracing::info!("vtb-daemon stopped");
    Ok(())
}

async fn shut_down(daemon_host: Arc<DaemonHost>) {
    match Arc::try_unwrap(daemon_host) {
        Ok(host) => host.shutdown().await,
        Err(shared) => {
            shared.local_host().shutdown().await;
        }
    }
}

#[cfg(unix)]
fn registered_project_authorizer(
    projects: ProjectRegistry,
) -> vertebrae_chat_runtime::PathAuthorizer {
    vertebrae_chat_runtime::PathAuthorizer::with_root_provider(Arc::new(move || {
        projects
            .projects()
            .unwrap_or_default()
            .into_values()
            .map(|project| PathBuf::from(project.path))
            .collect()
    }))
}

type RealtimeBridge = (
    vertebrae_sacrum_realtime::AccountRealtimeClient,
    tokio::task::JoinHandle<()>,
);

fn start_realtime_bridge(
    state: Arc<vertebrae_daemon::local_server::LocalServerState>,
) -> Option<RealtimeBridge> {
    if matches!(
        vertebrae_daemon::enrollment_status(),
        Ok(vertebrae_daemon::EnrollmentStatus::Retired { .. }) | Err(_)
    ) {
        return None;
    }
    let config = vertebrae_sacrum_client::load_config_file().ok()?;
    let url = std::env::var("VTB_URL")
        .ok()
        .map(|v| v.trim().to_string())
        .filter(|v| !v.is_empty())
        .unwrap_or_else(|| config.sacrum.url.trim().to_string());
    let token = config
        .sacrum
        .token
        .as_deref()
        .map(str::trim)
        .filter(|t| !t.is_empty())
        .map(ToOwned::to_owned)?;
    if url.is_empty() {
        return None;
    }
    let mut client = vertebrae_sacrum_realtime::AccountRealtimeClient::new(url, token);
    let mut rx = client.subscribe();
    let observations = vertebrae_chat_runtime::account_catalog::ReviewThreadObservations::default();
    client.connect();
    let task = tokio::spawn(async move {
        loop {
            match rx.recv().await {
                Ok(update) => {
                    state.process_realtime(update, &observations).await;
                }
                Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => {
                    state.recover_catalog().await
                }
                Err(tokio::sync::broadcast::error::RecvError::Closed) => break,
            }
        }
    });
    Some((client, task))
}

async fn bind_local_server(
    data_dir: &std::path::Path,
    daemon_host: &DaemonHost,
    updates: &Arc<Updates>,
) -> Result<
    (
        vertebrae_daemon::local_server::LocalServer,
        Option<RealtimeBridge>,
    ),
    Box<dyn std::error::Error>,
> {
    let mut config =
        vertebrae_daemon::local_server::LocalServerConfig::new().with_data_dir(data_dir);
    if let Ok(extra) = std::env::var("VTB_LOCAL_SERVER_ALLOWED_ORIGINS") {
        for origin in extra.split(',').map(str::trim).filter(|o| !o.is_empty()) {
            config = config.with_allowed_origin(origin);
        }
    }
    #[cfg(unix)]
    let authorizer = registered_project_authorizer(ProjectRegistry::in_data_dir(data_dir));
    #[cfg(not(unix))]
    let authorizer = vertebrae_chat_runtime::PathAuthorizer::default();
    let state = vertebrae_daemon::local_server::LocalServerState::new(
        config,
        Arc::clone(daemon_host.local_host()),
        daemon_host.subscribe_workflow_state(),
        authorizer,
    );
    let state = Arc::new(state.with_updates(Arc::clone(updates)));
    let _ = state.reload_sacrum_client(None).await;
    let realtime_bridge = start_realtime_bridge(state.clone());
    let server = vertebrae_daemon::local_server::LocalServer::bind(state).await?;
    tracing::info!(
        http_url = %server.http_url(),
        ws_url = %server.ws_url(),
        "vtb-daemon local-server listening"
    );
    Ok((server, realtime_bridge))
}

#[cfg(unix)]
fn bind_local_uds(
    data_dir: &std::path::Path,
    local_host: &LocalHost,
) -> Result<vertebrae_chat_runtime::UdsChatRuntimeServer, Box<dyn std::error::Error>> {
    let authorizer = registered_project_authorizer(ProjectRegistry::in_data_dir(data_dir));
    let server = local_host.bind_uds(data_dir, authorizer)?;
    tracing::info!(
        socket_path = %server.socket_path().display(),
        "vtb-daemon LocalHost UDS server listening"
    );
    Ok(server)
}

fn load_workflow_capabilities(projects: &ProjectRegistry) -> Arc<DaemonCapabilities> {
    let config = vertebrae_sacrum_client::load_config_file().unwrap_or_default();
    let projects = vertebrae_daemon::load_projects(projects).unwrap_or_else(|error| {
        tracing::warn!(%error, "Projects not read");
        Vec::new()
    });

    build_startup_capabilities(
        &projects,
        config.typesafe.api_key,
        config.typesafe.api_key_secret,
        config.typesafe.url,
        config.providers,
    )
}

async fn enroll(args: EnrollArgs, data_dir: &Path) -> Result<(), Box<dyn std::error::Error>> {
    vertebrae_daemon::enrollment::validate_daemon_id(&args.daemon_id)?;
    if std::io::stdin().is_terminal() {
        return Err(
            "bootstrap credentials must be piped or redirected through --token-stdin".into(),
        );
    }
    let mut token = String::new();
    std::io::stdin().take(515).read_to_string(&mut token)?;
    if token.len() > 514 {
        return Err("bootstrap credential exceeds the input limit".into());
    }
    let token = token.trim();
    if token.len() > 512 {
        return Err("bootstrap credential exceeds the input limit".into());
    }
    if token.is_empty() {
        return Err(vertebrae_daemon::EnrollmentError::EmptyToken.into());
    }

    let storage = DaemonEnrollmentStorage::begin(args.replace_existing)?;
    let location = args
        .bind_location
        .then(|| LocalChatStore::ensure_installation_id(data_dir))
        .transpose()?;
    vertebrae_daemon::registration::complete_enrollment(
        storage,
        &args.endpoint,
        &args.daemon_id,
        token,
        location,
    )
    .await?;

    let place = location.map_or_else(String::new, |location| format!(" at location {location}"));
    println!(
        "Enrolled daemon {}{place}. Reconnect credentials were stored in the protected daemon configuration.",
        args.daemon_id
    );
    Ok(())
}

/// Wait for either SIGTERM or SIGINT (Ctrl+C).
///
/// On Unix, listens for both signals. On other platforms, only Ctrl+C.
async fn wait_for_shutdown_signal() {
    #[cfg(unix)]
    {
        use tokio::signal::unix::{SignalKind, signal};
        let sigterm = signal(SignalKind::terminate());
        let sigint = signal(SignalKind::interrupt());

        match (sigterm, sigint) {
            (Ok(mut sigterm), Ok(mut sigint)) => {
                tokio::select! {
                    _ = sigterm.recv() => tracing::info!("Received SIGTERM"),
                    _ = sigint.recv() => tracing::info!("Received SIGINT"),
                }
            }
            (term_res, int_res) => {
                tracing::error!(
                    sigterm_err = ?term_res.err(),
                    sigint_err = ?int_res.err(),
                    "Failed to install Unix signal handlers; falling back to Ctrl+C"
                );
                if let Err(error) = tokio::signal::ctrl_c().await {
                    tracing::error!(%error, "Failed to listen for Ctrl+C");
                } else {
                    tracing::info!("Received Ctrl+C");
                }
            }
        }
    }

    #[cfg(not(unix))]
    {
        if let Err(error) = tokio::signal::ctrl_c().await {
            tracing::error!(%error, "Failed to install Ctrl+C handler");
        } else {
            tracing::info!("Received Ctrl+C");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn enrollment_requires_explicit_stdin_input() {
        let args = [
            "vtb-daemon",
            "enroll",
            "--endpoint",
            "http://localhost:4000",
            "--daemon-id",
            "33333333-3333-3333-3333-333333333333",
        ];
        assert!(DaemonCli::try_parse_from(args).is_err());
        assert!(DaemonCli::try_parse_from(args.into_iter().chain(["--token-stdin"])).is_ok());
    }

    #[test]
    fn version_flag_reports_daemon_version() {
        let err = DaemonCli::try_parse_from(["vtb-daemon", "--version"]).unwrap_err();
        assert_eq!(err.kind(), clap::error::ErrorKind::DisplayVersion);
        let rendered = err.to_string();
        assert!(rendered.contains("vtb-daemon"));
        assert!(rendered.contains(release_version!()));
    }
}
