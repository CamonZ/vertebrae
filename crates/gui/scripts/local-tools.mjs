import { spawn } from "node:child_process";
import { createHash } from "node:crypto";
import { mkdirSync, realpathSync } from "node:fs";
import { join } from "node:path";
import { fileURLToPath } from "node:url";

const usingBun =
  process.versions.bun || process.env.npm_config_user_agent?.startsWith("bun/");

export function rustDriver() {
  return process.env.VTB_RUST_DRIVER || (usingBun ? "forge" : "cargo");
}

// Match gui-macos.sh even when the checkout is reached through a symlink.
// Keep the socket path short enough for macOS Unix domain sockets.
export function nativeDevConfig(root, env) {
  const key = createHash("sha256").update(root).digest("hex").slice(0, 16);
  env.VTB_WORKTREE_DAEMON_DIR ||= join(root, "test-output/macos-gui-home/daemon");
  if (env.VTB_HOST_LOGINS_CHECKOUT !== root || !env.CODEX_HOME) {
    env.CODEX_HOME = `/tmp/vtb-codex-${key}`;
  }
  return { identifier: `com.vertebrae.app.dev.w${key}` };
}

if (process.argv[1] === fileURLToPath(import.meta.url)) {
  const [, , command, ...args] = process.argv;
  let executable;
  let commandArgs;
  const env = { ...process.env };

  if (command === "generate-types") {
    executable = rustDriver();
    commandArgs = ["run", "--bin", "generate-types", ...args];
  } else {
    executable = usingBun ? "bun" : "tauri";
    commandArgs = usingBun ? ["run", "--bun", "tauri", command] : [command];
    env.VERTEBRAE_BUNDLE_SIDECARS = "1";
    const config = {};
    if (command === "dev" && process.platform === "darwin") {
      const root = realpathSync(fileURLToPath(new URL("../../../", import.meta.url)));
      Object.assign(config, nativeDevConfig(root, env));
      mkdirSync(env.CODEX_HOME, { recursive: true, mode: 0o700 });
    }
    if (usingBun) {
      const prepare = "bun scripts/prepare-sidecars.mjs";
      const build = { beforeBuildCommand: `${prepare} && bun run --bun build` };
      if (command === "dev") {
        const port = process.env.GUI_DEV_PORT || "1420";
        if (!/^\d+$/.test(port)) throw new Error("GUI_DEV_PORT must be a port number");
        env.SIDECAR_PROFILE ||= "debug";
        build.devUrl = `http://localhost:${port}`;
        build.beforeDevCommand = `${prepare} && bun run vite --port ${port}`;
      }
      config.build = build;
      commandArgs.push("--runner", rustDriver());
    }
    if (Object.keys(config).length) {
      commandArgs.push("--config", JSON.stringify(config));
    }
    commandArgs.push(...args);
  }

  const nativeDev = command === "dev" && process.platform === "darwin";
  if (nativeDev) {
    const session = fileURLToPath(new URL("../../../scripts/native-gui-session.py", import.meta.url));
    commandArgs.unshift(session, executable);
    executable = "python3";
  }
  const child = spawn(executable, commandArgs, {
    cwd: command === "generate-types" ? "src-tauri" : undefined,
    env,
    stdio: "inherit",
  });
  if (nativeDev) {
    for (const signal of ["SIGINT", "SIGTERM", "SIGHUP"]) {
      process.once(signal, () => child.kill("SIGTERM"));
    }
  }
  child.on("error", (error) => {
    console.error(error.message);
    process.exitCode = 1;
  });
  child.on("exit", (code, signal) => {
    if (signal) {
      process.kill(process.pid, signal);
      return;
    }
    process.exitCode = code;
  });
}
