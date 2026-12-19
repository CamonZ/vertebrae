import { act, fireEvent, render, screen } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { beforeEach, describe, expect, it, vi } from "vitest";
import { reportedToolSummary } from "../../../types/conversation";
import { ToolActivityGroup } from "./ToolActivityGroup";
import { TurnLiveContext } from "./TurnLiveContext";
import { activityLabel, groupToolMessages } from "./grouping";
import { ChatSessionContext } from "../toolChange/ChatSessionContext";
import type { ToolMessage } from "../types";
import { commands } from "../../../bindings";

vi.mock("../../../bindings", () => ({
  commands: { analyzeToolActivities: vi.fn(), classifyToolOperations: vi.fn() },
}));

const analyze = vi.mocked(commands.analyzeToolActivities);
const classify = vi.mocked(commands.classifyToolOperations);

beforeEach(() => {
  analyze.mockReset();
  classify.mockReset();
  analyze.mockImplementation((calls) =>
    Promise.resolve({
      status: "ok",
      data: calls.map(({ name }) => ({ operations: [{ source: name, activities: [], relationships: [] }] })),
    })
  );
});

const mkCall = (evt: string, status: ToolMessage["status"] = "pending"): ToolMessage => ({
  type: "tool", evt, toolId: evt, name: "exec", status,
  activityInput: { name: "exec", input: { code: "cargo test" } },
  rawInput: '  {"code":"cargo test"} ',
  ...(status !== "pending" ? { recordedResult: "exact\nrecorded result" } : {}),
});

describe("ToolActivityGroup", () => {
  it("groups contiguous tools and formats activity labels with overflow", () => {
    const a = mkCall("a");
    const b = mkCall("b");
    expect(groupToolMessages([a, b, { type: "agent", evt: "p", prose: "ok" }, mkCall("c")])).toEqual([
      [a, b],
      { type: "agent", evt: "p", prose: "ok" },
      [mkCall("c")],
    ]);
    const row = {
      operations: ["edits", "checks", "Git", "docs", "search", "edits"].map((activity) => ({
        activities: [activity], source: "x", relationships: [],
      })),
    };
    expect(activityLabel([row, row])).toBe("edits, checks, Git, docs +1 more");
  });

  it("shows reported summaries, hides shell wrapper tool names, and lazily mounts raw payloads", async () => {
    const user = userEvent.setup();
    const Raw = vi.fn(() => <div>expensive content</div>);
    const input = { command: "  cd /tmp && pwd\n", description: "Print working directory" };
    const summary = reportedToolSummary("Bash", input);
    const { rerender } = render(
      <ToolActivityGroup
        calls={[{
          ...mkCall("shell", "done"),
          activityInput: { name: "Bash", input },
          ...(summary ? { reportedSummary: summary } : {}),
          rawInput: ` ${JSON.stringify(input)}\n`,
          body: <Raw />,
        }]}
      />
    );
    const group = screen.getByRole("button", { name: "1 call for Print working directory" });
    expect(Raw).not.toHaveBeenCalled();
    group.focus();
    await user.keyboard("{Enter}");
    expect(group).toHaveAttribute("aria-expanded", "true");
    const row = screen.getByRole("button", { name: "Print working directory — Raw arguments and recorded result" });
    fireEvent.click(row);
    expect(screen.getByLabelText("Raw arguments").textContent).toBe(` ${JSON.stringify(input)}\n`);
    expect(screen.getByLabelText("Raw recorded result").textContent).toBe("exact\nrecorded result");

    rerender(
      <TurnLiveContext.Provider value={true}>
        <ToolActivityGroup calls={[mkCall("a", "err"), mkCall("b", "pending")]} />
      </TurnLiveContext.Provider>
    );
    expect(screen.getByText("1 awaiting results")).toBeInTheDocument();
    expect(screen.getByText("1 recorded errors")).toBeInTheDocument();
    await act(async () => Promise.resolve());
  });

  it("retains raw disclosure across group toggles and resets across sessions", () => {
    const view = (session: string) => (
      <ChatSessionContext.Provider value={session}>
        <ToolActivityGroup calls={[mkCall("same", "done")]} />
      </ChatSessionContext.Provider>
    );
    const { rerender } = render(view("a"));
    const group = screen.getByRole("button", { name: /1 call for/ });
    fireEvent.click(group);
    fireEvent.click(screen.getByRole("button", { name: /Raw arguments/ }));
    fireEvent.click(group);
    fireEvent.click(group);
    expect(screen.getByRole("button", { name: /Raw arguments/ })).toHaveAttribute("aria-expanded", "true");
    rerender(view("b"));
    expect(screen.getByRole("button", { name: /1 call for/ })).toHaveAttribute("aria-expanded", "false");
  });
});
