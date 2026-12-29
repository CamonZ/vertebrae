// Pictures of the dictation preview at fixed moments, without a microphone.
// Chrome draws them with its software renderer, so they repeat exactly.
//
//   bun perf/dictation-pictures.mjs           compare with perf/dictation-pictures
//   bun perf/dictation-pictures.mjs --update  replace them, then look at the change
//
// A comparison leaves what it saw in test-output/dictation-pictures. The saved
// pictures come from Chrome on macOS; text looks different elsewhere.
import { spawn } from "node:child_process";
import { existsSync, mkdirSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import path from "node:path";
import { createServer } from "vite";

const PICTURES = [
  ...["listening", "speech", "tone", "words", "wrap", "accents", "transcribing", "final"].map((moment) => ({ moment })),
  // Equally loud pitches, one and two at a time, and what they leave behind.
  ...["low", "middle", "high", "pair", "fading", "sweep-early", "sweep-late"].map((moment) => ({ moment })),
  { moment: "pair", theme: "light" },
  { moment: "fading", theme: "light" },
  ...[320, 820].flatMap((width) => ["pair", "speech"].map((moment) => ({ moment, width }))),
  { moment: "long", width: 320 },
  { moment: "speech", theme: "light" },
  { moment: "words", theme: "light" },
  // The palette follows the accent, except the original one.
  ...["ember", "jade", "cobalt"].flatMap((accent) => ["dark", "light"].map((theme) => ({ moment: "words", theme, accent }))),
  { moment: "speech", colors: "original" },
];
/** Of 255, for one channel of one pixel, and the share of pixels that may differ more. */
const TOLERANCE = 24;
const MOST_DIFFERENT = 0.002;

const root = path.resolve(import.meta.dirname, "..");
const update = process.argv.includes("--update");
const saved = path.join(root, "perf/dictation-pictures");
const output = update ? saved : path.join(root, "../../test-output/dictation-pictures");
mkdirSync(output, { recursive: true });

// By address: `localhost` can reach the server of another checkout on the same port.
const server = await createServer({ root, server: { host: "127.0.0.1", port: 0, strictPort: false }, logLevel: "error" });
await server.listen();
const base = `http://127.0.0.1:${server.httpServer.address().port}/perf/dictation.html`;

const profile = mkdtempSync(path.join(tmpdir(), "vtb-dictation-chrome-"));
const chrome = spawn(process.env.CHROME ?? "/Applications/Google Chrome.app/Contents/MacOS/Google Chrome", [
  "--headless=new", "--remote-debugging-port=0", `--user-data-dir=${profile}`, "--no-first-run",
  "--use-angle=swiftshader", "--enable-unsafe-swiftshader", "--force-color-profile=srgb", "--window-size=1000,800",
  "about:blank",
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
  for (const { moment, theme = "dark", width = 460, accent, colors } of PICTURES) {
    const name = `${[moment, theme, width === 460 || moment === "long" ? "" : width, accent, colors].filter(Boolean).join("-")}.png`;
    await send("Page.navigate", { url: `${base}?moment=${moment}&theme=${theme}&width=${width}&accent=${accent ?? ""}&colors=${colors ?? ""}` });
    const clip = await evaluate(`new Promise((resolve, reject) => {
      const started = Date.now();
      const look = () => {
        const frame = document.querySelector("[data-testid=preview-frame][data-ready]");
        if (frame) {
          const { x, y, width, height } = frame.getBoundingClientRect();
          resolve({ x: x - 8, y: y - 8, width: width + 16, height: Math.ceil(height) + 16, scale: 1 });
        } else if (Date.now() - started > 30000) reject(new Error("the preview was not ready"));
        else setTimeout(look, 50);
      };
      look();
    })`);
    const drawn = await evaluate(`!!document.querySelector("[data-testid=dictation-canvas]")`);
    if (!drawn && moment !== "final") throw new Error(`${name}: WebGL2 is not available`);
    const { data } = await send("Page.captureScreenshot", { format: "png", clip });
    writeFileSync(path.join(output, name), Buffer.from(data, "base64"));
    if (update) {
      console.log(`saved ${name}`);
      continue;
    }
    const expected = path.join(saved, name);
    if (!existsSync(expected)) throw new Error(`${name} was never saved`);
    const share = await evaluate(`(async () => {
      const read = async (data) => {
        const image = new Image();
        image.src = "data:image/png;base64," + data;
        await image.decode();
        const canvas = new OffscreenCanvas(image.width, image.height);
        const context = canvas.getContext("2d");
        context.drawImage(image, 0, 0);
        return context.getImageData(0, 0, image.width, image.height);
      };
      const [now, before] = [await read("${data}"), await read("${readFileSync(expected).toString("base64")}")];
      if (now.width !== before.width || now.height !== before.height) return 1;
      let different = 0;
      for (let at = 0; at < now.data.length; at += 4)
        if ([0, 1, 2].some((c) => Math.abs(now.data[at + c] - before.data[at + c]) > ${TOLERANCE})) different++;
      return different / (now.data.length / 4);
    })()`);
    const same = share <= MOST_DIFFERENT;
    failed ||= !same;
    console.log(`${same ? "ok     " : "CHANGED"} ${name} (${(share * 100).toFixed(3)}% differs)`);
  }
} finally {
  const exited = new Promise((resolve) => { chrome.once("exit", resolve); });
  chrome.kill();
  await exited;
  rmSync(profile, { recursive: true, force: true, maxRetries: 5 });
  await server.close();
}
process.exit(failed ? 1 : 0);
