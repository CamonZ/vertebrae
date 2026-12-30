import { afterEach, beforeEach, expect, it, vi } from "vitest";
import * as hegel from "@hegeldev/hegel";
import * as gs from "@hegeldev/hegel/generators";
import { commands } from "../bindings";
import { useChatStore } from "../stores/chatStore";
import { EMPTY_WORKSPACE } from "./chatWorkspace";
import {
  clearPersistedLocalChatSessions,
  persistLocalChatSession,
} from "../query/localChatPersistence";

type Model = { tabs: string[]; active: number };
type Step =
  | { kind: "chat"; key: string }
  | { kind: "run"; key: string }
  | { kind: "focus"; index: number };

const SESSIONS = 6;
const RUNS = 3;

const sessionId = (session: number) => `chat-${String(session)}`;
const runId = (run: number) => `run-${String(run)}`;

function resetStore() {
  localStorage.clear();
  clearPersistedLocalChatSessions();
  useChatStore.setState({
    sessions: {},
    activeSessionId: null,
    paneLayout: { ...EMPTY_WORKSPACE, order: [], activeId: null },
    panelOpen: false,
  });
}

async function persistSessions() {
  for (let session = 0; session < SESSIONS; session += 1) {
    await persistLocalChatSession({
      id: sessionId(session),
      label: `Chat ${String(session)}`,
      messages: [],
      status: "open",
      harness: "claude",
      backendSessionId: null,
      providerResumeId: null,
      projectPath: `/work/project-${String(session % 3)}`,
    });
  }
}

function toStep(drawn: number): Step {
  if (drawn < SESSIONS) return { kind: "chat", key: sessionId(drawn) };
  if (drawn < SESSIONS + RUNS) {
    return { kind: "run", key: runId(drawn - SESSIONS) };
  }

  return { kind: "focus", index: drawn };
}

function modelOpen(model: Model, key: string): Model {
  const open = model.tabs.indexOf(key);
  if (open >= 0) return { ...model, active: open };

  const at = model.active + 1;
  const tabs = [...model.tabs.slice(0, at), key, ...model.tabs.slice(at)];

  return { tabs, active: at };
}

function observedTabs(): Model {
  const { paneLayout } = useChatStore.getState();
  const tabs = paneLayout.order.map((pane) =>
    pane.kind === "run" ? pane.runId : (pane.sessionId ?? pane.id)
  );
  const active = paneLayout.order.findIndex(
    (pane) => pane.id === paneLayout.activeId
  );

  return { tabs, active };
}

async function apply(step: Step, model: Model): Promise<Model> {
  const store = useChatStore.getState();

  if (step.kind === "chat") {
    await store.selectPersistedSession(step.key);
    return modelOpen(model, step.key);
  }

  if (step.kind === "run") {
    store.openRunPane({ taskId: "task", runId: step.key });
    return modelOpen(model, step.key);
  }

  const { order } = store.paneLayout;
  const target = step.index % Math.max(order.length, 1);
  const pane = order.at(target);
  if (!pane) return model;

  store.focusPane(pane.id);

  return { ...model, active: target };
}

beforeEach(() => {
  vi.spyOn(commands, "discoverLocalChatChildSessions").mockResolvedValue({
    status: "ok",
    data: [],
  });
});

afterEach(() => {
  vi.restoreAllMocks();
});

it(
  "opening a chat or run that is not open adds a tab after the active one and never replaces a tab",
  () =>
    hegel.testAsync(
      async (tc) => {
        const drawn = tc.draw(
          gs.arrays(
            gs.integers({ minValue: 0, maxValue: SESSIONS + RUNS + 4 }),
            {
              minSize: 1,
              maxSize: 16,
            }
          )
        );

        resetStore();
        await persistSessions();

        let model: Model = { tabs: [], active: -1 };

        for (const step of drawn.map(toStep)) {
          model = await apply(step, model);

          expect(observedTabs()).toEqual(model);
        }
      },
      { testCases: 80 }
    ),
  60_000
);
