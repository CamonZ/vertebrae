import { expect, test } from "vitest";
import { testProjectScope } from "../test/projectScope";
import { paneConversation } from "./conversation";

const other = { ...testProjectScope, project_id: "project-b" };
const run = { id: "pane", kind: "run", taskId: "task", runId: "run" } as const;

test("a pane shows an interactive chat, an automated run, or nothing yet", () => {
  expect(
    paneConversation({ id: "pane", sessionId: "session" }, testProjectScope)
  ).toEqual({
    kind: "interactive",
    sessionId: "session",
  });
  expect(paneConversation({ ...run, scope: other }, testProjectScope)).toEqual({
    kind: "automated",
    scope: other,
    taskId: "task",
    runId: "run",
  });
  expect(paneConversation(run, testProjectScope)).toMatchObject({
    scope: testProjectScope,
  });
  expect(paneConversation(run, null)).toBeNull();
  expect(
    paneConversation({ id: "pane", kind: "opening" }, testProjectScope)
  ).toBeNull();
});
