# Schema migration by two releases

An older release migrates `local-chat.db` while newer ones may take the same
store further. Run from the repository root with Forge, Python 3 and npm:

```sh
python3 verification/schema-migration/check.py            # model, controls, rejected traces
python3 verification/schema-migration/check.py --conform  # record production runs and check them
```

`scripts/validate.sh tla` and `tla-conform` run these in CI.

## Actions

| Action | Production, in `crates/chat-runtime/src/store/schema.rs` |
| --- | --- |
| Open | `migrate_to` reads the version before its first transaction |
| OlderBegin | The `Immediate` transaction gets the write lock |
| Recheck | `read_supported_version` inside that transaction. Leaving it without a commit rolls back |
| OlderCommit | The migration and its `user_version` commit together |
| NewerBegin, NewerCommit | Another connection does the same for a release that knows more schemas |
| NewerIntrudes | Never happens in SQLite. The `Exclusive` control uses it |

## Properties

- `AcceptsOnlyKnownSchemas`: the older release never reports success for a schema it does not know.
- `RefusesOnlyNewerSchemas`: it refuses a store only because the store is newer.
- `NeverMigratesNewerSchema`: it writes only to the version it just read, which it knows. So a newer store gets no change.
- `ReleasesLock`: it holds no write lock once it is done.
- `Settles`: it ends. This assumes that it takes its next step and that a newer release commits what it began.

## Bounds and assumptions

The older release knows 3 schemas and the newest 5, from any starting version.
SQLite allows one writer at a time and applies a transaction whole. Versions only
go up. Not modelled:

- A lock held longer than the busy timeout, which ends in a SQLite error, and crashes.
- A newer release that migrates after the older one finished. No check in `migrate_to` can see that.
- `PRAGMA journal_mode = WAL`, which runs before the first read. Every release uses WAL, so it changes nothing in a store that one has opened.

`Rechecks = FALSE` removes the check under the lock and must violate
`AcceptsOnlyKnownSchemas`. `Exclusive = FALSE` lets others commit after the check
and must violate `NeverMigratesNewerSchema`.

## Conformance

`crates/chat-runtime/tests/schema_migration.rs` runs the production migrations on
one file with separate SQLite connections. The property test picks what the older
release knows, the starting version and how far a newer one goes after each
commit. It compares the result with a counter kept by the test, and a third
connection sees whether anything changed after the newer release went past the
older one. The other test opens the store while a newer release holds the lock.

`violations/` holds traces that must be rejected:

| Trace | Source |
| --- | --- |
| newer-schema-accepted | The shrunk failure of the property test, recorded from production without the check under the lock |
| newer-schema-migrated | The same trace, changed by hand so that the older release migrates the newer store |

To repeat the first, replace `read_supported_version(&tx, newest)?` with a plain
read of `user_version` and run the property test with
`VTB_SCHEMA_MIGRATION_TRACES` set to an existing directory.
