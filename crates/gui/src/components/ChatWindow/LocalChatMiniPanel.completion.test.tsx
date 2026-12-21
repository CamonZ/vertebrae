import { StatefulMiniPanel } from "../../test/miniPanel";
import { fireEvent, render, screen } from "@testing-library/react";
import { expect, it, vi } from "vitest";
import { commands } from "../../bindings";
import type { LocalChatSessionGroup } from "../../utils/localChatSessionGroups";

vi.mock("../../bindings", () => ({ commands: { getTask: vi.fn(), listWorkflows: vi.fn() } }));

const project: LocalChatSessionGroup = {
  id: "foreign", label: "Foreign", projectId: "foreign", projectPath: "/foreign", isCurrentProject: false, isFallback: false,
  sessions: ["associated", "general"].map((id) => ({
    id, label: id, title: id, harness: "claude", createdAt: "2026-01-01", updatedAt: "2026-01-01",
    projectPath: "/foreign", providerResumeId: null, messageCount: 1, lifecycle: "idle",
    association: id === "associated" ? { ticketId: "ticket", ticketTitle: "Work" } : null,
  })),
};

it("renders associated and unlinked catalog summaries without reading tasks or workflows", () => {
  render(<StatefulMiniPanel width={320} activeSessionId="associated" searchQuery="" onSearchQueryChange={vi.fn()} projects={[project]} deleteError={null} projectWarning={null} spawnOutlineBySessionId={new Map()} activityBySessionId={new Map([["associated", "thinking" as const]])} onSelect={vi.fn()} onDelete={vi.fn()} />);
  fireEvent.click(screen.getByRole("button", { name: "Work" }));
  expect(screen.getByRole("button", { name: /Open local chat associated/ })).toBeInTheDocument();
  expect(screen.getByRole("button", { name: /Open local chat general/ })).toBeInTheDocument();
  expect(commands.getTask).not.toHaveBeenCalled();
  expect(commands.listWorkflows).not.toHaveBeenCalled();
});
