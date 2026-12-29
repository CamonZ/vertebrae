import { act, fireEvent, render, screen, within } from "@testing-library/react";
import { createMemoryRouter, RouterProvider, type RouteObject } from "react-router-dom";
import { afterEach, beforeEach, expect, it, vi } from "vitest";
import { fakeCanvas, type Drawn } from "../../../test/fakeCanvas";

const invoke = vi.hoisted(() => vi.fn(() => new Promise(() => undefined)));
vi.mock("@tauri-apps/api/core", async (original) => ({ ...(await original<object>()), invoke }));

const ACCENT_CSS = `
  [data-accent="orchid"] { --color-accent: #e39ac4; }
  [data-accent="jade"] { --color-accent: #6ed3ab; }
  .light[data-accent="orchid"] { --color-accent: #85426a; }
  .light[data-accent="jade"] { --color-accent: #2f7258; }
`;
const GALLERY = "/galleries/thinking-lines";
const PREVIEW = "/dev/dictation";

let drawn: Drawn;
let frames: Map<number, FrameRequestCallback>;
let now: number;
let css: HTMLStyleElement;
const network = vi.fn();
const microphone = vi.fn();

beforeEach(() => {
  vi.resetModules();
  vi.clearAllMocks();
  localStorage.clear();
  css = document.head.appendChild(document.createElement("style"));
  css.textContent = ACCENT_CSS;
  drawn = fakeCanvas();
  frames = new Map();
  now = 0;
  let id = 0;
  vi.stubGlobal("requestAnimationFrame", (frame: FrameRequestCallback) => { frames.set(++id, frame); return id; });
  vi.stubGlobal("cancelAnimationFrame", (frame: number) => { frames.delete(frame); });
  vi.spyOn(performance, "now").mockImplementation(() => now);
  vi.stubGlobal("fetch", network);
  vi.stubGlobal("WebSocket", network);
  Object.defineProperty(navigator, "mediaDevices", { configurable: true, value: { getUserMedia: microphone } });
  Object.defineProperty(document, "fonts", { configurable: true, value: { ready: Promise.resolve(), load: () => Promise.resolve([]) } });
  vi.spyOn(HTMLElement.prototype, "clientWidth", "get").mockReturnValue(400);
  vi.spyOn(HTMLElement.prototype, "clientHeight", "get").mockReturnValue(140);
});
afterEach(() => {
  css.remove();
  vi.restoreAllMocks();
  vi.unstubAllGlobals();
  vi.unstubAllEnvs();
  Reflect.deleteProperty(navigator, "mediaDevices");
  Reflect.deleteProperty(document, "fonts");
});

/** Lets time pass in frames of a 60 Hz screen. */
async function pass(seconds = 0.1) {
  for (const end = now + seconds * 1000; now < end;) {
    now += 1000 / 60;
    const due = [...frames.values()];
    frames.clear();
    // Also lets observers and promises answer.
    await act(async () => { due.forEach((frame) => { frame(now); }); await Promise.resolve(); });
  }
}

/** The pages of a release, or of a development build. */
async function open(path = PREVIEW, { dev = false } = {}) {
  vi.stubEnv("DEV", dev);
  const { appRoutes } = await import("../../../router");
  const { useTheme } = await import("../../../hooks/useTheme");
  const { usePreferencesStore } = await import("../../../stores/preferencesStore");
  usePreferencesStore.setState({ theme: "dark", accent: "orchid" });
  const pages = appRoutes[0]?.children as RouteObject[];
  const router = createMemoryRouter(pages.map((page) => (page.index ? page : { ...page, path: `/${page.path ?? ""}` })), { initialEntries: [path] });
  function App() {
    useTheme();
    return <RouterProvider router={router} />;
  }
  const view = render(<App />);
  await pass();
  return { ...view, router, pages, settings: usePreferencesStore };
}

const press = (name: string) => { fireEvent.click(screen.getByRole("button", { name })); };
const scrub = (to: number) => {
  fireEvent.change(within(screen.getByRole("toolbar", { name: "Preview controls" })).getByRole("slider"), { target: { value: String(to) } });
};
const position = () => Number(within(screen.getByRole("toolbar", { name: "Preview controls" })).getByRole<HTMLInputElement>("slider").value);
const words = () => screen.queryByTestId("dictation-preview")?.textContent.trim();

it("opens from the gallery in a release, which has no flow player", async () => {
  const { pages, router } = await open(GALLERY);
  expect(pages.map(({ path }) => path)).not.toContain("dev/flows");
  fireEvent.click(screen.getByRole("link", { name: "Dictation preview" }));
  await pass();
  expect(router.state.location.pathname).toBe(PREVIEW);
  expect(screen.getByRole("button", { name: "Play" })).toBeInTheDocument();
});

it("keeps the flow player in development builds", async () => {
  const { pages } = await open(PREVIEW, { dev: true });
  expect(pages.map(({ path }) => path)).toEqual(expect.arrayContaining(["dev/flows", "dev/dictation"]));
});

it("plays, pauses, scrubs and tunes without the desktop, a microphone or a network", async () => {
  await open();
  press("Play");
  await pass(2.2);
  expect(words()).toBe("The internet");
  press("Pause");
  const paused = position();
  await pass(0.5);
  expect(position()).toBe(paused);
  scrub(4.9);
  await pass();
  expect(words()).toContain("interpersonal communication.");
  scrub(0.5);
  await pass();
  expect(words()).toBe("Listening…");
  fireEvent.change(screen.getByRole("slider", { name: "glow" }), { target: { value: "2" } });
  await pass();
  expect(screen.getByTestId("dictation-canvas")).toBeInTheDocument();
  // To the end, and once more from the start.
  scrub(7.3);
  await pass();
  press("Play");
  await pass(0.5);
  press("Play");
  await pass(0.5);
  expect(position()).toBeGreaterThan(0.3);
  expect(position()).toBeLessThan(0.7);

  expect(invoke).not.toHaveBeenCalled();
  expect(network).not.toHaveBeenCalled();
  expect(microphone).not.toHaveBeenCalled();
});

it("follows the accent and theme like the composer, while paused too", async () => {
  const { settings, unmount } = await open(`${PREVIEW}?moment=speech`);
  const seen = new Map<string, string[]>();
  for (const theme of ["dark", "light"] as const)
    for (const accent of ["orchid", "jade"] as const) {
      act(() => { settings.setState({ theme, accent }); });
      await pass();
      seen.set(`${theme} ${accent}`, drawn.colors);
      expect(screen.getByLabelText("Body")).toHaveValue(drawn.colors[1]);
    }
  expect(new Set([...seen.values()].map(String)).size).toBe(4);
  unmount();

  // The stage as the composer mounts it, without options.
  const { DictationStage } = await import("../../../components/ChatWindow/DictationStage");
  drawn.colors = [];
  render(<DictationStage phase="recording" preview="" elapsed={0} draftEmpty voice={null} onStop={vi.fn()} onCancel={vi.fn()} />);
  await pass();
  expect(drawn.colors).toEqual(seen.get("light jade"));
});

it("overrides the look for the preview only", async () => {
  const { settings, router } = await open(`${PREVIEW}?moment=speech`);
  const root = document.documentElement;
  const before = settings.getState();
  const stored = JSON.stringify(localStorage);
  const usual = drawn.colors;

  press("Original Aurora");
  await pass();
  expect(drawn.colors).toEqual(["#5685ff", "#a78bfa", "#f0abfc", "#f8faff"]);
  fireEvent.change(screen.getByLabelText("Crest"), { target: { value: "#00ff00" } });
  await pass();
  expect(drawn.colors).toEqual(["#5685ff", "#a78bfa", "#00ff00", "#f8faff"]);
  press("App accent");
  press("light");
  press("Jade");
  await pass();
  expect([root.className, root.dataset.accent]).toEqual(["light", "jade"]);
  expect(drawn.colors).not.toEqual(usual);
  expect(settings.getState()).toBe(before);
  expect(JSON.stringify(localStorage)).toBe(stored);

  // A new setting shows at once.
  act(() => { settings.setState({ accent: "iris" }); });
  expect([root.className, root.dataset.accent]).toEqual(["dark", "iris"]);
  press("light");
  await act(() => router.navigate(GALLERY));
  expect([root.className, root.dataset.accent]).toEqual(["dark", "iris"]);
});

it("shows words at once and no canvas with reduced motion", async () => {
  vi.stubGlobal("matchMedia", (query: string) => ({
    matches: query.includes("reduced-motion"), media: query, addEventListener: vi.fn(), removeEventListener: vi.fn(),
  }));
  await open();
  press("Play");
  await pass(2.2);
  expect(screen.queryByTestId("dictation-canvas")).toBeNull();
  expect(screen.getByRole("meter", { name: "Microphone level" })).toBeInTheDocument();
  expect(screen.getByText("internet").style.opacity).toBe("");
});

it("stops when closed, however often it was opened", async () => {
  const { router } = await open(GALLERY);
  const { getThinkingLineRenderer } = await import("../../../components/ThinkingLine");
  await act(() => router.navigate("/nowhere"));
  await pass();
  expect(frames.size).toBe(0);
  for (let visit = 0; visit < 4; visit++) {
    await act(() => router.navigate(PREVIEW));
    await pass();
    press("Play");
    await pass(0.3);
    expect(frames.size).toBeGreaterThan(0);
    await act(() => router.navigate("/nowhere"));
    await pass();
    expect(frames.size).toBe(0);
    expect(getThinkingLineRenderer().getStats().instances).toBe(0);
  }
  expect(drawn.shared).toHaveLength(1);
});
