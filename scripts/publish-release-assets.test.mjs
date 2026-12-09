import assert from "node:assert/strict";
import { chmod, mkdir, mkdtemp, readFile, rm, writeFile, cp } from "node:fs/promises";
import { generateKeyPairSync } from "node:crypto";
import { join } from "node:path";
import { tmpdir } from "node:os";
import { spawn } from "node:child_process";
import { fileURLToPath } from "node:url";
import test from "node:test";

const scriptsDirectory = fileURLToPath(new URL(".", import.meta.url));

test("publishes a Tauri Linux AppImage and keeps the GUI manifest compatible", async () => {
  const directory = await mkdtemp(join(tmpdir(), "vertebrae-release-assets-"));
  const binDirectory = join(directory, "bin");
  const releaseInput = join(directory, "release-input");
  const logPath = join(directory, "gh.log");
  const privateKey = generateKeyPairSync("rsa", { modulusLength: 2048 }).privateKey
    .export({ type: "pkcs8", format: "pem" });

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
          "stale-master-asset\ngui-latest.json\nlatest-x86_64-unknown-linux-gnu.json\nvtb-1.2.3-build-x86_64-unknown-linux-gnu",
        GH_TOKEN: "test-token",
        VTB_UPDATE_PRIVATE_KEY: privateKey,
        VTB_UPDATE_PUBLIC_KEY: "test-public-key",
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
      await readFile(join(directory, "gui-assets/vertebrae-gui-linux-x86_64-1.2.3-build.AppImage"), "utf8"),
      "linux app",
    );
    assert.equal(
      await readFile(join(directory, "gui-assets/vertebrae-gui-linux-x86_64-1.2.3-build.AppImage.sig"), "utf8"),
      "linux signature\n",
    );
    assert.equal(
      await readFile(join(directory, "gui-assets/vertebrae-gui-darwin-aarch64-1.2.3-build.app.tar.gz"), "utf8"),
      "mac app",
    );

    const manifest = JSON.parse(await readFile(join(directory, "gui-assets/gui-latest.json"), "utf8"));
    assert.equal(
      manifest.platforms["linux-x86_64"].url,
      "https://github.com/CamonZ/vertebrae/releases/download/channel-master/vertebrae-gui-linux-x86_64-1.2.3-build.AppImage",
    );
    assert.equal(manifest.platforms["linux-x86_64"].signature, "linux signature");
    const componentManifest = JSON.parse(
      await readFile(
        join(directory, "manifests/latest-x86_64-unknown-linux-gnu.json"),
        "utf8",
      ),
    );
    assert.equal(
      componentManifest.components.cli.url,
      "https://github.com/CamonZ/vertebrae/releases/download/channel-master/vtb-1.2.3-build-x86_64-unknown-linux-gnu",
    );
    assert.equal(
      componentManifest.components.scorer.url,
      "https://github.com/CamonZ/vertebrae/releases/download/channel-master/vtb-scorer-1.2.3-build-x86_64-unknown-linux-gnu",
    );

    const masterGhLog = await readFile(logPath, "utf8");
    assert.match(masterGhLog, /release create channel-master/);
    assert.match(masterGhLog, /release delete-asset channel-master stale-master-asset --yes/);
    assert.doesNotMatch(
      masterGhLog,
      /release delete-asset channel-master vtb-1\.2\.3-build-x86_64-unknown-linux-gnu --yes/,
    );
    assert.doesNotMatch(masterGhLog, /release delete-asset channel-master gui-latest\.json --yes/);
    assert.doesNotMatch(
      masterGhLog,
      /release delete-asset channel-master latest-x86_64-unknown-linux-gnu\.json --yes/,
    );

    await runPublisher({
      cwd: directory,
      env: {
        GH_LOG: logPath,
        GH_TOKEN: "test-token",
        VTB_UPDATE_PRIVATE_KEY: privateKey,
        VTB_UPDATE_PUBLIC_KEY: "test-public-key",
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
      stableManifest.platforms["linux-x86_64"].url,
      "https://github.com/CamonZ/vertebrae/releases/download/v1.2.3/vertebrae-gui-linux-x86_64-1.2.3-build.AppImage",
    );
    const stableGhLog = await readFile(logPath, "utf8");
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
  const privateKey = generateKeyPairSync("rsa", { modulusLength: 2048 }).privateKey
    .export({ type: "pkcs8", format: "pem" });

  try {
    await mkdir(binDirectory, { recursive: true });
    await mkdir(join(directory, "scripts"), { recursive: true });
    await writeFakeGh(binDirectory);
    await writeReleaseInputs(releaseInput);

    await runPublisher({
      cwd: directory,
      env: {
        GH_LOG: logPath,
        GH_EXISTING_RELEASE: "channel-master",
        GH_TOKEN: "test-token",
        VTB_UPDATE_PRIVATE_KEY: privateKey,
        VTB_UPDATE_PUBLIC_KEY: "test-public-key",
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

    const ghCommands = (await readFile(logPath, "utf8")).trim().split("\n");
    assert.equal(ghCommands[0], "release view channel-master");
  } finally {
    await rm(directory, { recursive: true, force: true });
  }
});

async function writeFakeGh(binDirectory) {
  await writeFile(
    join(binDirectory, "gh"),
    [
      "#!/usr/bin/env bash",
      "printf '%s\\n' \"$*\" >> \"$GH_LOG\"",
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

async function writeReleaseInputs(releaseInput) {
  await mkdir(join(releaseInput, "gui-aarch64-apple-darwin"), { recursive: true });
  await mkdir(join(releaseInput, "gui-x86_64-unknown-linux-gnu"), { recursive: true });

  await writeFile(join(releaseInput, "gui-aarch64-apple-darwin", "Vertebrae_1.2.3_arm64.app.tar.gz"), "mac app");
  await writeFile(join(releaseInput, "gui-aarch64-apple-darwin", "Vertebrae_1.2.3_arm64.app.tar.gz.sig"), "mac signature\n");
  await writeFile(join(releaseInput, "gui-x86_64-unknown-linux-gnu", "Vertebrae_1.2.3_amd64.AppImage"), "linux app");
  await writeFile(join(releaseInput, "gui-x86_64-unknown-linux-gnu", "Vertebrae_1.2.3_amd64.AppImage.sig"), "linux signature\n");

  for (const target of [
    "aarch64-apple-darwin",
    "x86_64-unknown-linux-gnu",
  ]) {
    const targetDirectory = join(releaseInput, `binaries-${target}`);
    await mkdir(targetDirectory, { recursive: true });
    await writeFile(join(targetDirectory, `vtb-1.2.3-build-${target}`), "cli");
    await writeFile(join(targetDirectory, `vtb-daemon-1.2.3-build-${target}`), "daemon");
    await writeFile(join(targetDirectory, `vtb-gate-1.2.3-build-${target}`), "gate");
    await writeFile(join(targetDirectory, `vtb-scorer-1.2.3-build-${target}`), "scorer");
  }
}

async function runPublisher({ cwd, env }) {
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
  assert.equal(exitCode, 0, stderr);
}
