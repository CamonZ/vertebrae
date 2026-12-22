import { describe, it, expect, vi } from "vitest";
import { fireEvent, render, screen } from "../../test/test-utils";
import type { Task } from "../../bindings";
import { PaneFrame } from "../../test/PaneFrame";
import type { TaskTreeNode as TaskTreeNodeType } from "../../types/ui";
import { TaskTreeView } from "./TaskTreeView";
import { useExpandedNodes } from "../../hooks/useExpandedNodes";
import { useSummaryExpanded } from "../../hooks/useSummaryExpanded";

function createTask(overrides?: Partial<Task>): Task {
  return {
    id: "feedface-0000-0000-0000-000000000000",
    title: "Test Task",
    description: null,
    level: "task",
    priority: null,
    tags: [],
    workflow_id: null,
    current_step_id: null,
    workflow_name: null,
    step_name: null,
    step_type: null,
    archived: false,
    worktree: null,
    rejection_reason: null,
    parent_id: null,
    dependency_ids: [],
    sections: [],
    refs: [],
    run_controls: null,
    created_at: "2025-01-01T00:00:00Z",
    updated_at: "2025-01-01T00:00:00Z",
    started_at: null,
    completed_at: null,
    ...overrides,
  };
}

function node(task: Task, children: TaskTreeNodeType[] = []): TaskTreeNodeType {
  return { task, has_blockers: false, blocker_count: 0, children };
}

function renderTree(hierarchy: TaskTreeNodeType[]) {
  return render(
    <TaskTreeView hierarchy={hierarchy} isLoading={false} error={null} />
  );
}

describe("TaskTreeNode", () => {
  it("renders the title and a metadata line carrying the short ID with copy", () => {
    renderTree([
      node(
        createTask({
          id: "feedface-1234-5678-9abc-def012345678",
          title: "Two line layout task",
        })
      ),
    ]);

    expect(screen.getByText("Two line layout task")).toBeInTheDocument();

    const idBadge = screen.getByTestId("task-tree-node-id");
    expect(idBadge).toHaveTextContent("feedface");
    expect(idBadge).not.toHaveTextContent(
      "feedface-1234-5678-9abc-def012345678"
    );
    // Copy affordance is preserved — the chip itself is the copy control.
    expect(idBadge).toHaveAttribute("role", "button");
    expect(idBadge).toHaveAccessibleName(/copy full/i);
  });

  it("renders a level glyph keyed to the task level", () => {
    renderTree([
      node(
        createTask({
          id: "a0000000-0000-0000-0000-000000000001",
          level: "epic",
        })
      ),
      node(
        createTask({
          id: "a0000000-0000-0000-0000-000000000002",
          level: "ticket",
        })
      ),
      node(
        createTask({
          id: "a0000000-0000-0000-0000-000000000003",
          level: "task",
        })
      ),
    ]);

    const glyphs = screen.getAllByTestId("task-tree-node-level-glyph");
    expect(glyphs).toHaveLength(3);
    expect(glyphs[0]).toHaveAttribute("data-level", "epic");
    expect(
      glyphs[0].querySelector('[data-shape="diamond-filled"]')
    ).toBeInTheDocument();
    expect(glyphs[1]).toHaveAttribute("data-level", "ticket");
    expect(
      glyphs[1].querySelector('[data-shape="diamond-hollow"]')
    ).toBeInTheDocument();
    expect(glyphs[2]).toHaveAttribute("data-level", "task");
    expect(glyphs[2].querySelector('[data-shape="dot"]')).toBeInTheDocument();
  });

  it("shows the share of finished children on a parent row only", () => {
    const done = createTask({ id: "t1", level: "ticket", completed_at: "2025-01-01T00:00:00Z" });
    const open = createTask({ id: "t2", level: "ticket" });

    renderTree([node(createTask({ id: "epic", level: "epic" }), [node(done), node(open)])]);

    expect(screen.getAllByTestId("task-tree-node-child-progress")).toHaveLength(1);
  });

  it("renders each tag as a pill in the metadata line", () => {
    renderTree([node(createTask({ tags: ["backend", "urgent"] }))]);

    const pills = screen.getAllByTestId("task-tree-node-tag");
    expect(pills.map((p) => p.textContent)).toEqual(["backend", "urgent"]);
  });

  it("marks only high and critical priority", () => {
    renderTree([
      node(createTask({ id: "p1", priority: "critical" })),
      node(createTask({ id: "p2", priority: "high" })),
      node(createTask({ id: "p3", priority: "medium" })),
      node(createTask({ id: "p4", priority: "low" })),
    ]);

    const marks = screen.getAllByTestId("task-tree-node-priority");
    expect(marks.map((mark) => mark.textContent)).toEqual([
      "↑ Critical",
      "↑ High",
    ]);
  });

  it("caps tags at three and counts the rest", () => {
    renderTree([node(createTask({ tags: ["a", "b", "c", "d", "e"] }))]);
    expect(screen.getAllByTestId("task-tree-node-tag")).toHaveLength(3);
    expect(screen.getByText("+2")).toBeInTheDocument();
  });

  it("renders no priority arrow when priority is unset", () => {
    renderTree([node(createTask({ priority: null }))]);
    expect(
      screen.queryByTestId("task-tree-node-priority")
    ).not.toBeInTheDocument();
  });

  it("marks the selected row with aria-selected and a selected data flag", () => {
    const selected = createTask({
      id: "5e1ec7ed-0000-0000-0000-000000000000",
      title: "Selected",
    });
    const other = createTask({
      id: "0therrow-0000-0000-0000-000000000000",
      title: "Other",
    });

    render(
      <TaskTreeView
        hierarchy={[node(selected), node(other)]}
        isLoading={false}
        error={null}
        selectedTaskId={selected.id}
      />
    );

    const rows = screen.getAllByTestId("task-tree-node-row");
    const selectedRows = rows.filter(
      (row) => row.getAttribute("data-selected") === "true"
    );
    expect(selectedRows).toHaveLength(1);
    expect(selectedRows[0]).toHaveAttribute("aria-selected", "true");
    expect(selectedRows[0]).toHaveClass("t-row", "sel");
    expect(selectedRows[0]).toHaveTextContent("Selected");
  });

  it("moves selection to the next visible row with ArrowDown", () => {
    const first = createTask({
      id: "10000000-0000-0000-0000-000000000000",
      title: "First",
    });
    const second = createTask({
      id: "20000000-0000-0000-0000-000000000000",
      title: "Second",
    });
    const onTaskSelect = vi.fn();

    render(
      <PaneFrame>
        <TaskTreeView
          hierarchy={[node(first), node(second)]}
          isLoading={false}
          error={null}
          selectedTaskId={first.id}
          onTaskSelect={onTaskSelect}
        />
      </PaneFrame>
    );

    screen.getByRole("treeitem", { selected: true }).focus();
    fireEvent.keyDown(screen.getByRole("treeitem", { selected: true }), { key: "ArrowDown" });

    expect(onTaskSelect).toHaveBeenCalledTimes(1);
    expect(onTaskSelect).toHaveBeenCalledWith(second);
  });
});

// ── Done-task list controls (hide-done + done summary) ─────────────
function doneTask(id: string, title: string): Task {
  return createTask({ id, title, completed_at: "2025-01-02T00:00:00Z" });
}

/**
 * Renders the tree with the real expansion + summary hooks wired up, with the
 * given parent ids expanded so child controls are exercised against live
 * state. `onTaskSelect` is provided so keyboard navigation is active.
 */
function Harness({
  hierarchy,
  hideCompleted = false,
  filtering = false,
  expandIds = [],
  selectedTaskId,
  onTaskSelect = () => {},
}: {
  hierarchy: TaskTreeNodeType[];
  hideCompleted?: boolean;
  filtering?: boolean;
  expandIds?: string[];
  selectedTaskId?: string | null;
  onTaskSelect?: (task: Task) => void;
}) {
  const expandedNodes = useExpandedNodes();
  const summaryExpanded = useSummaryExpanded();
  if (expandIds.length && expandedNodes.expandedNodeIds.size === 0) {
    expandedNodes.expandAll(expandIds);
  }
  return (
    <TaskTreeView
      hierarchy={hierarchy}
      isLoading={false}
      error={null}
      selectedTaskId={selectedTaskId}
      onTaskSelect={onTaskSelect}
      expandedNodes={expandedNodes}
      summaryExpanded={summaryExpanded}
      hideCompleted={hideCompleted}
      filtering={filtering}
    />
  );
}

describe("hide-done + done summary controls", () => {
  it("hides completed LEAVES but keeps completed parents and open tasks", () => {
    const completedParent = node(
      doneTask("d1000000-0000-0000-0000-000000000000", "Done parent"),
      [
        node(
          createTask({
            id: "d1c00000-0000-0000-0000-000000000000",
            title: "Open grandchild",
          })
        ),
      ]
    );
    const hierarchy: TaskTreeNodeType[] = [
      node(
        createTask({
          id: "e0000000-0000-0000-0000-00000000000a",
          title: "Root",
          level: "epic",
        }),
        [
          node(
            createTask({
              id: "00pen000-0000-0000-0000-000000000000",
              title: "Open leaf",
            })
          ),
          node(doneTask("d0000000-0000-0000-0000-000000000000", "Done leaf")),
          completedParent,
        ]
      ),
    ];

    render(
      <Harness
        hierarchy={hierarchy}
        hideCompleted
        expandIds={[
          "e0000000-0000-0000-0000-00000000000a",
          "d1000000-0000-0000-0000-000000000000",
        ]}
      />
    );

    expect(screen.getByText("Open leaf")).toBeInTheDocument();
    expect(screen.getByText("Done parent")).toBeInTheDocument();
    expect(screen.getByText("Open grandchild")).toBeInTheDocument();
    expect(screen.queryByText("Done leaf")).not.toBeInTheDocument();
  });

  it("does nothing while filtering: a done leaf still renders", () => {
    const hierarchy: TaskTreeNodeType[] = [
      node(
        createTask({
          id: "e0000000-0000-0000-0000-00000000000b",
          title: "Root",
        }),
        [node(doneTask("d0000000-0000-0000-0000-000000000001", "Done leaf"))]
      ),
    ];

    render(
      <Harness
        hierarchy={hierarchy}
        hideCompleted
        filtering
        expandIds={["e0000000-0000-0000-0000-00000000000b"]}
      />
    );

    // hide-done is on, but filtering bypasses it.
    expect(screen.getByText("Done leaf")).toBeInTheDocument();
  });

  it("collapses >= 3 done leaves into a single '{n} completed' summary row", () => {
    const root = createTask({
      id: "e0000000-0000-0000-0000-00000000000c",
      title: "Root",
    });
    const hierarchy: TaskTreeNodeType[] = [
      node(root, [
        node(
          createTask({
            id: "0pen0000-0000-0000-0000-000000000000",
            title: "Open leaf",
          })
        ),
        node(doneTask("d0000000-0000-0000-0000-000000000010", "Done one")),
        node(doneTask("d0000000-0000-0000-0000-000000000011", "Done two")),
        node(doneTask("d0000000-0000-0000-0000-000000000012", "Done three")),
      ]),
    ];

    render(<Harness hierarchy={hierarchy} expandIds={[root.id]} />);

    const summary = screen.getByTestId("task-tree-summary-row");
    expect(summary).toHaveTextContent("3 completed");
    expect(screen.getByText("Open leaf")).toBeInTheDocument();
    expect(screen.queryByText("Done one")).not.toBeInTheDocument();
    expect(screen.queryByText("Done three")).not.toBeInTheDocument();
  });

  it("does NOT collapse when there are fewer than 3 done leaves", () => {
    const root = createTask({
      id: "e0000000-0000-0000-0000-00000000000d",
      title: "Root",
    });
    const hierarchy: TaskTreeNodeType[] = [
      node(root, [
        node(doneTask("d0000000-0000-0000-0000-000000000020", "Done one")),
        node(doneTask("d0000000-0000-0000-0000-000000000021", "Done two")),
      ]),
    ];

    render(<Harness hierarchy={hierarchy} expandIds={[root.id]} />);

    expect(
      screen.queryByTestId("task-tree-summary-row")
    ).not.toBeInTheDocument();
    expect(screen.getByText("Done one")).toBeInTheDocument();
    expect(screen.getByText("Done two")).toBeInTheDocument();
  });

  it("toggles the folded done leaves when the summary row is clicked", () => {
    const root = createTask({
      id: "e0000000-0000-0000-0000-00000000000e",
      title: "Root",
    });
    const hierarchy: TaskTreeNodeType[] = [
      node(root, [
        node(doneTask("d0000000-0000-0000-0000-000000000030", "Done one")),
        node(doneTask("d0000000-0000-0000-0000-000000000031", "Done two")),
        node(doneTask("d0000000-0000-0000-0000-000000000032", "Done three")),
      ]),
    ];

    render(<Harness hierarchy={hierarchy} expandIds={[root.id]} />);

    const summary = screen.getByTestId("task-tree-summary-row");
    expect(screen.queryByText("Done one")).not.toBeInTheDocument();
    expect(summary).toHaveTextContent("Show");

    fireEvent.click(summary);

    expect(screen.getByText("Done one")).toBeInTheDocument();
    expect(screen.getByText("Done three")).toBeInTheDocument();
    expect(screen.getByTestId("task-tree-summary-row")).toHaveTextContent(
      "Hide"
    );

    fireEvent.click(screen.getByTestId("task-tree-summary-row"));
    expect(screen.queryByText("Done one")).not.toBeInTheDocument();
  });

  it("bypasses collapse when hide-done is on (leaves hidden, no summary)", () => {
    const root = createTask({
      id: "e0000000-0000-0000-0000-00000000000f",
      title: "Root",
    });
    const hierarchy: TaskTreeNodeType[] = [
      node(root, [
        node(doneTask("d0000000-0000-0000-0000-000000000040", "Done one")),
        node(doneTask("d0000000-0000-0000-0000-000000000041", "Done two")),
        node(doneTask("d0000000-0000-0000-0000-000000000042", "Done three")),
      ]),
    ];

    render(
      <Harness hierarchy={hierarchy} hideCompleted expandIds={[root.id]} />
    );

    expect(
      screen.queryByTestId("task-tree-summary-row")
    ).not.toBeInTheDocument();
    expect(screen.queryByText("Done one")).not.toBeInTheDocument();
  });

  it("bypasses collapse when filtering (all done leaves render, no summary)", () => {
    const root = createTask({
      id: "e0000000-0000-0000-0000-000000000010",
      title: "Root",
    });
    const hierarchy: TaskTreeNodeType[] = [
      node(root, [
        node(doneTask("d0000000-0000-0000-0000-000000000050", "Done one")),
        node(doneTask("d0000000-0000-0000-0000-000000000051", "Done two")),
        node(doneTask("d0000000-0000-0000-0000-000000000052", "Done three")),
      ]),
    ];

    render(<Harness hierarchy={hierarchy} filtering expandIds={[root.id]} />);

    expect(
      screen.queryByTestId("task-tree-summary-row")
    ).not.toBeInTheDocument();
    expect(screen.getByText("Done one")).toBeInTheDocument();
    expect(screen.getByText("Done three")).toBeInTheDocument();
  });

  it("ArrowDown skips hidden done leaves during keyboard navigation", () => {
    const open1 = createTask({
      id: "a0000000-0000-0000-0000-0000000000a1",
      title: "Open A",
    });
    const open2 = createTask({
      id: "a0000000-0000-0000-0000-0000000000a2",
      title: "Open B",
    });
    const root = createTask({
      id: "a0000000-0000-0000-0000-0000000000a0",
      title: "Root",
    });
    const hierarchy: TaskTreeNodeType[] = [
      node(root, [
        node(open1),
        node(doneTask("a0000000-0000-0000-0000-0000000000d1", "Hidden done")),
        node(open2),
      ]),
    ];
    const onTaskSelect = vi.fn();

    render(
      <PaneFrame>
        <Harness
          hierarchy={hierarchy}
          hideCompleted
          expandIds={[root.id]}
          selectedTaskId={open1.id}
          onTaskSelect={onTaskSelect}
        />
      </PaneFrame>
    );

    // From the first open child, ArrowDown must land on the second open child,
    // skipping the hidden done leaf in between.
    fireEvent.keyDown(screen.getByRole("treeitem", { selected: true }), { key: "ArrowDown" });
    expect(onTaskSelect).toHaveBeenCalledWith(open2);
  });

  it("ArrowDown walks over the done summary without opening anything, then opens the next task", () => {
    const root = createTask({
      id: "b0000000-0000-0000-0000-0000000000b0",
      title: "Root",
    });
    const open1 = createTask({
      id: "b0000000-0000-0000-0000-0000000000b1",
      title: "Open A",
    });
    const sibling = createTask({
      id: "b0000000-0000-0000-0000-0000000000b9",
      title: "Sibling root",
    });
    const hierarchy: TaskTreeNodeType[] = [
      node(root, [
        node(open1),
        node(doneTask("b0000000-0000-0000-0000-0000000000d1", "Done one")),
        node(doneTask("b0000000-0000-0000-0000-0000000000d2", "Done two")),
        node(doneTask("b0000000-0000-0000-0000-0000000000d3", "Done three")),
      ]),
      node(sibling),
    ];
    const onTaskSelect = vi.fn();

    render(
      <PaneFrame>
        <Harness
          hierarchy={hierarchy}
          expandIds={[root.id]}
          selectedTaskId={open1.id}
          onTaskSelect={onTaskSelect}
        />
      </PaneFrame>
    );

    fireEvent.keyDown(screen.getByRole("treeitem", { selected: true }), { key: "ArrowDown" });
    expect(screen.getByTestId("task-tree-summary-row")).toHaveFocus();
    expect(onTaskSelect).not.toHaveBeenCalled();

    fireEvent.keyDown(screen.getByTestId("task-tree-summary-row"), { key: "ArrowDown" });
    expect(onTaskSelect).toHaveBeenCalledWith(sibling);
  });

  // Mirrors the production bug: when an archived/filtered-out parent epic is
  // absent from the loaded set, its completed children are re-parented to the
  // root by buildTreeFromTasks. Root-level completed siblings must still fold.
  it("collapses >= 3 completed ROOT-level siblings into a summary row", () => {
    const hierarchy: TaskTreeNodeType[] = [
      node(
        createTask({
          id: "f0000000-0000-0000-0000-000000000000",
          title: "Open root",
        })
      ),
      node(doneTask("f0000000-0000-0000-0000-000000000001", "Orphan done one")),
      node(doneTask("f0000000-0000-0000-0000-000000000002", "Orphan done two")),
      node(
        doneTask("f0000000-0000-0000-0000-000000000003", "Orphan done three")
      ),
    ];

    render(<Harness hierarchy={hierarchy} />);

    expect(screen.getByTestId("task-tree-summary-row")).toHaveTextContent(
      "3 completed"
    );
    expect(screen.getByText("Open root")).toBeInTheDocument();
    expect(screen.queryByText("Orphan done one")).not.toBeInTheDocument();
    expect(screen.queryByText("Orphan done three")).not.toBeInTheDocument();
  });

  it("toggles the folded ROOT-level done siblings when the summary is clicked", () => {
    const hierarchy: TaskTreeNodeType[] = [
      node(doneTask("f1000000-0000-0000-0000-000000000001", "Root done one")),
      node(doneTask("f1000000-0000-0000-0000-000000000002", "Root done two")),
      node(doneTask("f1000000-0000-0000-0000-000000000003", "Root done three")),
    ];

    render(<Harness hierarchy={hierarchy} />);

    const summary = screen.getByTestId("task-tree-summary-row");
    expect(screen.queryByText("Root done one")).not.toBeInTheDocument();

    fireEvent.click(summary);

    expect(screen.getByText("Root done one")).toBeInTheDocument();
    expect(screen.getByText("Root done three")).toBeInTheDocument();
  });

  it("folds a fully-complete ROOT epic (all children done) at the top level", () => {
    // A completed top-level epic whose entire subtree is done participates in
    // the root collapse, alongside completed orphan leaves.
    const completedEpic = node(
      doneTask("f2000000-0000-0000-0000-000000000000", "Done epic"),
      [
        node(doneTask("f2c00000-0000-0000-0000-000000000001", "Done child")),
        node(doneTask("f2c00000-0000-0000-0000-000000000002", "Done child 2")),
      ]
    );
    const hierarchy: TaskTreeNodeType[] = [
      completedEpic,
      node(doneTask("f2000000-0000-0000-0000-000000000003", "Done leaf one")),
      node(doneTask("f2000000-0000-0000-0000-000000000004", "Done leaf two")),
    ];

    render(
      <Harness
        hierarchy={hierarchy}
        expandIds={["f2000000-0000-0000-0000-000000000000"]}
      />
    );

    expect(screen.getByTestId("task-tree-summary-row")).toHaveTextContent(
      "3 completed"
    );
    expect(screen.queryByText("Done epic")).not.toBeInTheDocument();
    expect(screen.queryByText("Done child")).not.toBeInTheDocument();
  });
});
