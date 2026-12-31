# Integration lab lifecycle

Commands of `scripts/integration-lab.py` that fail, are killed at any point and
overlap. Run from the repository root with Python 3 and npm:

```sh
python3 verification/integration-lab/check.py
```

`scripts/validate.sh tla` runs it in CI.

## Actions

| Action | Production, in `scripts/integration-lab.py` |
| --- | --- |
| Up, Down, Gui | `up`, `remove` and `gui`, inside `exclusive` |
| RemoveOne, Removed | `remove`, which finds resources by their Docker label |
| Create, Finish | The stages of `up`, then `save` |
| Fail | An error, Ctrl-C or `--fail-after` in a stage |
| Killed | The process ends without cleanup and the system releases its lock |

## Properties

- `ReadyIsWhole`: a lab that commands can use has every resource, all with one generation of credentials.
- `EndsClean`: a command that reports a removal or a failed start left nothing behind.
- `ObserverHasLab`: the app never runs while its lab is removed or replaced.
- `InstalledUntouched`: only resources of this lab are removed.

## Bounds and assumptions

Two commands at a time, three kinds of resources and three labs. The model assumes
that Docker keeps the label of what it creates and that `flock` ends with its
process. Docker failing during a removal counts as a kill: the command says to run
`down` again.

`Killed` ends the app together with its command. Production does not guarantee this:
after `kill -9` of `gui`, the app keeps running without the lock, so
`ObserverHasLab` does not hold for it. `docs/testing.md` says to quit it first.

Each negative control turns off one guard through `Broken`: the lock, removal by
label instead of by memory, removing `lab.json` first, and the scope of the
removal. Each must violate a named property.

## Link to production

`scripts/tests/test_integration_lab.py` runs the production `up` and `remove`
with a fake Docker, each command in a process of its own. It covers every pair of
successful, failed and killed commands followed by an `up` or a `down`, checks
`ReadyIsWhole`, `EndsClean` and `InstalledUntouched` after each command, and
checks the lock with two processes.
