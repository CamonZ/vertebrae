//! Which checkout on this machine belongs to which project.
//!
//! The registry is part of the daemon's `local-chat.db`. The daemon creates the
//! tables with its other migrations; any process may then read and change them.
//!
//! Before that, the projects are the `[projects]` entries of `config.toml`. The
//! first process to use the tables copies those entries, in one transaction
//! with the mark that it did. From then on only the database counts. The
//! entries stay in the file, unread, because other installations sharing the
//! file have yet to copy them, and an older release or a database restored from
//! before the copy needs them again.
//!
//! `verification/project-registry` models who may write where, and when.

use std::path::{Path, PathBuf};
use std::time::Duration;

use rusqlite::{Connection, OpenFlags, Transaction, TransactionBehavior, params};
use vertebrae_sacrum_client::client::connection_identity;
use vertebrae_sacrum_client::config::{
    ConfigWriteGuard, load_config_file_at, lock_config_snapshot_at,
};
use vertebrae_sacrum_client::{
    ProjectSection, Projects, SacrumConfig, VertebraeConfigFile, config_path,
};

const DATABASE_FILENAME: &str = "local-chat.db";
const BUSY_TIMEOUT: Duration = Duration::from_secs(5);

/// The migration that adds the registry to the daemon's database.
///
/// `connection_id` is the backend and API token a project was registered with.
/// The catalog's `accounts` document names the account behind each one, also
/// after the token was replaced.
pub const SCHEMA: &str = r#"
CREATE TABLE IF NOT EXISTS project_checkouts (
    slug TEXT PRIMARY KEY,
    project_id TEXT NOT NULL,
    path TEXT NOT NULL,
    connection_id TEXT NOT NULL
) WITHOUT ROWID;

CREATE TABLE IF NOT EXISTS project_checkouts_import (
    singleton INTEGER PRIMARY KEY CHECK (singleton = 1)
);

CREATE TRIGGER IF NOT EXISTS project_checkouts_are_imported_once
    BEFORE DELETE ON project_checkouts_import
BEGIN
    SELECT RAISE(ABORT, 'the projects of config.toml are imported once');
END;
"#;

#[derive(Debug, thiserror::Error)]
pub enum RegistryError {
    #[error("Could not locate the project registry: {0}")]
    Locate(String),
    #[error("Could not access the project registry: {0}")]
    Database(#[from] rusqlite::Error),
    #[error("Could not access the project registry: {0}")]
    Io(#[from] std::io::Error),
    #[error(transparent)]
    Config(#[from] vertebrae_sacrum_client::error::SacrumClientError),
    #[error("Project '{0}' has no checkout on this machine")]
    UnknownProject(String),
}

/// The projects registered with one daemon, whether or not it is running.
#[derive(Debug, Clone)]
pub struct ProjectRegistry {
    database: PathBuf,
    config: Option<PathBuf>,
}

impl ProjectRegistry {
    /// The registry of the daemon that this process belongs with.
    pub fn installed() -> Result<Self, RegistryError> {
        vertebrae_installer::daemon_control::daemon_data_dir()
            .map(|data_dir| Self::in_data_dir(&data_dir))
            .map_err(|error| RegistryError::Locate(error.to_string()))
    }

    pub fn in_data_dir(data_dir: &Path) -> Self {
        Self::in_database(&data_dir.join(DATABASE_FILENAME))
    }

    /// The registry in `database`, which need not exist yet.
    pub fn in_database(database: &Path) -> Self {
        Self {
            database: database.to_path_buf(),
            config: config_path(),
        }
    }

    /// Use another `config.toml` than the user's.
    pub fn with_config(mut self, config: &Path) -> Self {
        self.config = Some(config.to_path_buf());
        self
    }

    pub fn projects(&self) -> Result<Projects, RegistryError> {
        match self.open()? {
            Some(mut database) => {
                self.import(&mut database)?;
                read_projects(&database)
            }
            None => Ok(load_config_file_at(self.config()?)?.legacy_projects),
        }
    }

    /// Register a checkout, replacing the one registered as `slug`.
    pub fn register(&self, slug: &str, project: &ProjectSection) -> Result<(), RegistryError> {
        self.change(
            |projects| {
                projects.insert(slug.to_owned(), project.clone());
            },
            |transaction, connection_id| write_project(transaction, slug, project, connection_id),
        )
    }

    /// Forget a checkout. Returns whether it was registered.
    pub fn remove(&self, slug: &str) -> Result<bool, RegistryError> {
        self.change(
            |projects| projects.remove(slug).is_some(),
            |transaction, _| {
                transaction
                    .execute("DELETE FROM project_checkouts WHERE slug = ?1", [slug])
                    .map(|removed| removed > 0)
            },
        )
    }

    /// The configured account's connection to the project registered as `slug`.
    pub fn connection_to(&self, slug: &str) -> Result<SacrumConfig, RegistryError> {
        let project = self
            .projects()?
            .remove(slug)
            .ok_or_else(|| RegistryError::UnknownProject(slug.to_owned()))?;
        Ok(SacrumConfig::load_for_project(&project.id)?)
    }

    /// Apply a change where the projects are kept now.
    fn change<T>(
        &self,
        in_config: impl FnOnce(&mut Projects) -> T,
        in_database: impl FnOnce(&Transaction, &str) -> rusqlite::Result<T>,
    ) -> Result<T, RegistryError> {
        let mut database = match self.open()? {
            Some(database) => database,
            None => {
                // Importing needs this lock too, so what is saved under it to a
                // file that still counts will be imported.
                let file = ConfigWriteGuard::lock(self.config()?)?;
                match self.open()? {
                    Some(database) => database,
                    None => {
                        let mut config = file.read()?;
                        let result = in_config(&mut config.legacy_projects);
                        file.save(&config)?;
                        return Ok(result);
                    }
                }
            }
        };

        self.import(&mut database)?;
        let connection_id = connection_id(&load_config_file_at(self.config()?)?);
        let transaction = database.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let result = in_database(&transaction, &connection_id)?;
        transaction.commit()?;
        Ok(result)
    }

    /// The database, or `None` until the daemon has created the registry in it.
    ///
    /// Safe beside a daemon of any release: it neither creates nor migrates the
    /// database.
    fn open(&self) -> Result<Option<Connection>, RegistryError> {
        if !self.database.try_exists()? {
            return Ok(None);
        }

        // Read-write without create: a read-only connection cannot recover a
        // WAL that a stopped daemon left behind.
        let database = Connection::open_with_flags(
            &self.database,
            OpenFlags::SQLITE_OPEN_READ_WRITE | OpenFlags::SQLITE_OPEN_NO_MUTEX,
        )?;
        database.busy_timeout(BUSY_TIMEOUT)?;
        // A registration must survive a power loss once it was confirmed.
        database.execute_batch("PRAGMA synchronous = FULL; PRAGMA fullfsync = ON;")?;

        let has_registry = database
            .prepare(
                "SELECT 1 FROM sqlite_master
                 WHERE type = 'table' AND name = 'project_checkouts_import'",
            )?
            .exists([])?;
        Ok(has_registry.then_some(database))
    }

    /// Copy the projects of `config.toml`, unless that has been done.
    fn import(&self, database: &mut Connection) -> Result<(), RegistryError> {
        if is_imported(database)? {
            return Ok(());
        }

        // Nobody may still be adding a project to the file.
        let file = lock_config_snapshot_at(self.config()?)?;
        let transaction = database.transaction_with_behavior(TransactionBehavior::Immediate)?;
        if is_imported(&transaction)? {
            return Ok(());
        }

        let connection_id = connection_id(file.config());
        for (slug, project) in &file.config().legacy_projects {
            write_project(&transaction, slug, project, &connection_id)?;
        }
        transaction.execute("INSERT INTO project_checkouts_import VALUES (1)", [])?;
        transaction.commit()?;
        Ok(())
    }

    fn config(&self) -> Result<&Path, RegistryError> {
        self.config
            .as_deref()
            .ok_or_else(|| RegistryError::Locate("no config directory".into()))
    }
}

fn connection_id(config: &VertebraeConfigFile) -> String {
    let token = config.sacrum.token.as_deref().unwrap_or_default();
    connection_identity(config.sacrum.url.trim(), token.trim())
}

fn is_imported(database: &Connection) -> rusqlite::Result<bool> {
    database
        .prepare("SELECT 1 FROM project_checkouts_import")?
        .exists([])
}

fn read_projects(database: &Connection) -> Result<Projects, RegistryError> {
    let projects = database
        .prepare("SELECT slug, project_id, path FROM project_checkouts")?
        .query_map([], |row| {
            let project = ProjectSection {
                id: row.get(1)?,
                path: row.get(2)?,
            };
            Ok((row.get(0)?, project))
        })?
        .collect::<rusqlite::Result<_>>()?;
    Ok(projects)
}

fn write_project(
    transaction: &Transaction,
    slug: &str,
    project: &ProjectSection,
    connection_id: &str,
) -> rusqlite::Result<()> {
    transaction.execute(
        "INSERT OR REPLACE INTO project_checkouts (slug, project_id, path, connection_id)
         VALUES (?1, ?2, ?3, ?4)",
        params![slug, project.id, project.path, connection_id],
    )?;
    Ok(())
}
