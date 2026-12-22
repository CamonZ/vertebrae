import { useState, useCallback, useMemo, useEffect } from "react";
import { useSearchParams } from "react-router-dom";
import type { TaskFilterOptions, Task, Level } from "../bindings";
import type { TaskTreeNode } from "../types/ui";
import { useUIStore } from "../stores/uiStore";
import { useSelectedProjectTaskId } from "../stores/uiSelectors";
import { useTasks } from "../hooks/useTasks";
import { activeRunsFromTasks } from "../hooks/useTaskRuns";
import { buildTreeFromTasks, collectExpandableIds } from "../utils/buildTreeFromTasks";
import { useExpandedNodes } from "../hooks/useExpandedNodes";
import { useShellHeader } from "../hooks/useShellHeader";
import { useSummaryExpanded } from "../hooks/useSummaryExpanded";
import { TaskTreeView } from "../components/TaskList";
import { TaskSummaryProvider } from "../components/TaskSummary/TaskSummaryProvider";
import { PaletteSearchButton } from "../components/molecules/PaletteSearchButton";
import { Dropdown } from "../components/molecules/Dropdown";
import { ScopeChip } from "../components/molecules/ScopeChip";
import { LiveCount } from "../components/shared/LiveCount";
import { Button } from "../components/atoms/Button";
import { openTaskDraft } from "../components/TaskDetail/openTaskDraft";
import { OverflowMenu, type OverflowMenuItem } from "../components/molecules/OverflowMenu";
import {
  TASK_SCOPE_CHIPS,
  deriveScopedTasks,
  deriveTaskListCounts,
  type TaskListCounts,
  type TaskScope,
} from "./tasksScope";

const LEVEL_SELECT_OPTIONS = [
  { value: "", label: "All levels" },
  { value: "epic", label: "Epics only" },
  { value: "ticket", label: "Tickets" },
  { value: "task", label: "Tasks" },
];

const INITIAL_FILTERS: TaskFilterOptions = {
  step_names: null, levels: null, tags: null, root_only: null,
  children_of: null, search: null, workflow_id: null, step_id: null,
};

interface ScopeBarProps {
  scope: TaskScope;
  onScopeChange: (next: TaskScope) => void;
  allCount: number | undefined;
  counts: TaskListCounts;
  selectedLevel: string;
  onLevelChange: (value: string) => void;
  recentOnly: boolean;
  onToggleRecent: () => void;
  hideCompleted: boolean;
  onToggleHideCompleted: () => void;
  allExpanded: boolean;
  hasExpandable: boolean;
  onToggleExpandAll: () => void;
}

function TasksScopeBar(p: ScopeBarProps) {
  const menuItems: OverflowMenuItem[] = [
    {
      key: "recent", label: "Updated in last 24h", checked: p.recentOnly,
      ...(p.counts.scopes.recent ? { badge: p.counts.scopes.recent } : {}),
      testId: "tasks-recent-only", onSelect: p.onToggleRecent,
    },
    {
      key: "hide-done", label: "Hide done",
      title: p.hideCompleted ? "Show completed tasks" : "Hide completed tasks",
      checked: p.hideCompleted, testId: "tasks-hide-done", onSelect: p.onToggleHideCompleted,
    },
    {
      key: "expand", label: p.allExpanded ? "Collapse all" : "Expand all",
      disabled: !p.hasExpandable, separatorBefore: true,
      testId: "tasks-expand-all", onSelect: p.onToggleExpandAll,
    },
  ];
  return (
    <div className="scope-row" data-testid="tasks-scope-bar">
      <div className="scope-primary" role="group" aria-label="Filter tasks by status">
        <ScopeChip
          active={p.scope === "all"}
          {...(p.allCount !== undefined ? { count: p.allCount } : {})}
          label="All"
          onClick={() => { p.onScopeChange("all"); }}
        />
        {TASK_SCOPE_CHIPS.map((item) => (
          <ScopeChip
            key={item.key}
            active={p.scope === item.key}
            count={p.counts.scopes[item.key]}
            label={item.label}
            onClick={() => { p.onScopeChange(p.scope === item.key ? "all" : item.key); }}
          />
        ))}
      </div>
      <div className="scope-secondary">
        <div className="scope-level">
          <Dropdown options={LEVEL_SELECT_OPTIONS} value={p.selectedLevel} onChange={p.onLevelChange} aria-label="Filter by level" id="level-filter" align="end" />
        </div>
        <OverflowMenu
          label="View options"
          triggerClassName={`ctl ctl-outline tasks-view-trigger${p.recentOnly || p.hideCompleted ? " on" : ""}`}
          testId="tasks-view-menu"
          items={menuItems}
        />
      </div>
    </div>
  );
}

export function TasksPage() {
  const [searchParams] = useSearchParams();
  const openTask = useUIStore((s) => s.openTask);
  const selectedTaskId = useSelectedProjectTaskId();
  const [filters, setFilters] = useState<TaskFilterOptions>(INITIAL_FILTERS);
  const [scope, setScope] = useState<TaskScope>("all");
  const [hideCompleted, setHideCompleted] = useState(false);
  const [recentOnly, setRecentOnly] = useState(false);
  const expandedNodes = useExpandedNodes();
  const summaryExpanded = useSummaryExpanded();

  useEffect(() => {
    const workflowId = searchParams.get("workflowId");
    if (workflowId) setFilters((prev) => (prev.workflow_id === workflowId ? prev : { ...prev, workflow_id: workflowId }));
    const taskId = searchParams.get("taskId")?.trim();
    if (taskId) openTask(taskId);
  }, [openTask, searchParams]);

  const { tasks, isLoading, error } = useTasks(filters);
  const activeRunsByTaskId = useMemo(() => activeRunsFromTasks(tasks), [tasks]);
  const scopedTasks = useMemo(() => deriveScopedTasks(tasks, scope, activeRunsByTaskId, recentOnly), [activeRunsByTaskId, tasks, scope, recentOnly]);
  const counts = useMemo(() => deriveTaskListCounts(tasks, activeRunsByTaskId), [activeRunsByTaskId, tasks]);
  const treeCache = useMemo(() => new WeakMap<Task, TaskTreeNode>(), []);
  const hierarchy = useMemo(() => buildTreeFromTasks(scopedTasks, treeCache), [scopedTasks, treeCache]);

  const filtering = scope !== "all" || recentOnly;
  const expandableIds = useMemo(() => collectExpandableIds(hierarchy), [hierarchy]);
  const { expandedNodeIds, expandAll } = expandedNodes;

  useEffect(() => {
    if (filtering && expandableIds.length > 0 && !expandableIds.every((id) => expandedNodeIds.has(id))) {
      expandAll(expandableIds);
    }
  }, [filtering, expandableIds, expandedNodeIds, expandAll]);

  const allExpanded = expandableIds.length > 0 && expandableIds.every((id) => expandedNodes.isNodeExpanded(id));
  const handleLevelChange = useCallback((value: string) => {
    setFilters((prev) => ({ ...prev, levels: value ? [value as Level] : null }));
  }, []);
  const handleTaskSelect = useCallback((task: Task) => { openTask(task.id); }, [openTask]);
  const handleToggleExpandAll = useCallback(() => {
    if (allExpanded) expandedNodes.resetExpandedNodes();
    else expandedNodes.expandAll(expandableIds);
  }, [allExpanded, expandableIds, expandedNodes]);

  const headerActions = useMemo(() => (
    <div className="flex items-center gap-3 text-meta">
      <LiveCount running={counts.running} />
      <Button size="sm" variant="primary" data-testid="tasks-new-task" onClick={() => { openTaskDraft(tasks); }}>
        New task
      </Button>
    </div>
  ), [counts.running, tasks]);
  useShellHeader(headerActions);

  return (
    <div className="tasks-v2 flex min-h-0 flex-1">
      <div className="list-col">
        <h1 className="sr-only">Tasks</h1>
        <div className="flex min-h-0 flex-1 flex-col overflow-hidden">
          <div className="list-head">
            <TasksScopeBar
              scope={scope} onScopeChange={setScope}
              allCount={isLoading || error ? undefined : tasks.length}
              counts={counts} selectedLevel={filters.levels?.[0] ?? ""}
              onLevelChange={handleLevelChange}
              recentOnly={recentOnly} onToggleRecent={() => { setRecentOnly((v) => !v); }}
              hideCompleted={hideCompleted} onToggleHideCompleted={() => { setHideCompleted((v) => !v); }}
              allExpanded={allExpanded} hasExpandable={expandableIds.length > 0}
              onToggleExpandAll={handleToggleExpandAll}
            />
            <PaletteSearchButton label="Search tasks" data-testid="task-search-button" />
          </div>
          <div className="list">
            <TaskSummaryProvider>
              <TaskTreeView
                hierarchy={hierarchy} isLoading={isLoading && tasks.length === 0} error={error}
                selectedTaskId={selectedTaskId} onTaskSelect={handleTaskSelect}
                expandedNodes={expandedNodes} hideCompleted={hideCompleted}
                filtering={filtering} summaryExpanded={summaryExpanded}
              />
            </TaskSummaryProvider>
          </div>
        </div>
      </div>
    </div>
  );
}
