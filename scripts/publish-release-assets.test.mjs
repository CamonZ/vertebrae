import assert from "node:assert/strict";
import { chmod, mkdir, mkdtemp, readFile, readdir, rm, writeFile, cp } from "node:fs/promises";
import { createHash, createPublicKey, generateKeyPairSync, verify } from "node:crypto";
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
          "stale-master-asset\ngui-latest-v3.json\nlatest-v3-aarch64-apple-darwin.json\nvtb-1.2.3-build-aarch64-apple-darwin\nlatest-x86_64-unknown-linux-gnu.json",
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

    const manifest = JSON.parse(await readFile(join(directory, "gui-assets/gui-latest-v3.json"), "utf8"));
    assert.deepEqual(manifest.platforms, {
      "darwin-aarch64": {
        url: "https://github.com/CamonZ/vertebrae/releases/download/channel-master/vertebrae-gui-darwin-aarch64-1.2.3-build.app.tar.gz",
        signature: "mac signature",
      },
    });
    assert.deepEqual(await readdir(join(directory, "manifests")), ["latest-v3-aarch64-apple-darwin.json"]);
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
    assert.doesNotMatch(masterGhLog, /release delete-asset channel-master gui-latest-v3\.json --yes/);
    assert.doesNotMatch(
      masterGhLog,
      /release delete-asset channel-master latest-v3-aarch64-apple-darwin\.json --yes/,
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
      await readFile(join(directory, "gui-assets/gui-latest-v3.json"), "utf8"),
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

const target = "aarch64-apple-darwin";
const componentPointer = `latest-v3-${target}.json`;
const guiPointer = "gui-latest-v3.json";
const readJson = async (path) => JSON.parse(await readFile(path, "utf8"));

function releaseAssets(version, build = "build") {
  const gui = `vertebrae-gui-darwin-aarch64-${version}-${build}.app.tar.gz`;
  return [
    ...["vtb", "vtb-daemon", "vtb-gate", "vtb-scorer"].map((name) => `${name}-${version}-${build}-${target}`),
    `daemon-release-${version}-${build}-${target}.json`,
    gui,
    `${gui}.sig`,
  ];
}

// What a shipped v3 updater checks, written from its contract instead of the
// publisher's code: the signed list, then every download against its entry.
async function assertServesRelease(channel, version, publicKey) {
  const manifest = await readJson(join(channel, componentPointer));
  const key = createPublicKey({ key: Buffer.from(publicKey, "base64"), type: "spki", format: "der" });
  const signed = (payload, signature) => verify(null, Buffer.from(payload), key, Buffer.from(signature, "base64"));
  const names = ["cli", "daemon", "daemon-release", "gate", "gui", "scorer"];
  const entries = names.map((name) => {
    const entry = manifest.components[name];
    return [name, entry.version, entry.build, entry.target, entry.url, entry.sha256, entry.size, entry.signature, entry.public_key];
  });

  assert.equal(manifest.schema, 2);
  assert.equal(manifest.public_key, publicKey);
  assert.deepEqual(Object.keys(manifest.components).sort(), names);
  assert.ok(signed(
    JSON.stringify(["vertebrae-manifest-v2", 2, "master", manifest.generated_at, publicKey, entries]),
    manifest.signature,
  ));

  for (const [name, entry] of Object.entries(manifest.components)) {
    const bytes = await readFile(join(channel, entry.url.split("/").at(-1)));
    assert.equal(entry.version, version);
    assert.equal(entry.size, bytes.length);
    assert.equal(entry.sha256, createHash("sha256").update(bytes).digest("hex"));
    assert.ok(signed(
      `vertebrae-artifact-v1\ncomponent=${name}\nversion=${version}\nbuild=${entry.build}\ntarget=${target}\nurl=${entry.url}\nsha256=${entry.sha256}\nsize=${entry.size}\n`,
      entry.signature,
    ));
  }

  const gui = await readJson(join(channel, guiPointer));
  const { url, signature } = gui.platforms["darwin-aarch64"];
  assert.equal(gui.version, version);
  assert.equal(url, manifest.components.gui.url);
  assert.equal(signature, (await readFile(join(channel, `${url.split("/").at(-1)}.sig`), "utf8")).trim());
}

async function withMasterChannel(run) {
  const directory = await mkdtemp(join(tmpdir(), "vertebrae-release-channel-"));
  const binDirectory = join(directory, "bin");
  const releaseInput = join(directory, "release-input");
  const store = join(directory, "store");
  const env = {
    ...testSigningKeys(),
    GH_LOG: join(directory, "gh.log"),
    GH_STORE: store,
    GH_TOKEN: "test-token",
    ARTIFACT_TAG: "channel-master",
    UPDATE_SHA: "abcdef1234567890abcdef1234567890abcdef12",
    UPDATE_CHANNEL: "master",
    CHANNEL_TAG: "channel-master",
    UPDATE_BUILD: "build",
    GITHUB_REPOSITORY: "CamonZ/vertebrae",
    PATH: `${binDirectory}:${process.env.PATH}`,
  };
  const publish = async (version, { compatibility, fails, failDelete = "" } = {}) => {
    await rm(releaseInput, { recursive: true, force: true });
    await writeReleaseInputs(releaseInput, version, compatibility);
    await runPublisher({
      cwd: directory,
      env: { ...env, UPDATE_VERSION: version, GH_FAIL_DELETE: failDelete },
      fails,
    });
  };

  try {
    await mkdir(binDirectory);
    await mkdir(join(directory, "scripts"));
    await writeFakeGh(binDirectory);
    await run({ channel: join(store, "channel-master"), publicKey: env.VTB_UPDATE_PUBLIC_KEY, publish });
  } finally {
    await rm(directory, { recursive: true, force: true });
  }
}

test("a mixed channel converges on the current release, also after an interrupted cleanup", async () => {
  const bridge = releaseAssets("0.1.0-build.589", "7e87cdfe");
  const previous = releaseAssets("0.1.0-build.599", "cc097cd0");
  const olderPointers = ["gui-latest.json", "gui-latest-v2.json", `latest-${target}.json`, `latest-v2-${target}.json`];
  const mixed = [...bridge, ...previous, ...olderPointers, guiPointer, componentPointer];
  const version = "0.1.0-build.600";
  const current = [...releaseAssets(version), guiPointer, componentPointer].sort();

  // Stopping at each obsolete asset covers every partial cleanup.
  await Promise.all(["", ...bridge, ...previous, ...olderPointers].map((failDelete) =>
    withMasterChannel(async ({ channel, publicKey, publish }) => {
      await mkdir(channel, { recursive: true });
      for (const name of mixed) await writeFile(join(channel, name), `old ${name}`);

      if (failDelete) {
        await publish(version, { failDelete, fails: /could not delete/ });
        assert.ok((await readdir(channel)).includes(failDelete));
        await assertServesRelease(channel, version, publicKey);
      }

      for (let repeat = 0; repeat < 2; repeat += 1) {
        await publish(version);
        assert.deepEqual((await readdir(channel)).sort(), current);
        await assertServesRelease(channel, version, publicKey);
      }
    }),
  ));
});

test("every release moves the channel whatever daemon it ships, and bad daemon metadata does not", async () => {
  await withMasterChannel(async ({ channel, publicKey, publish }) => {
    for (const [version, compatibility] of [
      ["1.0.0", { chat_protocol: 3, storage_schema: 11 }],
      ["1.1.0", { chat_protocol: 3, storage_schema: 12 }],
      ["1.2.0", { chat_protocol: 4, storage_schema: 13 }],
    ]) {
      await publish(version, { compatibility });
      await assertServesRelease(channel, version, publicKey);
      assert.deepEqual((await readdir(channel)).sort(), [...releaseAssets(version), guiPointer, componentPointer].sort());

      const document = await readJson(join(channel, `daemon-release-${version}-build-${target}.json`));
      assert.deepEqual([document.chat_protocol, document.storage_schema], Object.values(compatibility));
    }

    // Metadata of another build never reaches the channel.
    await publish("1.4.0", { compatibility: { version: "1.3.0" }, fails: /daemon release is 1\.3\.0/ });
    await publish("1.4.0", { compatibility: { storage_schema: 0 }, fails: /no valid storage_schema/ });
    await publish("1.4.0", { compatibility: { document: 2 }, fails: /unsupported daemon release document/ });
    await assertServesRelease(channel, "1.2.0", publicKey);
  });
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
      '    delete-asset)',
      '      if [[ "$4" == "${GH_FAIL_DELETE:-}" ]]; then echo "could not delete $4" >&2; exit 1; fi',
      '      rm "$release/$4" ;;',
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
