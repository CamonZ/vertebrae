import { optionalPhase, phaseOf } from "../../chat/chatSession";
import { act, render } from "@testing-library/react";
import { useContext, type ComponentProps, type ContextType } from "react";
import { vi } from "vitest";
import {
  commands,
  events,
  type ReviewThread,
  type ReviewThreadChanged,
} from "../../bindings";
import { useChatStore } from "../../stores/chatStore";
import { usePreferencesStore } from "../../stores/preferencesStore";
import { inlineDiscussionCatalog } from "../../test/inlineDiscussionCatalog";
import {
  allPersistedLocalChatSessions,
  clearPersistedLocalChatSessions,
} from "../../query/localChatPersistence";
import { ROWS, snapshot } from "./discussionFixture";
import {
  MainChatCommentsContext,
  type MainChatComments,
} from "./mainChatComments";
import { SelectionDiscussionProvider } from "./SelectionDiscussionContext";
import { InlineSelectionDiscussion } from "./SelectionDiscussionThread";
import { SelectionDiscussionContext } from "./selectionDiscussionState";
import {
  SelectionDiscussions,
  captureCodeSelection,
  type CodeSelection,
} from "./selectionDiscussions";
import { SideDiscussions } from "./SideDiscussions";

export const PROJECT = "project-id";

const OK = { status: "ok", data: null } as const;
const mocked = vi.mocked(commands);

const ANCHORS: CodeSelection[] = snapshot.files.flatMap((file) =>
  Array.from({ length: ROWS }, (_, row) =>
    captureCodeSelection(
      file,
      { start: row + 1, end: row + 1, side: "additions" },
      { kind: "worktree", wholeBranch: true }
    )
  ).filter((anchor) => anchor !== null)
);

export function anchorAt(index: number) {
  const anchor = ANCHORS.at(index % ANCHORS.length);
  if (!anchor) throw new Error("The fixture has no anchors.");

  return anchor;
}

export interface Close {
  backendSessionId: string;
  persisted: boolean;
  midTurn: boolean;
}

export class FakeBackend {
  readonly catalog = new Map<string, ReviewThread>();
  readonly annotations = new Set<string>();
  readonly closes: Close[] = [];
  readonly log: string[] = [];

  constructor() {
    mocked.getProjects.mockResolvedValue({
      status: "ok",
      data: [{ path: "/project", project_id: PROJECT, slug: "project" }],
    });

    mocked.captureReviewAnchor.mockImplementation((request) => {
      this.catalog.set(request.threadId, catalogRow(request.threadId));

      return Promise.resolve({
        status: "ok",
        data: {
          originalBlobId: "blob",
          originalCommitId: "commit",
          code: "n1\n",
        },
      });
    });

    mocked.listReviewThreads.mockImplementation(() =>
      Promise.resolve({ status: "ok", data: [...this.catalog.values()] })
    );

    mocked.tombstoneReviewThread.mockImplementation((project, id) =>
      Promise.resolve(this.tombstone(project, id))
    );

    mocked.closeLocalChatSession.mockImplementation((backendSessionId) =>
      Promise.resolve(this.close(backendSessionId))
    );

    mocked.deleteLocalChatAnnotations.mockImplementation((sessionId) => {
      this.annotations.delete(sessionId);
      this.log.push(`annotations ${sessionId}`);

      return Promise.resolve(OK);
    });
  }

  private tombstone(project: string, threadId: string) {
    if (!this.catalog.delete(threadId))
      return {
        status: "error",
        error: { message: "Review thread was not found." },
      } as const;

    this.log.push(`tombstone ${threadId}`);
    emitThreadChange({ projectId: project, threadId, thread: null });

    return OK;
  }

  private close(backendSessionId: string) {
    const session = Object.values(useChatStore.getState().sessions).find(
      (candidate) => phaseOf(candidate).backend === backendSessionId
    );

    this.closes.push({
      backendSessionId,
      persisted: !!session && session.id in allPersistedLocalChatSessions(),
      midTurn: !!optionalPhase(session)?.turn,
    });
    this.log.push(`close ${session?.id ?? backendSessionId}`);

    return OK;
  }
}

function catalogRow(threadId: string): ReviewThread {
  return {
    threadId,
    revision: 1,
    checkoutPath: "/w",
    payload: {
      parentChatId: "parent",
      path: "a",
      side: "RIGHT",
      homeKind: "worktree",
      toolUseId: null,
      originalCommitId: "commit",
      originalBlobId: "blob",
      originalStartLine: 1,
      originalLine: 1,
      startLine: 1,
      line: 1,
      status: "open",
      outdatedNoted: false,
      originKind: "local",
      originRef: null,
    },
  };
}

export function emitThreadChange(payload: ReviewThreadChanged) {
  const listener = vi.mocked(events.reviewThreadChanged.listen).mock.lastCall;

  listener?.[0]({ event: "review-thread-changed", id: 0, payload });
}

export function resetDiscussions() {
  vi.clearAllMocks();
  localStorage.clear();
  clearPersistedLocalChatSessions();
  useChatStore.getState().reset();
  usePreferencesStore.setState({ inlineDiscussionPreference: { mode: "follow" } });

  mocked.getSupportedLocalChatHarnesses.mockResolvedValue({
    status: "ok",
    data: inlineDiscussionCatalog,
  });
  mocked.checkReviewAnchorWorktree.mockResolvedValue(OK);
  mocked.createLocalChatSession.mockResolvedValue(OK);
  mocked.sendLocalChatMessage.mockResolvedValue({status:"ok",data:true});
  mocked.interruptLocalChatTurn.mockResolvedValue(OK);
  mocked.mapReviewThreads.mockResolvedValue({ status: "ok", data: [] });
  mocked.putReviewThread.mockResolvedValue(OK);
  mocked.readReviewAnchor.mockResolvedValue({ status: "ok", data: "n1\n" });
  mocked.loadLocalChatSessionIndex.mockResolvedValue({
    status: "ok",
    data: [],
  });

  return new FakeBackend();
}

let current: NonNullable<
  ContextType<typeof SelectionDiscussionContext>
> | null = null;

export function discussion() {
  if (!current) throw new Error("The discussion provider is not mounted.");

  return current;
}

function Probe() {
  const context = useContext(SelectionDiscussionContext);
  if (context) current = context;

  return null;
}

function Threads() {
  const context = useContext(SelectionDiscussionContext);

  return context?.threads.map((thread) => (
    <InlineSelectionDiscussion key={thread.id} threadId={thread.id} />
  ));
}

export function renderChat(
  controller = new SelectionDiscussions(),
  onAttachComment?: ComponentProps<
    typeof SelectionDiscussionProvider
  >["onAttachComment"]
) {
  const chat = (main: MainChatComments | null) => (
    <MainChatCommentsContext.Provider value={main}>
      <SelectionDiscussionProvider
        controller={controller}
        snapshot={null}
        worktreePath="/w"
        parentChatId="parent"
        projectPath="/project"
        harness="claude"
        onOpen={vi.fn()}
        onAttach={vi.fn()}
        onAttachComment={onAttachComment}
      >
        <Probe />
        <SideDiscussions />
        <Threads />
      </SelectionDiscussionProvider>
    </MainChatCommentsContext.Provider>
  );
  const view = render(chat(null));

  return {
    ...view,
    /** Queue the main chat's pending comments, as its composer would. */
    setMainComments: (main: MainChatComments) => {
      view.rerender(chat(main));
    },
  };
}

export const settle = () =>
  act(async () => {
    for (let tick = 0; tick < 5; tick++) await Promise.resolve();
  });

export function threadIds() {
  return discussion().threads.map(({ id }) => id);
}

export function sessionIdOf(threadId: string) {
  const sessionId = discussion().threads.find(
    ({ id }) => id === threadId
  )?.sessionId;
  if (!sessionId) throw new Error(`Discussion ${threadId} has no session.`);

  return sessionId;
}

export function sessionOf(threadId: string) {
  const sessionId = sessionIdOf(threadId);
  const session = Object.values(useChatStore.getState().sessions).find(
    ({ id }) => id === sessionId
  );
  if (!session) throw new Error(`Discussion ${threadId} has no open session.`);

  return session;
}

export async function start(anchor: CodeSelection) {
  const before = new Set(threadIds());

  await act(async () => {
    await discussion().discuss(anchor, "");
  });

  const id = threadIds().find((threadId) => !before.has(threadId));
  if (!id) throw new Error("No discussion started.");

  return id;
}

export async function ask(backend: FakeBackend, threadId: string) {
  act(() => {
    discussion().send(threadId, "Question");
  });
  await settle();

  const sessionId = discussion().threads.find(
    ({ id }) => id === threadId
  )?.sessionId;
  if (sessionId) backend.annotations.add(sessionId);
}

export async function deleteDiscussion(threadId: string) {
  await act(() => discussion().deleteDiscussion(threadId));
}

export function sessionsOf(threadId: string) {
  return Object.values({
    ...allPersistedLocalChatSessions(),
    ...useChatStore.getState().sessions,
  }).filter((session) => session.discussion?.reviewThreadId === threadId);
}
