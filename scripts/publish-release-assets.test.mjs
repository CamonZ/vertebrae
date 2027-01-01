import assert from "node:assert/strict";
import { createHash, createPublicKey, generateKeyPairSync, verify } from "node:crypto";
import { spawn } from "node:child_process";
import { cp, mkdir, mkdtemp, readFile, readdir, rm, writeFile } from "node:fs/promises";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { fileURLToPath } from "node:url";
import test from "node:test";

const scriptsDirectory = fileURLToPath(new URL(".", import.meta.url));

const MACOS = "aarch64-apple-darwin";
const LINUX = "x86_64-unknown-linux-gnu";
const MANIFEST = "bundles-v1.json";
const BUILD = "build";
const DOWNLOADS = "https://github.com/CamonZ/vertebrae/releases/download";

const packages = (version) => [
  `vertebrae-desktop-${version}-${BUILD}-${MACOS}.dmg`,
  `vertebrae-headless-${version}-${BUILD}-${MACOS}.tar.gz`,
  `vertebrae-headless-${version}-${BUILD}-${LINUX}.tar.gz`,
];

// The last release that installed Desktop updaters can read.
const V3_POINTERS = ["gui-latest-v3.json", `latest-v3-${MACOS}.json`];
const V3_GUI = "vertebrae-gui-darwin-aarch64-1.0.0-old.app.tar.gz";
const V3_FILES = [
  V3_GUI,
  ...["vtb", "vtb-daemon", "vtb-gate", "vtb-scorer"].map((name) => `${name}-1.0.0-old-${MACOS}`),
  `daemon-release-1.0.0-old-${MACOS}.json`,
];
const OBSOLETE = ["latest-x86_64-unknown-linux-gnu.json", `vtb-0.9.0-older-${MACOS}`, ...packages("1.1.0")];

const sorted = (...names) => names.flat().sort();
const readJson = async (path) => JSON.parse(await readFile(path, "utf8"));

// What a reader of the manifest checks, written from docs/releases.md instead
// of the publisher's code.
async function assertServesRelease({ store, publicKey }, { channel, tag }, version) {
  const manifest = await readJson(join(store, `channel-${channel}`, MANIFEST));
  const key = createPublicKey({ key: Buffer.from(publicKey, "base64"), type: "spki", format: "der" });
  const signed = (payload, signature) => verify(null, Buffer.from(payload), key, Buffer.from(signature, "base64"));

  const { daemon, bundles } = manifest;
  assert.equal(manifest.version, version);
  assert.ok(signed(
    JSON.stringify([
      "vertebrae-bundles-v1", 1, channel, version, BUILD, manifest.generated_at, publicKey,
      [daemon.readiness_probe, daemon.chat_protocol, daemon.storage_schema],
      bundles.map((bundle) => [bundle.distribution, bundle.target, bundle.url, bundle.sha256, bundle.size, bundle.signature]),
    ]),
    manifest.signature,
  ));

  assert.deepEqual(
    bundles.map(({ distribution, target }) => [distribution, target]),
    [["desktop", MACOS], ["headless", MACOS], ["headless", LINUX]],
  );
  assert.deepEqual(bundles.map(({ url }) => url), packages(version).map((name) => `${DOWNLOADS}/${tag}/${name}`));

  for (const { distribution, target, url, sha256, size, signature } of bundles) {
    const bytes = await readFile(join(store, url.slice(DOWNLOADS.length)));
    assert.equal(size, bytes.length);
    assert.equal(sha256, createHash("sha256").update(bytes).digest("hex"));
    assert.ok(signed(
      `vertebrae-artifact-v1\ncomponent=${distribution}\nversion=${version}\nbuild=${BUILD}\ntarget=${target}\nurl=${url}\nsha256=${sha256}\nsize=${size}\n`,
      signature,
    ));
  }
  return manifest;
}

const MASTER = { channel: "master", tag: "channel-master" };

async function seedV3Release(store, extra = []) {
  const directory = join(store, MASTER.tag);
  await mkdir(directory, { recursive: true });
  for (const name of [...V3_FILES, ...extra]) await writeFile(join(directory, name), `old ${name}`);

  const url = (name) => `${DOWNLOADS}/${MASTER.tag}/${name}`;
  const components = Object.fromEntries(V3_FILES.map((name, index) => [`component-${index}`, { url: url(name) }]));
  await writeFile(join(directory, V3_POINTERS[0]), JSON.stringify({ platforms: { "darwin-aarch64": { url: url(V3_GUI) } } }));
  await writeFile(join(directory, V3_POINTERS[1]), JSON.stringify({ components }));

  const names = [...V3_FILES, ...V3_POINTERS];
  const read = () => Promise.all(names.map((name) => readFile(join(directory, name), "utf8")));
  const before = await read();
  return async () => assert.deepEqual(await read(), before);
}

async function withReleases(run) {
  const directory = await mkdtemp(join(tmpdir(), "vertebrae-release-"));
  const store = join(directory, "store");
  const calls = join(directory, "gh.calls");
  const keys = signingKeys();

  const publish = async (version, { release = MASTER, daemon = {}, without, failAt = 0, env = {}, fails } = {}) => {
    await writeReleaseBundles(join(directory, "release-bundles"), version, daemon);
    if (without) await rm(join(directory, "release-bundles", without));
    await rm(calls, { force: true });

    const child = spawn("bash", ["scripts/publish-release-assets.sh"], {
      cwd: directory,
      env: {
        ...process.env,
        ...keys,
        GH_STORE: store,
        GH_CALLS: calls,
        GH_FAIL_AT: String(failAt),
        GH_TOKEN: "test-token",
        ARTIFACT_TAG: release.tag,
        CHANNEL_TAG: `channel-${release.channel}`,
        UPDATE_CHANNEL: release.channel,
        UPDATE_SHA: "abcdef1234567890abcdef1234567890abcdef12",
        UPDATE_VERSION: version,
        UPDATE_BUILD: BUILD,
        GITHUB_REPOSITORY: "CamonZ/vertebrae",
        PATH: `${join(directory, "bin")}:${process.env.PATH}`,
        ...env,
      },
      stdio: ["ignore", "ignore", "pipe"],
    });
    let stderr = "";
    child.stderr.setEncoding("utf8");
    child.stderr.on("data", (chunk) => { stderr += chunk; });
    const exitCode = await new Promise((resolve, reject) => {
      child.once("error", reject);
      child.once("close", resolve);
    });

    if (fails) {
      assert.notEqual(exitCode, 0);
      assert.match(stderr, fails);
    } else {
      assert.equal(exitCode, 0, stderr);
    }
    return (await readFile(calls, "utf8").catch(() => "")).split("\n").length - 1;
  };
  const assets = async (tag) => (await readdir(join(store, tag))).sort();

  try {
    await mkdir(store);
    await mkdir(join(directory, "scripts"));
    for (const name of ["publish-release-assets.sh", "create-bundle-manifest.mjs"]) {
      await cp(join(scriptsDirectory, name), join(directory, "scripts", name));
    }
    await writeFakeGh(join(directory, "bin"));
    return await run({ store, publicKey: keys.VTB_UPDATE_PUBLIC_KEY, publish, assets });
  } finally {
    await rm(directory, { recursive: true, force: true });
  }
}

test("a stable release holds the three packages and its channel points to them", async () => {
  await withReleases(async (releases) => {
    const release = { channel: "release", tag: "v1.2.3" };
    await releases.publish("1.2.3", { release });

    const manifest = await assertServesRelease(releases, release, "1.2.3");
    assert.deepEqual(manifest.daemon, { readiness_probe: 1, chat_protocol: 3, storage_schema: 11 });
    assert.deepEqual(await releases.assets("v1.2.3"), sorted(MANIFEST, packages("1.2.3")));
    assert.deepEqual(await releases.assets("channel-release"), [MANIFEST]);

    // A published version never changes.
    await releases.publish("1.2.3", { release, fails: /already exists/ });
    await assertServesRelease(releases, release, "1.2.3");

    const next = { channel: "release", tag: "v1.3.0" };
    await releases.publish("1.3.0", { release: next });
    await assertServesRelease(releases, next, "1.3.0");
    assert.deepEqual(await releases.assets("v1.2.3"), sorted(MANIFEST, packages("1.2.3")));
  });
});

test("the first master release creates the channel and the next one replaces its packages", async () => {
  await withReleases(async (releases) => {
    for (const version of ["1.2.0", "1.3.0"]) {
      await releases.publish(version);
      await assertServesRelease(releases, MASTER, version);
      assert.deepEqual(await releases.assets(MASTER.tag), sorted(MANIFEST, packages(version)));
    }
  });
});

test("a publish stopped at any step leaves a complete release and the v3 release, and a retry finishes it", async () => {
  const current = sorted(MANIFEST, packages("1.3.0"), V3_FILES, V3_POINTERS);
  const interrupt = (failAt) => withReleases(async (releases) => {
    await seedV3Release(releases.store);
    await releases.publish("1.2.0");
    const assertV3Unchanged = await seedV3Release(releases.store, OBSOLETE);

    const steps = await releases.publish("1.3.0", failAt ? { failAt, fails: /injected failure/ } : {});
    const { version } = await readJson(join(releases.store, MASTER.tag, MANIFEST));
    assert.ok(["1.2.0", "1.3.0"].includes(version));
    await assertServesRelease(releases, MASTER, version);
    await assertV3Unchanged();

    if (failAt) await releases.publish("1.3.0");
    await assertServesRelease(releases, MASTER, "1.3.0");
    await assertV3Unchanged();
    assert.deepEqual(await releases.assets(MASTER.tag), current);
    return steps;
  });

  const steps = await interrupt(0);
  assert.ok(steps > packages("").length + OBSOLETE.length);
  await Promise.all(Array.from({ length: steps }, (_, step) => interrupt(step + 1)));
});

test("an incomplete, inconsistent or wrongly signed release never reaches GitHub", async () => {
  await withReleases(async (releases) => {
    await releases.publish("1.2.0");
    const before = await releases.assets(MASTER.tag);
    const refused = async (options) => assert.equal(await releases.publish("1.3.0", options), 0);

    for (const without of packages("1.3.0")) await refused({ without, fails: /ENOENT/ });
    for (const target of [MACOS, LINUX]) {
      await refused({ without: `daemon-release-${target}.json`, fails: /ENOENT/ });
      await refused({ daemon: { [target]: { version: "1.2.9" } }, fails: /daemon release is 1\.2\.9/ });
      await refused({ daemon: { [target]: { build: "other" } }, fails: /daemon release is 1\.3\.0 \(other\)/ });
      await refused({ daemon: { [target]: { document: 2 } }, fails: /unsupported daemon release document/ });
      await refused({ daemon: { [target]: { storage_schema: 0 } }, fails: /no valid storage_schema/ });
      await refused({ daemon: { [target]: { chat_protocol: 4 } }, fails: /differ between targets/ });
    }
    const { VTB_UPDATE_PUBLIC_KEY } = signingKeys();
    await refused({ env: { VTB_UPDATE_PUBLIC_KEY }, fails: /matching Ed25519 key pair/ });

    assert.deepEqual(await releases.assets(MASTER.tag), before);
    await assertServesRelease(releases, MASTER, "1.2.0");
  });
});

function signingKeys() {
  const { privateKey, publicKey } = generateKeyPairSync("ed25519");
  return {
    VTB_UPDATE_PRIVATE_KEY: privateKey.export({ type: "pkcs8", format: "pem" }),
    VTB_UPDATE_PUBLIC_KEY: publicKey.export({ type: "spki", format: "der" }).toString("base64"),
  };
}

async function writeReleaseBundles(directory, version, daemon) {
  await rm(directory, { recursive: true, force: true });
  await mkdir(directory);
  for (const name of packages(version)) await writeFile(join(directory, name), `contents of ${name}`);
  for (const target of [MACOS, LINUX]) {
    await writeFile(join(directory, `daemon-release-${target}.json`), JSON.stringify({
      document: 1,
      version,
      build: BUILD,
      readiness_probe: 1,
      chat_protocol: 3,
      storage_schema: 11,
      ...daemon[target],
    }));
  }
}

// Releases are folders below GH_STORE. Every download and change of a single
// asset or release is one step, and step GH_FAIL_AT fails before it happens.
async function writeFakeGh(directory) {
  await mkdir(directory);
  await writeFile(join(directory, "gh"), `#!/usr/bin/env bash
set -euo pipefail
command=$2
release="$GH_STORE/$3"
shift 3

step() {
  echo "$command $*" >> "$GH_CALLS"
  if [[ "$(wc -l < "$GH_CALLS")" -eq "$GH_FAIL_AT" ]]; then
    echo "injected failure" >&2
    exit 1
  fi
}

case "$command" in
  create)
    step
    [[ ! -d "$release" ]] || { echo "release already exists" >&2; exit 1; }
    mkdir "$release" ;;
  view)
    [[ -d "$release" ]] || exit 1
    if [[ "$*" == *"--json assets"* ]]; then ls -1 "$release"; fi ;;
  download)
    step
    [[ "$1 $3" == "--pattern --dir" ]]
    cp "$release/$2" "$4/" ;;
  upload)
    for file in "$@"; do
      [[ "$file" != --* ]] || continue
      step "$file"
      if [[ " $* " != *" --clobber "* && -e "$release/$(basename "$file")" ]]; then
        echo "asset already exists" >&2
        exit 1
      fi
      cp "$file" "$release/"
    done ;;
  delete-asset)
    step "$1"
    rm "$release/$1" ;;
  *) exit 1 ;;
esac
`, { mode: 0o755 });
}
