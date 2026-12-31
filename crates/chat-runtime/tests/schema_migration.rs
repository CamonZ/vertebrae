//! An older release never migrates, or accepts, a store that a newer release
//! has already taken further. See `verification/schema-migration`.

use std::path::{Path, PathBuf};
use std::time::Duration;

use hegel::{generators as gs, HealthCheck, TestCase};
use rusqlite::{Connection, TransactionBehavior};
use serde_json::{json, Value};
use tempfile::TempDir;
use vertebrae_chat_runtime::store::schema::migrate_to;
use vertebrae_chat_runtime::store::{LocalChatStore, StoreError, CURRENT_SCHEMA_VERSION};

/// Schemas of releases that do not exist yet.
const FUTURE_SCHEMA_VERSION: u32 = CURRENT_SCHEMA_VERSION + 2;

/// Long enough for the older release to be waiting for the write lock. The
/// outcome is the same if it is not.
const LOCK_HELD: Duration = Duration::from_millis(50);

#[derive(Debug, PartialEq)]
struct Snapshot {
    /// Changes whenever a connection other than the observer commits.
    data_version: i64,
    schema_version: u32,
    schema: Vec<String>,
}

/// One store, opened by a newer release and by an observer that never writes.
struct SharedStore {
    dir: TempDir,
    newer: Connection,
    observer: Connection,
    trace: Vec<Value>,
}

impl SharedStore {
    fn at_version(version: u32) -> Self {
        let dir = TempDir::new().unwrap();
        let database = database(&dir);
        let mut store = Self {
            newer: Connection::open(&database).unwrap(),
            observer: Connection::open(&database).unwrap(),
            dir,
            trace: Vec::new(),
        };

        store.advance_newer(version);
        store.trace = vec![json!({ "state": { "stored": version, "pc": "closed" } })];
        store
    }

    fn older(&self) -> Connection {
        Connection::open(database(&self.dir)).unwrap()
    }

    fn version(&self) -> u32 {
        user_version(&self.observer)
    }

    fn advance_newer(&mut self, target: u32) {
        let trace = &mut self.trace;
        let mut record = |version: u32| {
            trace.push(json!({ "action": "NewerCommit", "state": { "stored": version } }));
        };

        let stored = user_version(&self.newer);
        if stored < CURRENT_SCHEMA_VERSION {
            migrate_to(
                &mut self.newer,
                target.min(CURRENT_SCHEMA_VERSION),
                |version| {
                    record(version);
                    Ok(())
                },
            )
            .unwrap();
        }

        for version in stored.max(CURRENT_SCHEMA_VERSION) + 1..=target {
            let tx = self
                .newer
                .transaction_with_behavior(TransactionBehavior::Immediate)
                .unwrap();
            apply_future_migration(&tx, version);
            tx.commit().unwrap();
            record(version);
        }
    }

    fn snapshot(&self) -> Snapshot {
        Snapshot {
            data_version: self
                .observer
                .query_row("PRAGMA data_version", [], |row| row.get(0))
                .unwrap(),
            schema_version: self.version(),
            schema: schema(&self.observer),
        }
    }

    /// Save the run for `verification/schema-migration/check.py --conform`.
    fn write_trace(&self, older: u32) {
        let Some(directory) = std::env::var_os("VTB_SCHEMA_MIGRATION_TRACES") else {
            return;
        };
        let mut lines = vec![self.trace[0].clone()];
        lines[0]["older"] = json!(older);
        lines.extend_from_slice(&self.trace[1..]);

        let text: Vec<String> = lines.iter().map(Value::to_string).collect();
        let name = format!("{}.jsonl", uuid::Uuid::new_v4());
        std::fs::write(Path::new(&directory).join(name), text.join("\n")).unwrap();
    }
}

fn database(dir: &TempDir) -> PathBuf {
    dir.path().join("local-chat.db")
}

fn user_version(conn: &Connection) -> u32 {
    conn.query_row("PRAGMA user_version", [], |row| row.get(0))
        .unwrap()
}

fn schema(conn: &Connection) -> Vec<String> {
    conn.prepare("SELECT name || ':' || coalesce(sql, '') FROM sqlite_master ORDER BY name")
        .unwrap()
        .query_map([], |row| row.get(0))
        .unwrap()
        .collect::<Result<_, _>>()
        .unwrap()
}

fn apply_future_migration(conn: &Connection, version: u32) {
    conn.execute_batch(&format!(
        "CREATE TABLE future_{version} (id INTEGER PRIMARY KEY);
         PRAGMA user_version = {version};"
    ))
    .unwrap();
}

#[hegel::test(test_cases = 200, suppress_health_check = [HealthCheck::TooSlow])]
fn an_older_release_stops_at_a_newer_schema(tc: TestCase) {
    let versions = |from: u32, to: u32| gs::integers::<u32>().min_value(from).max_value(to);
    let older = tc.draw(versions(1, CURRENT_SCHEMA_VERSION));
    let start = tc.draw(versions(0, FUTURE_SCHEMA_VERSION));

    let mut store = SharedStore::at_version(start);
    let mut connection = store.older();
    let mut expected_version = start;
    let mut finished = false;
    let mut overtaken = (start > older).then(|| store.snapshot());

    let result = migrate_to(&mut connection, older, |version| {
        assert!(overtaken.is_none(), "migrated a newer schema to {version}");
        assert_eq!(version, expected_version + 1);
        assert_eq!(store.version(), version);
        expected_version = version;
        finished = version == older;
        store
            .trace
            .push(json!({ "action": "OlderCommit", "state": { "stored": version } }));

        if tc.draw(gs::booleans()) {
            expected_version = tc.draw(versions(version, FUTURE_SCHEMA_VERSION));
            store.advance_newer(expected_version);
        }
        overtaken = (expected_version > older).then(|| store.snapshot());
        Ok(())
    });

    let (outcome, seen) = match result {
        Ok(version) => ("accepted", version),
        Err(StoreError::UnsupportedSchemaVersion {
            found,
            max_supported,
        }) => {
            assert_eq!(max_supported, older);
            ("refused", found)
        }
        Err(error) => panic!("unexpected error: {error:?}"),
    };
    store.trace.push(json!({
        "state": { "pc": outcome, "seen": seen, "stored": store.version() }
    }));
    store.write_trace(older);

    // A release that finished before it was overtaken has nothing left to refuse.
    if expected_version > older && !finished {
        assert_eq!((outcome, seen), ("refused", expected_version));
    } else {
        assert_eq!((outcome, seen), ("accepted", older));
    }

    assert_eq!(store.version(), expected_version);
    if let Some(before) = overtaken {
        assert_eq!(store.snapshot(), before);
    }
}

#[test]
fn opening_a_store_while_a_newer_release_migrates_it_is_refused() {
    for start in 1..CURRENT_SCHEMA_VERSION {
        let mut store = SharedStore::at_version(start);
        let newer = &mut store.newer;
        newer.execute_batch("BEGIN IMMEDIATE").unwrap();
        apply_future_migration(newer, FUTURE_SCHEMA_VERSION);
        let newer_schema = schema(newer);

        let refused = std::thread::scope(|scope| {
            scope.spawn(move || {
                std::thread::sleep(LOCK_HELD);
                newer.execute_batch("COMMIT").unwrap();
            });
            LocalChatStore::open(database(&store.dir)).err()
        });

        assert!(
            matches!(
                refused,
                Some(StoreError::UnsupportedSchemaVersion {
                    found: FUTURE_SCHEMA_VERSION,
                    max_supported: CURRENT_SCHEMA_VERSION,
                })
            ),
            "from schema {start}: {refused:?}"
        );
        assert_eq!(store.version(), FUTURE_SCHEMA_VERSION);
        assert_eq!(schema(&store.observer), newer_schema);
    }
}
