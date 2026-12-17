import { afterEach, expect, it, vi } from "vitest";
import { commands } from "../../bindings";
import { queryClient } from "../../query/queryClient";
import { readSessions, replaceSessions } from "../../query/localChatCatalog";
import { useChatStore } from "../../stores/chatStore";
import { createLocalSession } from "../../stores/openChat";
import { toIndexEntry } from "../../utils/localChatIndex";
import { moveChatCommand } from "./moveChat";

afterEach(() => {
  vi.restoreAllMocks();
  queryClient.clear();
  useChatStore.setState({ sessions: {} });
});

it("retries the same move and updates the whole conversation without losing replay IDs", async () => {
  const root = {
    ...createLocalSession("Root", "/a"),
    providerResumeId: "native",
  };
  const child = { ...createLocalSession("Child", "/a"), parentChatId: root.id };
  const sessions = { [root.id]: root, [child.id]: child };
  useChatStore.setState({ sessions });
  replaceSessions(sessions, true);

  vi.spyOn(commands, "getProjects").mockResolvedValue({
    status: "ok",
    data: ["a", "b"].map((slug) => ({
      slug,
      project_id: slug,
      path: "/" + slug,
    })),
  });
  vi.spyOn(commands, "saveLocalChatSessionIndex").mockResolvedValue({
    status: "ok",
    data: null,
  });
  const move = vi
    .spyOn(commands, "moveLocalChat")
    .mockRejectedValueOnce(new Error("lost reply"))
    .mockResolvedValue({
      status: "ok",
      data: [root, child].map((session) =>
        toIndexEntry({ ...session, projectPath: "/b" })
      ),
    });

  const command = moveChatCommand(root, vi.fn());
  const targets = await command?.argument?.load();
  expect(targets?.map((item) => item.label)).toEqual(["b"]);
  const moveToB = targets?.[0];
  if (!moveToB) throw new Error("Missing destination");
  await expect(moveToB.run()).rejects.toThrow("lost reply");
  expect(readSessions()).toMatchObject({ [root.id]: { projectPath: "/a" } });
  await moveToB.run();

  expect(move.mock.calls[0]).toEqual([root.id, "/a", "b", expect.any(String)]);
  expect(move.mock.calls[1]).toEqual(move.mock.calls[0]);
  for (const state of [readSessions(), useChatStore.getState().sessions]) {
    expect(state[root.id]).toMatchObject({
      projectPath: "/b",
      providerResumeId: "native",
    });
    expect(state[child.id]).toMatchObject({
      projectPath: "/b",
      parentChatId: root.id,
    });
  }
});
