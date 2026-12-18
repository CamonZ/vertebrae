import { phaseOf } from "../../chat/sessionPhase";
import { act, fireEvent, screen, within } from "@testing-library/react";
import { vi } from "vitest";
import { useChatStore, type ChatMessage } from "../../stores/chatStore";
import {
  anchorAt,
  ask,
  discussion,
  renderChat,
  sessionOf,
  settle,
  start,
  type FakeBackend,
} from "./discussionDeleteFixture";

export const REPLY: ChatMessage = {
  kind: "assistant",
  itemId: "reply-1",
  text: "Read this carefully, then update the parser.",
  timestamp: "2024-01-01T12:00:01Z",
};

/** A discussion opened inline whose question got `REPLY`. */
export async function finishedDiscussion(
  backend: FakeBackend,
  onAttachComment = vi.fn()
) {
  const chat = renderChat(undefined, onAttachComment);
  await settle();

  const id = await start(anchorAt(0));
  await ask(backend, id);

  const session = sessionOf(id);
  act(() => {
    useChatStore.setState((state) => ({
      sessions: {
        ...state.sessions,
        [session.id]: {
          ...session,
          phase: { ...phaseOf(session), kind: "idle", turn: null, command: undefined },
          activeTurn: null,
          lifecycle: "idle",
          messages: [...session.messages, REPLY],
        },
      },
    }));
  });
  await settle();

  return { id, onAttachComment, chat };
}

export function thread() {
  const inline = screen.getAllByTestId("selection-mini-thread").at(1);
  if (!inline) throw new Error("The inline discussion is not open.");

  return within(inline);
}

export const nextFrame = () =>
  act(
    () =>
      new Promise<void>((resolve) => {
        requestAnimationFrame(() => {
          resolve();
        });
      })
  );

export function transcript() {
  return thread().getByRole("region", { name: "Discussion transcript" });
}

/** The reply's rendered paragraph, where "carefully" is at 10–19. */
export function replyText() {
  const text = transcript().querySelector(
    '[data-local-chat-assistant-item-id="reply-1"] p'
  )?.firstChild;
  if (!(text instanceof Text)) throw new Error("The reply is not rendered.");

  return text;
}

export function replyResponseId() {
  const response = replyText().parentElement?.closest<HTMLElement>(
    "[data-local-chat-assistant-response-id]"
  );
  const id = response?.dataset.localChatAssistantResponseId;
  if (!id) throw new Error("The reply has no response id.");

  return id;
}

export function commentOnCarefully(body: string) {
  const text = replyText();

  act(() => {
    window.getSelection()?.setBaseAndExtent(text, 10, text, 19);
  });
  fireEvent.mouseUp(transcript());
  fireEvent.click(screen.getByRole("button", { name: "Add comment" }));
  fireEvent.change(
    screen.getByRole("textbox", { name: "Comment on selected text" }),
    { target: { value: body } }
  );

  return screen.getByRole("textbox", { name: "Comment on selected text" });
}

export function anchorOf(id: string) {
  const open = discussion().threads.find((thread) => thread.id === id);
  if (!open) throw new Error(`Discussion ${id} is not open.`);

  return open.anchor;
}

export function queued() {
  return thread().queryByTestId("selection-mini-pending-comments");
}
