import { spawn } from "node:child_process";
import { fileURLToPath } from "node:url";

const usingBun =
  process.versions.bun || process.env.npm_config_user_agent?.startsWith("bun/");

export function rustDriver() {
  return process.env.VTB_RUST_DRIVER || (usingBun ? "forge" : "cargo");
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
      commandArgs.push("--runner", rustDriver(), "--config", JSON.stringify({ build }));
    }
    commandArgs.push(...args);
  }

  const child = spawn(executable, commandArgs, {
    cwd: command === "generate-types" ? "src-tauri" : undefined,
    env,
    stdio: "inherit",
  });
  child.on("error", (error) => {
    console.error(error.message);
    process.exitCode = 1;
  });
  child.on("exit", (code, signal) => {
    if (signal) {
      process.kill(process.pid, signal);
      return;
    }
    if (code !== 0 || command !== "generate-types") {
      process.exitCode = code;
      return;
    }
    const probeChild = spawn(
      executable,
      ["run", "-p", "vertebrae-code-scoring", "--bin", "generate-probe-catalog"],
      { env, stdio: "inherit" },
    );
    probeChild.on("error", (error) => {
      console.error(error.message);
      process.exitCode = 1;
    });
    probeChild.on("exit", (probeCode, probeSignal) => {
      if (probeSignal) process.kill(process.pid, probeSignal);
      else process.exitCode = probeCode;
    });
  });
}
