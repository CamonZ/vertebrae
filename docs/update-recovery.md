# Update recovery

An update replaces two things that are versioned apart: the app, and the
`vtb-daemon` it talks to. [The daemon](#updates-by-the-daemon) installs both
together, when the app or `vtb upgrade` asks it to. Apps from before that
install component releases on their own, by the same rules.

The daemon migrates the chat store when it starts, and an older daemon cannot
open the result. This page says how an update proves that the right daemon runs,
when it may go back, and what a user does when it cannot finish. The code is in
`crates/installer/src/{release,rollback,update_machine,bundle_update,daemon_probe}.rs`;
the model and its evidence are in
[`verification/updater`](../verification/updater/README.md).

## What a daemon says about itself

`vtb-daemon release-info` prints one document without starting anything:

```json
{"document":1,"version":"1.2.3","build":"abc","readiness_probe":1,"chat_protocol":3,"storage_schema":12}
```

The release build runs the built daemon to produce it. Component releases
publish it as the signed `daemon-release` component of the v3 manifest, and
[bundle releases](releases.md) as `daemon` in theirs. The updater refuses a v3
manifest without it, or one that names another version or build, and keeps it in
the update journal as `target`.

## Readiness probe

The probe is the first frame on the chat socket, sent instead of the chat
`Hello`, and has its own version. The updater accepts a daemon only when the
process that the service manager started owns the socket, and it answers `ready`
with exactly the signed release, including the schema its open store is really
at. A daemon answers `ready` after its migrations, chat socket and local server
are done. An app of another chat protocol or schema can therefore verify the
new daemon, but still cannot chat with it.

A published probe version never changes its meaning. A daemon that adds
version 2 keeps answering version 1.

## Going back

After a failure the previous daemon comes back only with proof:

1. The replaced binary answers `release-info`, can open the schema the store is
   at now, and has the chat protocol and schema of the app that stays.
2. If the new daemon may have started, it is stopped, the updater takes the
   daemon host lock, and reads the schema again. No migration can commit
   between that check and the restore.

Anything unknown counts as incompatible. Without proof the update is *held*: the
new daemon stays installed and running, the journal keeps its target and the
reason, and approving the same release again finishes it. There is no database
downgrade and no snapshot restore.

The refresh at app startup follows the same rules. In addition, an older app
does not install its bundled daemon over a store it cannot open, a newer
daemon, or an unfinished update.

## Updates by the daemon

The installed daemon looks for a [complete release](releases.md) every 15
minutes, with or without the app. It installs one only on request: the local
server's `install_update` names the version and build that the user approved.
`update_status` tells what is on offer and how the update goes, and
`check_for_update` looks at once. The code is `crates/daemon/src/updates.rs`.

Settings > Updates in the app and [`vtb upgrade`](vtb-guide/upgrade.md) are
clients of these operations and keep no update state of their own, so they
always agree. The daemon refuses a second update while one is unfinished, and
both clients then follow the one that runs.

Which package is fetched depends on the installation. The app records its path
in `desktop-app` in the data directory when it starts, and the daemon then
updates that app and the tools together from the Desktop package. Without that
file it uses the Headless one. A recorded app that is gone stops updates until
it is opened again, or until `vtb-daemon install` replaces the tools.

1. **Stage.** The package is downloaded to `update-staging`, and its size,
   SHA-256 and signature are checked. Every tool has to run and name the
   release, and the daemon has to be exactly the signed one. The journal then
   becomes `claimed`. Nothing installed has changed.
2. **Wait.** The update goes on once no workflow step runs, no chat has a turn,
   an open permission request or a background command, and the app is closed.
   New chats and steps are then held back. The wait survives restarts. The app
   never closes on its own: the user quits it, or chooses "Restart to update",
   which [hands the app over](#closing-and-reopening-the-app).
3. **Install.** `vtb-daemon apply-update` runs outside the service, because the
   service manager ends everything in it: in its own process group on macOS, and
   as the transient unit `vertebrae-update` on Linux. It copies the previous
   tools (`prepared`), replaces the app and the tools with the daemon last
   (`installed`), and restarts the service.
4. **Prove.** Within two starts, the new daemon has to pass the readiness probe
   and also name its release on the local server, where the app and `vtb`
   connect. The update is then `done`.

After a failure the previous app and tools return together, under the rules of
[Going back](#going-back) (`rolled`). Without that proof all new files stay, and
the update is held (`manual`). Each phase can be repeated, so an update that was
interrupted goes on when the daemon starts again. After three interrupted
attempts it goes back.

### Closing and reopening the app

"Restart to update" saves open tabs and drafts, sends `close_app_for_update` and
quits once that succeeds. The daemon refuses while a chat or step runs, and the
app then stays open. Otherwise it holds back new work from that moment and sets
`reopen_app` in the journal. From here the daemon and its `apply-update` process
own the sequence, and nothing of the app keeps running.

| How it ends | The app |
| --- | --- |
| The new daemon proved itself | Opens |
| The previous daemon is back and proved itself the same way | Opens, and shows why the update failed |
| The new files stay, and their daemon proved itself | Opens, and shows why the update is held |
| No daemon proved itself | Stays closed. An alert says why |
| Nothing could be installed, or the app did not close within 30 seconds | Opens with the daemon that kept running |

`reopen_app` is cleared on disk before the app opens, so it opens at most once.
If the process is killed after the update ended and before that, the next daemon
opens the app. If it is killed between the two, the app stays closed.

The opened app leaves a daemon alone that already serves the installed release.

The log of an installation is `update.log` beside the daemon's logs.

If the installing process is killed on macOS after it unloaded the service,
nothing runs until the next login. Run `vtb-daemon install` from a package, or
log in again.

## What the user does

| Situation | Step |
| --- | --- |
| The update failed or was rolled back | Install it again, in Settings > Updates or with `vtb upgrade install` |
| The app stayed closed after an update | Open it, which also starts the daemon. `vtb upgrade status` says how the update ended |
| Installing the app keeps failing | Install the current app by hand and open it. It finishes the update |
| The daemon never becomes ready | Reopen the app to check again. The notice names the log to inspect |
| The daemon held its own update | Nothing if it runs. Otherwise run `vtb-daemon install` from the current package, or open the current app |
| The installed app is older than the store | Install the current app by hand |

Chats are kept in all of these.

## Pointers and older clients

Updaters read `gui-latest-v3.json` and `latest-v3-<target>.json`. Releases are
now [complete bundles](releases.md), which these updaters cannot install, so the
pair and its files stay on the last component release. A publish to the rolling
master channel removes every other file that it did not publish. If that cleanup
stops halfway, the next publish finishes it.

A channel that never had a component release is shown as unavailable in the app.

Updaters from before the `v3` pointers read the unversioned and `v2` ones, which
are no longer published. These apps find no update and cannot be fixed remotely.
Their user installs the current app by hand once:

1. Download `vertebrae-desktop-<version>-<build>-aarch64-apple-darwin.dmg` from the
   [master channel release](https://github.com/CamonZ/vertebrae/releases/tag/channel-master).
2. Quit Vertebrae, open the image and replace the installed app with the one in it.
3. Open the app. It replaces the command line tools and daemon that the old app
   managed, and the new daemon migrates the chat store.

Do not reopen the old app afterwards: it cannot use the migrated store.

## Trusted signing keys

A reader accepts a component manifest or `bundles-v1.json` only when one of the
Ed25519 keys in `TRUSTED_MANIFEST_KEYS` (`crates/installer/src/manifest.rs`)
signed it. The key inside the manifest only selects one of them. Both channels sign with the same
key: the `VTB_UPDATE_PRIVATE_KEY` secret and `VTB_UPDATE_PUBLIC_KEY` variable of
the `master` and `release` GitHub environments. The app bundle has a separate
Tauri key, which this section does not cover.

An installed app trusts only the keys it was built with. If the publisher signs
with a key that app does not have, it refuses every update. To rotate:

1. Generate the new key pair. Add its public key to `TRUSTED_MANIFEST_KEYS` and
   keep the old one. Do not change the GitHub environments yet.
2. Publish that release on both channels, signed with the old key. It is the
   bridge: every app that installs it trusts both keys.
3. Before the first release signed with the new key, move the updater and the
   publisher to a new manifest name. In the same change, make the publisher
   keep the old manifest on the bridge together with the files it names, which
   its cleanup would otherwise remove. An app that skipped the bridge then
   installs it first. Without this step such an app needs a manual install.
4. Replace the secret and the variable in both environments together. The
   publisher refuses a pair that does not match.
5. Remove the old key from the list in a later release, and replace
   `crates/installer/tests/fixtures/published-manifest.json` with a manifest
   signed by the new key.

If the old private key leaked, whoever has it can sign for every app that still
trusts it, so skip the overlap: publish an app that trusts only the new key and
have users **install it by hand**. Installed apps cannot be told to distrust a
key.

## Limits

- Updaters from before the keys were pinned accept a manifest signed by any key
  it carries. They cannot be fixed remotely.
- A detached daemon that no service manager owns is not replaced by an update.
  The check after the restart reports it.
- An update that failed, and whose previous daemon predates `release-info`, is
  always held, even if going back would have worked.
