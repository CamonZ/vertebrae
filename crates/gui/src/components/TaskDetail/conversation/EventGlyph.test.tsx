import { describe, it, expect } from "vitest";
import { render, screen } from "@testing-library/react";
import { EventGlyph, resolveGlyph } from "./EventGlyph";
import type { ConversationEvent } from "../../../types/conversation";
import type {
  ThresholdMarker,
  ToolMarker,
  MainMarker,
  DelegationEdge,
  ThresholdMarkerKind,
} from "./legacyMarkers";

const threshold = (kind: ThresholdMarkerKind): ThresholdMarker => ({
  lane: "threshold",
  kind,
  x: 0,
  timestampMs: 0,
  executionId: "e",
  taskId: "t",
  fromStep: null,
  toStep: null,
  label: "",
});

const toolMarker = (
  toolName: string,
  kind: "tool_use" | "tool_result",
  isError = false,
): ToolMarker => ({
  lane: "tool",
  kind,
  x: 0,
  timestampMs: 0,
  executionId: "e",
  taskId: "t",
  toolId: "tu-1",
  toolName,
  isError,
});

describe("resolveGlyph", () => {
  it("maps threshold markers to expected glyphs and variants", () => {
    const cases: Array<[ThresholdMarkerKind, string, string]> = [
      ["transition", "arrow-right", "default"],
      ["retry", "rotate-cw", "default"],
      ["rejection", "x-circle", "error"],
      ["approval", "check-circle", "default"],
      ["model_fallback", "shuffle", "default"],
      ["execution_start", "play-circle", "default"],
      ["execution_end", "flag", "default"],
    ];
    for (const [kind, glyph, variant] of cases) {
      const r = resolveGlyph(threshold(kind));
      expect(r.glyph).toBe(glyph);
      expect(r.variant).toBe(variant);
    }
  });

  it("maps tool, main, and delegation markers", () => {
    expect(resolveGlyph(toolMarker("Bash", "tool_use"))).toEqual({
      glyph: "terminal",
      variant: "default",
      label: "tool call",
    });
    expect(resolveGlyph(toolMarker("Read", "tool_result", false))).toEqual({
      glyph: "file-text",
      variant: "filled",
      label: "tool result",
    });
    expect(resolveGlyph(toolMarker("Edit", "tool_result", true))).toEqual({
      glyph: "edit",
      variant: "error",
      label: "tool error",
    });
    expect(resolveGlyph(toolMarker("UnknownTool", "tool_use")).glyph).toBe("wrench");
    expect(resolveGlyph(toolMarker("custom_search_tool", "tool_use")).glyph).toBe("search");

    const main: MainMarker = {
      lane: "main",
      kind: "message",
      x: 0,
      timestampMs: 0,
      executionId: "e",
      taskId: "t",
      rowIndex: 0,
    };
    expect(resolveGlyph(main)).toMatchObject({ glyph: "brain", label: "thinking" });

    const delegation: DelegationEdge = {
      lane: "delegation",
      x: 0,
      timestampMs: 0,
      parentTaskId: "p",
      childTaskId: "c",
      parentTaskRunId: null,
      childTaskRunId: null,
      parentRowIndex: 0,
      childRowIndex: 1,
      childLevel: "ticket",
    };
    expect(resolveGlyph(delegation)).toMatchObject({ glyph: "git-branch", label: "delegation" });
  });

  it("maps conversation events", () => {
    const ts = "2026-01-01T00:00:00Z";
    const events: Array<[ConversationEvent, string, string?]> = [
      [{ kind: "session_start", timestamp: ts, model: "claude", sessionId: "s-1" }, "play"],
      [{ kind: "session_end", timestamp: ts, durationMs: 100, numTurns: 1, costUsd: 0 }, "stop"],
      [{ kind: "thinking", timestamp: ts, text: "hmm" }, "brain"],
      [
        {
          kind: "tool_call",
          timestamp: ts,
          toolId: "tu-1",
          toolName: "Bash",
          displayName: "Bash",
          icon: "terminal",
          summary: "ls",
          input: {},
        },
        "terminal",
      ],
      [{ kind: "tool_result", timestamp: ts, toolUseId: "tu-1", isError: false, result: "ok" }, "wrench", "filled"],
      [{ kind: "tool_result", timestamp: ts, toolUseId: "tu-1", isError: true, result: "boom" }, "wrench", "error"],
    ];

    for (const [ev, glyph, variant] of events) {
      const r = resolveGlyph(ev);
      expect(r.glyph).toBe(glyph);
      if (variant) expect(r.variant).toBe(variant);
    }
  });
});

describe("EventGlyph component", () => {
  it("renders metadata, size, fill variants, error tint, title override, and className", () => {
    const { rerender } = render(
      <EventGlyph
        event={threshold("approval")}
        size={24}
        title="Approved by reviewer"
        className="ml-2 my-custom"
      />,
    );
    const el = screen.getByTestId("event-glyph");
    expect(el).toHaveAttribute("data-glyph", "check-circle");
    expect(el).toHaveAttribute("data-variant", "default");
    expect(el).toHaveAttribute("title", "Approved by reviewer");
    expect(el.className).toContain("ml-2");
    expect(el.className).toContain("text-[var(--color-fg-soft)]");

    const svg = el.querySelector("svg");
    expect(svg).toHaveAttribute("width", "24");
    expect(svg).toHaveAttribute("fill", "none");

    rerender(<EventGlyph event={toolMarker("Read", "tool_result", false)} />);
    expect(screen.getByTestId("event-glyph").querySelector("svg")).toHaveAttribute(
      "fill",
      "currentColor",
    );

    rerender(<EventGlyph event={threshold("rejection")} />);
    expect(screen.getByTestId("event-glyph").className).toContain("text-[var(--color-err)]");
  });
});
