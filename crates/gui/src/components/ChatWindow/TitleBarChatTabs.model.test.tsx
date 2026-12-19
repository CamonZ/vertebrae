import { required } from "../../test/required";
import { act, cleanup, fireEvent, render, screen } from "@testing-library/react";
import { afterEach, expect, test } from "vitest";
import * as hegel from "@hegeldev/hegel";
import * as gs from "@hegeldev/hegel/generators";
import { EMPTY_WORKSPACE, type ChatPane } from "../../chat/chatWorkspace";
import { useChatStore, type ChatSession } from "../../stores/chatStore";
import { useUIStore, type ChatPanelPresentation } from "../../stores/uiStore";
import { TitleBarChatTabs } from "./TitleBarChatTabs";

interface View {
  panelOpen: boolean;
  presentation: ChatPanelPresentation;
}

type Step = { kind: "destination"; view: View } | { kind: "pick"; index: number };

const VIEWS: View[] = [
  { panelOpen: false, presentation: "compact" },
  { panelOpen: false, presentation: "suspended" },
  { panelOpen: false, presentation: "expanded" },
  { panelOpen: true, presentation: "compact" },
  { panelOpen: true, presentation: "expanded" },
];

const session = (id: string): ChatSession => ({
  id, label: id, title: `Chat ${id}`, messages: [], status: "open",
  harness: "claude", backendSessionId: null, providerResumeId: null,
});

function seed(count: number, view: View): ChatPane[] {
  const ids = Array.from({ length: count }, (_, index) => `s${String(index)}`);
  const order = ids.map((id): ChatPane => ({ id: `pane-${id}`, sessionId: id }));

  useChatStore.setState({
    sessions: Object.fromEntries(ids.map((id) => [id, session(id)])),
    activeSessionId: ids[0] ?? null,
    paneLayout: { ...EMPTY_WORKSPACE, order, activeId: order[0]?.id ?? null },
    panelOpen: view.panelOpen,
  });
  setView(view);

  return order;
}

function setView(view: View) {
  act(() => {
    useChatStore.setState({ panelOpen: view.panelOpen });
    useUIStore.getState().setChatPanelPresentation(view.presentation);
  });
}

const currentView = (): View => ({
  panelOpen: useChatStore.getState().panelOpen,
  presentation: useUIStore.getState().chrome.chatPanelPresentation,
});

const renderedIds = () => screen.queryAllByRole("tab").map((tab) => tab.getAttribute("data-entry-id"));

const chatPageShown = ({ panelOpen, presentation }: View) => panelOpen && presentation === "expanded";

function expectedIds(order: ChatPane[], view: View) {
  if (chatPageShown(view)) return order.map((pane) => pane.id);
  return view.panelOpen ? [useChatStore.getState().paneLayout.activeId] : [];
}

const overflowName = (hidden: number, alone: boolean) =>
  `${String(hidden)} ${alone ? "" : "more "}open ${hidden === 1 ? "chat" : "chats"}`;

function expectLayout(order: ChatPane[]) {
  const ids = renderedIds();
  const hidden = order.length - ids.length;

  expect(ids).toEqual(expectedIds(order, currentView()));
  if (hidden === 0) expect(screen.queryByTestId("chat-tabs-overflow")).toBeNull();
  else expect(screen.getByRole("button", { name: overflowName(hidden, ids.length === 0) })).toBeVisible();
}

function pick(pane: ChatPane) {
  const tab = screen.queryAllByRole("tab").find((node) => node.getAttribute("data-entry-id") === pane.id);
  if (tab) {
    fireEvent.click(tab);
    return;
  }

  fireEvent.click(screen.getByRole("button", { name: /open chat/ }));
  fireEvent.click(screen.getByRole("menuitem", { name: new RegExp(`^Chat ${String(pane.sessionId)}\\b`) }));
}

afterEach(() => {
  cleanup();
  useChatStore.setState({ sessions: {}, activeSessionId: null, paneLayout: EMPTY_WORKSPACE, panelOpen: false });
  useUIStore.getState().setChatPanelPresentation("compact");
});

test("title-bar tabs show every chat on the chat page, only the side chat's tab beside a page, and picking any chat reveals it", () => {
  hegel.test((tc) => {
    const count = tc.draw(gs.integers({ minValue: 1, maxValue: 5 }));
    const order = seed(count, tc.draw(gs.sampledFrom(VIEWS)));
    const steps = tc.draw(gs.arrays(
      gs.oneOf(
        gs.sampledFrom(VIEWS).map((view): Step => ({ kind: "destination", view })),
        gs.integers({ minValue: 0, maxValue: count - 1 }).map((index): Step => ({ kind: "pick", index })),
      ),
      { maxSize: 10 },
    ));

    render(<TitleBarChatTabs />);

    try {
      expectLayout(order);

      for (const step of steps) {
        if (step.kind === "destination") {
          setView(step.view);
          expectLayout(order);
          continue;
        }

        const before = currentView();
        const target = required(order[step.index]);
        pick(target);

        expect(currentView()).toEqual(before.panelOpen ? before : { panelOpen: true, presentation: "compact" });
        expect(useChatStore.getState().paneLayout.activeId).toBe(target.id);
        expect(Object.keys(useChatStore.getState().sessions)).toHaveLength(count);
        expect(screen.getByRole("tab", { selected: true })).toHaveAttribute("aria-controls", `chat-tabpanel-${target.id}`);
        expectLayout(order);
      }
    } finally {
      cleanup();
    }
  });
});
