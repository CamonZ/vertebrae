import { required } from "../../test/required";
import { act, fireEvent, render, screen } from "@testing-library/react";
import { afterEach, describe, expect, it, vi } from "vitest";
import { BackgroundActivityPanel } from "./BackgroundActivityPanel";
import { formatElapsed } from "./backgroundActivity";
import { BACKGROUND_LIST_KEYS, keyHintText } from "./chatShortcuts";
import { focusedPaletteScopes } from "../CommandPalette/paletteScopes";
import { applyBackgroundUpdate, EMPTY_BACKGROUND_WORK, markBackgroundWorkStale, type BackgroundWorkState, type BackgroundWorkUpdate } from "../../chat/backgroundWork";

vi.mock("../../bindings", () => ({ commands: {}, events: {} }));

const update = (o: Partial<BackgroundWorkUpdate>): BackgroundWorkUpdate => ({
  eventId: o.eventId ?? `${o.workId ?? "w"}-${o.status ?? "running"}`, workId: "w", generation: 0, kind: "command", providerKind: null,
  status: "running", description: null, progress: null, launchToolId: null, startedAt: null, finishedAt: null, error: null,
  observedAt: "2026-11-13T12:00:00Z", turnId: null, threadId: null, ...o,
});
const state = (...u: Partial<BackgroundWorkUpdate>[]): BackgroundWorkState => u.reduce((c, n) => applyBackgroundUpdate(c, update(n), { live: true }).state, EMPTY_BACKGROUND_WORK);

describe("BackgroundActivityPanel", () => {
  afterEach(() => vi.useRealTimers());

  it("renders empty/settled states, ticks elapsed without fabricating missing fields, counts fresh vs stale, and closes", () => {
    vi.useFakeTimers();
    let now = Date.parse("2026-11-13T12:01:05Z");
    const onClose = vi.fn();
    const { rerender } = render(<BackgroundActivityPanel work={EMPTY_BACKGROUND_WORK} />);
    expect(screen.queryByRole("banner")).toBeNull();
    expect(screen.getByText("No background tasks are running.")).toBeInTheDocument();
    expect(document.querySelector(".side-empty-state")).not.toBeNull();

    rerender(<BackgroundActivityPanel work={state({ workId: "a", description: "dev" }, { workId: "a", status: "completed" })} />);
    expect(screen.queryAllByTestId("background-activity-row")).toHaveLength(0);

    rerender(<BackgroundActivityPanel now={() => now} work={state({ workId: "dev", description: "npm run dev", progress: "listening on :5173", startedAt: "2026-11-13T12:00:00Z" })} />);
    expect(screen.getByTestId("background-activity-progress")).toHaveTextContent("listening on :5173");
    expect(screen.getByTestId("background-activity-elapsed")).toHaveTextContent("1m 05s");
    now += 2_000; act(() => vi.advanceTimersByTime(1_000));
    expect(screen.getByTestId("background-activity-elapsed")).toHaveTextContent("1m 07s");

    rerender(<BackgroundActivityPanel work={state({ workId: "w", description: "Audit" })} />);
    expect(screen.queryByTestId("background-activity-elapsed")).toBeNull();
    expect(screen.queryByTestId("background-activity-progress")).toBeNull();

    let work = markBackgroundWorkStale(state({ workId: "a", description: "server" }, { workId: "b", kind: "other", description: "index" }));
    work = applyBackgroundUpdate(work, update({ workId: "c", description: "tests", eventId: "c" }), { live: true }).state;
    rerender(<BackgroundActivityPanel work={work} onClose={onClose} />);
    expect(screen.getByTestId("background-activity").dataset.activeCount).toBe("1");
    expect(screen.getByText("1 background task running · 2 unconfirmed")).toBeInTheDocument();
    expect(screen.getAllByTestId("background-activity-row").map((r) => r.dataset.fresh)).toEqual(["false", "false", "true"]);
    fireEvent.click(screen.getByRole("button", { name: "Close Background tasks panel" }));
    expect(onClose).toHaveBeenCalledTimes(1);

    for (const [ms, txt] of [[0, "0s"], [12_400, "12s"], [185_000, "3m 05s"], [3_720_000, "1h 02m"], [-5_000, "0s"]] as const) expect(formatElapsed(ms)).toBe(txt);
  });

  it("supports keyboard nav, output toggle, clipboard copy, palette scope, and row-specific capabilities", () => {
    const writeText = vi.fn<(text: string) => Promise<void>>(async () => {});
    Object.defineProperty(navigator, "clipboard", { configurable: true, value: { writeText } });
    render(<BackgroundActivityPanel work={state({ workId: "dev", description: "npm run dev", progress: "ready on :1420" }, { workId: "quiet", description: "npm run build" }, { workId: "internal-id", progress: "working" })} />);
    const section = screen.getByRole("region", { name: "Background tasks" });
    const [dev, quiet, unnamed] = screen.getAllByTestId("background-activity-row");
    act(() => { section.focus(); });
    fireEvent.keyDown(section, { key: "ArrowDown" }); expect(dev).toHaveFocus();
    fireEvent.keyDown(required(dev), { key: "ArrowDown" }); expect(quiet).toHaveFocus();
    fireEvent.keyDown(required(quiet), { key: "ArrowUp" }); expect(dev).toHaveFocus();

    fireEvent.keyDown(required(dev), { key: "Enter" }); expect(dev).toHaveAttribute("aria-expanded", "true");
    fireEvent.keyDown(required(dev), { key: "Enter" }); expect(dev).toHaveAttribute("aria-expanded", "false");
    fireEvent.keyDown(required(dev), { key: "c", code: "KeyC", metaKey: true });
    expect(writeText).toHaveBeenCalledExactlyOnceWith("npm run dev");

    const { contexts, initial } = focusedPaletteScopes();
    expect(initial).toBe("background");
    const move = { key: keyHintText(BACKGROUND_LIST_KEYS.move) };
    expect(required(contexts[0]).items.map((i) => [i.label, i.access, i.hint])).toEqual([
      ["Next task", move, "npm run dev"], ["Previous task", move, "npm run dev"],
      [BACKGROUND_LIST_KEYS.output.label, { key: "↵" }, "npm run dev"],
      [BACKGROUND_LIST_KEYS.copy.label, { key: keyHintText(BACKGROUND_LIST_KEYS.copy) }, "npm run dev"],
    ]);
    act(() => required(required(contexts[0]).items.find((i) => i.label === "Next task")).run());
    expect(quiet).toHaveFocus();
    const quietLabels = required(focusedPaletteScopes().contexts[0]).items.map((i) => i.label);
    expect(quietLabels).not.toContain(BACKGROUND_LIST_KEYS.output.label);
    expect(quietLabels.join(" ")).not.toMatch(/stop/i);
    expect(quiet).toHaveAttribute("aria-keyshortcuts", "Meta+C");
    expect(unnamed).toHaveAttribute("aria-keyshortcuts", "Enter");
    writeText.mockClear();
    fireEvent.keyDown(required(unnamed), { key: "c", code: "KeyC", metaKey: true });
    expect(writeText).not.toHaveBeenCalled();
  });
});
