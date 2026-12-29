import { act, render, screen } from "@testing-library/react";
import { afterEach, beforeEach, expect, it, vi } from "vitest";
import type { VoiceFrame } from "../../bindings";
import { required } from "../../test/required";
import styles from "./dictation.css?raw";
import type { AuroraClock } from "../../dictation/aurora/AuroraWords";

vi.mock("../../bindings", async () => (await import("../../test/dictationBindings")).dictationBindings());

const FRAME: VoiceFrame = { sequence: 1, level: 200, flux: 90, bands: Array<number>(64).fill(120) };
/** The canvases that asked for WebGL2. */
let shared: HTMLCanvasElement[] = [];
let points: number[] = [];
let queued: FrameRequestCallback[] = [];

/** Accepts every call, counts contexts and notes how many grains are drawn. */
function fakeCanvas(supported: boolean) {
  const gl = new Proxy({}, {
    get(_, name: string) {
      if (name === "POINTS") return -1;
      if (/^[A-Z_0-9]+$/.test(name)) return 0;
      if (name === "drawArrays") return (mode: number, _first: number, count: number) => { if (mode === -1) points.push(count); };
      return () => ({});
    },
  });
  const flat = new Proxy({}, {
    get: (_, name) => {
      if (name === "getImageData") return () => ({ data: [255, 255, 255, 255] });
      if (name === "measureText") return () => ({ width: 7, actualBoundingBoxAscent: 9 });
      return () => undefined;
    },
    set: () => true,
  });
  vi.spyOn(HTMLCanvasElement.prototype, "getContext").mockImplementation((function (this: HTMLCanvasElement, kind: string) {
    if (kind !== "webgl2") return flat;
    shared.push(this);
    return supported ? gl : null;
  }) as unknown as HTMLCanvasElement["getContext"]);
}

const box = (left: number, top: number, width: number, height: number) => new DOMRect(left, top, width, height);

beforeEach(() => {
  vi.resetModules();
  [shared, points, queued] = [[], [], []];
  vi.stubGlobal("requestAnimationFrame", (frame: FrameRequestCallback) => queued.push(frame));
  vi.spyOn(HTMLElement.prototype, "clientWidth", "get").mockReturnValue(400);
  vi.spyOn(HTMLElement.prototype, "clientHeight", "get").mockReturnValue(140);
  vi.spyOn(Element.prototype, "getBoundingClientRect").mockReturnValue(box(0, 0, 400, 140));
  vi.spyOn(Element.prototype, "getClientRects").mockReturnValue([box(20, 10, 40, 20)] as unknown as DOMRectList);
});
afterEach(() => {
  vi.restoreAllMocks();
  vi.unstubAllGlobals();
});

function draw() {
  const frames = queued.splice(0);
  act(() => { for (const frame of frames) frame(performance.now()); });
}

async function open({ supported = true, manual = true } = {}) {
  fakeCanvas(supported);
  const { DictationStage } = await import("./DictationStage");
  const { ThinkingLine } = await import("../ThinkingLine");
  const clock: { current: AuroraClock | null } = { current: null };
  const listeners = new Set<(frame: VoiceFrame) => void>();
  const voice = (hear: (frame: VoiceFrame) => void) => {
    listeners.add(hear);
    return () => { listeners.delete(hear); };
  };
  const view = (preview: string, phase: "recording" | "transcribing" = "recording") => (
    <>
      <ThinkingLine variant="shimmer" text="Thinking…" paused />
      <DictationStage
        phase={phase} preview={preview} elapsed={65} draftEmpty voice={phase === "recording" ? voice : null}
        onStop={vi.fn()} onCancel={vi.fn()} aurora={{ manual, seed: 1 }} clock={clock}
      />
    </>
  );
  const { rerender, unmount } = render(view(""));
  return {
    show: (...args: Parameters<typeof view>) => { rerender(view(...args)); },
    hear: (frame: VoiceFrame) => { act(() => { listeners.forEach((hear) => { hear(frame); }); }); },
    pass: (seconds: number) => {
      act(() => { for (let at = 0; at < seconds; at += 0.02) clock.current?.advance(0.02); });
      draw();
    },
    listeners,
    unmount,
  };
}
const word = (text: string) => screen.getByText(text);

it("forms new words from grains once, as readable text, in one context with the thinking line", async () => {
  const stage = await open();
  expect(screen.getByTestId("dictation-time")).toHaveTextContent("1:05");
  stage.show("hola");
  expect(word("hola").style.opacity).toBe("0");
  stage.pass(0.4);
  expect(points.at(-1)).toBeGreaterThan(20);
  stage.pass(1.5);
  expect(word("hola").style.opacity).toBe("");
  points = [];
  stage.show("Hola, mañana");
  expect(word("Hola,").style.opacity).toBe("");
  expect(word("mañana").style.opacity).toBe("0");
  // Revised away while its grains are on their way.
  stage.show("Hola,");
  stage.pass(0.1);
  expect(points).toEqual([]);
  expect(shared).toHaveLength(1);
  expect(screen.getByTestId("thinking-line")).toBeInTheDocument();
});

it("keeps the room for the words and names its controls in every phase", async () => {
  const stage = await open();
  stage.show("hola");
  const time = screen.getByTestId("dictation-time").parentElement;
  const before = time?.textContent;
  const names = () => screen.getAllByRole("button").map((button) => button.getAttribute("aria-label"));
  expect(names()).toEqual(["Cancel dictation", "Stop dictation"]);
  stage.show("hola", "transcribing");
  expect(names()).toEqual(["Cancel dictation", "Stop dictation"]);
  expect(screen.getByText("Transcribing…")).toBeInTheDocument();
  // The label is not beside the clock, and no phase has a narrower column of its own.
  expect(time?.textContent).toBe(before);
  expect(styles.match(/\.hc-dictation-words\s*\{/g)).toHaveLength(1);
});

it("does not form words again that were there when it opened", async () => {
  fakeCanvas(true);
  const { DictationStage } = await import("./DictationStage");
  render(
    <DictationStage phase="transcribing" preview="already said" elapsed={1} draftEmpty={false} voice={null} onStop={vi.fn()} onCancel={vi.fn()} />,
  );
  expect(word("said").style.opacity).toBe("");
});

it("animates only while there is something to show, and stops when closed", async () => {
  const stage = await open({ manual: false });
  for (let frame = 0; frame < 5; frame++) draw();
  expect(queued).toHaveLength(1);
  stage.unmount();
  expect(stage.listeners.size).toBe(0);
  draw();
  expect(queued).toEqual([]);
});

it.each(["no WebGL2", "reduced motion"])("shows the words at once and a simple level with %s", async (reason) => {
  if (reason === "reduced motion") {
    vi.stubGlobal("matchMedia", (query: string) => ({
      matches: query.includes("reduced-motion"), media: query, addEventListener: vi.fn(), removeEventListener: vi.fn(),
    }));
  }
  const stage = await open({ supported: reason !== "no WebGL2" });
  expect(screen.queryByTestId("dictation-canvas")).toBeNull();
  const level = screen.getByRole("meter", { name: "Microphone level" });
  stage.hear(FRAME);
  expect(level).toHaveAttribute("aria-valuenow", "4");
  stage.show("hola");
  expect(word("hola").style.opacity).toBe("");
  stage.show("hola", "transcribing");
  expect(level).toHaveAttribute("aria-valuenow", "0");
  expect(screen.getByRole("button", { name: "Stop dictation" })).toBeDisabled();
});

it("shows words that were forming when the context is lost, and goes on when it returns", async () => {
  const stage = await open();
  const canvas = required(shared[0]);
  stage.show("hola");
  act(() => { canvas.dispatchEvent(new Event("webglcontextlost")); });
  expect(word("hola").style.opacity).toBe("");
  expect(screen.getByRole("meter")).toBeInTheDocument();
  act(() => { canvas.dispatchEvent(new Event("webglcontextrestored")); });
  expect(screen.getByTestId("dictation-canvas")).toBeInTheDocument();
  expect(word("hola").style.opacity).toBe("");
});
