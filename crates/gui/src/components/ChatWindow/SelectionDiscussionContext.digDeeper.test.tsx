import * as hegel from "@hegeldev/hegel";
import * as gs from "@hegeldev/hegel/generators";
import { act, fireEvent, render, screen, within } from "@testing-library/react";
import { useContext, type ContextType } from "react";
import { afterEach, beforeEach, expect, it, vi } from "vitest";
import {
  commands,
  type CapturedReviewAnchor,
  type LocalChatHarnessCatalog,
} from "../../bindings";
import { useChatStore } from "../../stores/chatStore";
import { inlineDiscussionCatalog } from "../../test/inlineDiscussionCatalog";
import { usePreferencesStore } from "../../stores/preferencesStore";
import { SelectionDiscussionProvider } from "./SelectionDiscussionContext";
import { SelectionDiscussionContext } from "./selectionDiscussionState";
import { SelectionDiscussions } from "./selectionDiscussions";
import { ScopedSignalChips } from "./workspace/signals/ScopeSignals";
import { entityKey, entityName } from "./codeEntity";
import {
  deferred,
  ENTITIES,
  ENTITY_NAMES,
  file,
  handSelection,
  labelOf,
  labels,
  signals,
  type Entity,
} from "../../test/digDeeperFixture";

vi.mock("../../bindings", async () =>
  (await import("../../test/discussionBindingsMock")).discussionBindingsMock()
);

const mockedCommands = vi.mocked(commands);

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
      {Object.values(ENTITIES).map(({ label, entity }) => (
        <ScopedSignalChips
          key={label}
          signals={signals}
          entity={entity}
          file={file}
          label={label}
        />
      ))}
    </SelectionDiscussionProvider>
  );
}

function digDeeper(entity: Entity, finding: number) {
  const chips = screen.getByRole("group", { name: ENTITIES[entity].label });
  const band = signals[finding]?.band ?? "";

  fireEvent.click(
    within(chips).getByRole("button", {
      name: `${labelOf(finding)}, ${band} signal`,
    })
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
  usePreferencesStore.setState({ inlineDiscussionPreference: { mode: "follow" } });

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

type Step =
  | { kind: "click"; entity: Entity; finding: number }
  | { kind: "select"; line: number }
  | { kind: "close" | "capture" | "catalog" | "settle" };

const STEP = gs.oneOf<Step>(
  gs.record({
    kind: gs.just("click" as const),
    entity: gs.sampledFrom(ENTITY_NAMES),
    finding: gs.integers({ minValue: 0, maxValue: signals.length - 1 }),
  }),
  gs.record({
    kind: gs.just("select" as const),
    line: gs.integers({ minValue: 10, maxValue: 13 }),
  }),
  gs.record({
    kind: gs.sampledFrom(["close", "capture", "catalog", "settle"] as const),
  })
);

const resolveCatalog = () => {
  catalog.resolve({ status: "ok", data: inlineDiscussionCatalog });
};

interface Asked {
  clicks: Map<Entity, number[]>;
  selections: string[];
}

function apply(step: Step, { clicks, selections }: Asked) {
  switch (step.kind) {
    case "click":
      digDeeper(step.entity, step.finding);
      clicks.set(step.entity, [
        ...(clicks.get(step.entity) ?? []),
        step.finding,
      ]);
      return;
    case "select": {
      const question = `Hand question ${String(selections.length)}`;
      selections.push(question);
      void discussion.discuss(handSelection(step.line), question);
      return;
    }
    case "close":
      act(() => {
        discussion.reopen(null);
      });
      return;
    case "capture":
      resolveNextCapture();
      return;
    case "catalog":
      resolveCatalog();
      return;
    case "settle":
      return;
  }
}

function expectEntityDiscussion(name: Entity, asked: readonly number[]) {
  const { entity } = ENTITIES[name];
  const thread = discussion.threads.find(
    (candidate) =>
      candidate.entity && entityKey(candidate.entity) === entityKey(entity)
  );
  if (!thread) throw new Error(`No discussion of the ${name}`);

  const [first = "", ...followUps] = userMessages(thread.sessionId);
  const prompt = startedPrompts().find((text) => text.includes(first)) ?? "";

  expect(1 + followUps.length).toBe(asked.length);
  expect(prompt).toContain(`"scope":${JSON.stringify(entityName(entity))}`);
  for (const label of labels) expect(first).toContain(label);
  followUps.forEach((question, index) => {
    expect(question).toContain(`Look closer at “${labelOf(asked[index + 1])}”`);
  });

  return thread;
}

function expectHandDiscussions(selections: readonly string[]) {
  const asked = discussion.threads
    .filter(({ entity }) => !entity)
    .map(({ sessionId }) => userMessages(sessionId)[0] ?? "");

  expect(asked.sort()).toEqual([...selections].sort());
}

function expectOneDiscussionPerEntity(
  steps: readonly Step[],
  { clicks, selections }: Asked
) {
  const subjects = mockedCommands.captureReviewAnchor.mock.calls.map(
    ([request]) => request.subject
  );
  const keys = discussion.threads.flatMap(({ entity }) =>
    entity ? [entityKey(entity)] : []
  );
  const clicked = [...clicks.keys()];

  expect(keys.sort()).toEqual(
    clicked.map((name) => entityKey(ENTITIES[name].entity)).sort()
  );
  expect(startedPrompts()).toHaveLength(clicks.size + selections.length);
  expect(
    subjects.filter((subject) => subject.kind === "code_entity")
  ).toHaveLength(clicks.size);

  const threads = clicked.map((name) =>
    expectEntityDiscussion(name, clicks.get(name) ?? [])
  );
  const kinds = steps.map(({ kind }) => kind);
  const last = steps.filter((step) => step.kind === "click").at(-1);
  const active = last && threads[clicked.indexOf(last.entity)];

  const lastClick = kinds.lastIndexOf("click");

  if (
    !active ||
    kinds.lastIndexOf("close") > lastClick ||
    kinds.lastIndexOf("select") > lastClick
  )
    return;

  expect(discussion.activeId).toBe(active.id);
  expect(discussion.focusRequest).toBe(active.id);
  expect(discussion.reveal).toMatchObject({
    kind: "discussion",
    id: active.id,
  });
}

it("generated Dig deeper clicks and hand selections each get their discussion, one per entity", async () => {
  await hegel.testAsync(
    async (tc) => {
      vi.clearAllMocks();
      useChatStore.getState().reset();
      catalog = deferred();
      captures = [];

      const steps = tc.draw(gs.arrays(STEP, { minSize: 1, maxSize: 14 }));
      const asked: Asked = { clicks: new Map(), selections: [] };
      const view = renderChanges();

      try {
        await settle();

        for (const step of steps) {
          apply(step, asked);
          await settle();
        }

        resolveCatalog();
        await resolveCaptures();
        await settle();

        expectHandDiscussions(asked.selections);
        expectOneDiscussionPerEntity(steps, asked);
      } finally {
        view.unmount();
      }
    },
    { seed: 0xd16d33, testCases: 40 }
  );
});
