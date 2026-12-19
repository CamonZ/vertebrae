import type { JsonValue } from "../../../bindings";
import { createLocalSession } from "../../../chat/openChat";
import { render, screen } from "@testing-library/react";
import { beforeEach, describe, expect, it, vi } from "vitest";
import { useChatStore } from "../../../stores/chatStore";
import { ChatSessionContext } from "./ChatSessionContext";
import { DEFAULT_DIFF_HEIGHT, MAX_DIFF_HEIGHT } from "./ResizableDiffViewport";
import { ToolRow } from "../EventRow";
import { PlainPatch, ToolChangeBlock } from "./ToolChangeBlock";
import { DiffReviewContext, type DiffReviewValue } from "./DiffReviewContext";
import { computePlacements, createDiffComment } from "./diffComments";
import { parsePatch } from "./diffLineMapper";
import { filePatch, numbered } from "./diffPatchBuilder.test.helpers";
import { parseWorktreeDelta } from "./worktreeDelta";

const near = vi.hoisted(() => ({ value: true }));
const seenAnnotations = vi.hoisted(() => [] as unknown[]);

vi.mock("../../../hooks/useNearViewport", () => ({ useNearViewport: () => near.value }));
vi.mock("@pierre/diffs/react", async () => {
  const { createContext } = await import("react");
  return {
    WorkerPoolContext: createContext(undefined),
    CodeView: ({ items }: { items: { id: string; fileDiff: { name: string }; annotations?: unknown[] }[] }) => {
      seenAnnotations.push(items.at(0)?.annotations);
      return <>{items.map((item) => <div key={item.id} data-testid="patch-diff">{item.fileDiff.name}</div>)}</>;
    },
  };
});

function seed(payload: JsonValue) {
  useChatStore.setState({
    sessions: {
      s1: {
        ...createLocalSession("Annotation"),
        id: "s1",
        toolAnnotations: {
          t1: { worktree_delta: { session_id: "s1", tool_id: "t1", recorded_at: "2024-01-01T12:00:00Z", kind: "worktree_delta", payload } },
        },
      },
    },
  });
}

const PATCH = "diff --git a/a b/a\n--- a/a\n+++ b/a\n@@ -1 +1 @@\n-x\n+y\n";

describe("ToolRow & ToolChangeBlock", () => {
  beforeEach(() => {
    useChatStore.setState({ sessions: {} });
    seenAnnotations.length = 0;
    near.value = true;
  });

  it("renders single/multi-file diffs, markers, malformed fallback, and pending guard", async () => {
    seed({ patch: PATCH + PATCH.replace(/\/a/g, "/b"), files: [{ path: "a", status: "modified" }, { path: "b", status: "modified" }] });
    const { rerender } = render(
      <ChatSessionContext.Provider value="s1">
        <ToolRow name="Edit" status="done" toolId="t1" body="tool output" />
      </ChatSessionContext.Provider>
    );
    expect(screen.getByText("2 files changed")).toBeTruthy();
    expect(screen.getByTitle("Worktree observation · cause not established")).toBeTruthy();
    expect((await screen.findAllByTestId("patch-diff")).map((d) => d.textContent)).toEqual(["a", "b"]);
    expect(screen.getByTestId("diff-viewport").style.maxHeight).toBe(`${String(DEFAULT_DIFF_HEIGHT)}px`);

    seed({ patch: "", files: [{ path: "b", status: "added", marker: { reason: "binary" } }] });
    rerender(<ChatSessionContext.Provider value="s1"><ToolRow name="Edit" status="done" toolId="t1" /></ChatSessionContext.Provider>);
    expect(screen.getByText(/Binary file/)).toBeTruthy();

    seed({ files: 3 });
    rerender(<ChatSessionContext.Provider value="s1"><ToolRow name="Edit" status="done" toolId="t1" /></ChatSessionContext.Provider>);
    expect(screen.getByRole("status").textContent).toMatch(/could not be/);

    seed({ patch: PATCH, files: [{ path: "a", status: "modified" }] });
    rerender(<ChatSessionContext.Provider value="s1"><ToolRow name="Edit" status="pending" toolId="t1" /></ChatSessionContext.Provider>);
    expect(screen.queryByTestId("tool-change-block")).toBeNull();
  });

  it("gates far-away review diffs and delivers annotations once near viewport", async () => {
    const base = numbered("l", 10);
    const patch = filePatch({ path: "f.ts", before: base, after: [...base.slice(0, 4), "X", ...base.slice(4)] });
    const delta = parseWorktreeDelta({ patch, files: [{ path: "f.ts", status: "modified" }] });
    const chain = [{ id: "t1", files: parsePatch(patch) }];
    const file = chain.at(0)?.files.at(0);
    if (!delta || !file) throw new Error("expected delta & file");
    const comment = createDiffComment({ id: "c1", body: "Why X?", home: { kind: "tool_call", toolUseId: "t1", toolName: "Edit" }, file, span: { side: "new", startLine: 5, endLine: 5 } });
    if (!comment) throw new Error("expected comment");
    const reviewVal: DiffReviewValue = {
      comments: [comment], placements: computePlacements([comment], chain, null), chain, worktree: null, focus: null,
      addComment: vi.fn(), updateComment: vi.fn(), removeComment: vi.fn(),
    };
    near.value = false;
    const view = render(
      <DiffReviewContext.Provider value={reviewVal}>
        <ToolChangeBlock delta={delta} toolName="Edit" toolId="t1" />
      </DiffReviewContext.Provider>
    );
    expect(screen.getByTestId("diff-placeholder")).toBeInTheDocument();
    expect(seenAnnotations).toHaveLength(0);

    near.value = true;
    view.rerender(
      <DiffReviewContext.Provider value={reviewVal}>
        <ToolChangeBlock delta={delta} toolName="Edit" toolId="t1" />
      </DiffReviewContext.Provider>
    );
    expect(await screen.findByTestId("patch-diff", {}, { timeout: 10_000 })).toBeInTheDocument();
    expect(seenAnnotations.at(-1)).toEqual([{ side: "additions", lineNumber: 5, metadata: { commentIds: ["c1"], draft: false } }]);
  });

  it("PlainPatch strips headers and caps laid-out rows to limit", () => {
    const rows = Array.from({ length: 500 }, (_, i) => `+line ${String(i)}`);
    render(<PlainPatch patches={[`diff --git a/a b/a\n--- a/a\n+++ b/a\n@@ -0,0 +1,500 @@\n${rows.join("\n")}`]} limit={MAX_DIFF_HEIGHT} />);
    const plain = screen.getByTestId("diff-placeholder");
    expect(plain.style.height).toBe(`${String(501 * 20)}px`);
    expect(plain.textContent.split("\n")).toHaveLength(MAX_DIFF_HEIGHT / 20);
  });
});
