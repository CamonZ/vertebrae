//! Which checkout on this machine belongs to which project.
//!
//! Implements the `vtb checkout` command group. It works without Sacrum and
//! without a running daemon.

use std::path::{Path, PathBuf};

use clap::{Args, Subcommand};
use serde::Serialize;
use uuid::Uuid;
use vertebrae_core::ServiceError;
use vertebrae_project_registry::{ProjectRegistry, RegistryError};
use vertebrae_sacrum_client::{ProjectSection, Projects};

#[derive(Debug, Subcommand)]
pub enum CheckoutCommand {
    /// List the projects with a checkout on this machine
    List,
    /// Register a checkout, or move a registered project to it
    Add(AddCheckoutArgs),
    /// Forget a project's checkout, and do not discover another until it is
    /// added again; its files stay where they are
    Remove {
        /// The slug it is registered as
        slug: String,
    },
    /// Choose the directories under which the daemon discovers checkouts
    #[command(subcommand)]
    Root(RootCommand),
}

#[derive(Debug, Subcommand)]
pub enum RootCommand {
    /// List the directories
    List,
    /// Discover checkouts of projects with an authorized origin under a directory
    Add { path: PathBuf },
    /// Stop looking under a directory, and forget what was discovered there
    Remove { path: PathBuf },
}

#[derive(Debug, Args)]
pub struct AddCheckoutArgs {
    /// The slug to register it as
    #[arg(value_parser = parse_slug)]
    pub slug: String,

    /// The project's full ID in Sacrum
    pub project_id: Uuid,

    /// The checkout's directory, or the folder around the project's repositories
    #[arg(default_value = ".")]
    pub path: PathBuf,
}

#[derive(Debug, PartialEq, Eq, Serialize)]
pub struct Checkout {
    slug: String,
    project_id: String,
    path: String,
    /// Found by the daemon, not registered by the user.
    discovered: bool,
}

#[derive(Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum CheckoutReport {
    Checkouts(Vec<Checkout>),
    Added(Checkout),
    Removed(String),
    Roots(Vec<String>),
    RootAdded(String),
    RootRemoved(String),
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
            Self::Root(command) => command.apply(registry),
        }
    }
}

impl RootCommand {
    fn apply(&self, registry: &ProjectRegistry) -> Result<CheckoutReport, ServiceError> {
        match self {
            Self::List => {
                let roots = registry.roots().map_err(registry_error)?;
                let roots = roots.iter().map(|root| root.display().to_string());
                Ok(CheckoutReport::Roots(roots.collect()))
            }
            Self::Add { path } => {
                let root = directory(path)?;
                registry.add_root(&root).map_err(registry_error)?;
                Ok(CheckoutReport::RootAdded(root))
            }
            Self::Remove { path } => {
                // One that is gone can only be named as it is listed.
                let root = directory(path).unwrap_or_else(|_| path.display().to_string());
                if !registry.remove_root(&root).map_err(registry_error)? {
                    return Err(ServiceError::validation_failed(format!(
                        "{root} is not a root; see `vtb checkout root list`"
                    )));
                }
                Ok(CheckoutReport::RootRemoved(root))
            }
        }
    }
}

fn list(registry: &ProjectRegistry) -> Result<Vec<Checkout>, ServiceError> {
    let checkouts = registry.checkouts().map_err(registry_error)?;
    let listed = |projects: Projects, discovered| {
        projects.into_iter().map(move |(slug, project)| Checkout {
            slug,
            project_id: project.id,
            path: project.path,
            discovered,
        })
    };

    let mut all: Vec<Checkout> = listed(checkouts.registered, false)
        .chain(listed(checkouts.discovered, true))
        .collect();
    all.sort_by(|one, other| one.slug.cmp(&other.slug));
    Ok(all)
}

/// The absolute path of an existing directory, without symbolic links.
fn directory(path: &Path) -> Result<String, ServiceError> {
    let unusable = |reason: String| {
        ServiceError::validation_failed(format!("cannot use {}: {reason}", path.display()))
    };
    let absolute = path
        .canonicalize()
        .map_err(|error| unusable(error.to_string()))?;
    if !absolute.is_dir() {
        return Err(unusable("not a directory".into()));
    }

    absolute
        .into_os_string()
        .into_string()
        .map_err(|_| unusable("its name is not valid UTF-8".into()))
}

fn add(args: &AddCheckoutArgs, registry: &ProjectRegistry) -> Result<Checkout, ServiceError> {
    let project = ProjectSection {
        id: args.project_id.to_string(),
        path: directory(&args.path)?,
    };
    registry
        .register(&args.slug, &project)
        .map_err(registry_error)?;

    Ok(Checkout {
        slug: args.slug.clone(),
        project_id: project.id,
        path: project.path,
        discovered: false,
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
                        let source = if checkout.discovered {
                            "  (discovered)"
                        } else {
                            ""
                        };
                        format!(
                            "{}  {}  {}{source}",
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
            Self::Roots(roots) if roots.is_empty() => {
                write!(f, "No roots. The daemon discovers no checkouts.")
            }
            Self::Roots(roots) => write!(f, "{}", roots.join("\n")),
            Self::RootAdded(root) => write!(
                f,
                "The daemon now discovers checkouts under {root}. See them with `vtb checkout list`."
            ),
            Self::RootRemoved(root) => {
                write!(
                    f,
                    "No longer looking under {root}. Its files are unchanged."
                )
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use clap::Parser;
    use vertebrae_project_registry::{DISCOVERY_SCHEMA, SCHEMA};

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
    fn roots_are_added_listed_and_removed() {
        let home = tempfile::tempdir().unwrap();
        let registry =
            ProjectRegistry::in_data_dir(home.path()).with_config(&home.path().join("config.toml"));
        let run = |args: &[&str]| parse(args).unwrap().apply(&registry);
        let code = home.path().canonicalize().unwrap().join("code");
        std::fs::create_dir(&code).unwrap();
        let code = code.to_str().unwrap();
        assert!(run(&["root", "add", code]).is_err(), "no daemon yet");

        rusqlite::Connection::open(home.path().join("local-chat.db"))
            .unwrap()
            .execute_batch(&[SCHEMA, DISCOVERY_SCHEMA].concat())
            .unwrap();
        std::fs::write(home.path().join("config.toml"), "").unwrap();
        run(&["root", "add", &format!("{code}/../code")]).unwrap();
        assert!(run(&["root", "add", &format!("{code}/missing")]).is_err());
        assert_eq!(run(&["root", "list"]).unwrap().to_string(), code);

        std::fs::remove_dir(code).unwrap();
        run(&["root", "remove", code]).unwrap();
        assert!(run(&["root", "remove", code]).is_err());
        assert_eq!(
            run(&["root", "list"]).unwrap(),
            CheckoutReport::Roots(Vec::new())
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
