import { act, cleanup, renderHook } from "@testing-library/react";
import { expect, it, vi } from "vitest";
import * as hegel from "@hegeldev/hegel";
import * as gs from "@hegeldev/hegel/generators";
import type { LoadLocalChatSessionReplayOutput } from "../bindings";
import { input, load, page, session } from "../chat/chatFixture";
import { shownEntry } from "../chat/chatWorkspace";
import { useChatStore } from "../stores/chatStore";
import { initializeProjectScope } from "../stores/projectSelection";
import { required } from "../test/required";
import {
  mockChatStorage,
  resetWorkspace,
  saveTranscriptTabs,
  scope,
  shownTexts,
} from "./restoredChatFixture";
import { useChatWorkspacePersistence } from "./useChatWorkspacePersistence";

type Reply =
  | { status: "ok"; data: LoadLocalChatSessionReplayOutput }
  | { status: "error"; error: { message: string } };
interface Pending {
  id: string;
  resolve: (reply: Reply) => void;
  reply: Reply;
}

const IDS = ["a", "b", "c"];
const KINDS = [
  "restore",
  "activate",
  "next",
  "live",
  "succeed",
  "fail",
  "retry",
  "panel",
] as const;

/** Drain promise chains; every timer-free step of a replay settles here. */
const settle = () =>
  act(async () => {
    for (let turn = 0; turn < 60; turn++) await Promise.resolve();
  });

it(
  "a visible restored chat settles on its own messages or a retryable error",
  () =>
    hegel.testAsync(
      async (tc) => {
        const steps = tc.draw(
          gs.arrays(
            gs.tuples(
              gs.sampledFrom(KINDS),
              gs.integers({ minValue: 0, maxValue: 5 })
            ),
            { minSize: 1, maxSize: 30 }
          )
        );
        const lastReplyFails = tc.draw(gs.booleans());

        resetWorkspace();

        // The provider's own record, independent of what the store holds.
        const transcript = new Map(IDS.map((id) => [id, [`${id} 1`]]));
        const rows = (id: string) => required(transcript.get(id));
        const requests = new Map(IDS.map((id) => [id, 0]));
        const retries = new Map(IDS.map((id) => [id, 0]));
        const failed = new Set<string>();
        const pending: Pending[] = [];
        const seen = new Set<string>();

        let finishLoading = () => {};
        mockChatStorage();
        saveTranscriptTabs(IDS, {
          loaded: new Promise((resolve) => {
            finishLoading = resolve;
          }),
        });
        const warn = vi
          .spyOn(console, "warn")
          .mockImplementation(() => undefined);
        load().mockImplementation(({ session_id: id }) => {
          requests.set(id, (requests.get(id) ?? 0) + 1);
          const reply = page(
            rows(id).map((text, n) => input(n + 1, text)),
            null,
            `${id}/${String(rows(id).length)}`
          );
          return new Promise((resolve) => pending.push({ id, resolve, reply }));
        });

        const restored = () =>
          useChatStore.getState().paneLayout.order.length > 0;
        const visible = () => {
          const { panelOpen, paneLayout } = useChatStore.getState();
          return panelOpen ? (shownEntry(paneLayout)?.sessionId ?? null) : null;
        };

        const deliver = async (index: number, fail: boolean) => {
          const request = pending
            .splice(index % Math.max(1, pending.length), 1)
            .at(0);
          if (!request) return;
          if (fail) failed.add(request.id);
          request.resolve(
            fail
              ? { status: "error", error: { message: "offline" } }
              : request.reply
          );
          await settle();
        };
        const live = (id: string) => {
          const text = `${id} ${String(rows(id).length + 1)}`;
          const timestamp = new Date(rows(id).length * 1000).toISOString();
          rows(id).push(text);
          if (restored())
            useChatStore
              .getState()
              .addMessage(id, { kind: "user", text, timestamp });
        };
        const retry = () => {
          const id = visible();
          if (!id || !failed.delete(id)) return;
          retries.set(id, (retries.get(id) ?? 0) + 1);
          useChatStore.getState().refreshProviderThreadSession(id);
        };
        const step = async ([kind, n]: (typeof steps)[number]) => {
          const id = required(IDS[n % IDS.length]);
          const store = useChatStore.getState();
          if (kind === "succeed" || kind === "fail") {
            await deliver(n, kind === "fail");
            return;
          }
          act(() => {
            if (kind === "restore") finishLoading();
            else if (kind === "live") live(id);
            else if (!restored()) return;
            else if (kind === "activate") store.focusPane(`pane-${id}`);
            else if (kind === "next") store.focusPaneByOffset(n % 2 ? 1 : -1);
            else if (kind === "retry") retry();
            else store.setPanelOpen(!store.panelOpen);
          });
          await settle();
        };
        const check = () => {
          const id = visible();
          if (id) seen.add(id);
          for (const name of IDS) {
            // One initial request per chat ever seen, plus one per user retry.
            expect(requests.get(name)).toBe(
              seen.has(name) ? 1 + (retries.get(name) ?? 0) : 0
            );
            if (!restored()) continue;
            const messages = shownTexts(name);
            expect(messages.every((text) => text.startsWith(`${name} `))).toBe(
              true
            );
            expect(new Set(messages).size).toBe(messages.length);
          }
        };
        const checkVisible = () => {
          const id = required(visible());
          const { providerReplay } = session(id);
          if (failed.has(id))
            expect(providerReplay).toMatchObject({
              kind: "failed",
              error: "offline",
            });
          else {
            expect(providerReplay).toMatchObject({
              kind: "loaded",
              error: null,
            });
            expect(shownTexts(id)).toEqual(rows(id));
          }
        };

        const { unmount } = renderHook(() => {
          useChatWorkspacePersistence();
        });
        try {
          act(() => {
            initializeProjectScope(scope);
          });
          await settle();
          for (const drawn of steps) {
            await step(drawn);
            check();
          }

          await step(["restore", 0]);
          act(() => {
            useChatStore.getState().setPanelOpen(true);
          });
          await settle();
          check();
          while (pending.length) await deliver(0, lastReplyFails);
          checkVisible();

          for (const id of IDS) {
            await step(["activate", IDS.indexOf(id)]);
            while (pending.length) await deliver(0, false);
            await step(["retry", 0]);
            while (pending.length) await deliver(0, false);
            check();
            checkVisible();
            expect(shownTexts(id)).toEqual(rows(id));
          }
        } finally {
          for (const { resolve, reply } of pending.splice(0)) resolve(reply);
          await settle();
          unmount();
          cleanup();
          warn.mockRestore();
        }
      },
      { testCases: 60 }
    ),
  60_000
);
