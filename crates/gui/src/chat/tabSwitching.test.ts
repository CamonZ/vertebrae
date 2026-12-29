import { expect, it } from "vitest";
import {
  actions,
  current,
  input,
  load,
  loaded,
  open,
  page,
  seed,
  session,
  text,
  user,
} from "./chatFixture";

/** Leave the chat for another one and come back, as the tab strip does. */
async function leaveAndReturn(id: string, whileHidden?: () => void) {
  const other = actions.startFreshSessionInNewTab("Other", "/repo/root");
  whileHidden?.();
  expect(current().activeSessionId).toBe(other);
  await actions.selectPersistedSession(id);
  expect(current().activeSessionId).toBe(id);
}

it("returning to a chat that live events kept current requests no replay", async () => {
  const request = load();
  const id = open();
  actions.setBackendSessionId(id, "backend");
  actions.addMessage(id, user("question"));
  actions.setProviderResumeId(id, "conv");

  await leaveAndReturn(id, () => {
    actions.addMessage(id, user("arrived while hidden", 2));
  });

  expect(request).not.toHaveBeenCalled();
  expect(session(id).messages).toMatchObject([
    { text: "question" },
    { text: "arrived while hidden" },
  ]);
});

it("a chat whose agent detached, or that is known only from the catalog, still loads its transcript", async () => {
  const request = load().mockResolvedValue(
    page([input(1, "question"), text(2, "reply")])
  );
  const id = seed();
  actions.addMessage(id, user("question"));
  await leaveAndReturn(id);
  await loaded(id);
  expect(request).toHaveBeenCalledTimes(1);

  const child = actions.ensureProviderThreadSession({
    harness: "claude",
    providerResumeId: "older",
    projectPath: "/repo/root",
  });
  actions.setBackendSessionId(child, "backend");
  actions.addMessage(child, user("live row of an older thread"));
  await actions.selectPersistedSession(child);
  expect(request).toHaveBeenCalledTimes(2);
});
