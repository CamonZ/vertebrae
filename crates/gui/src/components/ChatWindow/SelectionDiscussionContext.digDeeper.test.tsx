import * as hegel from "@hegeldev/hegel";
import * as gs from "@hegeldev/hegel/generators";
import { act, fireEvent, render, screen, within } from "@testing-library/react";
import { useContext, type ContextType } from "react";
import { afterEach, beforeEach, expect, it, vi } from "vitest";
import { commands, type CapturedReviewAnchor, type LocalChatHarnessCatalog } from "../../bindings";
import { useChatStore } from "../../stores/chatStore";
import { inlineDiscussionCatalog } from "../../test/inlineDiscussionCatalog";
import { usePreferencesStore } from "../../stores/preferencesStore";
import { SelectionDiscussionProvider } from "./SelectionDiscussionContext";
import { SelectionDiscussionContext } from "./selectionDiscussionState";
import { SelectionDiscussions } from "./selectionDiscussions";
import { ScopedSignalChips } from "./workspace/signals/ScopeSignals";
import { entityKey, entityName } from "./codeEntity";
import { deferred, ENTITIES, ENTITY_NAMES, file, handSelection, labelOf, labels, signals, type Entity } from "../../test/digDeeperFixture";

vi.mock("../../bindings", async () => (await import("../../test/discussionBindingsMock")).discussionBindingsMock());
const mockedCommands = vi.mocked(commands);

let discussion!: NonNullable<ContextType<typeof SelectionDiscussionContext>>;
let catalog = deferred<{ status: "ok"; data: LocalChatHarnessCatalog }>();
let captures: ReturnType<typeof deferred<{ status: "ok"; data: CapturedReviewAnchor }>>[] = [];

function Probe() {
  const ctx = useContext(SelectionDiscussionContext);
  if (ctx) discussion = ctx;
  return null;
}

const renderChanges = () => render(
  <SelectionDiscussionProvider controller={new SelectionDiscussions()} snapshot={null} worktreePath="/w" parentChatId="parent" projectPath="/project" harness="claude" onOpen={vi.fn()} onAttach={vi.fn()}>
    <Probe />
    {Object.values(ENTITIES).map(({ label, entity }) => <ScopedSignalChips key={label} signals={signals} entity={entity} file={file} label={label} />)}
  </SelectionDiscussionProvider>
);

const settle = () => act(async () => {});
const resolveNextCapture = () => captures.shift()?.resolve({ status: "ok", data: { originalBlobId: "blob", originalCommitId: "commit", code: "b\n" } });
const userMessages = (sessionId: string | null) =>
  (Object.values(useChatStore.getState().sessions).find(({ id }) => id === sessionId)?.messages ?? []).flatMap((m) => m.kind === "user" ? [m.text] : []);
const startedPrompts = () => mockedCommands.createLocalChatSession.mock.calls.map(([r]) => r.initial_prompt ?? "");

beforeEach(() => {
  vi.clearAllMocks(); useChatStore.getState().reset();
  usePreferencesStore.setState({ inlineDiscussionPreference: { mode: "follow" } });
  catalog = deferred(); captures = [];
  mockedCommands.getSupportedLocalChatHarnesses.mockImplementation(() => catalog.promise);
  mockedCommands.checkReviewAnchorWorktree.mockResolvedValue({ status: "ok", data: null });
  mockedCommands.captureReviewAnchor.mockImplementation(() => { const c = deferred<{ status: "ok"; data: CapturedReviewAnchor }>(); captures.push(c); return c.promise; });
  mockedCommands.createLocalChatSession.mockResolvedValue({ status: "ok", data: null });
});
afterEach(() => { useChatStore.getState().reset(); });

type Step = { kind: "click"; entity: Entity; finding: number } | { kind: "select"; line: number } | { kind: "close" | "capture" | "catalog" | "settle" };
const STEP = gs.oneOf<Step>(
  gs.record({ kind: gs.just("click" as const), entity: gs.sampledFrom(ENTITY_NAMES), finding: gs.integers({ minValue: 0, maxValue: signals.length - 1 }) }),
  gs.record({ kind: gs.just("select" as const), line: gs.integers({ minValue: 10, maxValue: 13 }) }),
  gs.record({ kind: gs.sampledFrom(["close", "capture", "catalog", "settle"] as const) })
);

function applyStep(step: Step, clicks: Map<Entity, number[]>, selections: string[]) {
  if (step.kind === "click") {
    const chips = screen.getByRole("group", { name: ENTITIES[step.entity].label });
    fireEvent.click(within(chips).getByRole("button", { name: `${labelOf(step.finding)}, ${signals[step.finding]?.band ?? ""} signal` }));
    fireEvent.click(within(screen.getByRole("dialog")).getByRole("button", { name: "Dig deeper" }));
    clicks.set(step.entity, [...(clicks.get(step.entity) ?? []), step.finding]);
  } else if (step.kind === "select") {
    const q = `Hand question ${String(selections.length)}`; selections.push(q);
    void discussion.discuss(handSelection(step.line), q);
  } else if (step.kind === "close") act(() => { discussion.reopen(null); });
  else if (step.kind === "capture") resolveNextCapture();
  else if (step.kind === "catalog") catalog.resolve({ status: "ok", data: inlineDiscussionCatalog });
}

it("generated Dig deeper clicks and hand selections each get their discussion, one per entity", async () => {
  await hegel.testAsync(async (tc) => {
    vi.clearAllMocks(); useChatStore.getState().reset(); catalog = deferred(); captures = [];
    const steps = tc.draw(gs.arrays(STEP, { minSize: 1, maxSize: 14 }));
    const clicks = new Map<Entity, number[]>(), selections: string[] = [];
    const view = renderChanges();
    try {
      await settle();
      for (const step of steps) { applyStep(step, clicks, selections); await settle(); }
      catalog.resolve({ status: "ok", data: inlineDiscussionCatalog });
      await settle();
      while (captures.length) { resolveNextCapture(); await settle(); }
      await settle();

      expect(discussion.threads.filter(({ entity }) => !entity).map(({ sessionId }) => userMessages(sessionId)[0] ?? "").sort()).toEqual([...selections].sort());
      const clicked = [...clicks.keys()];
      expect(discussion.threads.flatMap(({ entity }) => entity ? [entityKey(entity)] : []).sort()).toEqual(clicked.map((n) => entityKey(ENTITIES[n].entity)).sort());
      expect(startedPrompts()).toHaveLength(clicks.size + selections.length);
      expect(mockedCommands.captureReviewAnchor.mock.calls.filter(([r]) => r.subject.kind === "code_entity")).toHaveLength(clicks.size);

      const threads = clicked.map((name) => {
        const { entity } = ENTITIES[name];
        const thread = discussion.threads.find((c) => c.entity && entityKey(c.entity) === entityKey(entity));
        if (!thread) throw new Error(`No discussion of ${name}`);
        const [first = "", ...followUps] = userMessages(thread.sessionId);
        const asked = clicks.get(name) ?? [];
        expect(1 + followUps.length).toBe(asked.length);
        expect(startedPrompts().find((t) => t.includes(first)) ?? "").toContain(`"scope":${JSON.stringify(entityName(entity))}`);
        for (const label of labels) expect(first).toContain(label);
        followUps.forEach((q, i) => { expect(q).toContain(`Look closer at “${labelOf(asked[i + 1])}”`); });
        return thread;
      });

      const kinds = steps.map(({ kind }) => kind);
      const last = steps.filter((s) => s.kind === "click").at(-1);
      const active = last && threads[clicked.indexOf(last.entity)];
      const lastClick = kinds.lastIndexOf("click");
      if (active && kinds.lastIndexOf("close") <= lastClick && kinds.lastIndexOf("select") <= lastClick) {
        expect(discussion.activeId).toBe(active.id);
        expect(discussion.focusRequest).toBe(active.id);
        expect(discussion.reveal).toMatchObject({ kind: "discussion", id: active.id });
      }
    } finally { view.unmount(); }
  }, { seed: 0xd16d33, testCases: 25 });
});
