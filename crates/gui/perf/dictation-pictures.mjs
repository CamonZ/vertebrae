// Pictures of the dictation preview at fixed moments, without a microphone.
// Chrome draws them with its software renderer, so they repeat exactly.
//
//   bun perf/dictation-pictures.mjs           compare with perf/dictation-pictures
//   bun perf/dictation-pictures.mjs --update  replace them, then look at the change
//
// A comparison leaves what it saw in test-output/dictation-pictures. The saved
// pictures come from Chrome on macOS; text looks different elsewhere.
import { existsSync, mkdirSync, readFileSync, writeFileSync } from "node:fs";
import path from "node:path";
import { withPages } from "./chrome-page.mjs";

const PICTURES = [
  ...["listening", "speech", "tone", "words", "wrap", "accents", "transcribing", "final"].map((moment) => ({ moment })),
  { moment: "long", width: 320 },
  { moment: "speech", theme: "light" },
  { moment: "words", theme: "light" },
];
/** Of 255, for one channel of one pixel, and the share of pixels that may differ more. */
const TOLERANCE = 24;
const MOST_DIFFERENT = 0.002;

const root = path.resolve(import.meta.dirname, "..");
const update = process.argv.includes("--update");
const saved = path.join(root, "perf/dictation-pictures");
const output = update ? saved : path.join(root, "../../test-output/dictation-pictures");
mkdirSync(output, { recursive: true });

let failed = false;

const broken = await withPages([async ({ base, send, evaluate }) => {
  for (const { moment, theme = "dark", width = 460 } of PICTURES) {
    const name = `${moment}-${theme}.png`;
    await send("Page.navigate", { url: `${base}/dictation.html?moment=${moment}&theme=${theme}&width=${width}` });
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
}]);
process.exit(failed || broken ? 1 : 0);
