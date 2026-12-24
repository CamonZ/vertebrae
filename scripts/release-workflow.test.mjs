import assert from "node:assert/strict";
import { execFile, execFileSync } from "node:child_process";
import { createServer } from "node:http";
import { mkdtemp, readFile, rm, writeFile } from "node:fs/promises";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { promisify } from "node:util";
import test from "node:test";

const execFileAsync = promisify(execFile);
const workflowPath = new URL("../.github/workflows/release.yml", import.meta.url);
const releaseAssetUrl =
  "https://github.com/${{ github.repository }}/releases/download/channel-master/latest-x86_64-unknown-linux-gnu.json";

test("fetches the master manifest through a release-asset redirect", async () => {
  const workflow = await readFile(workflowPath, "utf8");
  const fetchCommand = extractMasterManifestFetch(workflow);
  const { server, url } = await startRedirectServer();

  try {
    assert.ok(
      fetchCommand.split(/\s+/).includes("--location"),
      "the fetch command must follow release-asset redirects",
    );
    assert.ok(
      fetchCommand.includes(JSON.stringify(releaseAssetUrl)),
      "the fetch command must use the master release asset URL",
    );
    const redirectedCommand = fetchCommand.replace(
      JSON.stringify(releaseAssetUrl),
      JSON.stringify(url),
    );
    const { stdout } = await execFileAsync(
      "bash",
      ["-c", `set -euo pipefail\n${redirectedCommand}`],
      { encoding: "utf8" },
    );

    assert.equal(
      stdout,
      '{"components":{"gui":{"version":"0.1.0-build.18"}}}\n',
    );
  } finally {
    await closeServer(server);
  }
});

test("resolves linux/amd64 digest from both single-object and OCI index manifests", async () => {
  const workflow = await readFile(workflowPath, "utf8");
  const jqFilter = workflow.match(/digest="\$\(jq -er '([\s\S]*?)' "\$manifest"\)"/)?.[1];
  assert.ok(jqFilter, "the release workflow must extract the linux-image digest with jq");

  const expectedDigest = "sha256:" + "a".repeat(64);
  const singleObject = JSON.stringify({
    Descriptor: { digest: expectedDigest, platform: { os: "linux", architecture: "amd64" } },
  });
  const ociIndexArray = JSON.stringify([
    {
      Descriptor: { digest: "sha256:" + "0".repeat(64), platform: { os: "unknown", architecture: "unknown" } },
    },
    {
      Descriptor: { digest: expectedDigest, platform: { os: "linux", architecture: "amd64" } },
    },
  ]);

  for (const payload of [singleObject, ociIndexArray]) {
    const stdout = execFileSync("jq", ["-er", jqFilter], {
      encoding: "utf8",
      input: payload,
    });
    assert.equal(stdout.trim(), expectedDigest);
  }
});

test("release workflow uses target-scoped GUI artifacts, Forge store cache, and omits Linux ARM64", async () => {
  const caller = await readFile(workflowPath, "utf8");
  const workflow = await readFile(new URL("release-build.yml", workflowPath), "utf8");
  assert.match(caller, /macos-build:\n    needs: metadata\n/);
  assert.match(caller, /linux-build:\n    needs: \[metadata, linux-image\]/);
  assert.match(caller, /publish:\n    needs: \[metadata, macos-build, linux-build\]/);
  assert.match(workflow, /name: gui-\$\{\{ inputs\.target \}\}/);
  assert.doesNotMatch(caller, /aarch64-unknown-linux-gnu/);
  assert.match(workflow, /FORGE_NATIVE_CACHE: '1'/);
  assert.match(workflow, /\.forge\/store/);
  assert.match(workflow, /\.forge\/native-cache/);
  assert.match(workflow, /store gc --older-than 7d/);
});

test("both release targets launch Tauri through the checked-out Bun package script", async () => {
  const workflow = await readFile(new URL("release-build.yml", workflowPath), "utf8");
  assert.doesNotMatch(workflow, /actions\/setup-node|\bnpm (?:ci|run)\b|\bnode \.\.\//);
  assert.match(workflow, /VTB_RUST_DRIVER: forge/);
  for (const os of ["macOS", "Linux"]) {
    const start = workflow.indexOf(`      - name: Build GUI bundle (${os})`);
    assert.notEqual(start, -1);
    const step = workflow.slice(start, workflow.indexOf("\n      - ", start + 1));
    assert.match(step, /bun run --bun tauri:build --target "\$TARGET"/);
  }
});

function extractMasterManifestFetch(workflow) {
  const step = workflow.match(
    /      - name: Read current master channel version\n[\s\S]*?(?=\n      - name:)/,
  )?.[0];
  assert.ok(step, "the release workflow must define the master manifest step");

  const command = step.match(
    /curl --fail[\s\S]*?latest-x86_64-unknown-linux-gnu\.json"/,
  )?.[0];
  assert.ok(command, "the master manifest step must fetch its release asset");

  return command.replace(/\\\s*/g, " ").replace(/\s+/g, " ").trim();
}

function startRedirectServer() {
  const server = createServer((request, response) => {
    if (request.url === "/asset") {
      response.writeHead(302, { Location: "/manifest" });
      response.end();
      return;
    }

    if (request.url === "/manifest") {
      response.end('{"components":{"gui":{"version":"0.1.0-build.18"}}}\n');
      return;
    }

    response.writeHead(404);
    response.end();
  });

  return new Promise((resolve, reject) => {
    server.once("error", reject);
    server.listen(0, "127.0.0.1", () => {
      const address = server.address();
      if (!address || typeof address === "string") {
        reject(new Error("redirect test server did not receive a TCP address"));
        return;
      }
      resolve({ server, url: `http://127.0.0.1:${address.port}/asset` });
    });
  });
}

function closeServer(server) {
  return new Promise((resolve, reject) => {
    server.close((error) => (error ? reject(error) : resolve()));
  });
}

test("release routing uses local runners only for protected pushes", async () => {
  const caller = await readFile(workflowPath, "utf8");
  const script = caller.match(/id: routing\n[\s\S]*?run: \|\n([\s\S]*?)\n      - uses: actions\/checkout@v4/)?.[1];
  assert.ok(script);
  assert.match(caller, /ref: \$\{\{ github\.sha \}\}/);
  for (const platform of ["linux", "macos"]) {
    assert.ok(caller.includes(platform + "_runner: ${{ steps.routing.outputs." + platform + " }}"));
    assert.ok(caller.includes("os: ${{ needs.metadata.outputs." + platform + "_runner }}"));
  }
  const build = await readFile(new URL("release-build.yml", workflowPath), "utf8");
  assert.match(build, /Build GUI bundle \(macOS\)\n +if: inputs.target == 'aarch64-apple-darwin'/);

  const route = async (overrides = {}) => {
    const dir = await mkdtemp(join(tmpdir(), "release-routing-"));
    const env = {
      GITHUB_OUTPUT: join(dir, "output"),
      GITHUB_EVENT_NAME: "push",
      GITHUB_REF: "refs/heads/master",
      PROTECTED_REF: "true",
      ...overrides,
    };
    env.GITHUB_REF_NAME = env.GITHUB_REF.replace(/^refs\/(heads|tags)\//, "");
    try {
      await execFileAsync("bash", ["-c", script], { env });
      return await readFile(env.GITHUB_OUTPUT, "utf8");
    } finally {
      await rm(dir, { recursive: true, force: true });
    }
  };
  const hosted = "linux=ubuntu-latest\nmacos=macos-26\n";
  const local = "linux=homelab\nmacos=vertebrae-release\n";
  assert.equal(await route(), local);
  assert.equal(await route({ GITHUB_REF: "refs/tags/v1.2.3" }), local);
  assert.equal(await route({ PROTECTED_REF: "false" }), hosted);
  const manual = { GITHUB_EVENT_NAME: "workflow_dispatch", REQUESTED_REF: "master" };
  assert.equal(await route(manual), hosted);
  assert.equal(await route({ ...manual, GITHUB_REF: "refs/tags/v1.2.3", REQUESTED_REF: "v1.2.3" }), hosted);
  await assert.rejects(route({ ...manual, REQUESTED_REF: "feature" }), /must match/);
  await assert.rejects(route({ GITHUB_REF: "refs/heads/v1.2.3" }), /Select master/);
  await assert.rejects(route({ GITHUB_EVENT_NAME: "pull_request" }));
});

test("macOS release rejects external GUI libraries before upload", async () => {
  const workflow = await readFile(new URL("../.github/workflows/release-build.yml", import.meta.url), "utf8");
  const check = "bash ../../scripts/check-macos-gui-links.sh";
  const build = workflow.indexOf("bun run --bun tauri:build");
  assert.ok(build >= 0 && workflow.indexOf(check) > build);
  assert.ok(workflow.indexOf(check) < workflow.indexOf("actions/upload-artifact", build));

  const dir = await mkdtemp(join(tmpdir(), "gui-links-"));
  try {
    await writeFile(join(dir, "otool"), '#!/bin/sh\nprintf "gui:\\n\\t/usr/lib/libSystem.B.dylib\\n\\t%s\\n" "$2"\n', { mode: 0o755 });
    const run = (lib) => execFileSync("bash", [
      new URL("./check-macos-gui-links.sh", import.meta.url).pathname, lib,
    ], { env: { ...process.env, PATH: dir + ":" + process.env.PATH }, stdio: "pipe" });
    run("@rpath/bundled.dylib");
    assert.throws(() => run("/opt/homebrew/opt/libgit2/lib/libgit2.1.9.dylib"), /Unexpected GUI dependency/);
  } finally {
    await rm(dir, { recursive: true, force: true });
  }
});
