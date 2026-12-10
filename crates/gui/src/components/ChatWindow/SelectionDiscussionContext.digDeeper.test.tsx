import * as hegel from "@hegeldev/hegel";
import * as gs from "@hegeldev/hegel/generators";
import { act, fireEvent, render, screen, within } from "@testing-library/react";
import { useContext, type ContextType } from "react";
import { afterEach, beforeEach, expect, it, vi } from "vitest";
import {
  commands,
  type CapturedReviewAnchor,
  type LocalChatHarnessCatalog,
  type Signal,
} from "../../bindings";
import { useChatStore } from "../../stores/chatStore";
import { inlineDiscussionCatalog } from "../../test/inlineDiscussionCatalog";
import { useUIStore } from "../../stores/uiStore";
import { parsePatch } from "../thread/toolChange/diffLineMapper";
import { SelectionDiscussionProvider } from "./SelectionDiscussionContext";
import { SelectionDiscussionContext } from "./selectionDiscussionState";
import { SelectionDiscussions } from "./selectionDiscussions";
import { reviewEntry } from "./workspace/signals/probeCatalog";
import { ScopedSignalChips } from "./workspace/signals/ScopeSignals";

vi.mock("../../bindings", () => {
  const listener = () => ({
    listen: vi.fn(() => Promise.resolve(() => {})),
  });

  return {
    commands: {
      getSupportedLocalChatHarnesses: vi.fn(),
      createLocalChatSession: vi.fn(),
      sendLocalChatMessage: vi.fn(() =>
        Promise.resolve({ status: "ok", data: null })
      ),
      interruptLocalChatTurn: vi.fn(() =>
        Promise.resolve({ status: "ok", data: null })
      ),
      closeLocalChatSession: vi.fn(() => Promise.resolve({ status: "ok" })),
      checkReviewAnchorWorktree: vi.fn(),
      captureReviewAnchor: vi.fn(),
      mapReviewThreads: vi.fn(() =>
        Promise.resolve({ status: "ok", data: [] })
      ),
      listReviewThreads: vi.fn(() =>
        Promise.resolve({ status: "ok", data: [] })
      ),
      putReviewThread: vi.fn(() =>
        Promise.resolve({ status: "ok", data: null })
      ),
      readReviewAnchor: vi.fn(() =>
        Promise.resolve({ status: "ok", data: "" })
      ),
      loadLocalChatSessionIndex: vi.fn(() =>
        Promise.resolve({ status: "ok", data: [] })
      ),
      getProjects: vi.fn(() => Promise.resolve({ status: "ok", data: [] })),
    },
    events: {
      localChatTextEvent: listener(),
      localChatSessionEndEvent: listener(),
      localChatSessionErrorEvent: listener(),
      localChatToolCallEvent: listener(),
      localChatToolResultEvent: listener(),
      localChatSessionInitEvent: listener(),
      localChatTurnStartedEvent: listener(),
      localChatSessionTitleEvent: listener(),
      localChatSessionUsageEvent: listener(),
      localChatFileChangeEvent: listener(),
      permissionRequestEvent: listener(),
      localChatSessionWarningEvent: listener(),
      localChatCompactionEvent: listener(),
      localChatAnnotationEvent: listener(),
      reviewThreadChanged: listener(),
      reviewThreadCatalogRecovered: listener(),
    },
  };
});

function deferred<T>() {
  let resolve!: (value: T) => void;
  const promise = new Promise<T>((settle) => {
    resolve = settle;
  });

  return { promise, resolve };
}

const [file] = parsePatch(
  "diff --git a/a.test.ts b/a.test.ts\n--- a/a.test.ts\n+++ b/a.test.ts\n@@ -10,2 +10,4 @@\n a\n+b\n+c\n d\n"
);

const signal: Signal = {
  head: "aposd_fn",
  probe: "s6_8_many_edge_case_branches",
  confidence: 0.86,
  band: "strong",
};

const entry = reviewEntry(signal.head, signal.probe);
if (!entry) throw new Error("The fixture signal has no review entry");

const { probe } = entry;
const mockedCommands = vi.mocked(commands);

const SCOPES = {
  file: { label: "Whole file signals", scope: { start: 1 }, lines: [10, 10] },
  function: {
    label: "Function signals",
    scope: { start: 11, end: 20 },
    lines: [11, 13],
  },
} as const;

type Scope = keyof typeof SCOPES;

let discussion!: NonNullable<ContextType<typeof SelectionDiscussionContext>>;

function Probe() {
  const context = useContext(SelectionDiscussionContext);
  if (context) discussion = context;

  return null;
}

let catalog = deferred<{ status: "ok"; data: LocalChatHarnessCatalog }>();
let captures: ReturnType<
  typeof deferred<{ status: "ok"; data: CapturedReviewAnchor }>
>[] = [];
const onOpen = vi.fn();

function renderChanges() {
  return render(
    <SelectionDiscussionProvider
      controller={new SelectionDiscussions()}
      snapshot={null}
      worktreePath="/w"
      parentChatId="parent"
      projectPath="/project"
      harness="claude"
      onOpen={onOpen}
      onAttach={vi.fn()}
    >
      <Probe />
      {Object.values(SCOPES).map(({ label, scope }) => (
        <ScopedSignalChips
          key={label}
          signals={[signal]}
          scope={scope}
          file={file}
          label={label}
        />
      ))}
    </SelectionDiscussionProvider>
  );
}

function digDeeper(scope: Scope) {
  const chips = screen.getByRole("group", { name: SCOPES[scope].label });

  fireEvent.click(
    within(chips).getByRole("button", { name: `${probe.label}, strong signal` })
  );
  fireEvent.click(
    within(screen.getByRole("dialog")).getByRole("button", {
      name: "Dig deeper",
    })
  );
}

const settle = () => act(async () => {});

function resolveNextCapture() {
  captures.shift()?.resolve({
    status: "ok",
    data: { originalBlobId: "blob", originalCommitId: "commit", code: "b\n" },
  });
}

async function resolveCaptures() {
  await settle();

  while (captures.length) {
    resolveNextCapture();
    await settle();
  }
}

function userMessages(sessionId: string | null) {
  const session = Object.values(useChatStore.getState().sessions).find(
    ({ id }) => id === sessionId
  );

  return (session?.messages ?? []).flatMap((message) =>
    message.kind === "user" ? [message.text] : []
  );
}

function startedPrompts() {
  return mockedCommands.createLocalChatSession.mock.calls.map(
    ([request]) => request.initial_prompt ?? ""
  );
}

beforeEach(() => {
  vi.clearAllMocks();
  useChatStore.getState().reset();
  useUIStore.setState({ inlineDiscussionPreference: { mode: "follow" } });

  catalog = deferred();
  captures = [];

  mockedCommands.getSupportedLocalChatHarnesses.mockImplementation(
    () => catalog.promise
  );
  mockedCommands.checkReviewAnchorWorktree.mockResolvedValue({
    status: "ok",
    data: null,
  });
  mockedCommands.captureReviewAnchor.mockImplementation(() => {
    const capture = deferred<{ status: "ok"; data: CapturedReviewAnchor }>();
    captures.push(capture);
    return capture.promise;
  });
  mockedCommands.createLocalChatSession.mockResolvedValue({
    status: "ok",
    data: null,
  });
});

afterEach(() => {
  useChatStore.getState().reset();
});

it("starts one discussion with its question on the first Dig deeper click while providers load", async () => {
  renderChanges();
  await settle();

  digDeeper("file");
  await resolveCaptures();

  expect(discussion.threads).toHaveLength(1);
  expect(startedPrompts()).toEqual([]);

  catalog.resolve({ status: "ok", data: inlineDiscussionCatalog });
  await settle();

  const thread = discussion.threads.at(0);
  if (!thread) throw new Error("Dig deeper started no discussion");

  const prompts = startedPrompts();

  expect(thread.anchor).toMatchObject({ startLine: 10, endLine: 10 });
  expect(userMessages(thread.sessionId)).toHaveLength(1);
  expect(prompts).toHaveLength(1);
  expect(prompts[0]).toContain("Question: A quick heuristic");
  expect(prompts[0]).toContain(probe.label);
  expect(discussion.activeId).toBe(thread.id);
  expect(discussion.focusRequest).toBe(thread.id);
  expect(discussion.reveal).toMatchObject({
    kind: "discussion",
    id: thread.id,
  });
  expect(onOpen).toHaveBeenCalled();
});

it("generated Dig deeper clicks start one discussion per anchor, each with its question sent", async () => {
  const STEPS = [
    "click file",
    "click function",
    "capture",
    "catalog",
    "settle",
  ];

  await hegel.testAsync(
    async (tc) => {
      mockedCommands.createLocalChatSession.mockClear();
      useChatStore.getState().reset();
      catalog = deferred();
      captures = [];

      const steps = tc.draw(
        gs.arrays(gs.sampledFrom(STEPS), { minSize: 1, maxSize: 12 })
      );
      const clicked = new Set<Scope>();
      const view = renderChanges();

      try {
        await settle();

        for (const step of steps) {
          if (step === "click file" || step === "click function") {
            const scope = step === "click file" ? "file" : "function";
            digDeeper(scope);
            clicked.add(scope);
          }
          if (step === "capture") resolveNextCapture();
          if (step === "catalog")
            catalog.resolve({ status: "ok", data: inlineDiscussionCatalog });
          await settle();
        }

        catalog.resolve({ status: "ok", data: inlineDiscussionCatalog });
        await resolveCaptures();
        await settle();

        const anchored = discussion.threads.map(({ anchor }) => [
          anchor.startLine,
          anchor.endLine,
        ]);

        expect(anchored.sort()).toEqual(
          [...clicked].map((scope) => [...SCOPES[scope].lines]).sort()
        );
        expect(startedPrompts()).toHaveLength(clicked.size);

        for (const thread of discussion.threads) {
          const sent = userMessages(thread.sessionId);

          expect(sent).toHaveLength(1);
          expect(sent[0]).toContain(probe.label);
        }
      } finally {
        view.unmount();
      }
    },
    { seed: 0xd16d33, testCases: 40 }
  );
});
