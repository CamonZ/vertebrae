import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

/**
 * The shared renderer against a recording fake WebGL2/2D context: what font
 * the glyph atlas is drawn in and when it is rebuilt.
 */
interface Recording {
  fonts: string[];
  uniforms: Map<string, number[]>;
}

function fakeContexts(recording: Recording) {
  const gl = new Proxy(
    {},
    {
      get(_target, prop: string) {
        if (prop === "getUniformLocation")
          return (_program: unknown, name: string) => name;
        if (prop === "getShaderParameter" || prop === "getProgramParameter")
          return () => true;
        if (prop === "uniform1f")
          return (location: string, value: number) => {
            const seen = recording.uniforms.get(location) ?? [];
            recording.uniforms.set(location, [...seen, value]);
          };
        if (/^[A-Z_0-9]+$/.test(prop)) return 0;
        return () => ({});
      },
    }
  );
  const context2d = () => {
    let font = "";
    return new Proxy(
      {},
      {
        get(_target, prop: string) {
          if (prop === "font") return font;
          if (prop === "measureText")
            return (text: string) => ({
              width: [...text].length * 7,
              actualBoundingBoxAscent: 20,
            });
          if (prop === "getImageData")
            return () => ({ data: [255, 128, 0, 255] });
          return () => undefined;
        },
        set(_target, prop: string, value: unknown) {
          if (prop === "font") {
            font = String(value);
            recording.fonts.push(font);
          }
          return true;
        },
      }
    );
  };
  vi.spyOn(HTMLCanvasElement.prototype, "getContext").mockImplementation(((
    kind: string
  ) =>
    kind === "webgl2"
      ? gl
      : context2d()) as unknown as HTMLCanvasElement["getContext"]);
}

describe("thinking line renderer", () => {
  let frames: FrameRequestCallback[] = [];
  let recording: Recording;

  /** Run queued animation frames at `now` until none are queued. */
  function flush(now: number) {
    for (let i = 0; i < 4 && frames.length; i += 1) {
      const queued = frames;
      frames = [];
      queued.forEach((frame) => frame(now));
    }
  }

  beforeEach(() => {
    vi.resetModules();
    recording = { fonts: [], uniforms: new Map() };
    fakeContexts(recording);
    frames = [];
    vi.stubGlobal("requestAnimationFrame", (frame: FrameRequestCallback) => {
      frames.push(frame);
      return frames.length;
    });
    document.documentElement.style.setProperty(
      "--font-sans",
      '"Geist", sans-serif'
    );
  });
  afterEach(() => {
    vi.restoreAllMocks();
    vi.unstubAllGlobals();
    document.documentElement.style.removeProperty("--font-sans");
  });

  async function attach(options: Record<string, unknown>) {
    const { getThinkingLineRenderer } = await import("./renderer");
    const renderer = getThinkingLineRenderer();
    expect(renderer.isAvailable("shimmer")).toBe(true);
    const handle = renderer.attach(document.createElement("canvas"), {
      variant: "shimmer",
      mode: "thinking",
      speed: 1,
      animate: false,
      text: "Thinking…",
      ...options,
    } as never);
    handle.resize(240, 24);
    return handle;
  }

  it("draws the glyph atlas in the interface face", async () => {
    await attach({});
    flush(16);
    expect(
      recording.fonts.some((font) =>
        /^400 \d+px "Geist", sans-serif$/.test(font)
      )
    ).toBe(true);
    expect(recording.fonts.some((font) => /mono/i.test(font))).toBe(false);
  });

  it("rebuilds the atlas when the interface font changes", async () => {
    const handle = await attach({});
    flush(16);
    const before = recording.fonts.length;
    document.documentElement.style.setProperty(
      "--font-sans",
      '"Inter", sans-serif'
    );
    // a still line redraws on its next update, against a rebuilt atlas
    handle.update({ text: "Writing…" });
    flush(32);
    expect(
      recording.fonts.slice(before).some((font) => font.includes('"Inter"'))
    ).toBe(true);
  });
});
