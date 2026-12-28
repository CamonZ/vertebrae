import { EMPTY_WORKSPACE } from "../../chat/chatWorkspace";
import { describe, it, expect, beforeEach, vi } from "vitest";
import { fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import { MemoryRouter } from "react-router-dom";
import { forwardRef, useImperativeHandle, type ReactNode } from "react";
import { ChatWindow } from "./ChatWindow";
import { useChatStore, type ChatSession } from "../../stores/chatStore";
import { commands, type ReviewThread } from "../../bindings";
import { required } from "../../test/required";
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
      },
      ref
    ) {
      useImperativeHandle(ref, () => ({ scrollTo: seen.scroll, getInstance: () => undefined }));
      seen.fileDiff = { lineAnnotations: props.items[0]?.annotations };
      return (
        <div data-testid="file-diff">
          {props.items.map((item) => (
            <div key={item.id}>
              <button
                type="button"
                onClick={() => { props.options?.onGutterUtilityClick?.({ start: 6, end: 6, side: "additions" }, { item }); }}
              >
                gutter file diff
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

/** Anchored on the tool call's patch; the app closed before a question was sent. */
const SAVED_THREAD: ReviewThread = {
  threadId: "saved",
  revision: 1,
  checkoutPath: "/worktree",
  payload: {
    parentChatId: "test-session", path: "f.ts", side: "RIGHT", homeKind: "tool_call", toolUseId: "t1",
    originalCommitId: "commit", originalBlobId: "blob", originalStartLine: 6, originalLine: 6, startLine: 6, line: 6,
    status: "open", outdatedNoted: false, originKind: "local", originRef: null,
  },
};

function seedSession() {
  const session: ChatSession = {
    id: "test-session",
    label: "Test Task",
    status: "open",
    harness: "claude",
    backendSessionId: null,
    providerResumeId: null,
    projectPath: "/test/project",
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
    seen.fileDiff = null;
    useChatStore.setState({ sessions: {}, activeSessionId: null, paneLayout: { ...EMPTY_WORKSPACE, order: [], activeId: null }, panelOpen: false });
  });

  it("keeps a tool-call comment on its patch, then sends and clears it", async () => {
    seedSession();
    render(<ChatWindow sessionId="test-session" />, { wrapper: MemoryRouter });
    fireEvent.click(screen.getByRole("button", { name: /1 call for/ }));
    fireEvent.click(screen.getByRole("button", { name: /Raw arguments/ }));
    await addComment("gutter file diff", "Why X?");

    expect(screen.getByTestId("local-chat-pending-comments")).toHaveAttribute("aria-label", "1 comments queued for your reply");

    await waitFor(() => {
      expect(seen.fileDiff?.lineAnnotations).toEqual([
        { side: "additions", lineNumber: 6, metadata: { commentIds: [expect.any(String) as unknown], draft: false } },
      ]);
    });
    expect(screen.getByText("Why X?")).toBeInTheDocument();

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

  it("restores a discussion that was never asked on its recorded patch, and asks its first question", async () => {
    mockedCommands.getProjects.mockResolvedValue({ status: "ok", data: [{ path: "/test/project", project_id: "project", slug: "project" }] });
    mockedCommands.listReviewThreads.mockResolvedValue({ status: "ok", data: [SAVED_THREAD] });
    mockedCommands.readReviewAnchor.mockResolvedValue({ status: "ok", data: "X\n" });
    seedSession();
    render(<ChatWindow sessionId="test-session" />, { wrapper: MemoryRouter });
    fireEvent.click(screen.getByRole("button", { name: /1 call for/ }));

    const marker = await within(await screen.findByTestId("tool-change-block")).findByRole("button", { name: "Reopen selection discussion" });
    expect(marker).toHaveTextContent("f.ts:6");
    expect(seen.fileDiff?.lineAnnotations).toMatchObject([{ side: "additions", lineNumber: 6 }]);
    expect(mockedCommands.createLocalChatSession.mock.calls).toEqual([]);

    fireEvent.click(marker);
    fireEvent.change(screen.getByRole("textbox", { name: "Ask about selected code" }), { target: { value: "Why add X?" } });
    const ask = screen.getByRole("button", { name: "Ask" });
    await waitFor(() => { expect(ask).toBeEnabled(); });
    fireEvent.click(ask);

    await waitFor(() => { expect(mockedCommands.createLocalChatSession.mock.calls).toHaveLength(1); });
    const launch = required(mockedCommands.createLocalChatSession.mock.calls[0])[0];
    expect(launch).toMatchObject({ discussion: true, provider_resume_id: null });
    expect(launch.initial_prompt).toContain('"code":"X"');
    expect(launch.initial_prompt).toContain("Question: Why add X?");
    expect(Object.values(useChatStore.getState().sessions).map((session) => session.discussion).filter(Boolean)).toEqual([
      { parentChatId: "test-session", reviewThreadId: "saved", worktreePath: "/worktree" },
    ]);
  });
});
