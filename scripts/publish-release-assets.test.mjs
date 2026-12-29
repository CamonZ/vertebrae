import assert from "node:assert/strict";
import { chmod, mkdir, mkdtemp, readFile, readdir, rm, writeFile, cp } from "node:fs/promises";
import { createPublicKey, generateKeyPairSync, verify } from "node:crypto";
import { join } from "node:path";
import { tmpdir } from "node:os";
import { spawn } from "node:child_process";
import { fileURLToPath } from "node:url";
import test from "node:test";

const scriptsDirectory = fileURLToPath(new URL(".", import.meta.url));

test("publishes only macOS assets and prunes Linux assets from the rolling master channel", async () => {
  const directory = await mkdtemp(join(tmpdir(), "vertebrae-release-assets-"));
  const binDirectory = join(directory, "bin");
  const releaseInput = join(directory, "release-input");
  const logPath = join(directory, "gh.log");
  const signingKeys = testSigningKeys();

  try {
    await mkdir(binDirectory, { recursive: true });
    await mkdir(join(directory, "scripts"), { recursive: true });
    await writeFakeGh(binDirectory);
    await writeReleaseInputs(releaseInput);

    await runPublisher({
      cwd: directory,
      env: {
        GH_LOG: logPath,
        GH_ASSETS:
          "stale-master-asset\ngui-latest.json\nlatest-aarch64-apple-darwin.json\nvtb-1.2.3-build-aarch64-apple-darwin\nlatest-x86_64-unknown-linux-gnu.json",
        GH_TOKEN: "test-token",
        ...signingKeys,
        ARTIFACT_TAG: "channel-master",
        UPDATE_SHA: "abcdef1234567890abcdef1234567890abcdef12",
        UPDATE_CHANNEL: "master",
        CHANNEL_TAG: "channel-master",
        UPDATE_VERSION: "1.2.3",
        UPDATE_BUILD: "build",
        GITHUB_REPOSITORY: "CamonZ/vertebrae",
        PATH: `${binDirectory}:${process.env.PATH}`,
      },
    });

    assert.equal(
      await readFile(join(directory, "gui-assets/vertebrae-gui-darwin-aarch64-1.2.3-build.app.tar.gz"), "utf8"),
      "mac app",
    );
    assert.equal(
      await readFile(join(directory, "gui-assets/vertebrae-gui-darwin-aarch64-1.2.3-build.app.tar.gz.sig"), "utf8"),
      "mac signature\n",
    );

    const manifest = JSON.parse(await readFile(join(directory, "gui-assets/gui-latest.json"), "utf8"));
    assert.deepEqual(manifest.platforms, {
      "darwin-aarch64": {
        url: "https://github.com/CamonZ/vertebrae/releases/download/channel-master/vertebrae-gui-darwin-aarch64-1.2.3-build.app.tar.gz",
        signature: "mac signature",
      },
    });
    assert.deepEqual((await readdir(join(directory, "manifests"))).sort(), [
      "latest-aarch64-apple-darwin.json",
      "latest-v2-aarch64-apple-darwin.json",
      "latest-v3-aarch64-apple-darwin.json",
    ]);
    const componentManifest = JSON.parse(
      await readFile(
        join(directory, "manifests/latest-v3-aarch64-apple-darwin.json"),
        "utf8",
      ),
    );
    assert.equal(
      componentManifest.components.cli.url,
      "https://github.com/CamonZ/vertebrae/releases/download/channel-master/vtb-1.2.3-build-aarch64-apple-darwin",
    );
    assert.equal(
      componentManifest.components.scorer.url,
      "https://github.com/CamonZ/vertebrae/releases/download/channel-master/vtb-scorer-1.2.3-build-aarch64-apple-darwin",
    );

    const masterGhLog = await readFile(logPath, "utf8");
    assert.match(masterGhLog, /release create channel-master/);
    assert.match(masterGhLog, /release delete-asset channel-master stale-master-asset --yes/);
    assert.match(masterGhLog, /release delete-asset channel-master latest-x86_64-unknown-linux-gnu\.json --yes/);
    assertUploadsOnlyMacos(masterGhLog);
    assert.doesNotMatch(
      masterGhLog,
      /release delete-asset channel-master vtb-1\.2\.3-build-aarch64-apple-darwin --yes/,
    );
    assert.doesNotMatch(masterGhLog, /release delete-asset channel-master gui-latest\.json --yes/);
    assert.doesNotMatch(
      masterGhLog,
      /release delete-asset channel-master latest-aarch64-apple-darwin\.json --yes/,
    );

    await runPublisher({
      cwd: directory,
      env: {
        GH_LOG: logPath,
        GH_TOKEN: "test-token",
        ...signingKeys,
        ARTIFACT_TAG: "v1.2.3",
        UPDATE_SHA: "abcdef1234567890abcdef1234567890abcdef12",
        UPDATE_CHANNEL: "release",
        CHANNEL_TAG: "channel-release",
        UPDATE_VERSION: "1.2.3",
        UPDATE_BUILD: "build",
        GITHUB_REPOSITORY: "CamonZ/vertebrae",
        PATH: `${binDirectory}:${process.env.PATH}`,
      },
    });

    const stableManifest = JSON.parse(
      await readFile(join(directory, "gui-assets/gui-latest.json"), "utf8"),
    );
    assert.equal(
      stableManifest.platforms["darwin-aarch64"].url,
      "https://github.com/CamonZ/vertebrae/releases/download/v1.2.3/vertebrae-gui-darwin-aarch64-1.2.3-build.app.tar.gz",
    );
    assert.deepEqual(Object.keys(stableManifest.platforms), ["darwin-aarch64"]);
    const stableGhLog = await readFile(logPath, "utf8");
    assertUploadsOnlyMacos(stableGhLog);
    assert.match(stableGhLog, /release create v1.2.3/);
    assert.match(stableGhLog, /release create channel-release/);
    assert.doesNotMatch(stableGhLog.slice(masterGhLog.length), /release delete-asset/);
  } finally {
    await rm(directory, { recursive: true, force: true });
  }
});

test("publishes when the channel release already exists", async () => {
  const directory = await mkdtemp(join(tmpdir(), "vertebrae-release-assets-"));
  const binDirectory = join(directory, "bin");
  const releaseInput = join(directory, "release-input");
  const logPath = join(directory, "gh.log");
  const signingKeys = testSigningKeys();

  try {
    await mkdir(binDirectory, { recursive: true });
    await mkdir(join(directory, "scripts"), { recursive: true });
    await writeFakeGh(binDirectory);
    await writeReleaseInputs(releaseInput);
    const strayInput = join(releaseInput, "binaries-x86_64-unknown-linux-gnu");
    await mkdir(strayInput);
    await writeFile(join(strayInput, "vtb-1.2.3-build-x86_64-unknown-linux-gnu"), "stray");

    await runPublisher({
      cwd: directory,
      env: {
        GH_LOG: logPath,
        GH_EXISTING_RELEASE: "channel-master",
        GH_TOKEN: "test-token",
        ...signingKeys,
        ARTIFACT_TAG: "channel-master",
        UPDATE_SHA: "abcdef1234567890abcdef1234567890abcdef12",
        UPDATE_CHANNEL: "master",
        CHANNEL_TAG: "channel-master",
        UPDATE_VERSION: "1.2.3",
        UPDATE_BUILD: "build",
        GITHUB_REPOSITORY: "CamonZ/vertebrae",
        PATH: `${binDirectory}:${process.env.PATH}`,
      },
    });

    const ghLog = await readFile(logPath, "utf8");
    assert.equal(ghLog.split("\n")[0], "release view channel-master");
    assertUploadsOnlyMacos(ghLog);
  } finally {
    await rm(directory, { recursive: true, force: true });
  }
});


function testSigningKeys() {
  const { privateKey, publicKey } = generateKeyPairSync("ed25519");
  return {
    VTB_UPDATE_PRIVATE_KEY: privateKey.export({ type: "pkcs8", format: "pem" }),
    VTB_UPDATE_PUBLIC_KEY: publicKey.export({ type: "spki", format: "der" }).toString("base64"),
  };
}

// The two shipped schema 1 verifiers signed the same prefix but used
// different, fixed component lists. Keep this independent of the publisher.
function acceptsLegacyManifest(manifest, components) {
  if (manifest.schema !== 1 || components.some((name) => !manifest.components[name])) return false;
  let payload = `vertebrae-manifest-v1\nschema=1\nchannel=${manifest.channel}\ngenerated_at=${manifest.generated_at}\n`;
  for (const component of components) {
    const artifact = manifest.components[component];
    payload += `vertebrae-artifact-v1\ncomponent=${component}\nversion=${artifact.version}\nbuild=${artifact.build}\ntarget=${artifact.target}\nurl=${artifact.url}\nsha256=${artifact.sha256}\nsize=${artifact.size}\n`;
  }
  const key = createPublicKey({ key: Buffer.from(manifest.public_key, "base64"), type: "spki", format: "der" });
  return verify(null, Buffer.from(payload), key, Buffer.from(manifest.signature, "base64"));
}

test("successive releases publish matching legacy and v2 update metadata", async () => {
  const directory = await mkdtemp(join(tmpdir(), "vertebrae-release-compatibility-"));
  const binDirectory = join(directory, "bin");
  const releaseInput = join(directory, "release-input");
  const store = join(directory, "store");
  const channel = join(store, "channel-master");
  const legacyFour = ["gui", "cli", "daemon", "gate"];
  const legacyFive = [...legacyFour, "scorer"];
  const env = {
    ...testSigningKeys(),
    GH_LOG: join(directory, "gh.log"),
    GH_STORE: store,
    GH_TOKEN: "test-token",
    ARTIFACT_TAG: "channel-master",
    UPDATE_SHA: "abcdef1234567890abcdef1234567890abcdef12",
    UPDATE_CHANNEL: "master",
    CHANNEL_TAG: "channel-master",
    GITHUB_REPOSITORY: "CamonZ/vertebrae",
    PATH: `${binDirectory}:${process.env.PATH}`,
  };
  try {
    await mkdir(binDirectory);
    await mkdir(join(directory, "scripts"));
    await writeFakeGh(binDirectory);

    for (const [version, format, reader, otherReader] of [
      ["1.2.3", "legacy-five", legacyFive, legacyFour],
      ["1.2.4", "", legacyFour, legacyFive],
      ["1.2.5", "", legacyFour, legacyFive],
    ]) {
      await rm(releaseInput, { recursive: true, force: true });
      await writeReleaseInputs(releaseInput, version);
      await runPublisher({
        cwd: directory,
        env: { ...env, UPDATE_VERSION: version, UPDATE_BUILD: "build", VTB_LEGACY_MANIFEST_FORMAT: format },
      });

      const gui = JSON.parse(await readFile(join(channel, "gui-latest.json"), "utf8"));
      for (const pointer of ["gui-latest-v2.json", "gui-latest-v3.json"]) {
        assert.deepEqual(JSON.parse(await readFile(join(channel, pointer), "utf8")), gui);
      }
      assert.equal(gui.version, version);

      const legacy = JSON.parse(await readFile(join(channel, "latest-aarch64-apple-darwin.json"), "utf8"));
      const current = JSON.parse(await readFile(join(channel, "latest-v2-aarch64-apple-darwin.json"), "utf8"));
      assert.equal(legacy.components.gui.url, gui.platforms["darwin-aarch64"].url);
      assert.equal(current.components.gui.url, legacy.components.gui.url);
      assert.equal(current.schema, 2);
      assert.ok(current.components.scorer);
      assert.equal(Boolean(legacy.components.scorer), format === "legacy-five");
      assert.equal(acceptsLegacyManifest(legacy, reader), true);
      assert.equal(acceptsLegacyManifest(legacy, otherReader), false);
      assert.equal(acceptsLegacyManifest(current, reader), false);
      for (const artifact of Object.values(current.components)) {
        await readFile(join(channel, artifact.url.split("/").at(-1)));
      }

      legacy.components.cli.url += "-tampered";
      assert.equal(acceptsLegacyManifest(legacy, reader), false);
    }
  } finally {
    await rm(directory, { recursive: true, force: true });
  }
});

const readJson = async (path) => JSON.parse(await readFile(path, "utf8"));

test("older pointers stay on the last release their updaters can verify", async () => {
  const directory = await mkdtemp(join(tmpdir(), "vertebrae-release-bridge-"));
  const binDirectory = join(directory, "bin");
  const releaseInput = join(directory, "release-input");
  const channel = join(directory, "store/channel-master");
  const env = {
    ...testSigningKeys(),
    GH_LOG: join(directory, "gh.log"),
    GH_STORE: join(directory, "store"),
    GH_TOKEN: "test-token",
    ARTIFACT_TAG: "channel-master",
    UPDATE_SHA: "abcdef1234567890abcdef1234567890abcdef12",
    UPDATE_CHANNEL: "master",
    CHANNEL_TAG: "channel-master",
    UPDATE_BUILD: "build",
    GITHUB_REPOSITORY: "CamonZ/vertebrae",
    PATH: `${binDirectory}:${process.env.PATH}`,
  };
  const publish = async (version, compatibility, fails) => {
    await rm(releaseInput, { recursive: true, force: true });
    await writeReleaseInputs(releaseInput, version, compatibility);
    await runPublisher({ cwd: directory, env: { ...env, UPDATE_VERSION: version }, fails });
  };
  const target = "aarch64-apple-darwin";
  try {
    await mkdir(binDirectory);
    await mkdir(join(directory, "scripts"));
    await writeFakeGh(binDirectory);

    await publish("1.0.0");
    await publish("1.1.0");
    // A client that skips every release after the bridge still goes through it.
    await publish("1.2.0", { storage_schema: 12 });
    await publish("1.3.0", { chat_protocol: 4, storage_schema: 13 });

    for (const [pointers, version] of [
      [[`latest-v3-${target}.json`, "gui-latest-v3.json"], "1.3.0"],
      [[`latest-v2-${target}.json`, "gui-latest-v2.json"], "1.1.0"],
      [[`latest-${target}.json`, "gui-latest.json"], "1.1.0"],
    ]) {
      const [components, gui] = await Promise.all(pointers.map((name) => readJson(join(channel, name))));
      assert.equal(components.components.daemon.version, version);
      assert.equal(gui.version, version);
      for (const { url } of [...Object.values(components.components), ...Object.values(gui.platforms)]) {
        await readFile(join(channel, url.split("/").at(-1)));
      }
    }
    const released = (await readJson(join(channel, `latest-v3-${target}.json`))).components["daemon-release"];
    const document = await readJson(join(channel, released.url.split("/").at(-1)));
    assert.deepEqual([document.chat_protocol, document.storage_schema], [4, 13]);
    const assets = await readdir(channel);
    assert.ok(!assets.some((name) => /1\.[02]\.0/.test(name)), assets.join());

    // Metadata of another build never reaches the channel.
    await publish("1.4.0", { version: "1.3.0" }, /daemon release is 1\.3\.0/);
    await publish("1.4.0", { storage_schema: 0 }, /no valid storage_schema/);
    await publish("1.4.0", { document: 2 }, /unsupported daemon release document/);
    assert.equal((await readJson(join(channel, `latest-v3-${target}.json`))).components.daemon.version, "1.3.0");
  } finally {
    await rm(directory, { recursive: true, force: true });
  }
});

function assertUploadsOnlyMacos(ghLog) {
  const uploads = ghLog.split("\n").filter((command) => command.startsWith("release upload "));
  assert.ok(uploads.length > 0);
  assert.doesNotMatch(uploads.join("\n"), /linux|appimage/i);
}

async function writeFakeGh(binDirectory) {
  await writeFile(
    join(binDirectory, "gh"),
    [
      "#!/usr/bin/env bash",
      "printf '%s\\n' \"$*\" >> \"$GH_LOG\"",
      'if [[ -n "${GH_STORE:-}" ]]; then',
      '  release="$GH_STORE/$3"',
      '  case "$2" in',
      '    create) mkdir -p "$release" ;;',
      '    view) [[ -d "$release" ]] || exit 1',
      '      if [[ "$*" == *"--json assets"* ]]; then ls -1 "$release"; fi ;;',
      '    upload) shift 3',
      '      for upload in "$@"; do',
      '        [[ "$upload" == --* ]] && continue',
      '        file="${upload%%#*}"',
      '        name="${upload#*#}"',
      '        cp "$file" "$release/$(basename "$name")"',
      '      done ;;',
      '    delete-asset) rm "$release/$4" ;;',
      '    download) cp "$release/$5" "$7/$5" ;;',
      '    *) exit 1 ;;',
      '  esac',
      '  exit 0',
      'fi',
      'if [[ "$1" == "release" && "$2" == "view" && "$*" == *"--json assets"* ]]; then',
      '  printf "%s\\n" "${GH_ASSETS:-}"',
      "fi",
      'if [[ "$1" == "release" && "$2" == "view" && "$*" != *"--json assets"* ]]; then',
      '  [[ "${GH_EXISTING_RELEASE:-}" == "$3" ]] || exit 1',
      "fi",
      "",
    ].join("\n"),
  );
  await chmod(join(binDirectory, "gh"), 0o755);
}

async function writeReleaseInputs(releaseInput, version = "1.2.3", compatibility = {}) {
  await mkdir(join(releaseInput, "gui-aarch64-apple-darwin"), { recursive: true });

  await writeFile(join(releaseInput, "gui-aarch64-apple-darwin", `Vertebrae_${version}_arm64.app.tar.gz`), "mac app");
  await writeFile(join(releaseInput, "gui-aarch64-apple-darwin", `Vertebrae_${version}_arm64.app.tar.gz.sig`), "mac signature\n");

  const target = "aarch64-apple-darwin";
  const targetDirectory = join(releaseInput, `binaries-${target}`);
  await mkdir(targetDirectory, { recursive: true });
  await writeFile(join(targetDirectory, `vtb-${version}-build-${target}`), "cli");
  await writeFile(join(targetDirectory, `vtb-daemon-${version}-build-${target}`), "daemon");
  await writeFile(join(targetDirectory, `vtb-gate-${version}-build-${target}`), "gate");
  await writeFile(join(targetDirectory, `vtb-scorer-${version}-build-${target}`), "scorer");
  const daemonRelease = {
    document: 1,
    version,
    build: "build",
    readiness_probe: 1,
    chat_protocol: 3,
    storage_schema: 11,
    ...compatibility,
  };
  await writeFile(join(targetDirectory, `daemon-release-${version}-build-${target}.json`), JSON.stringify(daemonRelease));
}

async function runPublisher({ cwd, env, fails }) {
  await Promise.all([
    cp(join(scriptsDirectory, "publish-release-assets.sh"), join(cwd, "scripts/publish-release-assets.sh"), { recursive: false }),
    cp(join(scriptsDirectory, "create-gui-update-manifest.mjs"), join(cwd, "scripts/create-gui-update-manifest.mjs"), { recursive: false }),
    cp(join(scriptsDirectory, "create-release-manifest.mjs"), join(cwd, "scripts/create-release-manifest.mjs"), { recursive: false }),
  ]);
  await chmod(join(cwd, "scripts/publish-release-assets.sh"), 0o755);

  const child = spawn("bash", ["scripts/publish-release-assets.sh"], {
    cwd,
    env: { ...process.env, ...env },
    stdio: ["ignore", "pipe", "pipe"],
  });
  let stderr = "";
  child.stderr.setEncoding("utf8");
  child.stderr.on("data", (chunk) => { stderr += chunk; });
  const exitCode = await new Promise((resolve, reject) => {
    child.once("error", reject);
    child.once("exit", resolve);
  });
  if (fails) {
    assert.notEqual(exitCode, 0);
    assert.match(stderr, fails);
  } else {
    assert.equal(exitCode, 0, stderr);
  }
}
