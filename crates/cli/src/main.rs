use clap::Parser;
use serde::Serialize;
use std::process;
use tracing_subscriber::EnvFilter;

use vertebrae_cli::CliArgs;
use vertebrae_cli::commands::{Command, CommandResult, UpgradeCommand};
use vertebrae_core::ServiceError;
use vertebrae_project_registry::ProjectRegistry;
use vertebrae_sacrum_client::{Projects, SacrumClientError, SacrumClientResult, SacrumConfig};

/// Initialize logging based on DEBUGGING environment variable
///
/// Examples:
/// - `DEBUGGING=trace` - show all trace logs
/// - `DEBUGGING=debug` - show debug and above
/// - `DEBUGGING=info` - show info and above
/// - `DEBUGGING=warn` - show warn and above
/// - `DEBUGGING=error` - show error only
fn init_logging() {
    let env_filter = EnvFilter::try_from_default_env().unwrap_or_else(|_| EnvFilter::new("warn"));

    tracing_subscriber::fmt()
        .with_env_filter(env_filter)
        .with_target(true)
        .with_level(true)
        .init();
}

#[tokio::main]
async fn main() {
    init_logging();

    if let Err(e) = run_app().await {
        eprintln!("error: {}", e);
        if let Some(hint) = e.hint() {
            eprintln!("{}", hint);
        }
        process::exit(1);
    }
}

/// Main application logic - separated for testability
async fn run_app() -> Result<(), ServiceError> {
    let args = CliArgs::parse();
    run_with_args(args).await
}

/// Run the application with the given arguments
async fn run_with_args(args: CliArgs) -> Result<(), ServiceError> {
    if let Some(Command::Init(ref cmd)) = args.command {
        let result = cmd
            .execute()
            .await
            .map_err(|e| ServiceError::config_error(e.to_string()))?;
        if args.json {
            print_json(&result)?;
        } else {
            println!("{}", result);
        }
        return Ok(());
    }

    // Flow validation is offline: it needs no project or Sacrum connection,
    // and reports an invalid spec (in text or JSON) with a non-zero exit.
    if let Some(Command::Flow(ref cmd)) = args.command {
        let report = cmd.execute()?;
        if args.json {
            print_json(&report)?;
        } else if report.valid {
            println!("{report}");
        } else {
            eprintln!("{report}");
        }
        if !report.valid {
            process::exit(1);
        }
        return Ok(());
    }

    if let Some(Command::Checkout(ref cmd)) = args.command {
        let report = cmd.execute()?;
        if args.json {
            print_json(&report)?;
        } else {
            println!("{report}");
        }
        return Ok(());
    }

    if let Some(Command::Upgrade(ref cmd)) = args.command {
        return upgrade(cmd, args.json).await;
    }

    let config = SacrumConfig::load(registered_projects).map_err(|e| {
        ServiceError::config_error(format!("Failed to load Sacrum configuration: {}", e))
    })?;

    // Initialize Sacrum HTTP client
    let client = vertebrae_sacrum_client::GraphqlClient::new(config);

    // Run the command or show welcome message
    match args.command {
        Some(mut cmd) => {
            cmd.resolve_ids(&client).await?;
            let result = if args.json {
                cmd.execute_json(&client).await?
            } else {
                cmd.execute(&client).await?
            };
            print_command_result(result);
        }
        None => {
            println!("Welcome to Vertebrae!");
            println!("Use 'vtb --help' for usage information.");
        }
    }

    Ok(())
}

/// Updates concern this computer, so they need no project or Sacrum connection.
async fn upgrade(command: &UpgradeCommand, json: bool) -> Result<(), ServiceError> {
    let result = if json {
        command.execute_json().await?
    } else {
        command.execute().await?
    };
    print_command_result(result);
    Ok(())
}

fn registered_projects() -> SacrumClientResult<Projects> {
    ProjectRegistry::installed()
        .and_then(|registry| registry.projects())
        .map_err(|error| SacrumClientError::ConfigError(error.to_string()))
}

fn print_json<T: Serialize>(value: &T) -> Result<(), ServiceError> {
    let value =
        serde_json::to_value(value).map_err(|e| ServiceError::validation_failed(e.to_string()))?;
    println!("{}", CommandResult::Json(value));
    Ok(())
}

fn print_command_result(result: CommandResult) {
    match result {
        CommandResult::Raw(value) => print!("{value}"),
        CommandResult::NoOutput => {}
        CommandResult::Message(_) | CommandResult::Table(_) | CommandResult::Json(_) => {
            println!("{result}");
        }
        CommandResult::Incomplete(result) => {
            print_command_result(*result);
            process::exit(1);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const ID1: &str = "a1b2c3d4-0000-4000-8000-000000000001";
    const ID2: &str = "a1b2c3d4-0000-4000-8000-000000000002";
    const WF1: &str = "a1b2c3d4-0000-4000-8000-000000000006";

    #[test]
    fn parses_valid_subcommands_and_options() {
        let long_title = "a".repeat(500);
        let valid_cases: Vec<Vec<&str>> = vec![
            vec!["vtb", "add", "My task"],
            vec!["vtb", "add", ""],
            vec!["vtb", "add", "Task with special chars !@#$%^&*()"],
            vec!["vtb", "add", &long_title],
            vec![
                "vtb",
                "add",
                "Task title",
                "--level",
                "epic",
                "--priority",
                "high",
                "-d",
                "desc",
                "-t",
                "backend",
                "-t",
                "api",
                "-t",
                "v2",
            ],
            vec!["vtb", "list"],
            vec!["vtb", "list", "--level", "epic", "--status", "backlog"],
            vec!["vtb", "show", ID1],
            vec!["vtb", "delete", ID1],
            vec![
                "vtb",
                "update",
                ID1,
                "--title",
                "New title",
                "--priority",
                "high",
            ],
            vec!["vtb", "depend", ID1, "--on", ID2],
            vec!["vtb", "blockers", ID1],
            vec!["vtb", "ready"],
            vec!["vtb", "workflow", "list"],
            vec!["vtb", "workflow", "show", WF1],
            vec![
                "vtb",
                "workflow",
                "update",
                WF1,
                "--factory-name",
                "Shared Factory",
            ],
            vec!["vtb", "workflow", "update", WF1, "--factory-name", ""],
        ];

        for argv in valid_cases {
            let args = CliArgs::try_parse_from(&argv).unwrap();
            assert!(args.command.is_some(), "expected command for {argv:?}");
            assert!(!args.json);
        }

        let bare = CliArgs::try_parse_from(["vtb"]).unwrap();
        assert!(bare.command.is_none());
        assert!(!bare.json);

        let add = CliArgs::try_parse_from(["vtb", "add", "Test task title"]).unwrap();
        let debug = format!("{:?}", add.command.unwrap());
        assert!(debug.contains("Add") && debug.contains("Test task title"));
    }

    #[test]
    fn rejects_invalid_commands_and_flags() {
        let invalid_cases: &[(&[&str], Option<&str>)] = &[
            (&["vtb", "add"], Some("required")),
            (
                &["vtb", "add", "Task", "--level", "invalid"],
                Some("invalid"),
            ),
            (
                &["vtb", "add", "Task", "--priority", "wrong"],
                Some("wrong"),
            ),
            (&["vtb", "ADD", "Task"], None),
            (&["vtb", "daemon", "status"], None),
            (&["vtb", "--help"], None),
            (&["vtb", "--version"], None),
        ];

        for (argv, expected_substr) in invalid_cases {
            let err = CliArgs::try_parse_from(*argv).err().unwrap().to_string();
            if let Some(needle) = expected_substr {
                assert!(
                    err.to_lowercase().contains(needle),
                    "expected '{needle}' in error for {argv:?}, got: {err}"
                );
            }
        }
    }

    #[test]
    fn global_json_flag_accepted_in_any_position() {
        let cases: &[&[&str]] = &[
            &["vtb", "--json", "list"],
            &["vtb", "list", "--json"],
            &["vtb", "--json", "show", ID1],
            &["vtb", "--json", "add", "My task"],
            &["vtb", "blockers", ID1, "--json"],
            &["vtb", "--json", "sections", ID1],
            &["vtb", "refs", "--json", ID1],
        ];

        for argv in cases {
            let args = CliArgs::try_parse_from(*argv).unwrap();
            assert!(args.json, "expected json=true for {argv:?}");
            assert!(args.command.is_some());
        }
    }
}
