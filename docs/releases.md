# Releases

A release is one version in two complete distributions, published on GitHub
Releases. Both contain `vtb`, `vtb-daemon`, `vtb-gate` and `vtb-scorer`. Only
Desktop contains the GUI. Tools are never published on their own.

| Package | Contents |
| --- | --- |
| `vertebrae-desktop-<version>-<build>-aarch64-apple-darwin.dmg` | `Vertebrae.app`, with the tools in `Contents/MacOS` |
| `vertebrae-headless-<version>-<build>-aarch64-apple-darwin.tar.gz` | The tools and licenses in one folder named like the archive |
| `vertebrae-headless-<version>-<build>-x86_64-unknown-linux-gnu.tar.gz` | The same for Linux |

There are no Linux ARM, Linux Desktop or Intel macOS releases. The Linux tools
are built on Ubuntu 24.04. They need glibc 2.39 or newer, OpenSSL 3 and libstdc++,
and no display libraries.

Open the Desktop image and copy the app. Headless installs itself with one command,
`vtb-daemon install` in the unpacked folder; see
[Install without the GUI](SACRUM_CONFIG.md#install-without-the-gui). It always installs
all four tools. The code is in `crates/installer/src/bundle.rs`.

## Where they are

| Channel | Packages | Current manifest |
| --- | --- | --- |
| `master`, every push | `channel-master`, replaced by each publish | `channel-master` |
| `release`, every `vX.Y.Z` tag | The release of that tag, never changed | `channel-release`, and a copy beside the packages |

## Signed manifest

`bundles-v1.json` describes the release that a channel offers:

```json
{
  "schema": 1,
  "channel": "master",
  "version": "0.1.0-build.700",
  "build": "0a1b2c3d",
  "generated_at": "2027-01-01T00:00:00.000Z",
  "daemon": { "readiness_probe": 1, "chat_protocol": 3, "storage_schema": 12 },
  "bundles": [
    {
      "distribution": "headless",
      "target": "x86_64-unknown-linux-gnu",
      "url": "https://github.com/…",
      "sha256": "…",
      "size": 1,
      "signature": "…"
    }
  ],
  "public_key": "…",
  "signature": "…"
}
```

`bundles` always has the three packages. `daemon` is what `vtb-daemon
release-info` printed on both targets, without its identity;
[Update recovery](update-recovery.md) says what an updater decides from it.

Signatures are base64 Ed25519 by a key in `TRUSTED_MANIFEST_KEYS`. Never trust
`public_key` by itself: it only selects one of them.

- The manifest signature covers the compact UTF-8 JSON array
  `["vertebrae-bundles-v1", schema, channel, version, build, generated_at,
  public_key, [readiness_probe, chat_protocol, storage_schema], bundles]`, where
  each bundle is `[distribution, target, url, sha256, size, signature]` in the
  order of the manifest.
- A bundle signature covers the same text as the component artifacts of the v3
  manifest (`signature_payload` in `crates/installer/src/manifest.rs`), with the
  distribution as `component`.

Readers ignore fields they do not know, which are not signed. Any other change
needs a new file name.

## How a release is made

`.github/workflows/release.yml` builds each target once, then publishes:

1. `scripts/build-release-binaries.sh` builds the four tools. On macOS, Tauri
   puts them in the app, signs and notarizes it, and makes the DMG.
2. `scripts/package-release-bundles.sh` collects the packages. Headless for
   macOS uses the signed tools from the app.
3. `scripts/check-release-bundle.sh` opens each package on its own platform and
   checks its contents, the architecture, and the version that every tool reports.
4. `scripts/publish-release-assets.sh` signs the manifest, uploads the packages
   and then moves the channel. Nothing is uploaded when a package is missing or
   the daemons disagree. A publish that stops halfway leaves the channel on a
   complete release, and running it again finishes it.

## Installed Desktop apps

Desktop apps up to now update themselves from `gui-latest-v3.json` and
`latest-v3-aarch64-apple-darwin.json`. They download each tool on its own, so
they cannot read a bundle, and a v3 manifest cannot name one.

The publisher therefore never moves or removes the v3 pointers on
`channel-master`, nor the files they name. They stay on the last component
release. An installed app keeps working, can still install that release, and
reports no newer one. To get a bundle release, install the Desktop DMG by hand.

The Desktop app in a bundle still has the v3 updater, which does not find newer
bundles. Its daemon does, and
[installs them on request](update-recovery.md#updates-by-the-daemon). Remove the v3 pointers and files only
when no supported app reads them.
