# Speech model installer

Two pinned revisions, one installed folder each, and attempts that are retried,
overlap, get cancelled or end in a crash. Run from the repository root with
Forge, Python 3 and npm:

```sh
python3 verification/parakeet-install/check.py            # model, controls, rejected traces
python3 verification/parakeet-install/check.py --conform  # record production runs and check them
```

`scripts/validate.sh tla` and `tla-conform` run these in CI.

## Actions

| Action | Production, in `crates/sacrum-realtime/src/parakeet_model/` |
| --- | --- |
| Accept, LoseConsent | `Consent::accept`; the record is missing, damaged or for other terms |
| Start | `ParakeetModel::download`, after `Consent::authorize` made a `DownloadGrant` |
| Fetch, Receive, Reuse | `fetch::download_all` into `staging/<revision>` |
| Verify, Discard | `Disk::activate`, and the checksum of each file as it finishes |
| Activate | The rename to `revisions/<revision>` |
| Settle, Tidy | `Disk::settle`, after an activation or at startup |
| Fail | No space, a lost connection or a disk error, at any step |
| Cancel, Stop | `ParakeetModel::cancel`, which returns once the attempt has stopped |
| Restart | The app ends at any point and opens again, perhaps pinning the other revision |

## Properties

- `FetchNeedsConsent`: an attempt reaches the network only if the decision covered the current revision when it started.
- `InstalledNeedsNoNetwork`: an installed model is never fetched again.
- `InstalledIsVerified`: an installed folder holds its own revision, whole. Never partial or damaged files, or another revision's.
- `LastValidKept`: an installed revision goes only after the current one is in place.
- `OneInstall`: attempts never run at the same time.
- `CancelEnds`: a cancelled attempt ends. This assumes that it gets to run and that a started activation ends. The control without fairness shows that this matters.

## Bounds and assumptions

Two revisions, two attempts at a time and four that reach the network. A crash
keeps what was written: the order of the disk syncs is not modelled. Nobody else
changes the folders. The license text is part of a revision here; the property
test in `tests.rs` covers new terms for the same files.

Each negative control turns off one guard through `Broken` and must violate a
named property. The steps to each violation are saved in
`target/verification/counterexamples/parakeet-install/`. `consent.json`, without
the consent guard, reaches the network before the license was accepted.

## Conformance

The `records_*` tests in `install_tests.rs` run the production model and
installer against a local server and a temporary folder. They observe the files,
the requests and the saved decision, also before each step of an activation.

`violations/` holds traces that must be rejected. All but the last are recordings
whose last line was changed by hand:

| Trace | Fault |
| --- | --- |
| retry-without-consent | A retry downloads after the decision was lost |
| interrupted-download-installed | A crash leaves a partial folder installed |
| old-files-as-new-revision | The old model's files are installed as the new revision |
| failed-update-removes-old-model | A failed update removes the installed model |
| installed-model-fetched-again | An installed model is downloaded again |
| download-without-consent | A fresh setup downloads and installs without a decision |

The last was recorded by `records_a_declined_license` from the production
installer, with `self.covers(release)` in `Consent::authorize` replaced by
`true`. To repeat it, make that change and run `check.py --conform`.
