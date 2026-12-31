# Update recovery

An update replaces two things that are versioned apart: the app, and the
`vtb-daemon` it talks to. The daemon migrates the chat store when it starts,
and an older daemon cannot open the result. This page says how an update proves
that the right daemon runs, when it may go back, and what a user does when it
cannot finish. The code is in `crates/installer/src/{release,rollback,
update_machine,daemon_probe}.rs`; the model and its evidence are in
[`verification/updater`](../verification/updater/README.md).

## What a daemon says about itself

`vtb-daemon release-info` prints one document without starting anything:

```json
{"document":1,"version":"1.2.3","build":"abc","readiness_probe":1,"chat_protocol":3,"storage_schema":12}
```

The release build runs the built daemon to produce it and publishes it as the
signed `daemon-release` component of the manifest. The updater refuses a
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

## What the user does

| Situation | Step |
| --- | --- |
| The update was held, or the app quit during it | Settings > Updates, install the update again |
| Installing the app keeps failing | Install the current app by hand and open it. It finishes the update |
| The daemon never becomes ready | Reopen the app to check again. The notice names the log to inspect |
| The installed app is older than the store | Install the current app by hand |

Chats are kept in all of these.

## Older clients and skipped releases

Updaters from before this page verify a new daemon with their own chat protocol
and schema, and put their old daemon back when either differs. They cannot be
fixed remotely, so they must never be offered such a release:

- Updaters that know the probe read `latest-v3-<target>.json` and
  `gui-latest-v3.json`. Every release publishes these, so skipping releases
  changes nothing for them.
- The older pointers (`latest-v2-*`, `latest-*`, `gui-latest-v2.json`,
  `gui-latest.json`) are published only while a release has chat protocol 3 and
  schema 11. After that they stay on the last such release, the *bridge*. An
  older client installs the bridge first and continues from there.
  `scripts/publish-release-assets.sh` enforces this and keeps the bridge's
  files on the rolling channel. The operator's rules are in
  [Signed updates and release runners](vtb://artifact/70fb1fe1-a189-4ba3-b8d5-41bbe0686282).
- Until a channel publishes its first release with `v3` pointers, an app that
  knows the probe shows that channel as unavailable.
- A client whose own protocol or schema is older than 3 and 11 cannot verify the
  bridge either. Its user has to **install the current app by hand once**. On
  first start that app installs its own daemon, which migrates the store.

## Trusted signing keys

The updater accepts a component manifest only when one of the Ed25519 keys in
`TRUSTED_MANIFEST_KEYS` (`crates/installer/src/manifest.rs`) signed it. The key
inside the manifest only selects one of them. Both channels sign with the same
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
   publisher to a new pointer version, as was done for `v3`. Leave the old
   pointers on the bridge and keep its files. An app that skipped the bridge
   then installs it first. Without this step such an app needs a manual install.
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
