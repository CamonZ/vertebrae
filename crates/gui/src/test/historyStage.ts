import { listen } from "@tauri-apps/api/event";
import { act } from "@testing-library/react";
import { vi } from "vitest";
import { selectProjectScope } from "../stores";
import { useProjectScopeStore } from "../stores/projectSelection";
import {
  HistoryDaemon,
  serveCommands,
  type DaemonProject,
} from "./historyDaemon";

const project = (name: string): DaemonProject => ({
  slug: name,
  project_id: name,
  path: `/work/${name}`,
});
export const [A, B, C] = [project("a"), project("b"), project("c")];

export let daemon: HistoryDaemon;
let socketListeners: Set<(event: { payload: string }) => void>;

export function install(next: HistoryDaemon) {
  daemon = next;
  daemon.projects = [A, B, C];
  serveCommands(daemon.commands);
}

/** Query results reach components on a timer, so promises alone do not settle them. */
export const settle = () =>
  act(async () => {
    for (let turn = 0; turn < 4; turn++)
      await new Promise((resolve) => {
        setTimeout(resolve, 0);
      });
  });

/** Call before each test: an online machine with no project selected. */
export function resetStage() {
  install(new HistoryDaemon());
  socketListeners = new Set();
  vi.spyOn(console, "warn").mockImplementation(() => undefined);
  vi.mocked(listen).mockImplementation((name, callback) => {
    if (name !== "websocket-state-changed")
      return Promise.resolve(() => undefined);
    const listener = callback as unknown as (event: {
      payload: string;
    }) => void;
    socketListeners.add(listener);
    return Promise.resolve(() => {
      socketListeners.delete(listener);
    });
  });
  useProjectScopeStore.setState({ scope: null });
}

export function announceConnection() {
  for (const listener of [...socketListeners])
    listener({ payload: "connected" });
}

export function switchAccount(account: string, next: DaemonProject) {
  daemon.account = account;
  daemon.selected = next;
  act(() => {
    selectProjectScope({ scope: daemon.scope(), same_connection: false });
  });
}
