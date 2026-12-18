import { required } from "../../test/required";
import { EMPTY_WORKSPACE } from "../../chat/chatWorkspace";
import { firePaneControl } from "../../test/paneControls";
import { endPanelMotion } from "../../test/panelMotion";
import { describe, it, expect, beforeEach, vi } from "vitest";
import { act, fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import { forwardRef, useImperativeHandle, type ReactNode } from "react";
import { ChatWindow } from "./ChatWindow";
import { useChatStore, type ChatSession } from "../../stores/chatStore";
import { commands } from "../../bindings";
import { focusedPaletteScopes } from "../CommandPalette/paletteScopes";
import { filePatch, numbered } from "../thread/toolChange/diffPatchBuilder.test.helpers";

Element.prototype.scrollIntoView = vi.fn();
const mockedCommands = vi.mocked(commands);

const BASE = numbered("l", 20);
const WITH_X = [...BASE.slice(0, 5), "X", ...BASE.slice(5)];
const TOOL_PATCH = filePatch({ path: "f.ts", before: BASE, after: WITH_X });

interface Annotated {
  side: string;
  lineNumber: number;
  metadata: unknown;
}
const seen = vi.hoisted(() => ({
  scroll: vi.fn(),
  fileDiff: null as { lineAnnotations?: Annotated[] } | null,
  items: [] as Array<{ id: string; annotations?: Annotated[] }>,
}));

vi.mock("@pierre/diffs/react", async (importOriginal) => {
  const original = await importOriginal<typeof import("@pierre/diffs/react")>();
  return {
    ...original,
    CodeView: forwardRef(function CodeView(
      props: {
        items: Array<{ id: string; fileDiff: unknown; annotations?: Annotated[] }>;
        options?: { onGutterUtilityClick?: (range: unknown, context: unknown) => void };
        renderAnnotation?: (...args: unknown[]) => ReactNode;
        renderCustomHeader?(item: unknown): ReactNode;
      },
      ref
    ) {
      useImperativeHandle(ref, () => ({ scrollTo: seen.scroll, getInstance: () => undefined }));
      const inline = !props.renderCustomHeader;
      if (inline) {
        seen.fileDiff = { lineAnnotations: props.items[0]?.annotations };
      } else {
        seen.items = props.items;
      }
      return (
        <div data-testid={inline ? "file-diff" : "code-view"}>
          {props.items.map((item) => (
            <div key={item.id}>
              {props.renderCustomHeader?.(item)}
              <button
                type="button"
                onClick={() => { props.options?.onGutterUtilityClick?.({ start: 6, end: 6, side: "additions" }, { item }); }}
              >
                {inline ? "gutter file diff" : "gutter code view"}
              </button>
              {item.annotations?.map((a) => (
                <div key={a.lineNumber}>{props.renderAnnotation?.(a, item.fileDiff, item)}</div>
              ))}
            </div>
          ))}
        </div>
      );
    }),
  };
});

vi.mock("../../bindings", async () => {
  const { withBuiltinProviders } = await import("../../test/localChatCatalog");
  const ok = (data: unknown) => vi.fn().mockResolvedValue({ status: "ok", data });
  const listener = () => ({ listen: vi.fn(() => Promise.resolve(() => {})) });
  return {
    commands: {
      prewarmLocalChatSession: ok(false),
      releaseLocalChatStandby: ok(null),
      worktreeFileExists: ok(true),
      listComparisonChoices: ok([]),
      loadWorktreeChanges: vi.fn(() => Promise.resolve({
        status: "ok",
        data: {
          base_branch: null,
          base_unavailable: null,
          comparison: { base_commit: "base-sha", selected_base_commit: "base-sha", target_commit: "head-sha", working_tree: true, merge_base: true },
          totals: { additions: 1, deletions: 0, binary_files: 0 },
          files: [{ path: "f.ts", old_path: null, status: "modified", marker: null, totals: { additions: 1, deletions: 0, binary_files: 0 }, patch: TOOL_PATCH }],
        },
      })),
      listWorktreeDirectory: ok({ path: "", entries: [], truncated: false }),
      getCurrentProjectPath: ok("/test/project"),
      getSupportedLocalChatHarnesses: ok(
        withBuiltinProviders({
          default_harness: "claude",
          harnesses: [{
            harness: "claude", label: "Claude", available: true, unavailable_reason: null,
            default_model_id: "sonnet", default_reasoning_effort: null, reasoning_efforts: [], supports_resume: true,
            models: [{ id: "sonnet", label: "Sonnet" }],
          }],
        })
      ),
      createLocalChatSession: ok(null),
      getLocalFileRoots: ok(["/test/project"]),
      inferLocalChatSessionTitle: ok({ title: "Inferred Title", confidence: 0.91, sufficient_signal: true }),
      sendLocalChatMessage: ok(null),
      closeLocalChatSession: ok(null),
      resolvePermissionRequest: ok(null),
      getTask: ok(null),
      getStep: ok(null),
      getWorkflowWithTasks: ok(null),
      getCurrentProject: ok("test-project"),
      getTaskExecutions: ok([]),
      getProjects: ok([]),
      listReviewThreads: ok([]),
      mapReviewThreads: ok([]),
      readReviewAnchor: ok(""),
    },
    events: {
      reviewThreadChanged: listener(),
      reviewThreadCatalogRecovered: listener(),
      localChatSessionInitEvent: listener(),
      localChatSessionUsageEvent: listener(),
      localChatTextEvent: listener(),
      localChatAnnotationEvent: listener(),
      localChatToolCallEvent: listener(),
      localChatToolResultEvent: listener(),
      permissionRequestEvent: listener(),
      localChatSessionEndEvent: listener(),
      localChatSessionErrorEvent: listener(),
      localChatSessionWarningEvent: listener(),
    },
  };
});

function seedSession() {
  const session: ChatSession = {
    id: "test-session",
    label: "Test Task",
    status: "open",
    harness: "claude",
    backendSessionId: null,
    providerResumeId: null,
    association: {
      ticketId: null, ticketTitle: null, worktreePath: "/worktree", branch: "feature",
      lastProcessedAt: null, processedAtCount: 0, awaitingWorktree: null, recentWorktrees: [],
    },
    messages: [
      { kind: "tool_call", toolName: "Edit", toolId: "t1", input: "{}", timestamp: "2024-01-01T12:00:00Z" },
      { kind: "tool_result", toolId: "t1", result: "ok", isError: false, timestamp: "2024-01-01T12:00:01Z" },
    ],
    toolAnnotations: {
      t1: {
        worktree_delta: {
          session_id: "test-session",
          tool_id: "t1",
          kind: "worktree_delta",
          recorded_at: "2024-01-01T12:00:01Z",
          payload: { patch: TOOL_PATCH, files: [{ path: "f.ts", status: "modified" }] },
        },
      },
    },
  };
  useChatStore.setState({ sessions: { "test-session": session }, activeSessionId: "test-session", panelOpen: true });
}

async function addComment(gutterName: string, text: string) {
  fireEvent.click(await screen.findByRole("button", { name: gutterName }));
  fireEvent.change(screen.getByRole("textbox", { name: "New diff comment" }), { target: { value: text } });
  fireEvent.click(screen.getByRole("button", { name: "Send to main chat" }));
}

describe("ChatWindow diff review comments", () => {
  beforeEach(() => {
    vi.clearAllMocks();
    localStorage.clear();
    seen.items = [];
    seen.fileDiff = null;
    useChatStore.setState({ sessions: {}, activeSessionId: null, paneLayout: { ...EMPTY_WORKSPACE, order: [], activeId: null }, panelOpen: false });
  });

  it("shares a tool-call comment with All Changes, then sends and clears it", async () => {
    seedSession();
    render(<ChatWindow sessionId="test-session" />);
    fireEvent.click(screen.getByRole("button", { name: /1 call for/ }));
    fireEvent.click(screen.getByRole("button", { name: /Raw arguments/ }));
    await addComment("gutter file diff", "Why X?");

    expect(screen.getByTestId("local-chat-pending-comments")).toHaveAttribute("aria-label", "1 comments queued for your reply");

    firePaneControl("Changes");
    await waitFor(() => { expect(seen.items).toHaveLength(1); });
    await waitFor(() => {
      expect(required(seen.items[0]).annotations).toEqual([
        { side: "additions", lineNumber: 6, metadata: { commentIds: [expect.any(String) as unknown], draft: false } },
      ]);
    });

    firePaneControl("Changes");
    fireEvent.click(screen.getByTitle("Start session"));
    await waitFor(() => {
      expect(mockedCommands.createLocalChatSession).toHaveBeenCalledWith(
        expect.objectContaining({
          initial_prompt: expect.stringContaining("Why X?") as unknown,
        })
      );
    });
    await waitFor(() => { expect(screen.queryByTestId("local-chat-pending-comments")).toBeNull(); });
  });

  it("writes a comment in All Changes, shows it inline, and navigates back from its chip", async () => {
    seedSession();
    render(<ChatWindow sessionId="test-session" />);
    fireEvent.click(screen.getByRole("button", { name: /1 call for/ }));
    fireEvent.click(screen.getByRole("button", { name: /Raw arguments/ }));
    firePaneControl("Changes");
    await waitFor(() => { expect(seen.items).toHaveLength(1); });
    await addComment("gutter code view", "Rename X");
    expect(required(seen.items[0]).annotations).toHaveLength(1);

    firePaneControl("Changes");
    endPanelMotion();
    await waitFor(() => {
      expect(seen.fileDiff?.lineAnnotations).toEqual([
        { side: "additions", lineNumber: 6, metadata: { commentIds: [expect.any(String) as unknown], draft: false } },
      ]);
    });
    expect(screen.getByText("Rename X")).toBeTruthy();

    fireEvent.click(screen.getByTestId("local-chat-comment-icon-1"));
    expect(screen.getByRole("button", { name: "Changes" })).toHaveAttribute("aria-pressed", "true");
  });

  it("marks an All Changes comment outdated when the patch changes on refresh", async () => {
    seedSession();
    render(<ChatWindow sessionId="test-session" />);
    firePaneControl("Changes");
    await waitFor(() => { expect(seen.items).toHaveLength(1); });
    await addComment("gutter code view", "Rename X");

    const moved = filePatch({ path: "f.ts", before: BASE, after: ["top", ...WITH_X] });
    mockedCommands.loadWorktreeChanges.mockResolvedValueOnce({
      status: "ok",
      data: {
        base_branch: null,
        base_unavailable: null,
        comparison: { base_commit: "base-sha", selected_base_commit: "base-sha", target_commit: "head-sha", working_tree: true, merge_base: true },
        totals: { additions: 2, deletions: 2, binary_files: 0 },
        files: [{ path: "f.ts", old_path: null, status: "modified", marker: null, totals: { additions: 1, deletions: 1, binary_files: 0 }, patch: moved }],
      },
    });

    const side = screen.getByRole("complementary", { name: "Side column" });
    const refresh = focusedPaletteScopes(within(side).getByRole("region", { name: "Worktree changes" }))
      .contexts.find((s) => s.id === "changes")?.items.find((i) => i.label === "Refresh changes");
    await act(async () => { await required(refresh).run(); });

    await waitFor(() => { expect(screen.getByText("outdated")).toBeInTheDocument(); });
    firePaneControl("Changes");
    endPanelMotion();
    fireEvent.click(screen.getByTestId("local-chat-comment-icon-1"));
    expect(screen.getByTestId("local-chat-comment-popover")).toHaveTextContent("outdated");
  });
});
