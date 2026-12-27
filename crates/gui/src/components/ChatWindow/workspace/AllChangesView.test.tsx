import { required } from "../../../test/required";
import { fireEvent, render, screen } from "@testing-library/react";
import { forwardRef, useImperativeHandle, useMemo, type ReactNode, type Ref } from "react";
import userEvent from "@testing-library/user-event";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import type { CodeViewDiffItem } from "@pierre/diffs/react";
import AllChangesRenderer, { type AllChangesViewProps } from "./AllChangesView";
import { inDiffOrder } from "./diffOrder";
import { ComparisonScores } from "./comparisonScores";
import { preparePatches } from "../../thread/toolChange/preparePatches";
import type { ComparisonScore, WorktreeChange } from "../../../bindings";

const scrollTo = vi.fn();
const containerScroll = vi.fn();
let renderedItems: readonly CodeViewDiffItem[] = [];
let renderedSelection: unknown;
let renderedDiffStyle: string | undefined;

type MockProps = {
  items: readonly CodeViewDiffItem[];
  options: { diffStyle?: string };
  selectedLines?: unknown;
  renderCustomHeader(item: CodeViewDiffItem): ReactNode;
  renderCodeViewHeader?(): ReactNode;
  containerRef?: Ref<HTMLDivElement>;
};

vi.mock("@pierre/diffs/react", async (importOriginal) => ({
  ...(await importOriginal<typeof import("@pierre/diffs/react")>()),
  CodeView: forwardRef(function CodeView(props: MockProps, ref) {
    useImperativeHandle(ref, () => ({ scrollTo, getInstance: () => undefined }));
    renderedItems = props.items;
    renderedSelection = props.selectedLines;
    renderedDiffStyle = props.options.diffStyle;
    return <div ref={props.containerRef}>{props.renderCodeViewHeader?.()}{props.items.map((item) => <div key={item.id}>{props.renderCustomHeader(item)}</div>)}</div>;
  }),
}));

const patch = (p: string) => `diff --git a/${p} b/${p}\n--- a/${p}\n+++ b/${p}\n@@ -1 +1 @@\n-a\n+b\n`;
const mkFile = (p: string, extra: Partial<WorktreeChange> = {}): WorktreeChange => ({
  path: p, old_path: null, status: "modified", marker: null, totals: { additions: 1, deletions: 1, binary_files: 0 }, patch: patch(p), ...extra,
});
const files = [mkFile("a.ts"), mkFile("image.png", { status: "added", marker: "binary", patch: "" }), mkFile("mode.sh", { patch: "" })];
const twoFiles = [mkFile("a.ts"), mkFile("b.ts")];

function AllChangesView(props: Omit<AllChangesViewProps, "parsedPatches">) {
  const parsedPatches = useMemo(() => preparePatches({ kind: "patch", patches: props.files.map((f) => (f.marker ? "" : f.patch)), review: true }), [props.files]);
  return <AllChangesRenderer {...props} parsedPatches={parsedPatches} />;
}

beforeEach(() => {
  scrollTo.mockReset(); containerScroll.mockReset();
  HTMLElement.prototype.scrollTo = containerScroll as unknown as HTMLElement["scrollTo"];
  vi.stubGlobal("requestAnimationFrame", (cb: FrameRequestCallback) => { cb(0); return 0; });
  vi.stubGlobal("cancelAnimationFrame", () => {});
});
afterEach(() => vi.unstubAllGlobals());

describe("AllChangesView", () => {
  it("virtualizes text diffs, lists fallbacks, and preserves fileDiff on layout change", () => {
    const onOpen = vi.fn();
    const view = render(<AllChangesView files={files} jumpTarget={null} onOpen={onOpen} diffStyle="unified" />);
    expect(renderedItems.map((i) => i.id)).toEqual(["a.ts"]);
    expect([renderedItems[0]?.fileDiff.isPartial, renderedDiffStyle]).toEqual([true, "unified"]);
    expect(screen.getByText("Binary file — diff not shown")).toBeVisible();
    expect(screen.getByText("No text hunks (mode or metadata change).")).toBeVisible();
    fireEvent.click(screen.getByRole("button", { name: "Open a.ts" }));
    expect(onOpen).toHaveBeenCalledExactlyOnceWith("a.ts");

    const diff = required(renderedItems[0]).fileDiff;
    view.rerender(<AllChangesView files={files} jumpTarget={null} onOpen={onOpen} diffStyle="split" />);
    expect([renderedDiffStyle, required(renderedItems[0]).fileDiff]).toEqual(["split", diff]);
  });

  it("shows the files in the order inDiffOrder gives", () => {
    const mixed = [mkFile("b.ts"), ...files];
    const parsed = preparePatches({ kind: "patch", patches: mixed.map((f) => (f.marker ? "" : f.patch)), review: true });
    const { container } = render(<AllChangesView files={mixed} jumpTarget={null} />);
    const shown = Array.from(container.querySelectorAll("[data-changes-path]"), (row) => row.getAttribute("data-changes-path"));

    expect(shown).toEqual(["image.png", "mode.sh", "b.ts", "a.ts"]);
    expect(inDiffOrder(mixed, parsed).files.map((f) => f.path)).toEqual(shown);
  });

  it("folds independently via toggle, keyboard, and name click unless selecting text", async () => {
    const user = userEvent.setup();
    render(<AllChangesView files={twoFiles} jumpTarget={null} onOpen={vi.fn()} />);
    const toggle = screen.getByRole("button", { name: "Toggle diff for a.ts" });
    const name = screen.getByText("a.ts", { selector: ".changes-diff-name" });
    const version = required(required(renderedItems[0]).version);

    document.getSelection()?.selectAllChildren(name);
    fireEvent.click(name);
    expect(toggle).toHaveAttribute("aria-expanded", "true");
    document.getSelection()?.removeAllRanges();
    fireEvent.click(name);
    expect(renderedItems.map((i) => i.collapsed)).toEqual([true, false]);
    expect(required(renderedItems[0]).version).toBeGreaterThan(version);

    toggle.focus();
    await user.keyboard("{Enter}");
    expect(toggle).toHaveAttribute("aria-expanded", "true");
    await user.keyboard(" ");
    expect(toggle).toHaveAttribute("aria-expanded", "false");
  });

  it("handles jump scrolling, focusHeader without unfolding, line ranges, and header signal chips", () => {
    const props = { files, onOpen: vi.fn() };
    const view = render(<AllChangesView {...props} jumpTarget={{ path: "a.ts", nonce: 1 }} />);
    expect(scrollTo).toHaveBeenCalledExactlyOnceWith({ type: "item", id: "a.ts", align: "start" });
    view.rerender(<AllChangesView {...props} files={[...files]} jumpTarget={{ path: "a.ts", nonce: 1 }} />);
    expect(scrollTo).toHaveBeenCalledTimes(1);

    const header = screen.getByRole("button", { name: "Toggle diff for a.ts" });
    fireEvent.click(header);
    view.rerender(<AllChangesView {...props} jumpTarget={{ path: "a.ts", nonce: 2, focusHeader: true }} />);
    expect(header).toHaveFocus();
    expect(header).toHaveAttribute("aria-expanded", "false");

    view.rerender(<AllChangesView {...props} jumpTarget={{ path: "a.ts", line: 1, endLine: 2, side: "old", nonce: 3 }} />);
    expect(required(renderedItems[0]).collapsed).toBe(false);
    expect(renderedSelection).toEqual({ id: "a.ts", range: { start: 1, end: 2, side: "deletions" } });
    expect(scrollTo).toHaveBeenLastCalledWith({ type: "line", id: "a.ts", lineNumber: 1, side: "deletions", align: "center" });

    view.rerender(<AllChangesView {...props} jumpTarget={{ path: "image.png", nonce: 4, focusHeader: true }} />);
    expect(containerScroll).toHaveBeenCalledExactlyOnceWith({ top: 0, behavior: "auto" });
    expect(document.activeElement).toHaveTextContent("image.png");

    const unit = (kind: "file" | "diff", signals: ComparisonScore["signals"]): ComparisonScore => ({
      kind, path: "a.ts", line: 1, end_line: 1, scores: { gguf_sha256: "m", ui_hidden_probes: [], heads: {} }, signals,
    });
    view.rerender(
      <ComparisonScores.Provider value={[
        unit("file", [{ head: "aposd_file", probe: "s4_4_interface_small_relative_to_functionality", confidence: 0.9, band: "strong" }, { head: "aposd_file", probe: "retired", confidence: 1, band: "strong" }]),
        unit("diff", [{ head: "aposd_diff", probe: "s2_4_diff_adds_special_case", confidence: 0.9, band: "strong" }]),
      ]}><AllChangesView {...props} jumpTarget={null} /></ComparisonScores.Provider>
    );
    fireEvent.click(screen.getByRole("button", { name: "Model’s read of this file" }));
    const fileGroup = screen.getByRole("group", { name: "Whole file signals" });
    expect(Array.from(fileGroup.querySelectorAll("button"), (c) => [c.textContent, c.dataset.band])).toEqual([["shallow interface, strong signal", "strong"]]);
    expect(screen.getByRole("group", { name: "Change signals" }).firstElementChild).toHaveTextContent(/^This change$/);
  });
});
