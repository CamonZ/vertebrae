import { describe, expect, it } from "vitest";
import { render, screen } from "@testing-library/react";
import { Thread } from "./Thread";
import { ThreadFindContext, messageMatches, normalizeFindQuery, threadMatches } from "./find";
import type { Thread as ThreadModel, ToolMessage } from "./types";

const tool: ToolMessage = { evt: "tool-1", type: "tool", cmd: "rg", kind: "shell", body: "needle in output", collapsed: true };

const runThread = (): ThreadModel => ({
  id: "exec-1",
  step: { to: "implement", kind: "llm" },
  turns: [{
    id: "t0",
    messages: [
      { evt: "a1", type: "agent", speaker: "Agent", prose: "Decomposing." },
      {
        type: "spawn", evt: "spawn-1",
        thread: {
          id: "sub-1", label: "write_failing_test", kind: "llm", spawnLabel: "subagent",
          turns: [{ id: "st0", messages: [{ evt: "sa1", type: "agent", speaker: "Subagent", prose: "found the haystack" }] }],
        },
      },
    ],
  }],
});

const renderThread = (query: string) =>
  render(
    <ThreadFindContext.Provider value={normalizeFindQuery(query)}>
      <Thread thread={runThread()} depth={0} mode="bare" reveal="deep" readOnly />
    </ThreadFindContext.Provider>
  );

describe("thread find", () => {
  it("matches message fields, nested subagents, and opens collapsed matches", () => {
    expect(messageMatches(tool, "needle")).toBe(true);
    expect(messageMatches(tool, "rg")).toBe(true);
    expect(messageMatches(tool, "absent")).toBe(false);
    expect(threadMatches(runThread(), "haystack")).toBe(true);
    expect(threadMatches(runThread(), "implement")).toBe(true);

    renderThread("");
    expect(screen.queryByText("found the haystack")).toBeNull();

    const { container } = renderThread("HAYSTACK");
    expect(screen.getByText("found the haystack")).toBeInTheDocument();
    const marked = container.querySelectorAll("[data-find-match]");
    expect(marked).toHaveLength(1);
    expect(marked[0]).toHaveTextContent("found the haystack");

    const { container: labelContainer } = renderThread("write_failing");
    expect(labelContainer.querySelector(".sth-sum[data-find-match]")).not.toBeNull();
  });
});
