import { describe, expect, it } from "vitest";
import { render, screen } from "@testing-library/react";
import { SessionGroupList } from "./SessionGroupList";
import type { LocalChatSessionGroup } from "../../utils/localChatSessionGroups";
import type { LocalChatSessionSummary } from "../../utils/localChatPersistence";

const makeSummary = (overrides: Partial<LocalChatSessionSummary> = {}): LocalChatSessionSummary => ({
  id: "s1", label: "Chat 1", harness: "claude", createdAt: "2024-01-01T00:00:00Z", updatedAt: "2024-01-01T00:00:00Z",
  projectPath: null, providerResumeId: null, messageCount: 1, lifecycle: "idle", ...overrides,
});
const makeGroup = (overrides: Partial<LocalChatSessionGroup> = {}): LocalChatSessionGroup => ({
  id: "g1", label: "Test Project", projectId: "project-1", projectPath: "/test/project",
  isCurrentProject: false, isFallback: false, sessions: [makeSummary()], ...overrides,
});

describe("SessionGroupList", () => {
  it("renders groups, marks active session, stays stable on rerender, and handles empty list", () => {
    const groups = [
      makeGroup({ id: "g1", label: "Alpha", sessions: [makeSummary({ id: "s1" }), makeSummary({ id: "s2", label: "Chat 2" })] }),
      makeGroup({ id: "g2", label: "Beta", sessions: [makeSummary({ id: "s3" })] }),
    ];
    const renderList = (list: LocalChatSessionGroup[], active: string) => (
      <SessionGroupList
        sessionGroups={list}
        activeSessionId={active}
        renderGroup={(g, rows) => <section key={g.id} data-testid={`group-${g.id}`}><h3>{g.label}</h3>{rows}</section>}
        renderRow={(s, state) => <div key={s.id} data-testid={`row-${s.id}`} data-active={state.isActive || undefined}>{s.label}</div>}
      />
    );
    const { rerender, container } = render(renderList(groups, "s2"));
    expect(screen.getByTestId("group-g1")).toBeInTheDocument();
    expect(screen.getByTestId("group-g2")).toBeInTheDocument();
    expect(screen.getByTestId("row-s1")).not.toHaveAttribute("data-active");
    expect(screen.getByTestId("row-s2")).toHaveAttribute("data-active");

    rerender(renderList(groups, "s2"));
    expect(screen.getAllByTestId(/^row-/)).toHaveLength(3);

    rerender(renderList([], ""));
    expect(container.querySelectorAll('[data-testid^="group-"]')).toHaveLength(0);
  });
});
