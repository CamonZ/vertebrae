import assert from "node:assert/strict";
import { execFile, execFileSync } from "node:child_process";
import { createServer } from "node:http";
import { access, mkdtemp, readFile, rm, writeFile } from "node:fs/promises";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { promisify } from "node:util";
import test from "node:test";

const execFileAsync = promisify(execFile);
const workflowPath = new URL("../.github/workflows/release.yml", import.meta.url);
const releaseAssetUrl =
  "https://github.com/${{ github.repository }}/releases/download/channel-master/latest-aarch64-apple-darwin.json";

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

test("release workflow builds and publishes only macOS from target-scoped artifacts", async () => {
  const caller = await readFile(workflowPath, "utf8");
  const workflow = await readFile(new URL("release-build.yml", workflowPath), "utf8");
  const jobs = [...caller.split("\njobs:\n")[1].matchAll(/^  ([\w-]+):$/gm)].map((match) => match[1]);
  assert.deepEqual(jobs, ["metadata", "macos-build", "check-macos-scorer", "publish"]);
  assert.deepEqual([...caller.matchAll(/^      target: (.+)$/gm)].map((match) => match[1]), ["aarch64-apple-darwin"]);
  assert.match(caller, /macos-build:\n    needs: metadata\n/);
  assert.match(caller, /publish:\n    needs: \[metadata, macos-build\]\n/);
  assert.match(workflow, /name: gui-\$\{\{ inputs\.target \}\}/);
  assert.match(workflow, /FORGE_NATIVE_CACHE: '1'/);
  assert.match(workflow, /\.forge\/store/);
  assert.match(workflow, /\.forge\/native-cache/);
  assert.match(workflow, /store gc --older-than 7d/);
});

test("release workflows keep no Linux image, target, packaging, metadata or build dependency", async () => {
  for (const name of ["release.yml", "release-build.yml"]) {
    const workflow = await readFile(new URL(name, workflowPath), "utf8");
    assert.doesNotMatch(
      workflow,
      /linux|homelab|appimage|docker|ghcr\.io|container:|packages: |\/root\/|apt-get|\.deb\b|\brpm\b/i,
      name,
    );
  }
  await assert.rejects(access(new URL("../docker/release.Dockerfile", import.meta.url)), { code: "ENOENT" });
});

test("the release target launches Tauri through the checked-out Bun package script", async () => {
  const workflow = await readFile(new URL("release-build.yml", workflowPath), "utf8");
  assert.doesNotMatch(workflow, /actions\/setup-node|\bnpm (?:ci|run)\b|\bnode \.\.\//);
  assert.match(workflow, /VTB_RUST_DRIVER: forge/);
  assert.equal(workflow.match(/tauri:build/g).length, 1);
  const start = workflow.indexOf("      - name: Build GUI bundle (macOS)");
  assert.notEqual(start, -1);
  const step = workflow.slice(start, workflow.indexOf("\n      - ", start + 1));
  assert.match(step, /bun run --bun tauri:build --target "\$TARGET"/);
  for (const secret of ["TAURI_SIGNING_PRIVATE_KEY", "APPLE_CERTIFICATE", "APPLE_SIGNING_IDENTITY", "APPLE_KEY_P8"]) {
    assert.ok(step.includes(secret + ": ${{ secrets." + secret + " }}"), secret);
  }
});

test("the release links the checked speech runtime of the locked version", async () => {
  const workflow = await readFile(new URL("release-build.yml", workflowPath), "utf8");
  const fetched = workflow.indexOf('scripts/fetch-sherpa-onnx.sh "$TARGET"');
  assert.notEqual(fetched, -1);
  assert.ok(fetched < workflow.indexOf("tauri:build"));
  assert.match(workflow, /SHERPA_ONNX_ARCHIVE_DIR=\$folder" >> "\$GITHUB_ENV"/);

  const script = await readFile(new URL("fetch-sherpa-onnx.sh", import.meta.url), "utf8");
  const lock = await readFile(new URL("../Cargo.lock", import.meta.url), "utf8");
  const locked = lock.match(/name = "sherpa-onnx-sys"\nversion = "([^"]+)"/)?.[1];
  assert.equal(script.match(/^version=(.+)$/m)?.[1], locked);
});

function extractMasterManifestFetch(workflow) {
  const step = workflow.match(
    /      - name: Read current master channel version\n[\s\S]*?(?=\n      - name:)/,
  )?.[0];
  assert.ok(step, "the release workflow must define the master manifest step");

  const command = step.match(
    /curl --fail[\s\S]*?latest-aarch64-apple-darwin\.json"/,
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
  assert.ok(caller.includes("macos_runner: ${{ steps.routing.outputs.macos }}"));
  assert.ok(caller.includes("os: ${{ needs.metadata.outputs.macos_runner }}"));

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
  const hosted = "macos=macos-26\n";
  const local = "macos=vertebrae-release\n";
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

test("macOS release checks the microphone declarations before upload", async () => {
  const workflow = await readFile(new URL("release-build.yml", workflowPath), "utf8");
  const build = workflow.indexOf("bun run --bun tauri:build");
  const check = workflow.indexOf("bash ../../scripts/check-macos-microphone.sh", build);
  assert.ok(build >= 0 && check > build);
  assert.ok(check < workflow.indexOf("actions/upload-artifact", build));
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
