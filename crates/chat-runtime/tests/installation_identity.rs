//! The installation ID survives every way a daemon can start on its data
//! directory, and is never replaced silently.

use std::collections::BTreeSet;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Barrier;

use hegel::{generators as gs, HealthCheck, TestCase};
use rusqlite::{Connection, OptionalExtension};
use tempfile::TempDir;
use uuid::Uuid;
use vertebrae_chat_runtime::store::schema::migrate_to;
use vertebrae_chat_runtime::store::{
    LocalChatStore, StoreError, CURRENT_SCHEMA_VERSION, LEGACY_INSTALLATION_ID_FILENAME,
    LOCAL_CHAT_DB_FILENAME,
};

const INVALID: [&str; 5] = [
    "",
    "corrupt",
    "00000000-0000-0000-0000-000000000000",
    "0b7e7a5e-3c1c-4c53-9f0e-2d5f4d1f6a1",
    "0b7e7a5e-3c1c-4c53-9f0e-2d5f4d1f6a10 0b7e7a5e-3c1c-4c53-9f0e-2d5f4d1f6a10",
];

#[derive(Clone, Copy, Debug, PartialEq)]
enum Legacy {
    Absent,
    Valid(Uuid),
    Invalid(&'static str),
}

/// A data directory beside the identity it should have.
struct Installation {
    dir: TempDir,
    stored: Option<Uuid>,
    legacy: Legacy,
    backup: Option<Option<Uuid>>,
    seen: BTreeSet<Uuid>,
}

impl Installation {
    fn new() -> Self {
        Self {
            dir: TempDir::new().unwrap(),
            stored: None,
            legacy: Legacy::Absent,
            backup: None,
            seen: BTreeSet::new(),
        }
    }

    fn file(&self, name: &str) -> PathBuf {
        self.dir.path().join(name)
    }

    fn leave_legacy(&mut self, legacy: Legacy) {
        let path = self.file(LEGACY_INSTALLATION_ID_FILENAME);
        match legacy {
            Legacy::Absent => drop(fs::remove_file(path)),
            Legacy::Valid(id) => fs::write(path, format!("{id}\n")).unwrap(),
            Legacy::Invalid(text) => fs::write(path, text).unwrap(),
        }
        if let Legacy::Valid(id) = legacy {
            self.seen.insert(id);
        }
        self.legacy = legacy;
    }

    fn start(&mut self, daemons: usize) {
        let results = open_together(self.dir.path(), daemons);

        match (self.legacy, self.stored) {
            (Legacy::Invalid(_), _) => assert!(results.iter().all(|result| matches!(
                result,
                Err(StoreError::InvalidLegacyInstallationId { .. })
            ))),
            (Legacy::Valid(legacy), Some(stored)) if legacy != stored => {
                for result in results {
                    let Err(StoreError::ConflictingInstallationId {
                        stored: kept,
                        legacy: refused,
                        ..
                    }) = result
                    else {
                        panic!("conflict accepted: {result:?}");
                    };
                    assert_eq!((kept, refused), (stored, legacy));
                }
            }
            (Legacy::Valid(id), _) | (Legacy::Absent, Some(id)) => {
                assert!(results.into_iter().all(|result| result.unwrap() == id));
                self.stored = Some(id);
            }
            (Legacy::Absent, None) => {
                let ids: BTreeSet<Uuid> = results.into_iter().map(Result::unwrap).collect();
                assert_eq!(ids.len(), 1, "concurrent starts disagree: {ids:?}");
                let id = ids.into_iter().next().unwrap();
                assert!(!id.is_nil() && self.seen.insert(id), "{id} is not new");
                self.stored = Some(id);
            }
        }
    }

    /// Stop a daemon once its store has reached `version`.
    fn interrupt_migration(&self, version: u32) {
        let mut conn = Connection::open(self.file(LOCAL_CHAT_DB_FILENAME)).unwrap();
        let _ = migrate_to(&mut conn, CURRENT_SCHEMA_VERSION, |committed| {
            if committed == version {
                return Err(StoreError::InvalidInput("stopped".into()));
            }
            Ok(())
        });
    }

    fn back_up(&mut self) {
        let database = self.file(LOCAL_CHAT_DB_FILENAME);
        if database.exists() {
            fs::copy(database, self.file("backup.db")).unwrap();
            self.backup = Some(self.stored);
        }
    }

    fn restore(&mut self) {
        if let Some(stored) = self.backup {
            fs::copy(self.file("backup.db"), self.file(LOCAL_CHAT_DB_FILENAME)).unwrap();
            self.stored = stored;
        }
    }

    fn check(&self) {
        assert_eq!(
            identity_row(&self.file(LOCAL_CHAT_DB_FILENAME)),
            self.stored
        );

        let legacy = fs::read_to_string(self.file(LEGACY_INSTALLATION_ID_FILENAME)).ok();
        let expected = match self.legacy {
            Legacy::Absent => None,
            Legacy::Valid(id) => Some(format!("{id}\n")),
            Legacy::Invalid(text) => Some(text.to_owned()),
        };
        assert_eq!(legacy, expected);
    }
}

fn open_together(data_dir: &Path, daemons: usize) -> Vec<Result<Uuid, StoreError>> {
    let barrier = Barrier::new(daemons);
    std::thread::scope(|scope| {
        let workers: Vec<_> = (0..daemons)
            .map(|_| {
                scope.spawn(|| {
                    barrier.wait();
                    LocalChatStore::open_installation(data_dir)?.installation_id()
                })
            })
            .collect();
        workers
            .into_iter()
            .map(|worker| worker.join().unwrap())
            .collect()
    })
}

/// The identity as another program would read it.
fn identity_row(database: &Path) -> Option<Uuid> {
    if !database.exists() {
        return None;
    }
    let conn = Connection::open(database).unwrap();
    let migrated: bool = conn
        .query_row(
            "SELECT EXISTS (SELECT 1 FROM sqlite_master WHERE name = 'installation_identity')",
            [],
            |row| row.get(0),
        )
        .unwrap();
    if !migrated {
        return None;
    }
    let text: Option<String> = conn
        .query_row(
            "SELECT installation_id FROM installation_identity",
            [],
            |row| row.get(0),
        )
        .optional()
        .unwrap();
    text.map(|text| text.parse().unwrap())
}

#[hegel::test(test_cases = 60, suppress_health_check = [HealthCheck::TooSlow])]
fn one_identity_survives_starts_interruptions_and_restores(tc: TestCase) {
    let mut installation = Installation::new();

    for _ in 0..tc.draw(gs::integers::<usize>().min_value(1).max_value(10)) {
        match tc.draw(gs::integers::<u8>().min_value(0).max_value(9)) {
            0..=3 => {
                installation.start(tc.draw(gs::integers::<usize>().min_value(1).max_value(4)));
            }
            4 | 5 => {
                let versions = gs::integers::<u32>().min_value(1);
                installation
                    .interrupt_migration(tc.draw(versions.max_value(CURRENT_SCHEMA_VERSION)));
            }
            6 => installation.back_up(),
            7 => installation.restore(),
            8 => {
                let known = installation.stored.filter(|_| tc.draw(gs::booleans()));
                installation.leave_legacy(Legacy::Valid(known.unwrap_or_else(Uuid::new_v4)));
            }
            _ => {
                let kind = tc.draw(
                    gs::integers::<usize>()
                        .min_value(0)
                        .max_value(INVALID.len()),
                );
                let legacy = INVALID
                    .get(kind)
                    .map_or(Legacy::Absent, |text| Legacy::Invalid(text));
                installation.leave_legacy(legacy);
            }
        }
        installation.check();
    }
}

#[test]
fn simultaneous_first_starts_agree_on_one_identity() {
    for _ in 0..20 {
        let mut installation = Installation::new();
        installation.start(8);
        installation.check();
    }
}

#[test]
fn an_upgrade_stopped_after_any_migration_keeps_the_legacy_identity() {
    for version in 1..=CURRENT_SCHEMA_VERSION {
        let mut installation = Installation::new();
        installation.leave_legacy(Legacy::Valid(Uuid::new_v4()));
        installation.interrupt_migration(version);
        installation.start(1);
        installation.check();
    }
}

#[test]
fn a_restored_backup_keeps_its_identity_and_an_empty_directory_gets_another() {
    let mut original = Installation::new();
    original.start(1);
    let id = original.stored.unwrap();

    let mut restored = Installation::new();
    fs::copy(
        original.file(LOCAL_CHAT_DB_FILENAME),
        restored.file(LOCAL_CHAT_DB_FILENAME),
    )
    .unwrap();
    restored.stored = Some(id);
    restored.start(1);
    restored.check();

    let mut independent = Installation::new();
    independent.start(1);
    assert_ne!(independent.stored, Some(id));
}

#[test]
fn the_database_refuses_to_change_or_drop_the_identity() {
    let mut installation = Installation::new();
    installation.start(1);

    let conn = Connection::open(installation.file(LOCAL_CHAT_DB_FILENAME)).unwrap();
    for statement in [
        "UPDATE installation_identity SET installation_id = '0b7e7a5e-3c1c-4c53-9f0e-2d5f4d1f6a10'",
        "DELETE FROM installation_identity",
        "INSERT INTO installation_identity VALUES (2, '0b7e7a5e-3c1c-4c53-9f0e-2d5f4d1f6a10')",
        "INSERT INTO installation_identity VALUES (1, '0b7e7a5e-3c1c-4c53-9f0e-2d5f4d1f6a10')",
    ] {
        assert!(conn.execute(statement, []).is_err(), "{statement}");
    }
    drop(conn);

    installation.check();
}

#[test]
fn a_store_without_an_identity_says_so() {
    let dir = TempDir::new().unwrap();
    let store = LocalChatStore::open(dir.path().join(LOCAL_CHAT_DB_FILENAME)).unwrap();
    assert!(matches!(
        store.installation_id(),
        Err(StoreError::MissingInstallationId)
    ));
}

#[test]
fn finding_the_identity_neither_creates_nor_migrates_the_store() {
    let installation = Installation::new();
    let data_dir = installation.dir.path();
    let database = installation.file(LOCAL_CHAT_DB_FILENAME);
    assert_eq!(
        LocalChatStore::find_installation_id(data_dir).unwrap(),
        None
    );
    assert!(!database.exists());

    let legacy = Uuid::new_v4();
    let older = CURRENT_SCHEMA_VERSION - 1;
    migrate_to(&mut Connection::open(&database).unwrap(), older, |_| Ok(())).unwrap();
    fs::write(
        installation.file(LEGACY_INSTALLATION_ID_FILENAME),
        legacy.to_string(),
    )
    .unwrap();

    assert_eq!(
        LocalChatStore::find_installation_id(data_dir).unwrap(),
        Some(legacy)
    );
    let schema: u32 = Connection::open(&database)
        .unwrap()
        .query_row("PRAGMA user_version", [], |row| row.get(0))
        .unwrap();
    assert_eq!(schema, older);
}

#[test]
fn an_ensured_identity_is_the_one_the_daemon_then_starts_with() {
    let installation = Installation::new();
    let data_dir = installation.dir.path();
    let id = LocalChatStore::ensure_installation_id(data_dir).unwrap();

    assert_eq!(
        LocalChatStore::ensure_installation_id(data_dir).unwrap(),
        id
    );
    let store = LocalChatStore::open_installation(data_dir).unwrap();
    assert_eq!(store.installation_id().unwrap(), id);

    let legacy = Uuid::new_v4();
    fs::write(
        installation.file(LEGACY_INSTALLATION_ID_FILENAME),
        legacy.to_string(),
    )
    .unwrap();
    assert!(matches!(
        LocalChatStore::find_installation_id(data_dir),
        Err(StoreError::ConflictingInstallationId { .. })
    ));
}
