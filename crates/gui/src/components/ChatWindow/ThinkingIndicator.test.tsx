import { required } from "../../test/required";
import { afterEach, describe, expect, it, vi } from "vitest";
import { render, screen } from "@testing-library/react";
import { normalizeStatusText } from "../ThinkingLine/textFit";
import { ThinkingIndicator } from "./ThinkingIndicator";
import { FUTURISTIC_COMPACTING_ACTIONS, FUTURISTIC_COMPACTING_PHRASES, FUTURISTIC_THINKING_PHRASES } from "./thinkingPhrases";

const gpu = vi.hoisted(() => ({ available: true }));
vi.mock("../ThinkingLine/renderer", () => ({
  getThinkingLineRenderer: () => ({
    subscribe: () => () => {}, isAvailable: () => gpu.available,
    attach: () => ({ update() {}, resize() {}, setVisible() {}, dispose() {} }),
  }),
}));

describe("ThinkingIndicator", () => {
  afterEach(() => { gpu.available = true; vi.restoreAllMocks(); });

  it.each(["shimmer", "uplink", "assembler"] as const)("falls back when WebGL2 is unavailable (%s full & compact)", (style) => {
    gpu.available = false;
    vi.spyOn(Math, "random").mockReturnValue(0);
    const { rerender } = render(<ThinkingIndicator style={style} />);
    const label = required(screen.getByRole("status").getAttribute("aria-label"));
    expect(screen.queryByTestId("thinking-line")).not.toBeInTheDocument();
    const fallback = screen.getByTestId("thinking-line-fallback");
    expect(fallback).toHaveTextContent(normalizeStatusText(label));
    expect(fallback.querySelector(".text-secondary")).not.toBeNull();

    rerender(<ThinkingIndicator style={style} compact />);
    expect(screen.getByTestId("thinking-line-fallback")).toHaveTextContent("");
    expect(screen.getByTestId("thinking-line-fallback")).toHaveStyle({ width: "40px", height: "10px" });
    expect(screen.getByRole("status")).toHaveAccessibleName(/\S/);
  });

  it("renders default shimmer, compacting mode, compact badge, and semantic labels", () => {
    const { rerender } = render(<ThinkingIndicator />);
    expect(screen.getByText("Thinking…")).toBeInTheDocument();
    expect(screen.getByTestId("thinking-line")).toHaveAttribute("data-variant", "shimmer");
    expect(screen.getByTestId("thinking-line")).toHaveAttribute("data-mode", "thinking");
    expect(screen.getByTestId("thinking-line-box")).toHaveClass("text-secondary", "thinking-indicator__line");
    expect(screen.getByTestId("thinking-line-box")).not.toHaveClass("font-mono");

    rerender(<ThinkingIndicator label="Compacting conversation…" />);
    expect(screen.getByTestId("thinking-line")).toHaveAttribute("data-mode", "compacting");
    expect(screen.getByRole("status")).toHaveAccessibleName("Compacting conversation…");

    rerender(<ThinkingIndicator compact />);
    expect(screen.getByTestId("thinking-indicator")).toHaveAttribute("data-compact", "true");
    expect(screen.queryByText("Thinking…")).not.toBeInTheDocument();
    expect(screen.getByTestId("thinking-line-box")).toHaveStyle({ width: "40px", height: "10px" });

    rerender(<ThinkingIndicator style="uplink" label="Stopping…" />);
    expect(screen.getByRole("status")).toHaveAccessibleName("Stopping…");
  });

  it("uses stable sci-fi phrases for thinking and compacting in expressive styles", () => {
    const random = vi.spyOn(Math, "random").mockReturnValue(0);
    const { rerender } = render(<ThinkingIndicator style="uplink" />);
    const thinking = screen.getByRole("status").textContent ?? "";
    expect(FUTURISTIC_THINKING_PHRASES).toContain(thinking);
    random.mockReturnValue(0.99);
    rerender(<ThinkingIndicator style="uplink" />);
    expect(screen.getByRole("status")).toHaveTextContent(thinking);

    random.mockReturnValue(0);
    rerender(<ThinkingIndicator style="assembler" label="Compacting conversation…" />);
    const compacting = screen.getByRole("status").textContent ?? "";
    expect(FUTURISTIC_COMPACTING_PHRASES).toHaveLength(50);
    expect(FUTURISTIC_COMPACTING_PHRASES).toContain(compacting);
    expect(FUTURISTIC_COMPACTING_PHRASES.every((p) => FUTURISTIC_COMPACTING_ACTIONS.some((a) => p.startsWith(`${a} `)))).toBe(true);
    expect(FUTURISTIC_THINKING_PHRASES.every((p) => !FUTURISTIC_COMPACTING_ACTIONS.some((a) => p.startsWith(`${a} `)))).toBe(true);
    random.mockReturnValue(0.99);
    rerender(<ThinkingIndicator style="assembler" label="Compacting conversation…" />);
    expect(screen.getByRole("status")).toHaveTextContent(compacting);

    rerender(<ThinkingIndicator compact label="Compacting conversation…" style="uplink" />);
    expect(screen.getByTestId("thinking-line")).toHaveAttribute("data-mode", "compacting");
    expect(FUTURISTIC_COMPACTING_PHRASES).toContain(screen.getByRole("status").getAttribute("aria-label"));
  });
});
