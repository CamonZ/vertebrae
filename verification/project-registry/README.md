# Project registry

The projects of a machine move from `[projects]` in `config.toml` to the daemon's
`local-chat.db` while CLI, GUI and daemon processes read and change them. Run from
the repository root with Forge, Python 3 and npm:

```sh
python3 verification/project-registry/check.py            # model, controls, rejected traces
python3 verification/project-registry/check.py --conform  # record production runs and check them
```

`scripts/validate.sh tla` and `tla-conform` run these in CI.

## Actions

| Action | Production, in `crates/project-registry/src/lib.rs` |
| --- | --- |
| Begin, BeginChange | `projects`, or `register` and `remove` |
| Open | `open` looks for the tables |
| ReadFile | `projects` without tables |
| LockFile, LookAgain, SaveFile | `change` without tables: `ConfigWriteGuard::lock`, the second `open`, `save` |
| CheckMark | `is_imported` before the lock |
| LockImport | `lock_config_snapshot_at` locks the file and reads it |
| Import | The transaction of `import`, which looks for the mark again |
| ChangeRow, Return | The transaction of `change`, or the result of `projects` |
| CreateTables | The daemon's migration to schema 13; that to 14 changes no row |
| Kill, PowerLoss | One process or all of them stop, in any step |
| BackUp, Restore | The user copies the database and puts it back while nothing uses it |
| MarkFirst, CopyLater | Never happen. The `MarksAtomic` control uses them |

## Properties

- `NothingLost`: what was registered and not removed is in the one place that counts, which is the file until the mark is set and the database after it.
- `ReadsAreCurrent`: a read returns the projects of some moment while it ran.
- `OneWriter`: once the mark is set, nothing writes the file. There are no dual writes.
- `MarkNeedsTables`: there is no mark without tables.

If two processes register one slug, the last to commit wins. A slug in the database
always wins over the same slug in the file, which is not read again.

## Bounds and assumptions

Two processes, with two slugs and one checkout or one slug and two checkouts, any
initial file and one backup. Assumed:

- SQLite applies a transaction whole and keeps it after a power loss. The registry
  sets `synchronous = FULL` and `fullfsync`. The file is replaced atomically.
- A killed process loses its file lock.
- Every process that writes `config.toml` takes its lock. An editor does not. What it
  saves during the copy may be missed, and what it saves later is not read.

Not modelled: discovered checkouts, which [CheckoutDiscovery.tla](../../crates/daemon/model/CheckoutDiscovery.tla)
covers, locks held longer than the busy timeout, which end in an error, older
releases that write the file after the copy, and the accounts behind connections.
No check cuts the power of a real machine. The tests kill processes instead.

Each control removes one step and must violate `NothingLost`:

| Control | Removes | Regression test |
| --- | --- | --- |
| `Rechecks` | The second `open` under the file lock | `a_change_that_waited_for_the_file_goes_to_the_new_tables` |
| `LocksFile` | The file lock during the copy | `an_import_waits_for_a_change_to_the_file` |
| `ImportsOnce` | The second look for the mark | `an_import_that_waited_for_another_leaves_its_projects_alone` |
| `MarksAtomic` | One transaction for copy and mark | `a_killed_process_loses_nothing_it_confirmed`, if the kill falls between them |

## Conformance

`crates/project-registry/tests/registry.rs` runs the production registry on real
files. `histories_are_recorded_for_the_model` records generated histories of one
installation. Each step logs the file, tables, mark and rows, and the checker finds
the unlogged steps between them.

The other property tests compare with maps kept by the test: two installations that
share a file, with backups, restores and token changes; racing threads while the
tables appear; and a child process killed at a random moment.

`violations/` holds traces, written by hand, that must be rejected:

| Trace | Shows |
| --- | --- |
| both-written | A change that is written to the file and the database |
| marked-without-copy | An import that sets the mark without copying |
