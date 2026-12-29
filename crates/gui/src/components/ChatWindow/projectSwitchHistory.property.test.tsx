import * as hegel from "@hegeldev/hegel";
import * as gs from "@hegeldev/hegel/generators";
import { act, render } from "@testing-library/react";
import { beforeEach, expect, test, vi } from "vitest";
import { recoverAccountConnection } from "../../hooks/useAccountReconnect";
import { queryClient } from "../../query/queryClient";
import { useProjectScopeStore } from "../../stores/projectSelection";
import {
  HistoryDaemon,
  indexEntry,
  type DaemonProject,
} from "../../test/historyDaemon";
import { HistorySidebar, shownChats } from "../../test/historySidebar";
import {
  announceConnection,
  daemon,
  install,
  resetStage,
  settle,
  switchAccount,
} from "../../test/historyStage";
import { activateProject } from "../ProjectSwitcher/projectActivation";

vi.mock("../../bindings", async (original) => {
  const actual = await original<typeof import("../../bindings")>();
  const { overrideCommands } = await import("../../test/historyDaemon");
  return { ...actual, commands: overrideCommands(actual.commands) };
});
vi.mock("../../hooks/useHistoryRuns", () => ({
  useHistoryRuns: () => ({
    rows: [],
    tasksById: new Map(),
    hiddenCompletedCount: 0,
    isLoading: false,
    isError: false,
  }),
}));
vi.mock("../../hooks/useNotificationChangeListener", () => ({
  loadNotificationHistory: vi.fn(),
}));

beforeEach(resetStage);

const ACCOUNTS = ["one", "two"];

/** Two accounts with the same folders, driven through a drawn schedule. */
class Schedule {
  private created = 0;
  private readonly tc: hegel.TestCase;

  constructor(tc: hegel.TestCase) {
    this.tc = tc;
    install(new HistoryDaemon());
    daemon.account = "one";
    daemon.selected = this.pick(daemon.projects);
    daemon.held = () => true;
    for (const account of ACCOUNTS)
      daemon.local.set(
        account,
        daemon.projects.flatMap((owner) =>
          tc.draw(gs.booleans()) ? [this.addChat(account, owner)] : []
        )
      );
  }

  readonly actions = {
    switch: () => {
      act(() => {
        void activateProject(this.pick(daemon.projects));
      });
    },
    account: () => {
      switchAccount(
        daemon.account === "one" ? "two" : "one",
        this.pick(daemon.projects)
      );
    },
    chat: () => {
      this.addChat(daemon.account, this.pick(daemon.projects));
    },
    complete: () => {
      const rows = daemon.remote.get(daemon.account) ?? [];
      if (rows.length) daemon.completed.add(this.pick(rows).id);
    },
    network: () => {
      if (daemon.online) daemon.online = false;
      else this.reconnect();
    },
    answer: () => {
      if (!daemon.pending.length) return;
      const index = this.tc.draw(
        gs.integers({ minValue: 0, maxValue: daemon.pending.length - 1 })
      );
      const call = daemon.pending.splice(index, 1).at(0);
      act(() => {
        call?.answer();
      });
    },
  };

  reconnect() {
    daemon.online = true;
    act(() => {
      recoverAccountConnection();
      announceConnection();
    });
  }

  async answerAll() {
    daemon.held = () => false;
    while (daemon.pending.length) {
      act(() => {
        for (const call of daemon.pending.splice(0)) call.answer();
      });
      await settle();
      expectOwnChats();
    }
    await settle();
  }

  private pick<T>(values: readonly T[]) {
    return this.tc.draw(gs.sampledFrom([...values]));
  }

  private addChat(account: string, owner: DaemonProject) {
    this.created += 1;
    const row = indexEntry(
      `${account}:${owner.project_id}:${String(this.created)}`,
      owner.path,
      this.created
    );
    daemon.remote.set(account, [...(daemon.remote.get(account) ?? []), row]);
    return row;
  }
}

const selectedPrefix = () => {
  const scope = useProjectScopeStore.getState().scope;
  return `${String(scope?.connection_id)}:${String(scope?.project_id)}:`;
};

function expectOwnChats() {
  const shown = shownChats();
  expect(shown.filter((id) => !id.startsWith(selectedPrefix()))).toEqual([]);
  expect(new Set(shown).size).toBe(shown.length);
}

const eligibleChats = () =>
  (daemon.remote.get(daemon.account) ?? [])
    .map((row) => row.id)
    .filter(
      (id) => id.startsWith(selectedPrefix()) && !daemon.completed.has(id)
    )
    .reverse();

const ACTIONS = [
  "switch",
  "switch",
  "answer",
  "answer",
  "answer",
  "chat",
  "complete",
  "network",
  "account",
] as const;

test("only the selected project's chats are ever shown, and a refresh lists each eligible one once", async () => {
  await hegel.testAsync(
    async (tc) => {
      queryClient.clear();
      const schedule = new Schedule(tc);
      act(() => {
        useProjectScopeStore.setState({
          ...useProjectScopeStore.getInitialState(),
          scope: daemon.scope(),
        });
      });
      const view = render(<HistorySidebar />);
      try {
        for (const action of tc.draw(
          gs.arrays(gs.sampledFrom([...ACTIONS]), { minSize: 4, maxSize: 24 })
        )) {
          schedule.actions[action]();
          expectOwnChats();
          await settle();
          expectOwnChats();
        }

        schedule.reconnect();
        await schedule.answerAll();
        expect(shownChats()).toEqual(eligibleChats());
      } finally {
        view.unmount();
      }
    },
    { testCases: 60 }
  );
}, 60_000);
