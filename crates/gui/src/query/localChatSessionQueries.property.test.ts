import * as hegel from "@hegeldev/hegel";
import * as gs from "@hegeldev/hegel/generators";
import { afterEach, expect, it } from "vitest";
import type { ChatSession } from "../stores/chatStore";
import { applyRemoteLocalChatSession, toIndexEntry } from "../query/localChatPersistence";
import { queryClient } from "./queryClient";
import { readSessions, resetCatalog } from "./localChatSessionQueries";

afterEach(() => {
  queryClient.clear();
});

const paths = [null, "/a", "/b"];
const change = gs.tuples(gs.sampledFrom(["first", "second", "third"]), gs.sampledFrom(paths), gs.booleans());

it("partitions catalog changes, moves and tombstones by normalized project", () => {
  hegel.test((tc) => {
    resetCatalog();
    const model = new Map<string, string | null>();

    for (const [id, path, remove] of tc.draw(gs.arrays(change, { maxSize: 24 }))) {
      const session: ChatSession = {
        id,
        projectPath: path && path + "/",
        harness: "claude",
        label: id,
        status: "open",
        backendSessionId: null,
        providerResumeId: id,
        messages: [],
      };
      applyRemoteLocalChatSession(id, remove ? null : toIndexEntry(session));
      if (remove) model.delete(id);
      else model.set(id, path);

      for (const project of paths) {
        const expected = [...model].filter(([, owner]) => owner === project).map(([key]) => key);
        expect(Object.keys(readSessions(project && " " + project + "//")).sort()).toEqual(expected.sort());
      }
      expect(Object.keys(readSessions()).sort()).toEqual([...model.keys()].sort());
    }
  });
});
