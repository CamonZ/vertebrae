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
    path::PathBuf,
    process,
    sync::Arc,
    time::Duration,
};
use tracing_subscriber::EnvFilter;

use vertebrae_daemon::helpers::{
    resolve_all_provider_binaries_with_diagnostics, resolve_shell_path,
};
use vertebrae_daemon::{
    DaemonCapabilities, DaemonEnrollmentClient, DaemonEnrollmentStorage, DaemonHost,
    DaemonIdentity, LocalHost, ProjectEntry, WorkflowHostHooks, run_workflow_host,
};
use vertebrae_harness::HarnessFactoryConfig;

#[derive(Debug, Parser)]
#[command(
    name = "vtb-daemon",
    version,
    about = "Vertebrae local application and workflow execution daemon"
)]
struct DaemonCli {
    #[command(subcommand)]
    command: Option<DaemonCommand>,
}

#[derive(Debug, Subcommand)]
enum DaemonCommand {
    Enroll(EnrollArgs),
    /// Print this machine's enrollment as JSON, without credentials.
    EnrollmentStatus,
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
}

/// Initialize structured logging using tracing-subscriber.
///
/// Log level is controlled by the RUST_LOG env var (default: info).
fn init_logging() {
    let env_filter = EnvFilter::try_from_default_env().unwrap_or_else(|_| EnvFilter::new("info"));

    tracing_subscriber::fmt()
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

async fn run() -> Result<(), Box<dyn std::error::Error>> {
    let cli = DaemonCli::parse();
    match cli.command {
        Some(DaemonCommand::Enroll(args)) => return enroll(args).await,
        Some(DaemonCommand::EnrollmentStatus) => {
            println!(
                "{}",
                serde_json::to_string(&vertebrae_daemon::enrollment_status()?)?
            );
            return Ok(());
        }
        None => {}
    }

    // Acquire the daemon-lifetime lock and boot LocalHost unconditionally,
    // even when unenrolled, offline, or retired.
    let data_dir = vertebrae_daemon::resolve_daemon_data_dir()?;
    let daemon_host = Arc::new(DaemonHost::boot_in(
        &data_dir,
        Arc::new(LocalHost::in_data_dir(&data_dir)),
    )?);
    tracing::info!(
        lock_path = %daemon_host.lock_path().display(),
        "vtb-daemon LocalHost booted"
    );

    let (projects, capabilities) = load_workflow_projects_and_capabilities();

    #[cfg(unix)]
    let uds_server = bind_local_uds(&data_dir, daemon_host.local_host())?;

    let (shutdown_tx, shutdown_rx) = tokio::sync::watch::channel(false);
    let workflow_host_handle = {
        let host = Arc::clone(&daemon_host);
        let hooks = WorkflowHostHooks::production(projects, capabilities);
        tokio::spawn(async move {
            if let Err(error) = run_workflow_host(host, hooks, shutdown_rx).await {
                tracing::error!(%error, "WorkflowHost stopped with error; LocalHost remains active");
            }
        })
    };

    wait_for_shutdown_signal().await;
    tracing::info!("Shutdown signal received; stopping WorkflowHost and LocalHost");
    let _ = shutdown_tx.send(true);

    #[cfg(unix)]
    uds_server.shutdown().await;

    let _ = tokio::time::timeout(Duration::from_secs(15), workflow_host_handle).await;
    match Arc::try_unwrap(daemon_host) {
        Ok(host) => host.shutdown().await,
        Err(shared) => {
            shared.local_host().shutdown().await;
        }
    }
    tracing::info!("vtb-daemon stopped");
    Ok(())
}

#[cfg(unix)]
fn bind_local_uds(
    data_dir: &std::path::Path,
    local_host: &LocalHost,
) -> Result<vertebrae_chat_runtime::UdsChatRuntimeServer, Box<dyn std::error::Error>> {
    let authorizer = vertebrae_chat_runtime::PathAuthorizer::with_root_provider(Arc::new(|| {
        vertebrae_sacrum_client::load_config_file()
            .unwrap_or_default()
            .projects
            .values()
            .map(|section| PathBuf::from(&section.path))
            .collect()
    }));
    let server = local_host.bind_uds(data_dir, authorizer)?;
    tracing::info!(
        socket_path = %server.socket_path().display(),
        "vtb-daemon LocalHost UDS server listening"
    );
    Ok(server)
}

fn load_workflow_projects_and_capabilities() -> (Vec<ProjectEntry>, Arc<DaemonCapabilities>) {
    let config = vertebrae_sacrum_client::load_config_file().unwrap_or_default();
    let projects: Vec<ProjectEntry> = config
        .projects
        .iter()
        .map(|(slug, section)| ProjectEntry {
            slug: slug.clone(),
            project_id: section.id.clone(),
            path: section.path.clone(),
        })
        .collect();
    let capabilities = build_startup_capabilities(
        &projects,
        config.typesafe.api_key,
        config.typesafe.api_key_secret,
        config.typesafe.url,
        config.providers,
    );
    (projects, capabilities)
}

async fn enroll(args: EnrollArgs) -> Result<(), Box<dyn std::error::Error>> {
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

    let storage = DaemonEnrollmentStorage::begin(&args.daemon_id, args.replace_existing)?;
    let result = DaemonEnrollmentClient::new()?
        .exchange(&args.endpoint, &args.daemon_id, token)
        .await?;
    let identity = DaemonIdentity {
        endpoint: args.endpoint,
        daemon_id: result.daemon_id,
        access_token: result.access_token,
        refresh_token: result.refresh_token,
        refresh_token_expires_at: result.refresh_token_expires_at,
        access_token_expires_at: result.access_token_expires_at,
    };
    storage.save(&identity)?;
    println!(
        "Enrolled daemon {}. Reconnect credentials were stored in the protected daemon configuration.",
        identity.daemon_id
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
        assert!(rendered.contains(env!("CARGO_PKG_VERSION")));
    }
}
