//! Which checkout on this machine belongs to which project.
//!
//! Implements the `vtb checkout` command group. It works without Sacrum and
//! without a running daemon.

use std::path::PathBuf;

use clap::{Args, Subcommand};
use serde::Serialize;
use uuid::Uuid;
use vertebrae_core::ServiceError;
use vertebrae_project_registry::{ProjectRegistry, RegistryError};
use vertebrae_sacrum_client::ProjectSection;

#[derive(Debug, Subcommand)]
pub enum CheckoutCommand {
    /// List the projects with a checkout on this machine
    List,
    /// Register a checkout, or move a registered project to it
    Add(AddCheckoutArgs),
    /// Forget a project's checkout; its files stay where they are
    Remove {
        /// The slug it is registered as
        slug: String,
    },
}

#[derive(Debug, Args)]
pub struct AddCheckoutArgs {
    /// The slug to register it as
    #[arg(value_parser = parse_slug)]
    pub slug: String,

    /// The project's full ID in Sacrum
    pub project_id: Uuid,

    /// The checkout's directory
    #[arg(default_value = ".")]
    pub path: PathBuf,
}

#[derive(Debug, PartialEq, Eq, Serialize)]
pub struct Checkout {
    slug: String,
    project_id: String,
    path: String,
}

#[derive(Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum CheckoutReport {
    Checkouts(Vec<Checkout>),
    Added(Checkout),
    Removed(String),
}

impl CheckoutCommand {
    pub fn execute(&self) -> Result<CheckoutReport, ServiceError> {
        self.apply(&ProjectRegistry::installed().map_err(registry_error)?)
    }

    fn apply(&self, registry: &ProjectRegistry) -> Result<CheckoutReport, ServiceError> {
        match self {
            Self::List => list(registry).map(CheckoutReport::Checkouts),
            Self::Add(args) => add(args, registry).map(CheckoutReport::Added),
            Self::Remove { slug } => {
                if !registry.remove(slug).map_err(registry_error)? {
                    return Err(registry_error(RegistryError::UnknownProject(slug.clone())));
                }
                Ok(CheckoutReport::Removed(slug.clone()))
            }
        }
    }
}

fn list(registry: &ProjectRegistry) -> Result<Vec<Checkout>, ServiceError> {
    let projects = registry.projects().map_err(registry_error)?;
    Ok(projects
        .into_iter()
        .map(|(slug, project)| Checkout {
            slug,
            project_id: project.id,
            path: project.path,
        })
        .collect())
}

fn add(args: &AddCheckoutArgs, registry: &ProjectRegistry) -> Result<Checkout, ServiceError> {
    let unusable = |reason: String| {
        ServiceError::validation_failed(format!("cannot use {}: {reason}", args.path.display()))
    };
    let path = args
        .path
        .canonicalize()
        .map_err(|error| unusable(error.to_string()))?;
    if !path.is_dir() {
        return Err(unusable("not a directory".into()));
    }

    let project = ProjectSection {
        id: args.project_id.to_string(),
        path: path
            .to_str()
            .ok_or_else(|| unusable("its name is not valid UTF-8".into()))?
            .to_owned(),
    };
    registry
        .register(&args.slug, &project)
        .map_err(registry_error)?;

    Ok(Checkout {
        slug: args.slug.clone(),
        project_id: project.id,
        path: project.path,
    })
}

fn parse_slug(slug: &str) -> Result<String, String> {
    if slug.is_empty() || slug::slugify(slug) != slug {
        return Err("use lowercase letters, digits and single hyphens".into());
    }
    Ok(slug.to_owned())
}

fn registry_error(error: RegistryError) -> ServiceError {
    ServiceError::config_error(error.to_string())
}

impl std::fmt::Display for CheckoutReport {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Checkouts(checkouts) if checkouts.is_empty() => {
                write!(f, "No checkouts. Run `vtb init` in one to register it.")
            }
            Self::Checkouts(checkouts) => {
                let lines: Vec<String> = checkouts
                    .iter()
                    .map(|checkout| {
                        format!(
                            "{}  {}  {}",
                            checkout.slug, checkout.project_id, checkout.path
                        )
                    })
                    .collect();
                write!(f, "{}", lines.join("\n"))
            }
            Self::Added(checkout) => {
                write!(f, "Registered {} at {}.", checkout.slug, checkout.path)
            }
            Self::Removed(slug) => write!(f, "Forgot {slug}. Its files are unchanged."),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use clap::Parser;

    #[derive(Parser)]
    struct Cli {
        #[command(subcommand)]
        command: CheckoutCommand,
    }

    const PROJECT: &str = "11111111-1111-4111-8111-111111111111";

    fn parse(args: &[&str]) -> Result<CheckoutCommand, clap::Error> {
        Cli::try_parse_from([&["checkout"], args].concat()).map(|cli| cli.command)
    }

    #[test]
    fn a_checkout_is_added_moved_listed_and_removed() {
        let home = tempfile::tempdir().unwrap();
        let registry =
            ProjectRegistry::in_data_dir(home.path()).with_config(&home.path().join("config.toml"));
        let run = |args: &[&str]| parse(args).unwrap().apply(&registry);
        let checkout = |name: &str| {
            let path = home.path().canonicalize().unwrap().join(name);
            std::fs::create_dir_all(&path).unwrap();
            path.to_str().unwrap().to_owned()
        };

        let (first, second) = (checkout("first"), checkout("second"));
        run(&["add", "app", PROJECT, &first]).unwrap();
        run(&["add", "app", PROJECT, &second]).unwrap();

        let listed = run(&["list"]).unwrap();
        assert_eq!(listed.to_string(), format!("app  {PROJECT}  {second}"));

        run(&["remove", "app"]).unwrap();
        assert!(run(&["remove", "app"]).is_err());
        assert_eq!(
            run(&["list"]).unwrap(),
            CheckoutReport::Checkouts(Vec::new())
        );
    }

    #[test]
    fn unusable_arguments_register_nothing() {
        assert!(parse(&["add", "My App", PROJECT]).is_err());
        assert!(parse(&["add", "", PROJECT]).is_err());
        assert!(parse(&["add", "app", "11111111"]).is_err());

        let home = tempfile::tempdir().unwrap();
        let registry =
            ProjectRegistry::in_data_dir(home.path()).with_config(&home.path().join("config.toml"));
        let missing = home.path().join("missing");
        let file = home.path().join("file");
        std::fs::write(&file, "").unwrap();
        for path in [missing, file] {
            let command = parse(&["add", "app", PROJECT, path.to_str().unwrap()]).unwrap();
            assert!(command.apply(&registry).is_err());
        }
        assert!(registry.projects().unwrap().is_empty());
    }
}
