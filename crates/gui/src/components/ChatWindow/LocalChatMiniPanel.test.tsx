import { required } from "../../test/required";
import { StatefulMiniPanel } from "../../test/miniPanel";
import { useState } from "react";
import { fireEvent, render, screen, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { describe, expect, it, vi } from "vitest";
import type { Task } from "../../bindings";
import type { LocalChatSessionSummary } from "../../utils/localChatPersistence";
import type { LocalChatSessionGroup } from "../../utils/localChatSessionGroups";
import { DEFAULT_HISTORY_WIDTH } from "../../hooks/useChatHistoryPanelLayout";
import type { SpawnOutlineItem } from "./sessionListUtils";

vi.mock("../../hooks/useHistoryRuns", () => ({
  useHistoryRuns: () => ({ rows: [], tasksById: new Map<string, Task>(), hiddenCompletedCount: 0 }),
}));

function makeSession(id: string, overrides: Partial<LocalChatSessionSummary> = {}): LocalChatSessionSummary {
  return {
    id, label: id, title: null, harness: "claude",
    createdAt: "2026-01-01T00:00:00Z", updatedAt: "2026-01-01T00:00:00Z",
    projectPath: "/test/project", providerResumeId: null, messageCount: 1, lifecycle: "idle",
    ...overrides,
  };
}

function makeGroup(id: string, label: string, sessions: LocalChatSessionSummary[]): LocalChatSessionGroup {
  return {
    id, label, projectId: `project-${id}`, projectPath: `/test/${id}`,
    isCurrentProject: id === "current", isFallback: false, sessions,
  };
}

interface ControlledPanelProps {
  initialQuery?: string;
  project?: LocalChatSessionGroup;
  activeSessionId?: string;
  spawnOutlineBySessionId?: Map<string, SpawnOutlineItem[]>;
  onSelect?: (sessionId: string) => void;
  onSelectAgent?: (parentSessionId: string, agent: SpawnOutlineItem) => void;
  onDelete?: (sessionId: string) => void;
}

function ControlledPanel({
  initialQuery = "",
  project,
  activeSessionId,
  spawnOutlineBySessionId = new Map(),
  onSelect = vi.fn(),
  onSelectAgent = vi.fn(),
  onDelete = vi.fn(),
}: ControlledPanelProps) {
  const [query, setQuery] = useState(initialQuery);
  return (
    <StatefulMiniPanel
      width={DEFAULT_HISTORY_WIDTH}
      activeSessionId={activeSessionId ?? project?.sessions[0]?.id ?? "active"}
      activeProviderThreadId={null}
      searchQuery={query}
      onSearchQueryChange={setQuery}
      projects={[project].flatMap((shown) => shown ?? [])}
      deleteError={null}
      projectWarning={null}
      spawnOutlineBySessionId={spawnOutlineBySessionId}
      activityBySessionId={new Map()}
      thinkingIndicatorStyle="shimmer"
      onSelect={onSelect}
      onSelectAgent={onSelectAgent}
      onDelete={onDelete}
    />
  );
}

describe("LocalChatMiniPanel", () => {
  it("clears search via button and Escape while retaining input focus", async () => {
    const user = userEvent.setup();
    render(<ControlledPanel initialQuery="older" />);
    const input = screen.getByRole("searchbox", { name: "Search local chats" });

    await user.click(screen.getByRole("button", { name: "Clear search" }));
    expect(input).toHaveValue("");
    expect(input).toHaveFocus();
    expect(screen.getByTestId("local-chat-history-empty")).toHaveTextContent("No local chats yet.");

    await user.type(input, "missing");
    await user.keyboard("{Escape}");
    expect(input).toHaveValue("");
    expect(input).toHaveFocus();
  });

  it("supports filtering, selection, nested subagent selection, and deletion", async () => {
    const user = userEvent.setup();
    const parent = makeSession("parent", { label: "Inspect repository", title: "Inspect repository" });
    const agent: SpawnOutlineItem = { id: "spawn-1", spawnId: "tool-1", threadId: "agent-thread-1", label: "Reviewer", detail: "reviewer" };
    const onSelect = vi.fn();
    const onSelectAgent = vi.fn();
    const onDelete = vi.fn();

    render(
      <ControlledPanel
        initialQuery="inspect"
        project={makeGroup("current", "Current project", [parent])}
        spawnOutlineBySessionId={new Map([[parent.id, [agent]]])}
        onSelect={onSelect}
        onSelectAgent={onSelectAgent}
        onDelete={onDelete}
      />
    );

    const panel = within(screen.getByTestId("local-chat-mini-panel"));
    await user.click(panel.getByRole("button", { name: "Open local chat Inspect repository" }));
    expect(onSelect).toHaveBeenCalledWith(parent.id);

    await user.click(panel.getByRole("button", { name: "Subagents for Inspect repository" }));
    await user.click(panel.getByRole("button", { name: "Open spawned agent Reviewer from Inspect repository" }));
    expect(onSelectAgent).toHaveBeenCalledWith(parent.id, agent);

    const deleteButton = panel.getByRole("button", { name: "Delete local chat Inspect repository" });
    deleteButton.focus();
    fireEvent.keyDown(deleteButton, { key: "Enter" });
    expect(onSelect).toHaveBeenCalledTimes(1);
    await user.click(deleteButton);
    expect(onDelete).toHaveBeenCalledWith(parent.id);
  });

  it("uses arrow keys from search input to select filtered conversations", () => {
    const s1 = makeSession("matching", { label: "Matching session", title: "Matching session" });
    const s2 = makeSession("next", { label: "Next session", title: "Next session" });
    const onSelect = vi.fn();
    function NavHarness() {
      const [active, setActive] = useState(s1.id);
      return (
        <ControlledPanel
          initialQuery="session"
          activeSessionId={active}
          project={makeGroup("current", "Current project", [s1, s2])}
          onSelect={(id) => { onSelect(id); setActive(id); }}
        />
      );
    }
    render(<NavHarness />);

    const input = screen.getByRole("searchbox", { name: "Search local chats" });
    input.focus();
    fireEvent.keyDown(input, { key: "ArrowDown" });
    expect(onSelect).toHaveBeenCalledWith(s2.id);
    expect(input).toHaveFocus();

    fireEvent.keyDown(input, { key: "ArrowUp" });
    expect(onSelect).toHaveBeenLastCalledWith(s1.id);
  });

  it("groups stable ticket IDs, toggles by keyboard, and reveals older collapsed rows on search", async () => {
    const user = userEvent.setup();
    const assoc = (ticketId: string) => ({
      ticketId, ticketTitle: "Shared title", worktreePath: null, branch: null,
      lastProcessedAt: null, processedAtCount: 0, awaitingWorktree: null, recentWorktrees: [],
    });
    const sessions = Array.from({ length: 9 }, (_, i) =>
      makeSession(`chat-${String(i)}`, { title: i === 8 ? "Older needle" : `Chat ${String(i)}`, association: assoc("ticket-a") })
    );
    render(
      <ControlledPanel
        project={makeGroup("alpha", "Alpha", [...sessions, makeSession("distinct", { association: assoc("ticket-b") }), makeSession("standalone")])}
      />
    );

    const headings = screen.getAllByRole("button", { name: "Shared title" });
    expect(headings).toHaveLength(2);
    expect(headings[0]).toHaveAttribute("aria-expanded", "false");
    expect(screen.queryByRole("button", { name: /Open local chat Older needle/ })).not.toBeInTheDocument();

    required(headings[0]).focus();
    await user.keyboard("{Enter}");
    expect(headings[0]).toHaveAttribute("aria-expanded", "true");
    await user.keyboard(" ");
    expect(headings[0]).toHaveAttribute("aria-expanded", "false");

    await user.type(screen.getByRole("searchbox"), "needle");
    expect(screen.getByRole("button", { name: /Open local chat Older needle/ })).toBeInTheDocument();
  });
});
