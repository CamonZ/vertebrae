import { act, render, screen } from "@testing-library/react";
import { beforeEach, describe, expect, it, vi } from "vitest";
import type {
  LocalChatBackgroundRosterEvent,
  LocalChatBackgroundWorkEvent,
  LocalChatSessionEndEvent,
  LocalChatTurnStartedEvent,
} from "../bindings";
import { activeBackgroundWorkCount } from "../chat/backgroundWork";
import { phaseOf } from "../chat/chatSession";
import { EMPTY_WORKSPACE } from "../chat/chatWorkspace";
import { BackgroundActivityPanel } from "../components/ChatWindow/BackgroundActivityPanel";
import { getLocalChatLifecycle, isLocalChatLifecycleBusy, useChatStore, type ChatMessage, type ChatSession } from "../stores/chatStore";
import claudeEvents from "../test/fixtures/localChatBackground.claude.json";
import codexEvents from "../test/fixtures/localChatBackground.codex.json";
import {
  routeLocalChatBackgroundRosterEvent,
  routeLocalChatBackgroundWorkEvent,
  routeLocalChatSessionEndEvent,
  routeLocalChatTurnStartedEvent,
} from "./useLocalChatEventRouter";

vi.mock("../bindings", () => ({ commands: {}, events: {} }));

type Delivered =
  | { event: "local-chat-background-work-event"; payload: LocalChatBackgroundWorkEvent }
  | { event: "local-chat-background-roster-event"; payload: LocalChatBackgroundRosterEvent }
  | { event: "local-chat-turn-started-event"; payload: LocalChatTurnStartedEvent }
  | { event: "local-chat-session-end-event"; payload: LocalChatSessionEndEvent };

type DeliveredWork = Extract<Delivered, { event: "local-chat-background-work-event" }>;

const reset = (harness: "claude" | "codex") => {
  useChatStore.setState({
    sessions: {
      session: {
        id: "session", label: "Chat", messages: [], status: "open", harness,
        backendSessionId: "backend-1", providerResumeId: "root-thread", lifecycle: "idle", lifecycleError: null, streamingAssistant: null,
      },
    },
    activeSessionId: "session",
    paneLayout: { ...EMPTY_WORKSPACE, order: [], activeId: null },
    panelOpen: false,
  });
};

const current = (): ChatSession => {
  const s = Object.entries(useChatStore.getState().sessions).find(([k]) => k === "session")?.[1];
  if (!s) throw new Error("Missing session");
  return s;
};

const beginTurn = (harness: "claude" | "codex", turn_id: string) => {
  useChatStore.getState().beginActiveTurn("session");
  useChatStore.getState().setSessionLifecycle("session", "streaming");
  routeLocalChatTurnStartedEvent({ backend_session_id: "backend-1", harness, turn_id, thread_id: "root-thread", is_root: true });
};

function deliver(item: Delivered) {
  if (item.event === "local-chat-background-work-event") return routeLocalChatBackgroundWorkEvent(item.payload);
  if (item.event === "local-chat-background-roster-event") return routeLocalChatBackgroundRosterEvent(item.payload);
  if (item.event === "local-chat-session-end-event") return routeLocalChatSessionEndEvent(item.payload);
  useChatStore.getState().beginActiveTurn("session");
  useChatStore.getState().setSessionLifecycle("session", "streaming");
  return routeLocalChatTurnStartedEvent(item.payload);
}

const outcomes = (messages: ChatMessage[]) =>
  messages.flatMap((m) => (m.kind === "background_outcome" ? [`${m.workId}#${String(m.generation)}:${m.status}`] : []));

describe.each([
  {
    harness: "claude" as const,
    events: claudeEvents as Delivered[],
    synthesizedTurns: new Map<number, string>([[0, "turn-1"], [6, "turn-2"]]),
    launched: ["b7x2k", "c4d"],
    activeAtSecondTurn: 3,
    finalOutcomes: ["c4d#0:completed", "b7x2k#0:failed", "c4d#1:cancelled", "zz9#0:completed", "m3q#0:unknown"],
  },
  {
    harness: "codex" as const,
    events: codexEvents as Delivered[],
    synthesizedTurns: new Map<number, string>(),
    launched: ["call-dev", "call-watch"],
    activeAtSecondTurn: 1,
    finalOutcomes: ["call-dev#0:completed", "call-watch#0:failed"],
  },
])("$harness background work", (scenario) => {
  beforeEach(() => { reset(scenario.harness); });

  const replay = (events: Delivered[], duplicateBg = false) => {
    for (const [index, item] of events.entries()) {
      const turn = scenario.synthesizedTurns.get(index);
      if (turn) beginTurn(scenario.harness, turn);
      deliver(item);
      if (duplicateBg && item.event.startsWith("local-chat-background")) deliver(item);
    }
  };

  const assertFirstReply = () => {
    expect(isLocalChatLifecycleBusy(getLocalChatLifecycle(current()))).toBe(false);
    expect(activeBackgroundWorkCount(current().backgroundWork)).toBe(2);
    for (const id of scenario.launched) expect(current().backgroundWork?.records[id]?.originTurnId).toBe("turn-1");
    const { unmount } = render(<BackgroundActivityPanel work={current().backgroundWork} />);
    expect(screen.getByTestId("background-activity").dataset.activeCount).toBe("2");
    unmount();
  };

  it("stays visible after reply and settles while idle or in a later turn", () => {
    const firstEnd = scenario.events.findIndex((i) => i.event === "local-chat-session-end-event");
    let idleChecked = false;
    for (const [index, item] of scenario.events.entries()) {
      const turn = scenario.synthesizedTurns.get(index);
      const isTurn2 = turn === "turn-2" || (item.event === "local-chat-turn-started-event" && item.payload.turn_id === "turn-2");
      if (isTurn2) {
        expect(phaseOf(current()).turn ?? null).toBeNull();
        expect(activeBackgroundWorkCount(current().backgroundWork)).toBe(scenario.activeAtSecondTurn);
        idleChecked = true;
      }
      if (turn) beginTurn(scenario.harness, turn);
      expect(deliver(item)).toBe(true);
      if (index === firstEnd) assertFirstReply();
    }
    expect(idleChecked).toBe(true);
    expect(outcomes(current().messages)).toEqual(scenario.finalOutcomes);
    expect(activeBackgroundWorkCount(current().backgroundWork)).toBe(0);
    render(<BackgroundActivityPanel work={current().backgroundWork} />);
    expect(screen.getByText("No background tasks are running.")).toBeInTheDocument();
  });

  it("is idempotent under redelivery and handles disconnect/reconnect", () => {
    replay(scenario.events, true);
    expect(outcomes(current().messages)).toEqual(scenario.finalOutcomes);

    reset(scenario.harness);
    const firstEnd = scenario.events.findIndex((i) => i.event === "local-chat-session-end-event");
    replay(scenario.events.slice(0, firstEnd + 1));
    act(() => { useChatStore.getState().setBackendSessionId("session", null); });
    expect(activeBackgroundWorkCount(current().backgroundWork)).toBe(0);
    render(<BackgroundActivityPanel work={current().backgroundWork} />);
    expect(screen.getByText("2 unconfirmed")).toBeInTheDocument();

    act(() => { useChatStore.getState().setBackendSessionId("session", "backend-2"); });
    const work = scenario.events.find((i): i is DeliveredWork => i.event === "local-chat-background-work-event" && i.payload.status === "running");
    if (!work) throw new Error("Missing running work event");
    expect(routeLocalChatBackgroundWorkEvent({ ...work.payload, event_id: "late-old" })).toBe(false);
    expect(routeLocalChatBackgroundWorkEvent({ ...work.payload, backend_session_id: "backend-2", event_id: "reconnected" })).toBe(true);
    expect(activeBackgroundWorkCount(current().backgroundWork)).toBe(1);
  });
});

it("drops updates for disposed sessions", () => {
  reset("codex");
  const work = (codexEvents as Delivered[]).find((i) => i.event === "local-chat-background-work-event");
  if (!work) throw new Error("Missing work event");
  act(() => { useChatStore.setState({ sessions: {} }); });
  expect(deliver(work)).toBe(false);
  expect(useChatStore.getState().sessions).toEqual({});
});
