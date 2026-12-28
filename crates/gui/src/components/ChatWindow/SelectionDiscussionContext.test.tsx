import { required } from "../../test/required";
import { usePreferencesStore } from "../../stores/preferencesStore";
import { inlineDiscussionCatalog } from "../../test/inlineDiscussionCatalog";
import { SelectionDiscussionContext } from "./selectionDiscussionState";
import { act, fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import { useContext, type ContextType } from "react";
import { beforeEach, expect, it, vi } from "vitest";
import {
  commands as bindings,
  type LocalChatSessionEndEvent,
  type LocalChatTextEvent,
  type LocalChatToolCallEvent,
  type LocalChatToolResultEvent,
  type LocalChatTurnStartedEvent,
} from "../../bindings";
import { useChatStore } from "../../stores/chatStore";
import { useLocalChatEventRouter } from "../../hooks/useLocalChatEventRouter";
import { SelectionDiscussionProvider } from "./SelectionDiscussionContext";
import { InlineSelectionDiscussion } from "./SelectionDiscussionThread";
import { SelectionDiscussions, captureCodeSelection } from "./selectionDiscussions";
import { parsePatch } from "../thread/toolChange/diffLineMapper";

const transport = vi.hoisted(() => ({
  text: null as ((event: { payload: LocalChatTextEvent }) => void) | null,
  end: null as ((event: { payload: LocalChatSessionEndEvent }) => void) | null,
  started: null as ((event: { payload: LocalChatTurnStartedEvent }) => void) | null,
  toolCall: null as ((event: { payload: LocalChatToolCallEvent }) => void) | null,
  toolResult: null as ((event: { payload: LocalChatToolResultEvent }) => void) | null,
  unlisten: vi.fn(),
}));

const commands = vi.mocked(bindings);

vi.mock("../../bindings", () => {
  const ok = (data: unknown) => vi.fn(() => Promise.resolve({ status: "ok", data }));
  type Heard = "text" | "end" | "started" | "toolCall" | "toolResult";
  const listener = (key?: Heard) => ({
    listen: vi.fn((handler: never) => {
      if (key) (transport as Record<string, unknown>)[key] = handler;
      return Promise.resolve(transport.unlisten);
    }),
  });
  return {
    commands: {
      getSupportedLocalChatHarnesses: vi.fn(),
      createLocalChatSession: ok(null),
      sendLocalChatMessage: ok(null),
      interruptLocalChatTurn: ok(null),
      closeLocalChatSession: ok(null),
      checkReviewAnchorWorktree: ok(null),
      getProjects: ok([]),
      captureReviewAnchor: ok({ originalBlobId: "blob", originalCommitId: "commit", code: "selected\n" }),
      mapReviewThreads: ok([]),
      followDiscussionEdit: ok(true),
      loadLocalChatSessionIndex: ok([]),
      listReviewThreads: ok([]),
      readReviewAnchor: ok("selected"),
      putReviewThread: ok(null),
      resolvePermissionRequest: ok(null),
    },
    events: Object.fromEntries(
      [
        ["localChatTextEvent", "text"],
        ["localChatSessionEndEvent", "end"],
        ["localChatTurnStartedEvent", "started"],
        ["localChatToolCallEvent", "toolCall"],
        ["localChatToolResultEvent", "toolResult"],
        "localChatSessionErrorEvent",
        "localChatSessionInitEvent", "localChatSessionTitleEvent", "localChatSessionUsageEvent",
        "localChatFileChangeEvent", "permissionRequestEvent", "localChatSessionWarningEvent",
        "localChatCompactionEvent", "localChatAnnotationEvent", "reviewThreadChanged",
        "reviewThreadCatalogRecovered",
      ].map((e) => (Array.isArray(e) ? [e[0], listener(e[1] as Heard)] : [e, listener()]))
    ),
  };
});

const fixtureFiles = parsePatch("diff --git a/a b/a\n--- a/a\n+++ b/a\n@@ -1 +1 @@\n-old\n+selected\n");
const anchor = required(
  captureCodeSelection(
    required(fixtureFiles[0]),
    { start: 1, end: 1, side: "additions" },
    { kind: "worktree", wholeBranch: true }
  )
);

type LiveDiscussion = NonNullable<ContextType<typeof SelectionDiscussionContext>>;
let liveDiscussion: LiveDiscussion | null = null;
const getLiveDiscussion = () => required(liveDiscussion);

function Controls() {
  const context = required(useContext(SelectionDiscussionContext));
  liveDiscussion = context;
  return (
    <>
      <button onClick={() => { context.select(anchor); }}>Select fixture</button>
      <button onClick={() => { if (context.selection) void context.discuss(context.selection, ""); }}>
        Open mini
      </button>
      <button onClick={() => { context.attach?.(anchor); }}>Attach fixture</button>
      {context.threads.map((t) => <InlineSelectionDiscussion key={t.id} threadId={t.id} />)}
    </>
  );
}

function Router() {
  useLocalChatEventRouter();
  return null;
}

const turnIds = new Map<string, string>();
let turnSequence = 0;

function startTurn(backend: string) {
  const turn_id = `turn-${String(++turnSequence)}`;
  turnIds.set(backend, turn_id);
  act(() => {
    transport.started?.({ payload: { backend_session_id: backend, harness: "claude", turn_id, is_root: true } });
  });
}

function emitText(id: string, text: string, harness: "claude" | "codex" = "claude") {
  transport.text?.({
    payload: { backend_session_id: id, harness, text, is_partial: false, parent_tool_use_id: null },
  });
}

function end(id: string, completion_status = "completed") {
  transport.end?.({
    payload: {
      backend_session_id: id, harness: "claude", turn_id: turnIds.get(id) ?? "turn", is_root: true,
      completion_status, duration_ms: 1, cost_usd: 0, num_turns: 1, result: "",
      is_error: false, context_tokens: 0, context_window: 0,
    },
  });
}

let byScope = new Map<string, SelectionDiscussions>();
function controllerFor(scope: string) {
  let entry = byScope.get(scope);
  if (!entry) {
    entry = new SelectionDiscussions();
    byScope.set(scope, entry);
  }
  return entry;
}

function fixture(scope = "A", onAttach = vi.fn()) {
  return (
    <SelectionDiscussionProvider
      controller={controllerFor(scope)}
      key={scope}
      worktreePath={`/${scope}`}
      parentChatId={`parent-${scope}`}
      projectPath="/project"
      harness="claude"
      onAttach={onAttach}
    >
      <Controls />
    </SelectionDiscussionProvider>
  );
}

async function open() {
  await waitFor(() => { expect(getLiveDiscussion().canAsk).toBe(true); });
  fireEvent.click(screen.getByText("Select fixture"));
  fireEvent.click(screen.getByText("Open mini"));
  await screen.findByTestId("selection-mini-thread");
}

async function send(text = "Question") {
  const composer = screen.getByRole("textbox", { name: "Ask about selected code" });
  const askButton = screen.getByRole("button", { name: "Ask" });
  fireEvent.change(composer, { target: { value: text } });
  await waitFor(() => { expect(askButton).toBeEnabled(); });

  const sends = commands.sendLocalChatMessage.mock.calls.length;
  const creates = commands.createLocalChatSession.mock.calls.length;
  fireEvent.click(askButton);
  await waitFor(() => {
    expect(commands.sendLocalChatMessage.mock.calls.length + commands.createLocalChatSession.mock.calls.length)
      .toBeGreaterThan(sends + creates);
  });

  const sent = commands.sendLocalChatMessage.mock.calls;
  const backend =
    sent.length > sends
      ? required(sent.at(-1))[0]
      : required(commands.createLocalChatSession.mock.calls.at(-1))[0].backend_session_id;
  startTurn(backend);
  return backend;
}

beforeEach(() => {
  byScope = new Map();
  liveDiscussion = null;
  vi.clearAllMocks();
  useChatStore.getState().reset();
  commands.getSupportedLocalChatHarnesses.mockResolvedValue({ status: "ok", data: inlineDiscussionCatalog });
  commands.createLocalChatSession.mockResolvedValue({ status: "ok", data: null });
  usePreferencesStore.setState({
    inlineDiscussionPreference: { mode: "follow" },
    thinkingIndicatorStyle: "shimmer",
  });
  render(<Router />);
});

it("selection, opening a thread and attaching are passive; explicit asks capture context and reuse session", async () => {
  const attach = vi.fn();
  render(fixture("A", attach));
  await open();
  fireEvent.click(screen.getByText("Attach fixture"));

  expect(attach).toHaveBeenCalledWith(anchor);
  expect(commands.createLocalChatSession).not.toHaveBeenCalled();

  const id = await send();
  expect(commands.createLocalChatSession).toHaveBeenLastCalledWith(
    expect.objectContaining({
      discussion: true,
      working_dir: "/A",
      provider_resume_id: null,
      initial_prompt: expect.stringContaining('"code":"selected"') as unknown,
    })
  );

  act(() => { emitText(id, "Full answer"); end(id); });
  expect(screen.getByText("Full answer", { exact: false })).toBeVisible();

  const followUpId = await send("Follow up");
  expect(followUpId).toBe(id);
  expect(commands.createLocalChatSession).toHaveBeenCalledOnce();
  expect(commands.sendLocalChatMessage).toHaveBeenLastCalledWith(
    id,
    "Follow up",
    expect.objectContaining({ model_id: expect.any(String) as unknown })
  );
});

it("cancels during creation, interrupts late runtime, and survives for follow-up", async () => {
  let complete: ((v: Awaited<ReturnType<typeof commands.createLocalChatSession>>) => void) | null = null;
  commands.createLocalChatSession.mockImplementationOnce(() => new Promise((r) => { complete = r; }));
  render(fixture());
  await open();

  const id = await send();
  expect(screen.getByTestId("thinking-indicator")).toBeVisible();
  fireEvent.click(screen.getByText("Cancel response"));
  expect(screen.getByText("Stopping…")).toBeInTheDocument();
  expect(commands.interruptLocalChatTurn).not.toHaveBeenCalled();

  await act(async () => { required(complete)({ status: "ok", data: null }); });
  expect(commands.interruptLocalChatTurn).toHaveBeenCalledWith(id, turnIds.get(id));

  act(() => { end(id, "interrupted"); });
  expect(screen.queryByTestId("thinking-indicator")).toBeNull();
  expect(await send("After cancel")).toBe(id);
  expect(commands.createLocalChatSession).toHaveBeenCalledOnce();
});

it("switching worktree closes the discussion process and ignores late events", async () => {
  const view = render(fixture());
  await open();
  const id = await send();
  const oldText = transport.text;

  view.rerender(fixture("B"));
  expect(commands.closeLocalChatSession).toHaveBeenCalledWith(id);

  act(() => {
    oldText?.({ payload: { backend_session_id: id, harness: "claude", text: "wrong scope", is_partial: false, parent_tool_use_id: null } });
  });
  expect(screen.queryByTestId("selection-mini-thread")).toBeNull();
  expect(screen.queryByText(/wrong scope/)).toBeNull();
});

it("keeps the captured dedicated provider when switching preferences back to follow", async () => {
  usePreferencesStore.getState().setInlineDiscussionPreference({
    mode: "dedicated",
    providerId: "custom",
    modelId: "dedicated",
  });
  render(fixture());
  await open();

  const id = await send();
  expect(commands.createLocalChatSession).toHaveBeenLastCalledWith(
    expect.objectContaining({ harness: "codex", provider_id: "custom", model_id: "dedicated", discussion: true })
  );

  act(() => {
    usePreferencesStore.getState().setInlineDiscussionPreference({ mode: "follow" });
    emitText(id, "Dedicated answer", "codex");
    end(id);
  });

  expect(await send("Follow up")).toBe(id);
  expect(commands.sendLocalChatMessage).toHaveBeenCalledWith(
    id,
    "Follow up",
    expect.objectContaining({ model_id: "dedicated" })
  );
});

it("shows a discussion's Read call as one tool row in the chat transcript, apart from its answer", async () => {
  render(fixture());
  await open();
  const id = await send("What does this file do?");
  const source = { backend_session_id: id, harness: "claude", tool_id: "toolu_read", parent_tool_use_id: null } as const;

  act(() => {
    transport.toolCall?.({ payload: { ...source, tool_name: "Read", input: '{"file_path":"a"}' } });
    transport.toolResult?.({ payload: { ...source, result: "file contents", is_error: false } });
    emitText(id, "It declares three constants.");
    end(id);
  });

  const transcript = screen.getByRole("region", { name: "Discussion transcript" });
  expect(transcript.querySelector(".evlog.evlog--bare .thread")).not.toBeNull();
  expect(transcript.querySelectorAll(".tool-activity-group, .evtool")).toHaveLength(1);
  expect(within(transcript).getByRole("button", { name: /1 call for/ })).toBeVisible();

  const answer = within(transcript).getByText("It declares three constants.").closest(".evrow--agent");
  expect(answer).not.toBeNull();
  expect(transcript).not.toHaveTextContent(/tool_use|<invoke|toolu_read|"file_path"/);
  expect(screen.getByTestId("selection-mini-announcement")).toHaveTextContent("Reply complete.");
});
