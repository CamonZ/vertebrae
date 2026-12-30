import { act, fireEvent, screen, within } from "@testing-library/react";
import { MemoryRouter } from "react-router-dom";
import { vi, type MockInstance } from "vitest";
import {
  commands,
  type LocalChatHarnessKind,
  type QueueView,
} from "../../bindings";
import * as route from "../../hooks/localChatEventBridge";
import { setDaemonConnectionStateForTest } from "../../hooks/useDaemonConnectionState";
import { lookupChat, useChatStore } from "../../stores/chatStore";
import { useUIStore } from "../../stores/uiStore";
import { chatCatalogWithAgents } from "../../test/localChatCatalog";
import { required } from "../../test/required";
import { ChatWindow } from "./ChatWindow";

const store = useChatStore.getState;
export const EMPTY: QueueView = {
  reason: null,
  waiting: [],
  uncertain: null,
  dispatched: null,
  cancelled: [],
  paused: false,
  active: true,
};
export const root = { backend_session_id: "backend", is_root: true } as const;

const mockQueue = (): MockInstance<typeof commands.localChatDeliveryQueue> =>
  vi
    .spyOn(commands, "localChatDeliveryQueue")
    .mockImplementation(() =>
      Promise.resolve({ status: "ok", data: desk.view })
    );
const mockSubmit = (): MockInstance<typeof commands.submitLocalChatMessage> =>
  vi
    .spyOn(commands, "submitLocalChatMessage")
    .mockImplementation((_, request_id, prompt) => {
      desk.view = {
        ...desk.view,
        waiting: [...desk.view.waiting, { request_id, prompt }],
      };
      return Promise.resolve({
        status: "ok",
        data: {
          request_id,
          state: { kind: "queued", request_id },
          deduplicated: false,
        },
      });
    });

interface Desk {
  id: string;
  view: QueueView;
  queue: ReturnType<typeof mockQueue>;
  submit: ReturnType<typeof mockSubmit>;
  animate: ReturnType<typeof vi.fn>;
}
/** The open chat and the daemon behind it; `openDesk` fills in the mocks. */
export const desk = {
  id: "",
  view: EMPTY,
  animate: vi.fn(),
} as Desk;

export const pass = (ms = 0) => act(() => vi.advanceTimersByTimeAsync(ms));
export const composer = () =>
  screen.getByTestId<HTMLTextAreaElement>("local-chat-composer");
export const transcript = () => screen.getByTestId("chat-messages-scroll");
export const pending = () =>
  screen.queryByRole("list", { name: "Pending messages" });
export const items = () =>
  pending()
    ? within(required(pending()))
        .getAllByRole("listitem")
        .map((item) => item.textContent)
    : [];
export const rows = () =>
  required(lookupChat(desk.id)).messages.flatMap((m) =>
    m.kind === "user" ? [m.text] : m.kind === "tool_result" ? ["tool"] : []
  );
export const show = (sessionId = desk.id) => (
  <MemoryRouter>
    <ChatWindow key={sessionId} sessionId={sessionId} />
  </MemoryRouter>
);
export async function write(text: string, steer = false) {
  fireEvent.change(composer(), { target: { value: text } });
  fireEvent.keyDown(composer(), { key: "Enter", ctrlKey: steer });
  await pass();
}
export function start(turn: string, harness: LocalChatHarnessKind = "claude") {
  route.routeLocalChatTurnStartedEvent({ ...root, harness, turn_id: turn });
}
export function end(turn: string, harness: LocalChatHarnessKind = "claude") {
  route.routeLocalChatSessionEndEvent({
    ...root,
    harness,
    turn_id: turn,
    result: "",
    is_error: false,
    completion_status: "completed",
    duration_ms: 1,
    cost_usd: 0,
    num_turns: 1,
    context_tokens: 0,
    context_window: 0,
  });
}
/** The daemon hands the next message over and its turn starts. */
export function deliverNext(turn: string) {
  const [head, ...waiting] = desk.view.waiting;
  const { request_id, prompt } = required(head);
  desk.view = { ...desk.view, waiting };
  route.routeLocalChatDeliveredInputEvent({
    backend_session_id: "backend",
    request_id,
    turn_id: turn,
    content: prompt,
    queued: true,
    observed_at: new Date().toISOString(),
  });
  start(turn);
}
export function open(harness: LocalChatHarnessKind = "claude") {
  desk.id = store().openSession("Test", "/repo");
  const agent = harness === "acp" ? "local:acp:writer" : null;
  store().setSessionHarness(desk.id, harness, agent);
  store().setBackendSessionId(desk.id, "backend");
  store().beginActiveTurn(desk.id);
  start("t1", harness);
}
export const steered = (text: string, turn = "t1") => {
  route.routeLocalChatSteeringInputEvent({
    backend_session_id: "backend",
    turn_id: turn,
    input_id: "steer:1",
    content: text,
    observed_at: new Date().toISOString(),
  });
};

export function openDesk() {
  vi.useFakeTimers();
  setDaemonConnectionStateForTest({ kind: "connected", epoch: 1 });
  store().reset();
  useUIStore.setState((s) => ({ chatViews: { ...s.chatViews, drafts: {} } }));
  desk.view = EMPTY;
  desk.queue = mockQueue();
  desk.submit = mockSubmit();
  desk.animate = vi.fn();
  Object.assign(HTMLElement.prototype, { animate: desk.animate });
  const catalog = chatCatalogWithAgents();
  for (const provider of [...catalog.harnesses, ...catalog.providers])
    Object.assign(provider, {
      available: true,
      unavailable_reason: null,
      supports_steering: true,
    });
  vi.spyOn(commands, "getSupportedLocalChatHarnesses").mockResolvedValue({
    status: "ok",
    data: catalog,
  });
  vi.spyOn(commands, "resolveChatCheckout").mockResolvedValue({
    kind: "valid",
  });
  open();
}

export function closeDesk() {
  Reflect.deleteProperty(HTMLElement.prototype, "animate");
  setDaemonConnectionStateForTest(null);
  vi.useRealTimers();
  vi.restoreAllMocks();
}
