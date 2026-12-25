#!/usr/bin/env node
// Prepare Tauri sidecar binaries for the Vertebrae GUI bundle.
//
// Builds `vtb`, `vtb-daemon`, `vtb-gate`, and `vtb-scorer` from the workspace and stages them under
// `crates/gui/src-tauri/binaries/<bin>-<target-triple>` using the naming
// convention Tauri's `externalBin` expects.
//
// CI: SIDECAR_PREBUILT_DIR stages outputs from the current release matrix job
// without running Cargo. Missing prebuilt outputs fail rather than rebuilding.
//
// Profile: defaults to `release`. Set SIDECAR_PROFILE=debug or
// SIDECAR_PROFILE=fast-release to build and stage those profiles instead —
// `debug` is used by the GUI acceptance Docker build and local `tauri:dev`,
// while `fast-release` uses the local optimized Cargo profile for faster
// rebuilds than full `release`.
//
// Idempotency: the script always invokes the configured Rust driver so changed
// Rust inputs or Cargo/Forge env overrides are never masked by stale binaries.
// When the build is a no-op and the staged copies already match the profile,
// driver, and binary mtimes, the script skips copying them again.

import { spawnSync } from "node:child_process";
import {
  chmodSync,
  copyFileSync,
  existsSync,
  mkdirSync,
  readdirSync,
  readFileSync,
  rmSync,
  statSync,
  writeFileSync,
} from "node:fs";
import { dirname, join, resolve } from "node:path";
import { fileURLToPath, pathToFileURL } from "node:url";
import { rustDriver } from "./local-tools.mjs";

const SUPPORTED_TARGETS = new Set([
  "aarch64-apple-darwin",
  "x86_64-apple-darwin",
  "aarch64-unknown-linux-gnu",
  "x86_64-unknown-linux-gnu",
]);

const BINARIES = [
  { cargoPkg: "vertebrae-cli", binName: "vtb" },
  { cargoPkg: "vertebrae-daemon", binName: "vtb-daemon" },
  { cargoPkg: "vtb-gate", binName: "vtb-gate" },
  { cargoPkg: "vertebrae-code-scoring-runtime", binName: "vtb-scorer" },
];

const scriptDir = dirname(fileURLToPath(import.meta.url));
const guiDir = resolve(scriptDir, "..");
const tauriDir = join(guiDir, "src-tauri");
const workspaceRoot = resolve(guiDir, "..", "..");
const stagingDir = join(tauriDir, "binaries");

const SUPPORTED_PROFILES = new Set(["debug", "fast-release", "release"]);

function profileFromArgs(argv = process.argv.slice(2), env = process.env) {
  let profile = env.SIDECAR_PROFILE || "release";

  for (let index = 0; index < argv.length; index += 1) {
    const arg = argv[index];
    if (arg === "--debug") {
      profile = "debug";
    } else if (arg === "--fast-release") {
      profile = "fast-release";
    } else if (arg === "--release") {
      profile = "release";
    } else if (arg === "--profile") {
      const value = argv[index + 1];
      if (!value) {
        throw new Error(
          "--profile requires `debug`, `fast-release`, or `release`",
        );
      }
      profile = value;
      index += 1;
    } else if (arg.startsWith("--profile=")) {
      profile = arg.slice("--profile=".length);
    } else {
      throw new Error(`unknown argument: ${arg}`);
    }
  }

  if (!SUPPORTED_PROFILES.has(profile)) {
    throw new Error(`unsupported sidecar profile: ${profile}`);
  }

  return profile;
}

function detectTargetTriple() {
  // Tauri sets this env var when invoking beforeBuildCommand for the
  // active build target. Honor it so cross-compilation stays consistent.
  const fromEnv = process.env.TAURI_ENV_TARGET_TRIPLE;
  if (fromEnv && fromEnv.length > 0) {
    return fromEnv;
  }

  const result = spawnSync("rustc", ["-vV"], { encoding: "utf8" });
  if (result.error) {
    throw new Error(`failed to run rustc -vV: ${result.error.message}`);
  }
  if (result.status !== 0) {
    throw new Error(
      `rustc -vV failed (status ${result.status}): ${result.stderr}`,
    );
  }
  const match = result.stdout.match(/^host:\s*(.+)$/m);
  if (!match) {
    throw new Error("could not parse host target from `rustc -vV` output");
  }
  return match[1].trim();
}

function exeSuffix(target) {
  return target.includes("windows") ? ".exe" : "";
}

function targetRoot(root = workspaceRoot, env = process.env) {
  if (env.CARGO_TARGET_DIR && env.CARGO_TARGET_DIR.length > 0) {
    return resolve(root, env.CARGO_TARGET_DIR);
  }
  return join(root, "target");
}

function sourcePath(profile, binName, suffix, root = workspaceRoot, env = process.env) {
  return join(targetRoot(root, env), profile, `${binName}${suffix}`);
}

function stagedPath(binName, target, suffix, dir = stagingDir) {
  return join(dir, `${binName}-${target}${suffix}`);
}

function profileMarkerPath(target, dir = stagingDir) {
  return join(dir, `.sidecar-profile-${target}`);
}

function stagedProfileMatches(profile, target, dir = stagingDir, driver = "cargo") {
  const marker = profileMarkerPath(target, dir);
  if (!existsSync(marker)) return false;
  const lines = readFileSync(marker, "utf8").trim().split("\n");
  // Older markers and prebuilt Cargo sidecars record only the profile.
  return lines.length <= 2 && lines[0] === profile && (lines[1] ?? "cargo") === driver;
}

function needsRebuild(profile, target, suffix, dirs = {}) {
  const sourceRoot = dirs.workspaceRoot ?? workspaceRoot;
  const sourceEnv = dirs.env ?? (dirs.workspaceRoot ? {} : process.env);
  const stagedDir = dirs.stagingDir ?? stagingDir;

  if (!stagedProfileMatches(profile, target, stagedDir, dirs.driver)) {
    return true;
  }

  for (const { binName } of BINARIES) {
    const src = sourcePath(profile, binName, suffix, sourceRoot, sourceEnv);
    const dst = stagedPath(binName, target, suffix, stagedDir);
    if (!existsSync(dst)) {
      return true;
    }
    if (!existsSync(src)) {
      // No source yet — we need a build to produce one.
      return true;
    }
    const srcMtime = statSync(src).mtimeMs;
    const dstMtime = statSync(dst).mtimeMs;
    if (srcMtime > dstMtime) {
      return true;
    }
  }
  return false;
}

function stagedBinariesPresent(target, suffix) {
  return BINARIES.every(({ binName }) =>
    existsSync(stagedPath(binName, target, suffix)),
  );
}

function staleSidecarPaths(target, dir = stagingDir) {
  if (!existsSync(dir)) {
    return [];
  }

  const staleNames = new Set();
  for (const supportedTarget of SUPPORTED_TARGETS) {
    if (supportedTarget === target) {
      continue;
    }

    const suffix = exeSuffix(supportedTarget);
    staleNames.add(`.sidecar-profile-${supportedTarget}`);
    for (const { binName } of BINARIES) {
      staleNames.add(`${binName}-${supportedTarget}${suffix}`);
    }
  }

  return readdirSync(dir)
    .filter((name) => staleNames.has(name))
    .map((name) => join(dir, name));
}

function cleanStaleSidecars(target, dir = stagingDir) {
  for (const path of staleSidecarPaths(target, dir)) {
    rmSync(path, { force: true });
    console.log(`[prepare-sidecars] removed stale sidecar ${path}`);
  }
}

function buildSidecarArgs(profile) {
  const args = [
    "build",
    "-p",
    "vertebrae-cli",
    "-p",
    "vertebrae-daemon",
    "-p",
    "vtb-gate",
    "-p",
    "vertebrae-code-scoring-runtime",
  ];
  if (profile === "release") {
    args.splice(1, 0, "--release");
  } else if (profile === "fast-release") {
    args.splice(1, 0, "--profile", "fast-release");
  }
  return args;
}

function buildSidecars(profile, driver) {
  const args = buildSidecarArgs(profile);
  console.log(`[prepare-sidecars] ${driver} ${args.join(" ")}`);
  const result = spawnSync(driver, args, {
    cwd: workspaceRoot,
    stdio: "inherit",
  });
  if (result.error) {
    throw new Error(`failed to run ${driver} build: ${result.error.message}`);
  }
  if (result.status !== 0) {
    throw new Error(`${driver} build failed with status ${result.status}`);
  }
}

function stageBinaries(profile, target, suffix, driver) {
  mkdirSync(stagingDir, { recursive: true });
  for (const { binName } of BINARIES) {
    const src = sourcePath(profile, binName, suffix);
    const dst = stagedPath(binName, target, suffix);
    if (!existsSync(src)) {
      throw new Error(
        `expected built binary not found: ${src}. ` +
          "the build must produce vtb, vtb-daemon, vtb-gate, and vtb-scorer.",
      );
    }
    copyFileSync(src, dst);
    console.log(`[prepare-sidecars] staged ${src} -> ${dst}`);
  }
  writeFileSync(profileMarkerPath(target), `${profile}\n${driver}\n`);
}

// CI builds all three components once before Tauri. An explicit prebuilt
// directory is a strict contract: missing outputs fail instead of rebuilding.
function stagePrebuiltBinaries(profile, target, sourceDir, dir = stagingDir) {
  if (profile !== "release") {
    throw new Error("prebuilt sidecars require the release profile");
  }
  const sources = BINARIES.map(({ binName }) => {
    const path = join(sourceDir, `${binName}${exeSuffix(target)}`);
    if (!existsSync(path) || !statSync(path).isFile()) {
      throw new Error(`missing prebuilt sidecar: ${path}`);
    }
    return { binName, path };
  });
  mkdirSync(dir, { recursive: true });
  for (const { binName, path } of sources) {
    const destination = stagedPath(binName, target, exeSuffix(target), dir);
    copyFileSync(path, destination);
    chmodSync(destination, 0o755);
    console.log(`[prepare-sidecars] staged prebuilt ${path} -> ${destination}`);
  }
  writeFileSync(profileMarkerPath(target, dir), `${profile}\n`);
}

function main() {
  const profile = profileFromArgs();
  const target = detectTargetTriple();
  if (!SUPPORTED_TARGETS.has(target)) {
    console.error(
      `[prepare-sidecars] unsupported target triple: ${target}.\n` +
        `Supported targets: ${[...SUPPORTED_TARGETS].join(", ")}.\n` +
        "Add the triple to SUPPORTED_TARGETS in scripts/prepare-sidecars.mjs " +
        "and verify cross-compilation tooling is available.",
    );
    process.exit(1);
  }

  const suffix = exeSuffix(target);
  cleanStaleSidecars(target);

  if (process.env.SIDECAR_PREBUILT_DIR) {
    stagePrebuiltBinaries(profile, target, resolve(process.env.SIDECAR_PREBUILT_DIR));
    return;
  }

  const driver = rustDriver();
  buildSidecars(profile, driver);
  if (
    stagedBinariesPresent(target, suffix) &&
    !needsRebuild(profile, target, suffix, { driver })
  ) {
    console.log(
      `[prepare-sidecars] ${profile} sidecars for ${target} are up to date; skipping restage`,
    );
    return;
  }

  stageBinaries(profile, target, suffix, driver);
  console.log(`[prepare-sidecars] done for ${target} (${profile})`);
}

if (import.meta.url === pathToFileURL(process.argv[1]).href) {
  try {
    main();
  } catch (err) {
    console.error(`[prepare-sidecars] ${err.message}`);
    process.exit(1);
  }
}

export {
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
};
