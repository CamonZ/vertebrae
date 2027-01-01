import assert from "node:assert/strict";
import { execFile, execFileSync } from "node:child_process";
import { createServer } from "node:http";
import { constants } from "node:fs";
import { access, mkdir, mkdtemp, readFile, readdir, rm, writeFile } from "node:fs/promises";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { fileURLToPath } from "node:url";
import { promisify } from "node:util";
import test from "node:test";

const execFileAsync = promisify(execFile);
const workflowPath = new URL("../.github/workflows/release.yml", import.meta.url);
const V3_POINTER = "latest-v3-aarch64-apple-darwin.json";

test("continues the master version from the published manifest, and stops when it cannot", async () => {
  const script = extractMasterVersionScript(await readFile(workflowPath, "utf8"));
  const run = async (manifests, status) => {
    const directory = await mkdtemp(join(tmpdir(), "release-version-"));
    const { server, url } = await startReleaseServer(manifests, status);
    try {
      const output = join(directory, "output");
      const local = script.replace("https://github.com/${{ github.repository }}/releases/download/channel-master", url);
      assert.notEqual(local, script);
      await execFileAsync("bash", ["-e", "-c", local], {
        env: { ...process.env, GITHUB_OUTPUT: output },
      });
      return await readFile(output, "utf8");
    } finally {
      await closeServer(server);
      await rm(directory, { recursive: true, force: true });
    }
  };

  const v3 = { [V3_POINTER]: { components: { gui: { version: "0.1.0-build.599" } } } };
  const bundles = { "bundles-v1.json": { version: "0.1.0-build.601" } };
  assert.equal(await run({ ...v3, ...bundles }), "version=0.1.0-build.601\n");
  assert.equal(await run(v3), "version=0.1.0-build.599\n");
  assert.equal(await run({}), "version=\n");

  // An unknown version must not look like a first release or fall back to v3.
  await assert.rejects(run({ ...v3, "bundles-v1.json": {} }));
  await assert.rejects(run({ [V3_POINTER]: {} }));
  await assert.rejects(run({ ...v3, ...bundles }, 403), { stdout: /HTTP 403/ });
});

test("release workflow builds macOS ARM64 and Linux AMD64 and publishes only their bundles", async () => {
  const caller = await readFile(workflowPath, "utf8");
  const workflow = await readFile(new URL("release-build.yml", workflowPath), "utf8");
  const jobs = [...caller.split("\njobs:\n")[1].matchAll(/^  ([\w-]+):$/gm)].map((match) => match[1]);
  assert.deepEqual(jobs, ["metadata", "macos-build", "linux-build", "publish"]);
  assert.deepEqual(
    [...caller.matchAll(/^      target: (.+)$/gm)].map((match) => match[1]),
    ["aarch64-apple-darwin", "x86_64-unknown-linux-gnu"],
  );
  assert.match(caller, /linux-build:\n    needs: metadata\n[\s\S]*?      os: ubuntu-24\.04\n      target: x86_64/);
  assert.match(caller, /publish:\n    needs: \[metadata, macos-build, linux-build\]\n/);
  assert.match(caller, /pattern: bundles-\*\n          path: release-bundles\n          merge-multiple: true\n/);

  // Only checked bundles leave the build runner.
  assert.deepEqual([...workflow.matchAll(/^          name: (.+)$/gm)].map((match) => match[1]), ["bundles-${{ inputs.target }}"]);
  const order = ["scripts/package-release-bundles.sh", "scripts/check-release-bundle.sh", "actions/upload-artifact"];
  const positions = order.map((text) => workflow.indexOf(text));
  assert.ok(positions[0] > workflow.indexOf("tauri:build"));
  assert.deepEqual(positions, [...positions].sort((left, right) => left - right));

  assert.match(workflow, /FORGE_NATIVE_CACHE: '1'/);
  assert.match(workflow, /\.forge\/store/);
  assert.match(workflow, /\.forge\/native-cache/);
  assert.match(workflow, /store gc --older-than 7d/);
});

test("the Linux release build runs no step that belongs to the GUI", async () => {
  const workflow = await readFile(new URL("release-build.yml", workflowPath), "utf8");
  const steps = workflow.split(/\n      - /).slice(1);
  const gui = steps.filter((step) => /crates\/gui|setup-bun|bun install|sherpa|APPLE_/.test(step));
  assert.equal(gui.length, 6);
  for (const step of gui) assert.match(step, /\n        if: runner\.os == 'macOS'\n/, step);
});

test("the release target launches Tauri through the checked-out Bun package script", async () => {
  const workflow = await readFile(new URL("release-build.yml", workflowPath), "utf8");
  assert.doesNotMatch(workflow, /actions\/setup-node|\bnpm (?:ci|run)\b|\bnode \.\.\//);
  assert.match(workflow, /VTB_RUST_DRIVER: forge/);
  assert.equal(workflow.match(/tauri:build/g).length, 1);
  const start = workflow.indexOf("      - name: Build GUI bundle (macOS)");
  assert.notEqual(start, -1);
  const step = workflow.slice(start, workflow.indexOf("\n      - ", start + 1));
  assert.match(step, /bun run --bun tauri:build --target "\$TARGET" --bundles app,dmg$/m);
  for (const secret of ["APPLE_CERTIFICATE", "APPLE_SIGNING_IDENTITY", "APPLE_KEY_P8"]) {
    assert.ok(step.includes(secret + ": ${{ secrets." + secret + " }}"), secret);
  }
});

for (const target of ["aarch64-apple-darwin", "x86_64-unknown-linux-gnu"]) {
  test(`packages the ${target} bundles from one build`, async () => {
    const directory = await mkdtemp(join(tmpdir(), "release-bundles-"));
    const macos = target === "aarch64-apple-darwin";
    const built = join(directory, `target/${target}/release`);
    const tools = macos ? join(built, "bundle/macos/Vertebrae.app/Contents/MacOS") : built;
    const names = ["vtb", "vtb-daemon", "vtb-gate", "vtb-scorer"];
    try {
      await mkdir(tools, { recursive: true });
      for (const name of names) {
        // The unsigned build output must not replace the copies in the signed app.
        if (macos) await writeFile(join(built, name), "unsigned");
        await writeFile(join(tools, name), `#!/bin/sh\n[ "$*" = release-info ] && echo described by ${name}\n`, { mode: 0o755 });
      }
      await mkdir(join(built, "bundle/dmg"), { recursive: true });
      await writeFile(join(built, "bundle/dmg/Vertebrae_1.2.2_aarch64.dmg"), "stale image");
      await writeFile(join(built, "bundle/dmg/Vertebrae_1.2.3_aarch64.dmg"), "image");

      const env = { ...process.env, TARGET: target, UPDATE_VERSION: "1.2.3", UPDATE_BUILD: "build" };
      const script = fileURLToPath(new URL("package-release-bundles.sh", import.meta.url));
      await execFileAsync("bash", [script], { cwd: directory, env });

      const output = join(directory, "release-bundles");
      const headless = `vertebrae-headless-1.2.3-build-${target}`;
      const desktop = `vertebrae-desktop-1.2.3-build-${target}.dmg`;
      const expected = [`daemon-release-${target}.json`, `${headless}.tar.gz`, ...(macos ? [desktop] : [])];
      assert.deepEqual((await readdir(output)).sort(), expected.sort());
      assert.equal(await readFile(join(output, `daemon-release-${target}.json`), "utf8"), "described by vtb-daemon\n");
      if (macos) assert.equal(await readFile(join(output, desktop), "utf8"), "image");

      await execFileAsync("tar", ["-xzf", join(output, `${headless}.tar.gz`), "-C", directory]);
      const unpacked = join(directory, headless);
      assert.deepEqual((await readdir(unpacked)).sort(), ["LICENSE", "licenses", ...names]);
      for (const name of names) {
        assert.equal(await readFile(join(unpacked, name), "utf8"), await readFile(join(tools, name), "utf8"));
        await access(join(unpacked, name), constants.X_OK);
      }

      await assert.rejects(execFileAsync("bash", [script], {
        cwd: directory,
        env: { ...env, TARGET: "aarch64-unknown-linux-gnu" },
      }), /No release bundle supports/);
    } finally {
      await rm(directory, { recursive: true, force: true });
    }
  });
}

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

function extractMasterVersionScript(workflow) {
  const script = workflow.match(
    /      - name: Read current master channel version\n[\s\S]*?run: \|\n([\s\S]*?)\n      - uses:/,
  )?.[1];
  assert.ok(script, "the release workflow must read the master version");
  return script;
}

function startReleaseServer(manifests, status = 200) {
  const server = createServer((request, response) => {
    const name = request.url.split("/").at(-1);
    if (!Object.hasOwn(manifests, name)) {
      response.writeHead(404);
      response.end();
    } else if (!request.url.startsWith("/stored/")) {
      response.writeHead(302, { Location: `/stored${request.url}` });
      response.end();
    } else {
      response.writeHead(status);
      response.end(JSON.stringify(manifests[name]));
    }
  });

  return new Promise((resolve, reject) => {
    server.once("error", reject);
    server.listen(0, "127.0.0.1", () => {
      const address = server.address();
      if (!address || typeof address === "string") {
        reject(new Error("release test server did not receive a TCP address"));
        return;
      }
      resolve({ server, url: `http://127.0.0.1:${address.port}` });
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
