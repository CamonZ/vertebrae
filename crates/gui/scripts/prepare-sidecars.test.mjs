import assert from "node:assert/strict";
import { spawnSync } from "node:child_process";
import {
  chmodSync,
  copyFileSync,
  readFileSync,
  realpathSync,
  statSync,
  mkdirSync,
  mkdtempSync,
  rmSync,
  utimesSync,
  writeFileSync,
} from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { test } from "node:test";

import {
  buildSidecarArgs,
  stagePrebuiltBinaries,
  cleanStaleSidecars,
  needsRebuild,
  profileFromArgs,
  profileMarkerPath,
  sourcePath,
  stagedProfileMatches,
  stagedPath,
  staleSidecarPaths,
  targetRoot,
} from "./prepare-sidecars.mjs";

test("profileFromArgs defaults to release and honors env/flags", () => {
  assert.equal(profileFromArgs([], {}), "release");
  assert.equal(profileFromArgs([], { SIDECAR_PROFILE: "debug" }), "debug");
  assert.equal(
    profileFromArgs([], { SIDECAR_PROFILE: "fast-release" }),
    "fast-release",
  );
  assert.equal(profileFromArgs(["--release"], { SIDECAR_PROFILE: "debug" }), "release");
  assert.equal(profileFromArgs(["--debug"], {}), "debug");
  assert.equal(profileFromArgs(["--fast-release"], {}), "fast-release");
  assert.equal(
    profileFromArgs(["--fast-release"], { SIDECAR_PROFILE: "release" }),
    "fast-release",
  );
  assert.equal(profileFromArgs(["--profile", "debug"], {}), "debug");
  assert.equal(
    profileFromArgs(["--profile", "fast-release"], {}),
    "fast-release",
  );
  assert.equal(profileFromArgs(["--profile=release"], {}), "release");
  assert.equal(
    profileFromArgs(["--profile=fast-release"], { SIDECAR_PROFILE: "debug" }),
    "fast-release",
  );
});

test("buildSidecarArgs emits the expected Forge/Cargo profile flags", () => {
  const pkgArgs = [
    "-p",
    "vertebrae-cli",
    "-p",
    "vertebrae-daemon",
    "-p",
    "vtb-gate",
    "-p",
    "vertebrae-code-scoring-runtime",
  ];
  assert.deepEqual(buildSidecarArgs("debug"), ["build", ...pkgArgs]);
  assert.deepEqual(buildSidecarArgs("fast-release"), [
    "build",
    "--profile",
    "fast-release",
    ...pkgArgs,
  ]);
  assert.deepEqual(buildSidecarArgs("release"), [
    "build",
    "--release",
    ...pkgArgs,
  ]);
});

test("profileFromArgs rejects unsupported profiles", () => {
  assert.throws(
    () => profileFromArgs([], { SIDECAR_PROFILE: "relese" }),
    /unsupported sidecar profile: relese/,
  );
  assert.throws(
    () => profileFromArgs(["--profile", "fast"], {}),
    /unsupported sidecar profile: fast/,
  );
  assert.throws(() => profileFromArgs(["--profile"], {}), /requires/);
});

test("staleSidecarPaths identifies only supported non-host sidecars", (t) => {
  const stagingDir = mkdtempSync(join(tmpdir(), "vertebrae-sidecars-"));
  t.after(() => rmSync(stagingDir, { recursive: true, force: true }));

  const stale = [
    ".sidecar-profile-x86_64-apple-darwin",
    "vtb-x86_64-apple-darwin",
    "vtb-daemon-x86_64-apple-darwin",
    "vtb-gate-x86_64-apple-darwin",
    "vtb-scorer-x86_64-apple-darwin",
  ];
  const current = [
    "vtb-aarch64-apple-darwin",
    "vtb-daemon-aarch64-apple-darwin",
    "vtb-gate-aarch64-apple-darwin",
    "vtb-scorer-aarch64-apple-darwin",
  ];
  const unrelated = ["notes.txt", "vtb-unsupported-target"];
  const created = [...stale, ...current, ...unrelated].map((name) =>
    join(stagingDir, name),
  );

  for (const path of created) {
    writeFileSync(path, path.split("/").pop());
  }

  const staleNames = staleSidecarPaths("aarch64-apple-darwin", stagingDir).map(
    (path) => path.split("/").pop(),
  );
  assert.deepEqual(staleNames.sort(), stale.sort());

  cleanStaleSidecars("aarch64-apple-darwin", stagingDir);
  assert.deepEqual(staleSidecarPaths("aarch64-apple-darwin", stagingDir), []);
});

test("stagedProfileMatches requires an exact profile marker", (t) => {
  const stagingDir = mkdtempSync(join(tmpdir(), "vertebrae-sidecars-"));
  t.after(() => rmSync(stagingDir, { recursive: true, force: true }));

  const target = "aarch64-apple-darwin";
  assert.equal(stagedProfileMatches("debug", target, stagingDir), false);

  writeFileSync(profileMarkerPath(target, stagingDir), "release\n");
  assert.equal(stagedProfileMatches("release", target, stagingDir), true);
  assert.equal(stagedProfileMatches("fast-release", target, stagingDir), false);
  assert.equal(stagedProfileMatches("debug", target, stagingDir), false);

  writeFileSync(profileMarkerPath(target, stagingDir), "fast-release\nforge\n");
  assert.equal(
    stagedProfileMatches("fast-release", target, stagingDir, "forge"),
    true,
  );
  assert.equal(
    stagedProfileMatches("release", target, stagingDir, "forge"),
    false,
  );
  assert.equal(
    stagedProfileMatches("debug", target, stagingDir, "forge"),
    false,
  );
});

test("needsRebuild compares source and staged sidecar mtimes", (t) => {
  const workspaceRoot = mkdtempSync(join(tmpdir(), "vertebrae-workspace-"));
  const stagingDir = mkdtempSync(join(tmpdir(), "vertebrae-sidecars-"));
  t.after(() => {
    rmSync(workspaceRoot, { recursive: true, force: true });
    rmSync(stagingDir, { recursive: true, force: true });
  });

  const profile = "debug";
  const target = "aarch64-apple-darwin";
  const suffix = "";
  const dirs = { workspaceRoot, stagingDir };

  assert.equal(needsRebuild(profile, target, suffix, dirs), true);

  const sourceDir = join(workspaceRoot, "target", profile);
  mkdirSync(sourceDir, { recursive: true });
  writeFileSync(profileMarkerPath(target, stagingDir), `${profile}\n`);

  for (const binName of ["vtb", "vtb-daemon", "vtb-gate", "vtb-scorer"]) {
    const src = join(sourceDir, binName);
    const dst = stagedPath(binName, target, suffix, stagingDir);
    writeFileSync(src, "source");
    writeFileSync(dst, "staged");
    utimesSync(src, new Date(1000), new Date(1000));
    utimesSync(dst, new Date(2000), new Date(2000));
  }
  assert.equal(needsRebuild(profile, target, suffix, dirs), false);
  assert.equal(needsRebuild(profile, target, suffix, { ...dirs, driver: "forge" }), true);
  writeFileSync(profileMarkerPath(target, stagingDir), `${profile}\nforge\n`);
  assert.equal(needsRebuild(profile, target, suffix, { ...dirs, driver: "forge" }), false);
  assert.equal(needsRebuild(profile, target, suffix, dirs), true);
  writeFileSync(profileMarkerPath(target, stagingDir), `${profile}\n`);


  const staleDst = stagedPath("vtb", target, suffix, stagingDir);
  utimesSync(staleDst, new Date(500), new Date(500));
  assert.equal(needsRebuild(profile, target, suffix, dirs), true);

  for (const binName of ["vtb", "vtb-daemon", "vtb-gate", "vtb-scorer"]) {
    const dst = stagedPath(binName, target, suffix, stagingDir);
    utimesSync(dst, new Date(2000), new Date(2000));
  }
  writeFileSync(profileMarkerPath(target, stagingDir), "release\n");
  assert.equal(needsRebuild(profile, target, suffix, dirs), true);
  writeFileSync(profileMarkerPath(target, stagingDir), "fast-release\n");
  assert.equal(needsRebuild(profile, target, suffix, dirs), true);
});

test("prebuilt hook stages identical executable bytes without invoking Cargo", (t) => {
  const root = realpathSync(mkdtempSync(join(tmpdir(), "vertebrae-prebuilt-")));
  t.after(() => rmSync(root, { recursive: true, force: true }));
  const scriptDir = join(root, "crates/gui/scripts");
  mkdirSync(scriptDir, { recursive: true });
  const script = join(scriptDir, "prepare-sidecars.mjs");
  copyFileSync(new URL("./prepare-sidecars.mjs", import.meta.url), script);
  copyFileSync(new URL("./local-tools.mjs", import.meta.url), join(scriptDir, "local-tools.mjs"));
  for (const target of ["aarch64-apple-darwin", "x86_64-unknown-linux-gnu", "aarch64-unknown-linux-gnu"]) {
    const sourceDir = join(root, "target", target, "release");
    mkdirSync(sourceDir, { recursive: true });
    for (const name of ["vtb", "vtb-daemon", "vtb-gate", "vtb-scorer"]) {
      writeFileSync(join(sourceDir, name), `${target}:${name}:release-identity`);
    }
    const result = spawnSync(process.execPath, [script], {
      // Neither Cargo nor rustc can be used by the prebuilt branch.
      env: { PATH: join(root, "no-tools"), TAURI_ENV_TARGET_TRIPLE: target, SIDECAR_PREBUILT_DIR: sourceDir },
      encoding: "utf8",
    });
    assert.equal(result.status, 0, result.stderr);
    assert.doesNotMatch(result.stdout, /cargo build/);
    for (const name of ["vtb", "vtb-daemon", "vtb-gate", "vtb-scorer"]) {
      const staged = join(root, "crates/gui/src-tauri/binaries", `${name}-${target}`);
      assert.deepEqual(readFileSync(staged), readFileSync(join(sourceDir, name)));
      assert.equal(statSync(staged).mode & 0o777, 0o755);
    }
    // A missing prebuilt component must fail instead of silently compiling.
    rmSync(join(sourceDir, "vtb-gate"));
    const missing = spawnSync(process.execPath, [script], {
      env: { PATH: join(root, "no-tools"), TAURI_ENV_TARGET_TRIPLE: target, SIDECAR_PREBUILT_DIR: sourceDir },
      encoding: "utf8",
    });
    assert.equal(missing.status, 1);
    assert.match(missing.stderr, /missing prebuilt sidecar/);
  }
});

test("prebuilt staging rejects non-release profiles and incomplete sets", (t) => {
  const root = realpathSync(mkdtempSync(join(tmpdir(), "vertebrae-prebuilt-")));
  t.after(() => rmSync(root, { recursive: true, force: true }));
  const target = "aarch64-apple-darwin";
  const staging = join(root, "staging");
  assert.throws(() => stagePrebuiltBinaries("debug", target, root, staging), /release profile/);
  assert.throws(
    () => stagePrebuiltBinaries("fast-release", target, root, staging),
    /release profile/,
  );
  assert.throws(() => stagePrebuiltBinaries("release", target, root, staging), /missing prebuilt/);
});

test("profile switching stages binaries from target/<profile>/ and skips redundant copies", (t) => {
  const root = realpathSync(mkdtempSync(join(tmpdir(), "vertebrae-profile-switch-")));
  t.after(() => rmSync(root, { recursive: true, force: true }));

  const scriptDir = join(root, "crates/gui/scripts");
  const binDir = join(root, "fake-bin");
  mkdirSync(scriptDir, { recursive: true });
  mkdirSync(binDir, { recursive: true });

  const script = join(scriptDir, "prepare-sidecars.mjs");
  copyFileSync(new URL("./prepare-sidecars.mjs", import.meta.url), script);
  copyFileSync(new URL("./local-tools.mjs", import.meta.url), join(scriptDir, "local-tools.mjs"));

  const invocationsPath = join(root, "forge-invocations.log");
  const fakeForge = join(binDir, "forge");
  writeFileSync(
    fakeForge,
    `#!/usr/bin/env node
const fs = require("node:fs");
const path = require("node:path");
const args = process.argv.slice(2);
fs.appendFileSync(${JSON.stringify(invocationsPath)}, args.join(" ") + "\\n");
let profile = "debug";
if (args.includes("--release")) profile = "release";
const profileIdx = args.indexOf("--profile");
if (profileIdx !== -1 && args[profileIdx + 1]) profile = args[profileIdx + 1];
const outDir = path.join(process.cwd(), "target", profile);
fs.mkdirSync(outDir, { recursive: true });
for (const bin of ["vtb", "vtb-daemon", "vtb-gate", "vtb-scorer"]) {
  const file = path.join(outDir, bin);
  if (!fs.existsSync(file)) fs.writeFileSync(file, profile + ":" + bin);
}
`,
  );
  chmodSync(fakeForge, 0o755);

  const target = "aarch64-apple-darwin";
  const baseEnv = {
    ...process.env,
    CARGO_TARGET_DIR: join(root, "target"),
    PATH: `${binDir}:${process.env.PATH ?? ""}`,
    TAURI_ENV_TARGET_TRIPLE: target,
    VTB_RUST_DRIVER: "forge",
  };

  const runPrepare = (args, extraEnv = {}) => {
    const result = spawnSync(process.execPath, [script, ...args], {
      env: { ...baseEnv, ...extraEnv },
      encoding: "utf8",
    });
    assert.equal(result.status, 0, result.stderr);
    return result;
  };

  const assertStagedProfile = (expectedProfile) => {
    const marker = readFileSync(
      join(root, "crates/gui/src-tauri/binaries", `.sidecar-profile-${target}`),
      "utf8",
    );
    assert.equal(marker, `${expectedProfile}\nforge\n`);
    for (const bin of ["vtb", "vtb-daemon", "vtb-gate", "vtb-scorer"]) {
      const staged = join(root, "crates/gui/src-tauri/binaries", `${bin}-${target}`);
      assert.equal(readFileSync(staged, "utf8"), `${expectedProfile}:${bin}`);
    }
  };

  // 1. Initial debug staging
  runPrepare([], { SIDECAR_PROFILE: "debug" });
  assertStagedProfile("debug");

  // 2. Switch debug -> fast-release forces rebuild and restage
  runPrepare(["--profile", "fast-release"]);
  assertStagedProfile("fast-release");

  // 3. Re-running fast-release runs Forge but skips restaging unchanged binaries
  const skipped = runPrepare(["--fast-release"]);
  assert.match(skipped.stdout, /fast-release sidecars for .* are up to date; skipping restage/);
  assertStagedProfile("fast-release");

  // 4. Switch fast-release -> release forces rebuild and restage
  runPrepare(["--release"]);
  assertStagedProfile("release");

  const invocations = readFileSync(invocationsPath, "utf8").trim().split("\n");
  assert.equal(invocations.length, 4);
  assert.match(invocations[0], /^build -p vertebrae-cli/);
  assert.match(invocations[1], /^build --profile fast-release -p vertebrae-cli/);
  assert.equal(invocations[2], invocations[1]);
  assert.match(invocations[3], /^build --release -p vertebrae-cli/);
});

test("targetRoot and sourcePath honor CARGO_TARGET_DIR overrides", () => {
  assert.equal(targetRoot("/workspace", {}), "/workspace/target");
  assert.equal(targetRoot("/workspace", { CARGO_TARGET_DIR: "/custom/target" }), "/custom/target");
  assert.equal(
    targetRoot("/workspace", { CARGO_TARGET_DIR: "alt-target" }),
    "/workspace/alt-target",
  );
  assert.equal(
    sourcePath("debug", "vtb", "", "/workspace", { CARGO_TARGET_DIR: "/custom/target" }),
    "/custom/target/debug/vtb",
  );
});

test("prepare-sidecars always runs Forge, restages changed binaries, and preserves CARGO_INCREMENTAL overrides", (t) => {
  const root = realpathSync(mkdtempSync(join(tmpdir(), "vertebrae-sidecar-fresh-")));
  t.after(() => rmSync(root, { recursive: true, force: true }));

  const scriptDir = join(root, "crates/gui/scripts");
  const stagingDir = join(root, "crates/gui/src-tauri/binaries");
  const binDir = join(root, "fake-bin");
  const targetDir = join(root, "custom-target");
  const profileDir = join(targetDir, "debug");
  mkdirSync(scriptDir, { recursive: true });
  mkdirSync(binDir, { recursive: true });
  mkdirSync(profileDir, { recursive: true });

  const script = join(scriptDir, "prepare-sidecars.mjs");
  copyFileSync(new URL("./prepare-sidecars.mjs", import.meta.url), script);
  copyFileSync(new URL("./local-tools.mjs", import.meta.url), join(scriptDir, "local-tools.mjs"));

  const logPath = join(root, "forge-calls.log");
  const fakeForge = join(binDir, "forge");
  writeFileSync(
    fakeForge,
    `#!/bin/sh
set -eu
printf 'ARGV=%s INCREMENTAL=%s\\n' "$*" "\${CARGO_INCREMENTAL-<unset>}" >> "${logPath}"
if [ "\${FAKE_FORGE_REWRITE:-0}" = "1" ]; then
  for name in vtb vtb-daemon vtb-gate vtb-scorer; do
    printf '%s:%s' "$name" "$FAKE_FORGE_PAYLOAD" > "${profileDir}/$name"
  done
fi
`,
    { mode: 0o755 },
  );

  const target = "aarch64-apple-darwin";
  const baseEnv = {
    PATH: `${binDir}:${process.env.PATH ?? ""}`,
    TAURI_ENV_TARGET_TRIPLE: target,
    SIDECAR_PROFILE: "debug",
    CARGO_TARGET_DIR: targetDir,
    npm_config_user_agent: "bun/1.4.2",
  };

  // Initial build stages v1 binaries with CARGO_INCREMENTAL unset.
  const first = spawnSync(process.execPath, [script], {
    env: { ...baseEnv, FAKE_FORGE_REWRITE: "1", FAKE_FORGE_PAYLOAD: "v1" },
    encoding: "utf8",
  });
  assert.equal(first.status, 0, first.stderr);
  assert.equal(readFileSync(join(stagingDir, `vtb-${target}`), "utf8"), "vtb:v1");

  // Push staged mtimes into the future so an mtime-only pre-check would skip the build.
  const future = new Date(Date.now() + 60_000);
  for (const name of ["vtb", "vtb-daemon", "vtb-gate", "vtb-scorer"]) {
    utimesSync(join(stagingDir, `${name}-${target}`), future, future);
  }

  // No-op build still runs Forge (passing explicit CARGO_INCREMENTAL=0), skips restage.
  const noop = spawnSync(process.execPath, [script], {
    env: { ...baseEnv, CARGO_INCREMENTAL: "0", FAKE_FORGE_REWRITE: "0" },
    encoding: "utf8",
  });
  assert.equal(noop.status, 0, noop.stderr);
  assert.match(noop.stdout, /skipping restage/);
  assert.equal(readFileSync(join(stagingDir, `vtb-${target}`), "utf8"), "vtb:v1");

  // Changed Rust input causes Forge to emit v2 binaries; prepare-sidecars must restage them.
  const past = new Date(Date.now() - 60_000);
  for (const name of ["vtb", "vtb-daemon", "vtb-gate", "vtb-scorer"]) {
    utimesSync(join(stagingDir, `${name}-${target}`), past, past);
  }
  const updated = spawnSync(process.execPath, [script], {
    env: { ...baseEnv, CARGO_INCREMENTAL: "1", FAKE_FORGE_REWRITE: "1", FAKE_FORGE_PAYLOAD: "v2" },
    encoding: "utf8",
  });
  assert.equal(updated.status, 0, updated.stderr);
  assert.equal(readFileSync(join(stagingDir, `vtb-${target}`), "utf8"), "vtb:v2");

  const calls = readFileSync(logPath, "utf8").trim().split("\n");
  assert.equal(calls.length, 3);
  assert.match(calls[0], /^ARGV=build -p vertebrae-cli .* INCREMENTAL=<unset>$/);
  assert.match(calls[1], /^ARGV=build -p vertebrae-cli .* INCREMENTAL=0$/);
  assert.match(calls[2], /^ARGV=build -p vertebrae-cli .* INCREMENTAL=1$/);
});


test("native development separates checkout identities and Codex servers", async () => {
  const { nativeDevConfig } = await import("./local-tools.mjs");
  const a = { CODEX_HOME: "/host" };
  const b = { CODEX_HOME: "/host", VTB_HOST_LOGINS_CHECKOUT: "/a" };
  const first = nativeDevConfig("/a", a);
  const second = nativeDevConfig("/b", b);
  assert.notEqual(first.identifier, "com.vertebrae.app");
  assert.notEqual(first.identifier, second.identifier);
  assert.notEqual(a.CODEX_HOME, "/host");
  assert.notEqual(b.CODEX_HOME, "/host");
  assert.notEqual(a.CODEX_HOME, b.CODEX_HOME);
  assert.notEqual(a.VTB_WORKTREE_DAEMON_DIR, b.VTB_WORKTREE_DAEMON_DIR);
  const shared = { CODEX_HOME: "/host", VTB_HOST_LOGINS_CHECKOUT: "/a" };
  assert.deepEqual(nativeDevConfig("/a", shared), first);
  assert.equal(shared.CODEX_HOME, "/host");
});
