import { required } from "../../../test/required";
import { act, fireEvent, render, screen } from "@testing-library/react";
import { forwardRef, useEffect, useImperativeHandle, useMemo, type ReactNode, type Ref } from "react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import type { CodeViewDiffItem } from "@pierre/diffs/react";
import AllChangesRenderer, { type AllChangesViewProps } from "./AllChangesView";
import { preparePatches } from "../../thread/toolChange/preparePatches";
import { parsePatch } from "../../thread/toolChange/diffLineMapper";
import type { ChangeSides, SemanticOutcome, WorktreeChange } from "../../../bindings";

const scrollTo = vi.fn();
let listOnNextFrame = false;

type MockProps = {
  items: readonly CodeViewDiffItem<{ commentIds: string[] }>[];
  options: { onPostRender?(node: HTMLElement, instance: unknown): void };
  renderCustomHeader(item: CodeViewDiffItem<{ commentIds: string[] }>): ReactNode;
  containerRef?: Ref<HTMLDivElement>;
};

vi.mock("@pierre/diffs/react", async (importOriginal) => ({
  ...(await importOriginal<typeof import("@pierre/diffs/react")>()),
  CodeView: forwardRef(function CodeView(props: MockProps, ref) {
    const instances = useMemo(() => new Map<string, object>(), []);
    const listed = useMemo(() => new Set<string>(), []);
    const all = () => props.items.map((item) => {
      if (!instances.has(item.id)) instances.set(item.id, { getLineIndex: (l: number, s: string) => [l, s === "additions" ? 1 : 0] });
      return { id: item.id, type: "diff", item, instance: instances.get(item.id), element: document.body };
    });
    useImperativeHandle(ref, () => ({ scrollTo, getInstance: () => ({ getRenderedItems: () => all().filter((i) => listed.has(i.id)) }) }));
    useEffect(() => {
      const items = all();
      for (const item of items) props.options.onPostRender?.(document.body, item.instance);
      const list = () => { for (const item of items) listed.add(item.id); };
      if (listOnNextFrame) requestAnimationFrame(list); else list();
    });
    return (
      <div ref={props.containerRef}>
        {props.items.map((item) => (
          <section key={item.id} aria-label={`diff ${item.id}`} data-version={item.version} data-hunk-starts={item.fileDiff.hunks.map((h) => h.additionStart).join(",")}>
            {props.renderCustomHeader(item)}
          </section>
        ))}
      </div>
    );
  }),
}));

const change = (path: string, patch: string): WorktreeChange =>
  ({ path, old_path: null, status: "modified", marker: null, totals: { additions: 1, deletions: 1, binary_files: 0 }, patch });
const files = [
  change("f.ts", "diff --git a/f.ts b/f.ts\n--- a/f.ts\n+++ b/f.ts\n@@ -12,7 +12,7 @@\n   a();\n   b();\n   c();\n-  count += 1;\n+  count += 2;\n   d();\n   e();\n   f();\n"),
  change("notes.md", "diff --git a/notes.md b/notes.md\n--- a/notes.md\n+++ b/notes.md\n@@ -1 +1 @@\n-a\n+b\n"),
  change("fmt.rs", "diff --git a/fmt.rs b/fmt.rs\n--- a/fmt.rs\n+++ b/fmt.rs\n@@ -1,1 +1,3 @@\n-fn a() { 1 }\n+fn a() {\n+    1\n+}\n"),
];
const results: Record<string, SemanticOutcome> = {
  "f.ts": { status: "semantic", language: "typescript", declarations: [{ scope: [], subject: { kind: "function", keyword: "function", name: "f", old_line: 10, new_line: 10 }, change: { kind: "modified" }, facts: { items: [], omitted: 0 }, parts: [{ kind: "changed", old: { start: 15, end: 15 }, new: { start: 15, end: 15 }, facts: { items: [], omitted: 0 } }] }] },
  "notes.md": { status: "fallback", reason: "unsupported_language" },
  "fmt.rs": { status: "semantic", language: "rust", declarations: [] },
};
function sides(patch: string, semantic: SemanticOutcome | null): ChangeSides {
  const old: string[] = []; const next: string[] = [];
  for (const h of required(parsePatch(patch)[0]).hunks) for (const r of h.rows) { if (r.oldLine !== null) old[r.oldLine - 1] = r.text; if (r.newLine !== null) next[r.newLine - 1] = r.text; }
  const txt = (ls: string[]) => ({ kind: "text" as const, contents: `${Array.from(ls, (l) => l ?? "").join("\n")}\n`, revision: "r" });
  return { old: txt(old), new: txt(next), semantic };
}
const loader = (out: (c: WorktreeChange) => Promise<SemanticOutcome>) => async (c: WorktreeChange, sem: boolean) => sides(c.patch, sem ? await out(c) : null);
function AllChangesView(props: Omit<AllChangesViewProps, "parsedPatches" | "jumpTarget" | "onOpen">) {
  const parsedPatches = useMemo(() => preparePatches({ kind: "patch", patches: props.files.map((f) => f.patch), review: true }), [props.files]);
  return <AllChangesRenderer {...props} parsedPatches={parsedPatches} jumpTarget={null} onOpen={() => {}} />;
}
const load = vi.fn(loader((f) => Promise.resolve(required(results[f.path]))));

beforeEach(() => { load.mockClear(); scrollTo.mockReset(); vi.stubGlobal("requestAnimationFrame", (cb: FrameRequestCallback) => { cb(0); return 0; }); vi.stubGlobal("cancelAnimationFrame", () => {}); });
afterEach(() => { vi.unstubAllGlobals(); listOnNextFrame = false; });

describe("AllChangesView semantic data", () => {
  it("reads semantics once (even deferred), adds context, and marks formatting-only", async () => {
    const frames: FrameRequestCallback[] = [];
    vi.stubGlobal("requestAnimationFrame", (cb: FrameRequestCallback) => frames.push(cb));
    listOnNextFrame = true;
    render(<AllChangesView files={files} loadSides={load} />);
    await act(async () => {});
    await act(async () => { while (frames.length) frames.shift()?.(0); });
    expect(load.mock.calls.map(([f]) => f.path).sort()).toEqual(["f.ts", "fmt.rs", "notes.md"]);
    expect(screen.getByRole("region", { name: "diff f.ts" }).getAttribute("data-hunk-starts")).toBe("10,12");
    expect(screen.getByRole("region", { name: "diff fmt.rs" })).toHaveTextContent("formatting only");
    expect(screen.getByRole("button", { name: "Toggle diff for fmt.rs" })).toHaveAttribute("aria-expanded", "true");
    expect(screen.getByRole("region", { name: "diff notes.md" })).not.toHaveTextContent("line diff");
  });

  it("tracks pending/ready/off states, per-file re-versioning, viewed toggle, and moved summary", async () => {
    const pending = new Map<string, (o: SemanticOutcome) => void>();
    const onViewedChange = vi.fn();
    const { container, rerender } = render(<AllChangesView files={files} loadSides={loader((f) => new Promise((r) => pending.set(f.path, r)))} viewedPaths={new Set(["f.ts"])} onViewedChange={onViewedChange} />);
    await act(async () => {});
    const heading = () => container.querySelector('[data-changes-path="f.ts"]');
    const ver = (p: string) => screen.getByRole("region", { name: `diff ${p}` }).getAttribute("data-version");
    expect(heading()).toHaveAttribute("data-semantic", "pending");
    await act(async () => { required(pending.get("f.ts"))(required(results["f.ts"])); });
    const settled = ver("f.ts");
    expect(heading()).toHaveAttribute("data-semantic", "ready");
    await act(async () => { required(pending.get("notes.md"))(required(results["notes.md"])); });
    expect([ver("f.ts"), ver("notes.md") !== "0"]).toEqual([settled, true]);
    fireEvent.click(screen.getByRole("button", { name: "Toggle diff for f.ts" }));
    expect(onViewedChange).toHaveBeenCalledWith("f.ts", false);
    rerender(<AllChangesView files={files} />);
    await act(async () => {});
    expect(heading()).toHaveAttribute("data-semantic", "off");
    const moved: SemanticOutcome = { status: "semantic", language: "rust", declarations: [{ scope: [], subject: { kind: "function", keyword: "fn", name: "a", old_line: 1, new_line: 7 }, change: { kind: "moved", old: { start: 1, end: 3 }, new: { start: 7, end: 9 } }, facts: { items: [], omitted: 0 }, parts: [] }] };
    rerender(<AllChangesView files={[change("m.rs", "diff --git a/m.rs b/m.rs\n--- a/m.rs\n+++ b/m.rs\n@@ -1,3 +1,0 @@\n-fn a() {\n-    1\n-}\n@@ -9,1 +6,4 @@\n }\n+fn a() {\n+    1\n+}\n")]} loadSides={loader(() => Promise.resolve(moved))} />);
    await act(async () => {});
    expect(screen.getByRole("region", { name: "diff m.rs" })).toHaveTextContent("declarations: 1 moved");
  });
});
