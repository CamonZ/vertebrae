import { act, fireEvent, render, screen } from "@testing-library/react";
import { beforeEach, describe, expect, it, vi } from "vitest";
import { useProjectScopeStore } from "../../stores/projectSelection";
import { indexEntry, type DaemonProject } from "../../test/historyDaemon";
import { HistorySidebar, shownChats } from "../../test/historySidebar";
import {
  A,
  announceConnection,
  B,
  daemon,
  resetStage,
  settle,
  switchAccount,
} from "../../test/historyStage";
import { required } from "../../test/required";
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

beforeEach(resetStage);

async function select(next: DaemonProject) {
  act(() => {
    void activateProject(next);
  });
  await settle();
}

async function release(command: string) {
  act(() => {
    daemon.release(command);
  });
  await settle();
}

describe("switching projects with cached history", () => {
  const rows = [
    indexEntry("a1", A.path),
    indexEntry("b1", B.path, 1),
    indexEntry("b2", B.path, 2),
  ];

  it.each([
    ["the saved-project lookup", "getProjects"],
    ["the current-path lookup", "getCurrentProjectPath"],
    ["the remote history read", "loadLocalChatProjectHistory"],
  ])("offers the destination's rows while %s is pending", async (_, slow) => {
    daemon.local.set("account", rows);
    daemon.remote.set("account", [...rows, indexEntry("b3", B.path, 3)]);
    const onSelect = vi.fn();
    render(<HistorySidebar onSelect={onSelect} />);
    await select(A);
    expect(shownChats()).toEqual(["a1"]);

    daemon.held = (command) =>
      command === slow || command === "loadLocalChatProjectHistory";
    await select(B);
    expect(daemon.pending.map(({ command }) => command)).toContain(slow);
    expect(shownChats()).toEqual(["b2", "b1"]);
    fireEvent.click(
      required(document.querySelector('[data-history-session="b1"]'))
    );
    expect(onSelect).toHaveBeenCalledWith("b1");

    daemon.held = () => false;
    await release(slow);
    await release("loadLocalChatProjectHistory");
    expect(shownChats()).toEqual(["b3", "b2", "b1"]);
  });

  it("offers the rows of a project no list has named yet", async () => {
    daemon.local.set("account", rows);
    daemon.held = (command) =>
      command === "getProjects" || command === "loadLocalChatProjectHistory";
    render(<HistorySidebar />);
    await select(B);
    expect(shownChats()).toEqual(["b2", "b1"]);
  });

  it("keeps each project's own folder when switches overlap", async () => {
    daemon.local.set("account", rows);
    daemon.held = (command) =>
      command === "setCurrentProject" || command === "getProjects";
    render(<HistorySidebar />);
    await select(A);
    await select(B);
    await release("setCurrentProject");
    expect(shownChats()).toEqual(["b2", "b1"]);
  });

  it("does not borrow the folder of a project the backend has moved on to", async () => {
    daemon.local.set("account", rows);
    daemon.online = false;
    daemon.selected = A;
    useProjectScopeStore.setState({ scope: daemon.scope() });
    daemon.selected = B;
    render(<HistorySidebar />);
    await settle();
    expect(shownChats()).toEqual([]);
  });

  it("applies a read that outlived a switch away and back", async () => {
    daemon.remote.set("account", rows);
    daemon.held = (command) => command === "loadLocalChatProjectHistory";
    render(<HistorySidebar />);
    await select(B);
    await select(A);
    await select(B);
    await release("loadLocalChatProjectHistory");
    expect(shownChats()).toEqual(["b2", "b1"]);
  });
});

describe("switching to a project with no cached history", () => {
  const loading = () => screen.queryByText("Loading chat history…");
  const empty = () => screen.queryByTestId("local-chat-history-empty");

  it("says it is loading until a successful read confirms there are no chats", async () => {
    daemon.held = (command) => command === "loadLocalChatProjectHistory";
    render(<HistorySidebar />);
    await select(B);
    expect(loading()).toBeInTheDocument();
    expect(empty()).not.toBeInTheDocument();

    await release("loadLocalChatProjectHistory");
    expect(loading()).not.toBeInTheDocument();
    expect(empty()).toHaveTextContent("No local chats yet.");
  });

  it("offers a retry after a failed read instead of calling the project empty", async () => {
    daemon.remote.set("account", [indexEntry("b1", B.path)]);
    daemon.online = false;
    render(<HistorySidebar />);
    await select(B);
    expect(empty()).not.toBeInTheDocument();
    expect(loading()).not.toBeInTheDocument();

    daemon.online = true;
    fireEvent.click(screen.getByRole("button", { name: "Retry chat history" }));
    await settle();
    expect(shownChats()).toEqual(["b1"]);
    expect(
      screen.queryByRole("button", { name: "Retry chat history" })
    ).not.toBeInTheDocument();
  });

  it("names the project again once the connection is back", async () => {
    daemon.local.set("account", [indexEntry("b1", B.path)]);
    daemon.selected = B;
    daemon.online = false;
    useProjectScopeStore.setState({ scope: daemon.scope() });
    daemon.commands.getCurrentProjectPath = () =>
      Promise.resolve({ status: "ok", data: null });
    render(<HistorySidebar />);
    await settle();
    expect(shownChats()).toEqual([]);

    daemon.online = true;
    act(() => {
      announceConnection();
    });
    await settle();
    expect(shownChats()).toEqual(["b1"]);
    expect(screen.queryByRole("alert")).not.toBeInTheDocument();
  });

  it("offers a retry when the chats stored on this machine cannot be read", async () => {
    daemon.local.set("account", [indexEntry("b1", B.path)]);
    daemon.indexReadable = false;
    render(<HistorySidebar />);
    await select(B);
    expect(empty()).not.toBeInTheDocument();

    daemon.indexReadable = true;
    fireEvent.click(screen.getByRole("button", { name: "Retry chat history" }));
    await settle();
    expect(shownChats()).toEqual(["b1"]);
  });

  it("offers a retry when no source can name the project", async () => {
    daemon.local.set("account", [indexEntry("b1", B.path)]);
    daemon.selected = B;
    daemon.online = false;
    useProjectScopeStore.setState({ scope: daemon.scope() });
    daemon.commands.getCurrentProjectPath = () =>
      Promise.resolve({ status: "ok", data: null });
    render(<HistorySidebar />);
    await settle();
    expect(empty()).not.toBeInTheDocument();

    daemon.online = true;
    fireEvent.click(
      screen.getByRole("button", { name: "Retry saved projects" })
    );
    await settle();
    expect(shownChats()).toEqual(["b1"]);
  });
});

it("retires one account's rows when another account opens the same folder", async () => {
  daemon.local.set("account", [indexEntry("mine", A.path)]);
  daemon.local.set("other", [indexEntry("theirs", A.path)]);
  render(<HistorySidebar />);
  await select(A);
  expect(shownChats()).toEqual(["mine"]);

  switchAccount("other", A);
  expect(shownChats()).toEqual([]);
  await settle();
  expect(shownChats()).toEqual(["theirs"]);
});
