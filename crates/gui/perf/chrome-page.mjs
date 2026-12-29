// Chrome pages on this checkout's Vite server, for the dictation scripts.
import { spawn } from "node:child_process";
import { mkdtempSync, rmSync } from "node:fs";
import { tmpdir } from "node:os";
import path from "node:path";
import { createServer } from "vite";

const root = path.resolve(import.meta.dirname, "..");

/**
 * Gives each of `uses` a browser of its own, side by side, and closes everything
 * after them. Chrome draws with its software renderer, so pictures repeat
 * exactly. Returns whether a page logged an error or threw.
 */
export async function withPages(uses) {
  const server = await createServer({
    root,
    // Apart from a running app's, and complete before the first page, which would reload otherwise.
    cacheDir: "node_modules/.vite-dictation",
    optimizeDeps: { entries: ["perf/dictation*.html"] },
    server: { port: 0, strictPort: false },
    logLevel: "error",
  });
  try {
    await server.listen();
    const base = `http://localhost:${server.httpServer.address().port}/perf`;
    const pages = await Promise.allSettled(uses.map((use) => withPage(base, use)));
    const broken = pages.find(({ status }) => status === "rejected");
    if (broken) throw broken.reason;
    return pages.some(({ value }) => value);
  } finally {
    await server.close();
  }
}

async function withPage(base, use) {
  const profile = mkdtempSync(path.join(tmpdir(), "vtb-dictation-chrome-"));
  const chrome = spawn(process.env.CHROME ?? "/Applications/Google Chrome.app/Contents/MacOS/Google Chrome", [
    "--headless=new", "--remote-debugging-port=0", `--user-data-dir=${profile}`, "--no-first-run",
    "--use-angle=swiftshader", "--enable-unsafe-swiftshader", "--force-color-profile=srgb",
    "--window-size=1000,800", "about:blank",
  ]);
  let failed = false;
  try {
    const port = await new Promise((resolve, reject) => {
      chrome.stderr.on("data", (text) => {
        const found = /ws:\/\/127\.0\.0\.1:(\d+)/.exec(String(text));
        if (found) resolve(found[1]);
      });
      chrome.on("error", reject);
      setTimeout(() => { reject(new Error("Chrome did not start")); }, 20_000).unref();
    });
    const pages = await (await fetch(`http://127.0.0.1:${port}/json`)).json();
    const socket = new WebSocket(pages.find(({ type }) => type === "page").webSocketDebuggerUrl);
    await new Promise((resolve) => { socket.addEventListener("open", resolve, { once: true }); });
    const answers = new Map();
    let requests = 0;
    socket.addEventListener("message", ({ data }) => {
      const { id, method, params, result, error } = JSON.parse(data);
      // Such as a shader that does not compile.
      if (method === "Runtime.consoleAPICalled" && params.type === "error") {
        console.error("page:", ...params.args.map(({ value, description }) => value ?? description));
        failed = true;
      }
      if (method === "Runtime.exceptionThrown") {
        console.error("page:", params.exceptionDetails.exception?.description ?? params.exceptionDetails.text);
        failed = true;
      }
      answers.get(id)?.(error ? Promise.reject(new Error(error.message)) : result);
      answers.delete(id);
    });
    const send = (method, params = {}) => new Promise((resolve) => {
      answers.set(++requests, resolve);
      socket.send(JSON.stringify({ id: requests, method, params }));
    });
    const evaluate = async (expression) => {
      const { result, exceptionDetails } = await send("Runtime.evaluate", { expression, awaitPromise: true, returnByValue: true });
      if (exceptionDetails) throw new Error(exceptionDetails.exception?.description ?? exceptionDetails.text);
      return result.value;
    };
    await send("Page.enable");
    await send("Runtime.enable");
    await send("Emulation.setDeviceMetricsOverride", { width: 1000, height: 800, deviceScaleFactor: 2, mobile: false });
    await use({ base, send, evaluate });
  } finally {
    const exited = new Promise((resolve) => { chrome.once("exit", resolve); });
    chrome.kill();
    await exited;
    rmSync(profile, { recursive: true, force: true, maxRetries: 5 });
  }
  return failed;
}
