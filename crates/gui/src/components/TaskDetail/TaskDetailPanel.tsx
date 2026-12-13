import { sameProjectScope } from "../../stores/projectSelection";
import {
  sameProjectTarget,
  SELECTED_PROJECT_TARGET,
  useProjectQueryTarget,
  type ProjectTarget,
} from "../../query/projectTarget";
import {
  useCrossProjectLabel,
  VtbEntityScopeProvider,
} from "../shared/vtbEntityScope";
import { locationCrumb } from "./locationCrumb";
import { useState, useEffect, useRef, useCallback, useMemo } from "react";
import type { Task, TaskChangedEvent } from "../../bindings";
import { commands, events } from "../../bindings";
import {
  TASK_DETAIL_PANEL_ID,
  useEntityPanelStore,
} from "../../stores/entityPanelStore";
import { useTask } from "../../hooks/useTask";
import { useTaskArtifacts } from "../../hooks/useTaskArtifacts";
import { useTaskLocation } from "../../hooks/useTaskLocation";
import { useTasks } from "../../hooks/useTasks";
import { useRunTrace } from "../../hooks/useRunTrace";
import {
  useActiveTaskRun,
  useActiveTaskRunsForTasks,
} from "../../hooks/useTaskRuns";
import { useDeleteTask } from "../../hooks/useDeleteTask";
import { DeleteConfirmation } from "../DeleteConfirmation";
import { Spinner } from "../Spinner";
import { InlineEditField } from "./InlineEditField";
import { AcceptanceCriteria } from "./AcceptanceCriteria";
import { DependenciesSummary } from "./DependenciesSummary";
import { CodeRefsSummary } from "./CodeRefsSummary";
import { SpecSection } from "./SpecSection";
import { RunsInChatButton } from "./RunsInChatButton";
import {
  deriveRunControlsState,
  deriveHearthStateBreakdown,
  hasHearthStateBreakdown,
  isActiveRunStatus,
} from "../../utils/runState";
import { formatStepName } from "../../utils/formatStepName";
import { getPriorityIndicator } from "../../utils/taskPriority";
import { resolveHumanInputGate } from "../../utils/humanInputGate";
import { HumanInputGate } from "../ChatWindow/run/HumanInputGate";
import { IdentityBadge } from "../shared/EntityId";
import { Text } from "../atoms/Text";
import {
  CloseIcon,
  FloatingDetailPanel,
  IconButton,
  PanelHeader,
  PlayIcon,
  ReviewGateBanner,
  StopIcon,
} from "../panels";
import { SectionGroup } from "../molecules/SectionGroup";
import { SegmentedControl } from "../molecules/SegmentedControl";
import { StatusBadge } from "../molecules/StatusBadge";
import { IdChip, RunChip, StateBreakdown } from "../shared/HearthPrimitives";
import {
  taskLocationStepLabel,
  taskLocationWorkflowLabel,
} from "../../utils/taskLocation";
import { upsertTaskRunInQueryCache } from "../../query";
import { NumberInput } from "../atoms/NumberInput";

/** Canonical uppercase mono eyebrow used for every collapsible section header.
 * Muted (not accent), matching the reference `.acc-hd .name` (var(--fg-mute)) —
 * the same tone as the in-section subtitles' parent step. */
function SectionLabel({ children }: { children: string }) {
  return (
    <Text variant="eyebrow" color="tertiary">
      {children}
    </Text>
  );
}

function TaskLocationBadge({
  task,
  target,
}: {
  task: Task;
  target: ProjectTarget;
}) {
  const location = useTaskLocation(task, target);
  return (
    <StatusBadge
      state={{
        kind: "workflow",
        workflow: taskLocationWorkflowLabel(location),
        step: taskLocationStepLabel(location),
      }}
    />
  );
}

/** Debounce delay in milliseconds for batching rapid events */
const DEBOUNCE_MS = 100;

interface TaskDetailPanelProps {
  taskId: string | null;
  target?: ProjectTarget;
  onClose?: () => void;
  onTaskSelect?: (taskId: string) => void;
  /** Drilling out on close — applies the exit animation and drops focus. The
   *  parent (TasksPage) keeps the panel mounted through this window. */
  closing?: boolean;
  /** Fires when the float's exit animation ends, so the parent can unmount. */
  onExitAnimationEnd?: (event: {
    target: EventTarget;
    currentTarget: EventTarget;
  }) => void;
}

function formatDateTime(isoString: string | null): string {
  if (!isoString) return "-";

  try {
    const date = new Date(isoString);
    return date.toLocaleString(undefined, {
      month: "short",
      day: "numeric",
      hour: "2-digit",
      minute: "2-digit",
    });
  } catch {
    return isoString;
  }
}

interface TaskUpdateDraft {
  title: string;
  description: string | null;
  priority: string | null;
  add_tags: string[];
  remove_tags: string[];
  level: string | null;
  archived: boolean | null;
  worktree: string | null;
}

/** Update options that rewrite a task's editable fields unchanged. */
function taskUpdateBase(task: Task): TaskUpdateDraft {
  return {
    title: task.title,
    description: task.description ?? null,
    priority: task.priority ?? null,
    add_tags: [],
    remove_tags: [],
    level: task.level,
    archived: null,
    worktree: null,
  };
}

function parseMaxConcurrency(value: string): number | null | undefined {
  const trimmed = value.trim();
  if (!trimmed) return null;
  if (!/^\d+$/.test(trimmed)) return undefined;

  const parsed = Number(trimmed);
  return Number.isSafeInteger(parsed) && parsed > 0 && parsed <= 2_147_483_647
    ? parsed
    : undefined;
}

function DetailRow({
  label,
  children,
}: {
  label: string;
  children: React.ReactNode;
}) {
  return (
    <div className="flex items-center justify-between py-2">
      <span className="t-label text-[var(--color-fg-mute)]">{label}</span>
      <span className="font-mono text-secondary text-[var(--color-fg)]">
        {children}
      </span>
    </div>
  );
}

/**
 * TaskDetailPanel displays comprehensive task information in a side panel.
 * Uses an operator-first single-scroll layout with acceptance criteria
 * as the most prominent section, followed by execution progress.
 */
export function TaskDetailPanel({
  taskId,
  target = SELECTED_PROJECT_TARGET,
  onClose,
  onTaskSelect,
  closing = false,
  onExitAnimationEnd,
}: TaskDetailPanelProps) {
  const { scope: owner } = useProjectQueryTarget(target);
  const crossProjectLabel = useCrossProjectLabel(target);
  const openArtifactSelection = useEntityPanelStore((state) => state.artifact);
  const openArtifact = useEntityPanelStore((state) => state.openArtifact);
  const {
    artifacts,
    isLoading: artifactsLoading,
    error: artifactsError,
  } = useTaskArtifacts(taskId, target);
  const hasOpenAttachment =
    !closing &&
    !artifactsError &&
    openArtifactSelection != null &&
    sameProjectTarget(openArtifactSelection.target, target) &&
    artifacts.some((artifact) => artifact.id === openArtifactSelection.id);
  const [editingField, setEditingField] = useState<
    "title" | "priority" | "level" | null
  >(null);
  const [editValues, setEditValues] = useState<{
    title: string;
    priority: string | null;
    level: string;
  }>({
    title: "",
    priority: null,
    level: "task",
  });
  const [fieldError, setFieldError] = useState<string | null>(null);
  const [isSubmitting, setIsSubmitting] = useState(false);
  const [isRunningWorkflow, setIsRunningWorkflow] = useState(false);
  const [isWorkflowRunRequested, setIsWorkflowRunRequested] = useState(false);
  const [isStoppingWorkflow, setIsStoppingWorkflow] = useState(false);
  const [workflowError, setWorkflowError] = useState<string | null>(null);
  const [maxConcurrencyInput, setMaxConcurrencyInput] = useState("");

  const { task: taskData, isLoading, error, refetch } = useTask(taskId, owner);
  const taskLocation = useTaskLocation(taskData, target);
  const { tasks: allTasks } = useTasks(undefined, { target });
  const activeRun = useActiveTaskRun(taskId, target);
  useEffect(() => {
    if (!isWorkflowRunRequested || !activeRun) return;
    if (!isActiveRunStatus(activeRun.status)) {
      setIsWorkflowRunRequested(false);
    }
  }, [activeRun, isWorkflowRunRequested]);
  useEffect(() => {
    setIsWorkflowRunRequested(false);
    setMaxConcurrencyInput("");
  }, [taskId]);
  const { stepExecutions: activeRunExecutions } = useRunTrace(
    taskId,
    activeRun?.status === "waiting" ? activeRun.id : null,
    { includeExecutionLogs: false, scope: owner }
  );

  const {
    isDeleteDialogOpen,
    openDeleteDialog,
    closeDeleteDialog,
    cascade,
    setCascade,
    isDeleting,
    deleteError,
    confirmDelete,
  } = useDeleteTask(taskData?.id, { onDeleted: onClose, target });

  // Children and dependents come from the live task list: realtime updates
  // move parent_id and dependency_ids, while the detail read's relation lists
  // go stale when the last child or dependent leaves (empty lists are omitted
  // from the payload, so a merge keeps the old one).
  const children = useMemo(() => {
    if (!taskId) return [];
    return allTasks.filter((t) => t.parent_id === taskId);
  }, [taskId, allTasks]);
  const { activeRunsByTaskId: childActiveRuns } = useActiveTaskRunsForTasks(
    children.map((child) => child.id),
    target
  );

  const childrenIds = useMemo(() => children.map((t) => t.id), [children]);

  const dependentIds = useMemo(() => {
    if (!taskId) return [];
    return allTasks
      .filter((t) => t.dependency_ids?.includes(taskId))
      .map((t) => t.id);
  }, [taskId, allTasks]);

  const [fetchedLevels, setFetchedLevels] = useState<
    Record<string, Task["level"]>
  >({});
  // Titles for related tasks (e.g. the parent) fetched alongside their levels
  // when they aren't already in query data — backs the header "under <parent>"
  // crumb.
  const [fetchedTitles, setFetchedTitles] = useState<Record<string, string>>(
    {}
  );
  const taskLevelById = useMemo(() => {
    const map = new Map<string, Task["level"]>();
    for (const t of allTasks) map.set(t.id, t.level);
    for (const [id, level] of Object.entries(fetchedLevels)) {
      if (!map.has(id)) map.set(id, level);
    }
    return map;
  }, [allTasks, fetchedLevels]);
  const getTaskLevel = useCallback(
    (id: string) => taskLevelById.get(id) ?? null,
    [taskLevelById]
  );

  // Parent title for the header "under <parent>" crumb. Prefer query data, fall
  // back to the title fetched alongside relation levels above.
  const parentTitle = useMemo(() => {
    const pid = taskData?.parent_id;
    if (!pid) return null;
    return (
      allTasks.find((t) => t.id === pid)?.title ?? fetchedTitles[pid] ?? null
    );
  }, [taskData?.parent_id, allTasks, fetchedTitles]);

  useEffect(() => {
    if (!taskData) {
      return;
    }
    // Relation IDs come from the detail response. Only the parent title needs
    // a fallback fetch; dependency/dependent IDs render without per-row GETs.
    const relationIds = taskData.parent_id ? [taskData.parent_id] : [];
    const missing = relationIds.filter(
      (id) => !taskLevelById.has(id) && !(id in fetchedLevels)
    );
    if (missing.length === 0) {
      return;
    }
    let cancelled = false;
    void Promise.all(
      missing.map(async (id) => {
        const result = await commands.getTask(id, owner);
        return result.status === "ok"
          ? ([id, result.data.level, result.data.title] as const)
          : null;
      })
    )
      .then((entries) => {
        if (cancelled) return;
        const levelUpdates: Record<string, Task["level"]> = {};
        const titleUpdates: Record<string, string> = {};
        for (const entry of entries) {
          if (!entry) continue;
          levelUpdates[entry[0]] = entry[1];
          titleUpdates[entry[0]] = entry[2];
        }
        if (Object.keys(levelUpdates).length > 0) {
          setFetchedLevels((prev) => ({ ...prev, ...levelUpdates }));
          setFetchedTitles((prev) => ({ ...prev, ...titleUpdates }));
        }
      })
      .catch(() => {
        // The relation lookup is supplementary; the detail panel can render
        // without a parent title when this fallback request fails.
      });
    return () => {
      cancelled = true;
    };
  }, [owner, taskData, taskLevelById, fetchedLevels]);

  const acceptanceCriteria = useMemo(
    () =>
      (taskData?.sections ?? []).filter((s) => s.type === "testing_criterion"),
    [taskData?.sections]
  );

  const humanInputGate = useMemo(() => {
    if (!activeRun) return null;
    return resolveHumanInputGate(activeRun, activeRunExecutions);
  }, [activeRun, activeRunExecutions]);

  const pendingRefetch = useRef<ReturnType<typeof setTimeout> | null>(null);
  const refetchRef = useRef(refetch);
  refetchRef.current = refetch;

  const handleTaskChanged = useCallback(
    (event: { payload: TaskChangedEvent }) => {
      if (!sameProjectScope(event.payload.scope, owner)) return;
      const { task_id, change_type } = event.payload;

      if (task_id !== taskId) return;
      if (pendingRefetch.current) {
        clearTimeout(pendingRefetch.current);
        pendingRefetch.current = null;
      }
      // Complete projections are already applied by the global listener.
      // Deletion/archive and legacy events still need their recovery read.
      if (
        change_type !== "Deleted" &&
        !event.payload.archived &&
        event.payload.task
      )
        return;

      console.debug(
        `[TaskDetailPanel] Received ${change_type} event for task ${task_id.slice(0, 6)}`
      );

      if (change_type === "Deleted") {
        refetchRef.current();
        return;
      }

      pendingRefetch.current = setTimeout(() => {
        refetchRef.current();
        pendingRefetch.current = null;
      }, DEBOUNCE_MS);
    },
    [owner, taskId]
  );

  useEffect(() => {
    if (!taskId) {
      return;
    }

    const unlistenPromise = events.taskChangedEvent.listen(handleTaskChanged);

    return () => {
      unlistenPromise.then((unlisten) => unlisten());

      if (pendingRefetch.current) {
        clearTimeout(pendingRefetch.current);
      }
    };
  }, [taskId, handleTaskChanged]);

  const handleFieldClick = useCallback(
    (fieldName: "title" | "priority" | "level") => {
      if (!taskData) return;

      const fieldMap = {
        title: taskData.title,
        priority: taskData.priority || "",
        level: taskData.level,
      };

      setEditValues((prev) => ({ ...prev, [fieldName]: fieldMap[fieldName] }));
      setEditingField(fieldName);
      setFieldError(null);
    },
    [taskData]
  );

  const handleFieldChange = useCallback(
    (fieldName: "title" | "priority" | "level", value: string) => {
      setEditValues((prev) => ({ ...prev, [fieldName]: value }));
    },
    []
  );

  const handleFieldSave = useCallback(
    async (fieldName: "title" | "priority" | "level") => {
      if (!owner || !taskData?.id) return;

      setIsSubmitting(true);
      setFieldError(null);

      try {
        if (fieldName === "title" && !editValues.title.trim()) {
          setFieldError("Title cannot be empty");
          setIsSubmitting(false);
          return;
        }

        const options = taskUpdateBase(taskData);
        if (fieldName === "title") options.title = editValues.title;
        if (fieldName === "priority")
          options.priority = editValues.priority as string | null;
        if (fieldName === "level") options.level = editValues.level;

        const result = await commands.updateTask(owner, taskData.id, options);

        if (result.status === "error") {
          setFieldError(result.error.message);
        } else {
          setEditingField(null);
          refetch();
        }
      } catch (err) {
        setFieldError(
          err instanceof Error ? err.message : "Failed to save field"
        );
      } finally {
        setIsSubmitting(false);
      }
    },
    [owner, taskData, editValues, refetch]
  );

  const handleKeyDown = useCallback(
    (
      e: React.KeyboardEvent<
        HTMLInputElement | HTMLTextAreaElement | HTMLSelectElement
      >,
      fieldName: "title" | "priority" | "level"
    ) => {
      if (e.key === "Escape") {
        setEditingField(null);
        setFieldError(null);
      } else if (e.key === "Enter" && e.ctrlKey) {
        handleFieldSave(fieldName);
      }
    },
    [handleFieldSave]
  );

  const onUpdateField = useCallback(
    async (field: string, value: string | boolean | string[]) => {
      if (!owner || !taskData?.id) return;

      const options = taskUpdateBase(taskData);

      switch (field) {
        case "description":
          options.description = (value as string) || null;
          break;
        case "tags": {
          const newTags = value as string[];
          const currentTags = taskData.tags ?? [];
          options.add_tags = newTags.filter((t) => !currentTags.includes(t));
          options.remove_tags = currentTags.filter((t) => !newTags.includes(t));
          break;
        }
      }

      const result = await commands.updateTask(owner, taskData.id, options);
      if (result.status === "error") {
        throw new Error(result.error.message);
      }
      refetch();
    },
    [owner, taskData, refetch]
  );

  const handleRunWorkflow = useCallback(async () => {
    if (!taskData?.id) return;
    const maxConcurrency = parseMaxConcurrency(maxConcurrencyInput);
    if (maxConcurrency === undefined) {
      setWorkflowError("Max concurrency must be a positive integer.");
      return;
    }
    setIsRunningWorkflow(true);
    setIsWorkflowRunRequested(true);
    setWorkflowError(null);
    try {
      const result = await commands.runWorkflow(taskData.id, maxConcurrency);
      if (result.status === "error") {
        setWorkflowError(result.error.message);
        setIsWorkflowRunRequested(false);
      } else {
        // Seed the authoritative mutation result while the realtime event
        // updates the task's server-derived run_controls projection.
        upsertTaskRunInQueryCache(result.data);
      }
    } catch (err) {
      setIsWorkflowRunRequested(false);
      setWorkflowError(
        err instanceof Error ? err.message : "Failed to start workflow"
      );
    } finally {
      setIsRunningWorkflow(false);
    }
  }, [maxConcurrencyInput, taskData?.id]);

  const handleStopWorkflow = useCallback(async () => {
    if (!taskData?.id) return;
    setIsStoppingWorkflow(true);
    setWorkflowError(null);
    try {
      const activeRunId = activeRun?.id || null;
      const result = await commands.stopRun({
        task_run_id: activeRunId,
        task_id: activeRunId ? null : taskData.id,
      });
      if (result.status === "error") {
        setWorkflowError(result.error.message);
      } else {
        setIsWorkflowRunRequested(false);
      }
    } catch (err) {
      setWorkflowError(
        err instanceof Error ? err.message : "Failed to stop workflow"
      );
    } finally {
      setIsStoppingWorkflow(false);
    }
  }, [activeRun?.id, taskData?.id]);

  if (!taskId || !owner) {
    return null;
  }

  const priorityIndicator = taskData
    ? getPriorityIndicator(taskData.priority)
    : null;
  const runControlsState = deriveRunControlsState(
    taskData?.run_controls ?? null,
    { hasWorkflow: Boolean(taskLocation.workflowId), activeRun }
  );
  const childBreakdown = deriveHearthStateBreakdown(children, childActiveRuns);
  const hasChildBreakdown = hasHearthStateBreakdown(childBreakdown);
  const runWorkflowDisabled =
    isRunningWorkflow || isWorkflowRunRequested || runControlsState.runDisabled;
  const shouldShowStopWorkflow =
    isWorkflowRunRequested || runControlsState.showStop;
  const stopWorkflowDisabled =
    isStoppingWorkflow ||
    (runControlsState.stopDisabled &&
      !isRunningWorkflow &&
      !isWorkflowRunRequested);
  const isPendingReview = humanInputGate !== null;
  const showMaxConcurrencyInput = Boolean(
    taskLocation.workflowId &&
    !runControlsState.hasActiveRun &&
    !isWorkflowRunRequested
  );

  const deleteConfirmation =
    taskData && isDeleteDialogOpen ? (
      <DeleteConfirmation
        itemType="Task"
        itemName={taskData.title}
        isDeleting={isDeleting}
        error={deleteError}
        onConfirm={confirmDelete}
        onCancel={closeDeleteDialog}
        testId="task-delete-confirmation"
      >
        {childrenIds.length > 0 && (
          <div className="rounded-[var(--radius-md)] border border-[var(--color-line)] bg-[var(--color-bg-3)] p-2.5">
            <p className="mb-2 text-secondary font-medium text-[var(--color-warn)]">
              This task has {childrenIds.length} child task
              {childrenIds.length !== 1 ? "s" : ""}
            </p>
            <SegmentedControl
              ariaLabel="What happens to child tasks"
              options={[
                { value: "delete", label: "Delete all child tasks" },
                { value: "keep", label: "Keep child tasks without parent" },
              ]}
              value={cascade ? "delete" : "keep"}
              onChange={(value) => setCascade(value === "delete")}
              disabled={isDeleting}
            />
          </div>
        )}
      </DeleteConfirmation>
    ) : null;

  const headerControls = taskData ? (
    <>
      {taskLocation.workflowId &&
        !runControlsState.hasActiveRun &&
        !isWorkflowRunRequested && (
          <IconButton
            testId="task-detail-run-button"
            onClick={handleRunWorkflow}
            disabled={runWorkflowDisabled}
            ariaLabel="Run entire workflow"
            title="Run the entire workflow for this task"
          >
            {isRunningWorkflow ? (
              <Spinner className="h-3.5 w-3.5" />
            ) : (
              <PlayIcon />
            )}
            <span className="sr-only">
              {isRunningWorkflow ? "Running..." : "Run Workflow"}
            </span>
          </IconButton>
        )}
      {shouldShowStopWorkflow && (
        <IconButton
          testId="task-detail-stop-button"
          onClick={handleStopWorkflow}
          disabled={stopWorkflowDisabled}
          ariaLabel="Stop running workflow"
          title={
            runControlsState.isStopping
              ? "Cancel the in-flight stop request"
              : "Stop the running orchestrator for this task"
          }
        >
          {isStoppingWorkflow ? (
            <Spinner className="h-3.5 w-3.5" />
          ) : (
            <StopIcon />
          )}
          <span className="sr-only">
            {isStoppingWorkflow
              ? "Stopping..."
              : runControlsState.isStopping
                ? "Cancel orchestration"
                : "Stop"}
          </span>
        </IconButton>
      )}
      <IconButton
        onClick={openDeleteDialog}
        ariaLabel="Delete task"
        title="Delete this task"
        testId="task-detail-delete-button"
      >
        <svg
          className="h-4 w-4"
          fill="none"
          stroke="currentColor"
          viewBox="0 0 24 24"
          aria-hidden="true"
        >
          <path
            strokeLinecap="round"
            strokeLinejoin="round"
            strokeWidth={1.5}
            d="M19 7l-.867 12.142A1 1 0 0116.138 21H7.862a1 1 0 01-1.995-1.858L5 7m5 4v6m4-6v6m1-10V4a1 1 0 00-1-1h-4a1 1 0 00-1 1v3M4 7h16"
          />
        </svg>
      </IconButton>
      {onClose && <span className="t-action-sep" aria-hidden="true" />}
      {onClose && (
        <IconButton onClick={onClose} ariaLabel="Close panel">
          <CloseIcon />
        </IconButton>
      )}
    </>
  ) : null;

  const headerTitle = taskData ? (
    editingField === "title" ? (
      <div className="space-y-2">
        <input
          type="text"
          value={editValues.title}
          onChange={(e) => handleFieldChange("title", e.target.value)}
          onKeyDown={(e) => handleKeyDown(e, "title")}
          onBlur={() => handleFieldSave("title")}
          autoFocus
          disabled={isSubmitting}
          className="w-full rounded-[var(--radius-md)] border border-[var(--color-accent)] bg-[var(--color-bg-1)] px-2 py-1.5 font-sans text-lg font-semibold leading-snug text-[var(--color-fg)] placeholder-[var(--color-fg-faint)] disabled:opacity-50"
          placeholder="Enter title"
        />
        {fieldError && (
          <p className="font-sans text-secondary text-[var(--color-err)]">
            {fieldError}
          </p>
        )}
      </div>
    ) : (
      <h3
        data-panel-title
        onClick={() => handleFieldClick("title")}
        className="cursor-pointer rounded-[var(--radius-sm)] font-sans text-lg font-semibold leading-snug text-[var(--color-fg)] hover:bg-[var(--color-bg-1)]"
      >
        {taskData.title}
      </h3>
    )
  ) : (
    <span className="t-label text-[var(--color-fg-mute)]">Task Details</span>
  );

  const headerMetadata = taskData ? (
    <>
      <IdChip
        id={taskData.id}
        kind="task"
        level={taskData.level}
        testId="task-detail-id"
      />
      {/* Crumb line, per docs/design tasks-v2 detail header (`.dh-crumb`):
          "<id> · <level> · under <parent>". The run/step status lives in the
          hero below, so it isn't repeated here. */}
      <span
        aria-hidden
        className="font-mono text-meta text-[var(--color-fg-faint)]"
      >
        ·
      </span>
      <span
        data-testid="task-detail-level"
        className="font-mono text-meta text-[var(--color-fg-faint)]"
      >
        {taskData.level}
      </span>
      {crossProjectLabel && (
        <>
          <span
            aria-hidden
            className="font-mono text-meta text-[var(--color-fg-faint)]"
          >
            ·
          </span>
          <span
            data-testid="cross-project-indicator"
            className="font-mono text-meta text-[var(--color-accent)]"
          >
            {crossProjectLabel}
          </span>
        </>
      )}
      {taskData.parent_id && parentTitle && (
        <>
          <span
            aria-hidden
            className="font-mono text-meta text-[var(--color-fg-faint)]"
          >
            ·
          </span>
          <span className="font-mono text-meta text-[var(--color-fg-faint)]">
            under{" "}
            <button
              type="button"
              data-testid="task-detail-parent-link"
              onClick={() =>
                taskData.parent_id && onTaskSelect?.(taskData.parent_id)
              }
              className="cursor-pointer font-serif text-secondary italic text-[var(--color-fg-mute)] transition-colors hover:text-[var(--color-fg)]"
            >
              {parentTitle}
            </button>
          </span>
        </>
      )}
      {priorityIndicator && (
        <span
          className={`font-mono text-secondary font-bold ${priorityIndicator.color}`}
          aria-label={priorityIndicator.label}
        >
          {priorityIndicator.glyph}
        </span>
      )}
      {taskLocation.status !== "unassigned" && (
        <>
          <span
            aria-hidden
            className="font-mono text-meta text-[var(--color-fg-faint)]"
          >
            ·
          </span>
          <span
            data-testid="task-detail-location"
            className="font-mono text-meta text-[var(--color-fg-mute)]"
          >
            {(() => {
              const workflow = taskLocationWorkflowLabel(taskLocation);
              const step = formatStepName(
                taskLocationStepLabel(taskLocation),
                "Unavailable"
              );
              // "Backlog › Backlog" reads as a glitch: show a repeat once.
              return locationCrumb(workflow, step);
            })()}
          </span>
        </>
      )}
      {activeRun && (
        <RunChip
          status={activeRun.status}
          small
          data-testid="task-detail-run-status"
          data-run-status={activeRun.status}
        />
      )}
    </>
  ) : null;

  const content = (
    <div className="tasks-v2-detail-shell">
      {/* Header block: title + crumb + hero status read as one accent-tinted
          band with a gradient accent line at the bottom, per docs/design
          tasks-v2.html `.t-detail-head` (the hero lives inside the head). */}
      <div className="t-detail-head">
        <PanelHeader
          title={headerTitle}
          metadata={headerMetadata}
          controls={headerControls}
          className="t-detail-head-bar"
        />
      </div>

      {deleteConfirmation}

      {workflowError && (
        <div
          className="mx-4 mt-2 rounded-[var(--radius-md)] border border-[color-mix(in_oklch,var(--color-err)_30%,transparent)] bg-[var(--color-err-wash)] px-3 py-2 text-secondary text-[var(--color-err)]"
          role="alert"
        >
          {workflowError}
        </div>
      )}

      {isLoading && (
        <div className="flex flex-1 items-center justify-center">
          <div className="flex flex-col items-center gap-3">
            <Spinner className="h-8 w-8" />
            <p className="text-secondary text-[var(--color-fg-mute)]">
              Loading task...
            </p>
          </div>
        </div>
      )}

      {error && !isLoading && (
        <div className="flex flex-1 items-center justify-center p-4">
          <div className="text-center">
            <svg
              className="mx-auto mb-3 h-10 w-10 text-[var(--color-err)]"
              fill="none"
              stroke="currentColor"
              viewBox="0 0 24 24"
              aria-hidden="true"
            >
              <path
                strokeLinecap="round"
                strokeLinejoin="round"
                strokeWidth={1.5}
                d="M12 9v2m0 4h.01m-6.938 4h13.856c1.54 0 2.502-1.667 1.732-3L13.732 4c-.77-1.333-2.694-1.333-3.464 0L3.34 16c-.77 1.333.192 3 1.732 3z"
              />
            </svg>
            <p className="mb-2 text-content font-medium text-[var(--color-fg)]">
              Failed to load task
            </p>
            <p className="rounded-[var(--radius-md)] border border-[color-mix(in_oklch,var(--color-err)_30%,transparent)] bg-[var(--color-err-wash)] px-3 py-2 font-mono text-secondary text-[var(--color-err)]">
              {error}
            </p>
          </div>
        </div>
      )}

      {taskData && !isLoading && !error && (
        <div className="t-detail-body flex-1 overflow-auto">
          {isPendingReview && (
            <ReviewGateBanner
              title={`"${taskData.title}" is waiting on your review`}
              description="Accept to advance the workflow, or reject with feedback to send it back for revision."
              acceptLabel="Accept"
              rejectLabel="Reject"
            />
          )}

          {humanInputGate && (
            <div className="mx-4 mt-3">
              <HumanInputGate
                context={humanInputGate}
                stoppable={runControlsState.stoppable}
                isStopping={isStoppingWorkflow || runControlsState.isStopping}
                onStop={handleStopWorkflow}
              />
            </div>
          )}

          <SectionGroup
            className="accordion"
            label={<SectionLabel>Spec</SectionLabel>}
            defaultOpen
            testId="spec-section-wrapper"
            ariaLabel="Toggle Spec section"
          >
            <SpecSection
              description={taskData.description ?? null}
              sections={taskData.sections ?? []}
              onDescriptionChange={async (value) => {
                await onUpdateField("description", value);
              }}
            />
          </SectionGroup>

          <SectionGroup
            className="accordion"
            label={<SectionLabel>Test Criteria</SectionLabel>}
            defaultOpen={acceptanceCriteria.length > 0}
            testId="criteria-section"
            ariaLabel="Toggle Test Criteria section"
            count={acceptanceCriteria.length}
          >
            <AcceptanceCriteria
              scope={owner}
              criteria={acceptanceCriteria}
              taskId={taskData.id}
            />
          </SectionGroup>

          <SectionGroup
            className="accordion"
            label={<SectionLabel>Children</SectionLabel>}
            defaultOpen={children.length > 0}
            testId="children-section"
            ariaLabel="Toggle Children section"
            count={children.length}
          >
            {hasChildBreakdown && (
              <div className="pt-2" data-testid="task-detail-child-breakdown">
                <StateBreakdown {...childBreakdown} />
              </div>
            )}
            {children.length === 0 ? (
              <p className="py-2 text-secondary italic text-[var(--color-fg-mute)]">
                No child tasks
              </p>
            ) : (
              <div className="space-y-1 py-2">
                {children.map((child) => (
                  <button
                    key={child.id}
                    type="button"
                    onClick={() => onTaskSelect?.(child.id)}
                    className="flex w-full cursor-pointer items-center gap-2 rounded-[var(--radius-sm)] px-2 py-1.5 text-left transition-colors hover:bg-[var(--color-bg-2)]"
                    data-testid={`child-task-${child.id}`}
                  >
                    <IdentityBadge
                      id={child.id}
                      kind="task"
                      level={child.level}
                      copyable={false}
                      testId={`child-task-id-${child.id}`}
                    />
                    <span className="min-w-0 flex-1 truncate text-content text-[var(--color-fg-soft)]">
                      {child.title}
                    </span>
                    <span className="flex-shrink-0">
                      <TaskLocationBadge task={child} target={target} />
                    </span>
                  </button>
                ))}
              </div>
            )}
          </SectionGroup>

          <SectionGroup
            className="accordion"
            label={<SectionLabel>Dependencies</SectionLabel>}
            testId="dependencies-section"
            ariaLabel="Toggle Dependencies section"
            count={
              (taskData.dependency_ids?.length ?? 0) +
              dependentIds.length +
              (taskData.parent_id ? 1 : 0)
            }
          >
            <DependenciesSummary
              parentId={taskData.parent_id ?? null}
              dependsOnIds={taskData.dependency_ids ?? []}
              dependentIds={dependentIds}
              onTaskSelect={onTaskSelect}
              getTaskLevel={getTaskLevel}
            />
          </SectionGroup>

          <SectionGroup
            className="accordion"
            label={<SectionLabel>Code</SectionLabel>}
            testId="code-section"
            ariaLabel="Toggle Code section"
            count={taskData.refs?.length ?? 0}
          >
            <CodeRefsSummary
              codeRefs={taskData.refs ?? []}
              projectRoot={taskData.worktree ?? null}
            />
          </SectionGroup>

          <SectionGroup
            className="accordion"
            label={<SectionLabel>Attachments</SectionLabel>}
            defaultOpen={artifacts.length > 0}
            testId="attachments-section"
            ariaLabel="Toggle Attachments section"
            count={artifacts.length}
          >
            {artifactsLoading ? (
              <p className="py-2 text-secondary text-[var(--color-fg-mute)]">
                Loading attachments…
              </p>
            ) : artifactsError ? (
              <p role="alert" className="py-2 text-secondary text-[var(--color-err)]">
                {artifactsError}
              </p>
            ) : artifacts.length === 0 ? (
              <p className="py-2 text-secondary italic text-[var(--color-fg-mute)]">
                No attachments
              </p>
            ) : (
              <div className="space-y-1 py-2">
                {artifacts.map((artifact) => (
                  <button
                    key={artifact.id}
                    type="button"
                    data-testid={`task-artifact-${artifact.id}`}
                    onClick={() => openArtifact(artifact.id, target)}
                    className="flex w-full items-center gap-2 rounded-[var(--radius-sm)] px-2 py-1.5 text-left hover:bg-[var(--color-bg-2)]"
                  >
                    <span className="min-w-0 flex-1 truncate text-content text-[var(--color-fg-soft)]">
                      {artifact.logical_name ?? artifact.filename}
                    </span>
                    <span className="font-mono text-meta uppercase text-[var(--color-fg-mute)]">
                      {artifact.metadata?.content_kind ?? "raw"}
                    </span>
                  </button>
                ))}
              </div>
            )}
          </SectionGroup>

          <SectionGroup
            className="accordion"
            label={<SectionLabel>Details</SectionLabel>}
            testId="details-section"
            ariaLabel="Toggle Details section"
          >
            <div className="divide-y divide-[var(--color-line)] py-2">
              {(activeRun || showMaxConcurrencyInput) && (
                <div className="py-3">
                  <h4 className="mb-1 t-label text-[var(--color-fg-mute)]">
                    Run settings
                  </h4>
                  <div className="space-y-1">
                    {activeRun && (
                      <DetailRow label="Max concurrency">
                        <span data-testid="task-detail-run-max-concurrency">
                          {activeRun.max_concurrency ?? "global"}
                        </span>
                      </DetailRow>
                    )}
                    {showMaxConcurrencyInput && (
                      <div className="flex items-center justify-between py-2">
                        <label
                          htmlFor="task-detail-max-concurrency"
                          className="t-label text-[var(--color-fg-mute)]"
                          title="Leave blank to use Sacrum's global execution limit"
                          data-testid="task-detail-max-concurrency-label"
                        >
                          Max concurrency
                        </label>
                        <NumberInput
                          id="task-detail-max-concurrency"
                          data-testid="task-detail-max-concurrency"
                          size="compact"
                          min={1}
                          max={2147483647}
                          value={maxConcurrencyInput}
                          onValueChange={setMaxConcurrencyInput}
                          placeholder="∞"
                          aria-label="Maximum concurrency"
                          className="font-mono"
                          disabled={runWorkflowDisabled}
                        />
                      </div>
                    )}
                  </div>
                </div>
              )}

              <div className="py-3">
                <h4 className="mb-1 t-label text-[var(--color-fg-mute)]">
                  Priority
                </h4>
                {editingField === "priority" ? (
                  <div className="space-y-2">
                    <select
                      value={editValues.priority || ""}
                      onChange={(e) =>
                        handleFieldChange("priority", e.target.value)
                      }
                      onKeyDown={(e) => handleKeyDown(e, "priority")}
                      onBlur={() => handleFieldSave("priority")}
                      autoFocus
                      disabled={isSubmitting}
                      className="w-full rounded-[var(--radius-md)] border border-[var(--color-accent)] bg-[var(--color-bg-1)] px-2 py-1.5 text-content text-[var(--color-fg)] disabled:cursor-not-allowed disabled:opacity-50"
                    >
                      <option value="">None</option>
                      <option value="low">Low</option>
                      <option value="medium">Medium</option>
                      <option value="high">High</option>
                      <option value="critical">Critical</option>
                    </select>
                    {fieldError && (
                      <p className="text-secondary text-[var(--color-err)]">
                        {fieldError}
                      </p>
                    )}
                  </div>
                ) : (
                  <p
                    onClick={() => handleFieldClick("priority")}
                    className="cursor-pointer rounded-[var(--radius-sm)] p-2 text-content text-[var(--color-fg-soft)] hover:bg-[var(--color-bg-2)]"
                  >
                    {taskData.priority || "None"}
                  </p>
                )}
              </div>

              <div className="py-3">
                <h4 className="mb-1 t-label text-[var(--color-fg-mute)]">
                  Level
                </h4>
                {editingField === "level" ? (
                  <div className="space-y-2">
                    <div className="flex gap-2">
                      {["epic", "ticket", "task"].map((level) => (
                        <button
                          key={level}
                          type="button"
                          onClick={() => {
                            handleFieldChange("level", level);
                            handleFieldSave("level");
                          }}
                          disabled={isSubmitting}
                          className={`flex-1 cursor-pointer rounded-[var(--radius-md)] px-3 py-1.5 text-content font-medium transition-colors ${
                            editValues.level === level
                              ? "bg-[var(--color-accent)] text-[var(--color-bg)]"
                              : "border border-[var(--color-line-strong)] bg-[var(--color-bg-1)] text-[var(--color-fg-soft)] hover:bg-[var(--color-bg-2)]"
                          } disabled:cursor-not-allowed disabled:opacity-50`}
                        >
                          {level.charAt(0).toUpperCase() + level.slice(1)}
                        </button>
                      ))}
                    </div>
                    {fieldError && (
                      <p className="text-secondary text-[var(--color-err)]">
                        {fieldError}
                      </p>
                    )}
                  </div>
                ) : (
                  <p
                    onClick={() => handleFieldClick("level")}
                    className="cursor-pointer rounded-[var(--radius-sm)] p-2 text-content text-[var(--color-fg-soft)] hover:bg-[var(--color-bg-2)]"
                  >
                    {taskData.level.charAt(0).toUpperCase() +
                      taskData.level.slice(1)}
                  </p>
                )}
              </div>

              <div className="py-3">
                <h4 className="mb-1 t-label text-[var(--color-fg-mute)]">
                  Tags
                </h4>
                <InlineEditField
                  value={(taskData.tags ?? []).join(", ")}
                  placeholder="Click to add tags (comma-separated)"
                  onSave={async (value) => {
                    const tags = value
                      .split(",")
                      .map((t) => t.trim())
                      .filter((t) => t.length > 0);
                    await onUpdateField("tags", tags);
                  }}
                />
              </div>

              <div className="py-3">
                <h4 className="mb-1 t-label text-[var(--color-fg-mute)]">
                  Timeline
                </h4>
                <div className="space-y-1">
                  <DetailRow label="Created">
                    {formatDateTime(taskData.created_at ?? null)}
                  </DetailRow>
                  <DetailRow label="Updated">
                    {formatDateTime(taskData.updated_at ?? null)}
                  </DetailRow>
                  {taskData.started_at && (
                    <DetailRow label="Started">
                      {formatDateTime(taskData.started_at)}
                    </DetailRow>
                  )}
                  {taskData.completed_at && (
                    <DetailRow label="Completed">
                      {formatDateTime(taskData.completed_at)}
                    </DetailRow>
                  )}
                </div>
              </div>

              {taskData.worktree && (
                <div className="py-3">
                  <h4 className="mb-1 t-label text-[var(--color-fg-mute)]">
                    Worktree
                  </h4>
                  <p className="break-all font-mono text-secondary text-[var(--color-fg-soft)]">
                    {taskData.worktree}
                  </p>
                </div>
              )}
            </div>
          </SectionGroup>

          <RunsInChatButton taskId={taskData.id} />
        </div>
      )}
    </div>
  );

  // Floating glass overlay (mirrors the chat / Design inspector), per
  // docs/design/tasks-v2.html `.detail`. The shared FloatingDetailPanel owns the
  // surface, drag/keyboard resize, and focus model; `tasks-v2` scopes the inner
  // content's typography and section styles.
  return (
    <FloatingDetailPanel
      panelId={TASK_DETAIL_PANEL_ID}
      widthStorageKey="task-detail-panel-width"
      closing={closing}
      onExitAnimationEnd={onExitAnimationEnd}
      onClose={onClose}
      isOpen={taskId != null && !closing}
      shouldHandleEscape={() => editingField === null && onClose != null}
      className="tasks-v2 detail-opaque"
      testId="task-detail-panel"
      aboveChat={hasOpenAttachment}
    >
      {target.kind === "project" ? (
        <VtbEntityScopeProvider value={target}>
          {content}
        </VtbEntityScopeProvider>
      ) : (
        content
      )}
    </FloatingDetailPanel>
  );
}
