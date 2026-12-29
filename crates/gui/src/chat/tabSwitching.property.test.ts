import { expect, it, vi } from "vitest";
import * as hegel from "@hegeldev/hegel";
import * as gs from "@hegeldev/hegel/generators";
import { required } from "../test/required";
import { useChatStore } from "../stores/chatStore";
import { at, failure, load, page, session } from "./chatFixture";
import {
  callRow,
  finished,
  identity,
  recorded,
  replyRow,
  resultRow,
  shown,
  userRow,
  type Provider,
  type Row,
} from "./tabSwitchingFixture";
import { shownEntry } from "./chatWorkspace";
import { replayClient } from "../background/client";
import { prepareProviderReplay } from "./replay";

const IDS = ["a", "b", "c"];
const PAGE_ROWS = 6;
const KINDS = [
  "switch",
  "live",
  "missed",
  "tool",
  "stream",
  "finish",
  "revise",
  "refresh",
  "deliver",
  "deliver-newest",
  "project",
  "fail",
] as const;

type Reply = ReturnType<typeof page> | ReturnType<typeof failure>;
interface Pending {
  id: string;
  resolve: (reply: Reply) => void;
  reply: Reply;
}

async function settle() {
  for (let turn = 0; turn < 60; turn++) await Promise.resolve();
}

it(
  "switching keeps cached rows, never replays a current chat, and converges on the provider's history",
  () =>
    hegel.testAsync(
      async (tc) => {
        const steps = tc.draw(
          gs.arrays(
            gs.tuples(
              gs.sampledFrom(KINDS),
              gs.integers({ minValue: 0, maxValue: 5 }),
              gs.booleans()
            ),
            { minSize: 1, maxSize: 60 }
          )
        );
        vi.restoreAllMocks();
        const warn = vi
          .spyOn(console, "warn")
          .mockImplementation(() => undefined);
        let sequence = 0;
        const providers = new Map<string, Provider>();
        const provider = (id: string) => required(providers.get(id));
        const pending: Pending[] = [];

        const request = load().mockImplementation(
          ({ session_id: id, cursor }) => {
            const { rows, revision } = provider(id);
            const [version, boundary] = cursor
              ? (cursor.split("/").map(Number) as [number, number])
              : [revision, rows.length];
            const start = Math.max(0, boundary - PAGE_ROWS);
            const reply =
              version === revision
                ? page(
                    rows.slice(start, boundary).map((row) => row.event),
                    start ? `${String(revision)}/${String(start)}` : null,
                    `revision ${String(revision)}`
                  )
                : failure(
                    "transcript replay cursor no longer matches the transcript revision"
                  );
            return new Promise<Reply>((resolve) =>
              pending.push({ id, resolve, reply })
            );
          }
        );

        // The worker projects a snapshot of the chat; its answer can arrive
        // after newer live rows.
        vi.stubGlobal("Worker", vi.fn());
        const projections: (() => void)[] = [];
        vi.spyOn(replayClient, "run").mockImplementation((task) => {
          if (task.kind !== "replay")
            throw new Error(`Unexpected task ${task.kind}`);
          const prepared = prepareProviderReplay(task.input);
          return new Promise<never>((resolve) =>
            projections.push(() => {
              resolve(prepared as never);
            })
          );
        });
        const drain = async () => {
          while (pending.length || projections.length) {
            projections.shift()?.();
            await deliver(0, false);
            await settle();
          }
        };

        const record = (id: string, row: Row, live: boolean) => {
          const owner = provider(id);
          owner.rows.push(row);
          owner.revision++;
          if (live) useChatStore.getState().addMessage(id, row.message);
        };

        useChatStore.setState({ ...useChatStore.getInitialState() });
        for (const id of IDS) {
          const rows = [1, 2].map((n) =>
            userRow(++sequence, `${id}-${String(n)}`)
          );
          providers.set(id, {
            rows,
            revision: 1,
            openTools: [],
            streaming: null,
          });
          const messages = rows.map((row) => row.message);
          useChatStore.setState((state) => ({
            sessions: {
              ...state.sessions,
              [id]: {
                id,
                label: id,
                status: "open",
                harness: "claude",
                backendSessionId: null,
                providerResumeId: "conv",
                selectedSpeedTier: "default",
                messages,
                providerReplay: {
                  kind: "loaded",
                  generation: 1,
                  cacheKey: "revision 1",
                  error: null,
                  paging: { kind: "complete" },
                  lines: rows.map((row) => row.event),
                  installedMessages: messages,
                },
              },
            },
          }));
        }
        useChatStore.setState({
          panelOpen: true,
          activeSessionId: "a",
          paneLayout: {
            order: IDS.map((id) => ({ id: `pane-${id}`, sessionId: id })),
            activeId: "pane-a",
          },
        });
        const visible = () =>
          required(shownEntry(useChatStore.getState().paneLayout)?.sessionId);

        const deliver = async (index: number, fail: boolean) => {
          const reply = pending.splice(index, 1).at(0);
          if (!reply) return;
          reply.resolve(fail ? failure("offline") : reply.reply);
          await settle();
        };

        const switchTo = async (id: string) => {
          const before = request.mock.calls.length;
          const store = useChatStore.getState();
          store.focusPane(`pane-${id}`);
          store.loadVisibleTranscript();
          await store.selectPersistedSession(id);
          await settle();
          expect(visible()).toBe(id);
          expect(request).toHaveBeenCalledTimes(before);
        };
        const say = (id: string, live: boolean) => {
          record(id, userRow(++sequence, `${id}-${String(sequence)}`), live);
        };
        const stream = (id: string) => {
          const owner = provider(id);
          owner.streaming ??= `reply-${String(++sequence)}`;
          useChatStore.getState().addMessage(id, {
            kind: "assistant",
            itemId: owner.streaming,
            text: "part ",
            lifecycle: "streaming",
            isPartial: true,
            timestamp: at(1),
          });
        };
        const finish = (id: string, live: boolean) => {
          const owner = provider(id);
          if (owner.streaming)
            record(id, replyRow(++sequence, owner.streaming), live);
          owner.streaming = null;
        };
        const runTool = (id: string, live: boolean) => {
          const { openTools } = provider(id);
          const open = openTools.shift();
          if (open) {
            record(id, resultRow(++sequence, open), live);
            return;
          }
          const toolId = `tool-${String(++sequence)}`;
          openTools.push(toolId);
          record(id, callRow(sequence, toolId), live);
        };

        type Act = (id: string, n: number, live: boolean) => unknown;
        const acts: Record<(typeof KINDS)[number], Act> = {
          switch: switchTo,
          live: (id) => {
            say(id, true);
          },
          missed: (id) => {
            say(id, false);
          },
          tool: (id, _n, live) => {
            runTool(id, live);
          },
          stream,
          finish: (id, _n, live) => {
            finish(id, live);
          },
          revise: (id) => {
            provider(id).revision++;
          },
          refresh: (id) => {
            useChatStore.getState().refreshProviderThreadSession(id);
          },
          deliver: (_id, n) => deliver(n % Math.max(1, pending.length), false),
          "deliver-newest": () => deliver(pending.length - 1, false),
          project: (_id, n) =>
            projections
              .splice(n % Math.max(1, projections.length), 1)
              .at(0)?.(),
          fail: (_id, n) => deliver(n % Math.max(1, pending.length), true),
        };
        const step = async ([kind, n, live]: (typeof steps)[number]) => {
          // Half the steps act on the visible chat, so races on it are common.
          const id =
            kind === "switch" || n < IDS.length
              ? required(IDS[n % IDS.length])
              : visible();
          await acts[kind](id, n, live);
          await settle();
        };
        const checkRows = (id: string, before: string[]) => {
          const rows = shown(id);
          const names = rows.map(identity);
          expect(new Set(names).size, `duplicates in ${rows.join(", ")}`).toBe(
            rows.length
          );
          // Nothing the user could already see goes away or goes back.
          for (const row of before) {
            expect(names).toContain(identity(row));
            if (finished(row)) expect(rows).toContain(row);
          }
        };

        try {
          for (const drawn of steps) {
            const before = new Map(IDS.map((id) => [id, shown(id)]));
            await step(drawn);
            for (const id of IDS) checkRows(id, required(before.get(id)));
          }

          for (const id of IDS) {
            await step(["finish", IDS.indexOf(id), true]);
            await step(["switch", IDS.indexOf(id), true]);
          }
          await drain();
          for (const id of IDS) {
            useChatStore.getState().refreshProviderThreadSession(id);
            await settle();
            await drain();
            expect(session(id).providerReplay).toMatchObject({
              kind: "loaded",
              error: null,
            });
            expect(shown(id).join("\n")).toBe(
              recorded(provider(id)).join("\n")
            );
          }
        } finally {
          for (const { resolve, reply } of pending.splice(0)) resolve(reply);
          for (const project of projections.splice(0)) project();
          await settle();
          vi.unstubAllGlobals();
          warn.mockRestore();
        }
      },
      { testCases: 1000 }
    ),
  60_000
);
