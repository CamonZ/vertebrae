import { useState, useEffect, useRef, useCallback, useMemo } from "react";
import { useUIStore } from "../../stores/uiStore";
import { sameProjectScope } from "../../stores/projectSelection";
import { sameProjectTarget, SELECTED_PROJECT_TARGET, useProjectQueryTarget, type ProjectTarget } from "../../query/projectTarget";
import { useCrossProjectLabel, VtbEntityScopeProvider } from "../shared/vtbEntityScope";
import type { Artifact, Level, Priority, ProjectScope, Task, TaskChangedEvent, TaskRun } from "../../bindings";
import { commands, events } from "../../bindings";
import { TASK_DETAIL_PANEL_ID } from "../../stores/panels";
import { useTask } from "../../hooks/useTask";
import { useTaskArtifacts } from "../../hooks/useTaskArtifacts";
import { useTaskLocation } from "../../hooks/useTaskLocation";
import { useTasks } from "../../hooks/useTasks";
import { useStepExecution } from "../../hooks/useStepExecution";
import { useActiveTaskRun, useActiveTaskRunsForTasks } from "../../hooks/useTaskRuns";
import { useDeleteTask } from "../../hooks/useDeleteTask";
import { DeleteConfirmation } from "../DeleteConfirmation";
import { Spinner } from "../Spinner";
import { CodeRefsSummary } from "./CodeRefsSummary";
import { RecordSpec } from "./RecordSpec";
import { RunsInChatButton } from "./RunsInChatButton";
import { TaskDetailSummary } from "./TaskDetailSummary";
import { TaskDetailHeader } from "./TaskDetailHeader";
import { TaskRelationsEditor, type RelationKind } from "./TaskRelationsEditor";
import { TaskDetailDetailsSection } from "./TaskDetailDetailsSection";
import { TaskPlacementControl } from "./TaskPlacementControl";
import { TaskPropertyRow, type ParentRef } from "./TaskPropertyRow";
import { deriveRunControlsState, deriveHearthStateBreakdown, isActiveRunStatus } from "../../utils/runState";
import { resolveHumanInputGate } from "../../utils/humanInputGate";
import { HumanInputGate } from "../ChatWindow/run/HumanInputGate";
import { IdentityBadge } from "../shared/EntityId";
import { FloatingDetailPanel, ReviewGateBanner } from "../panels";
import { SectionGroup } from "../molecules/SectionGroup";
import { SegmentedControl } from "../molecules/SegmentedControl";
import { formatStepName } from "../../utils/formatStepName";
import { GroupLabel } from "./FieldLabel";
import { locationCrumb } from "../../utils/locationCrumb";
import { StateBreakdown } from "../shared/HearthPrimitives";
import { taskLocationStepLabel, taskLocationWorkflowLabel } from "../../utils/taskLocation";
import { queryClient, queryKeys, unwrapCommand, upsertTaskRunInQueryCache } from "../../query";

const DEBOUNCE_MS = 100;

interface TaskDetailPanelProps {
  taskId: string | null;
  target?: ProjectTarget;
  onClose?: () => void;
  onTaskSelect?: (taskId: string) => void;
  closing?: boolean;
  onExitAnimationEnd?: (event: { target: EventTarget; currentTarget: EventTarget }) => void;
}

function TaskLocationText({ task, target }: { task: Task; target: ProjectTarget }) {
  const location = useTaskLocation(task, target);
  return (
    <span className="text-meta text-[var(--color-fg-mute)]">
      {locationCrumb(taskLocationWorkflowLabel(location), formatStepName(taskLocationStepLabel(location), "Unavailable"))}
    </span>
  );
}

const taskUpdateBase = (task: Task) => ({
  title: task.title,
  description: task.description ?? null,
  priority: task.priority ?? null,
  add_tags: [] as string[],
  remove_tags: [] as string[],
  level: task.level as string | null,
  archived: null as boolean | null,
  worktree: null as string | null,
});

function parseMaxConcurrency(value: string): number | null | undefined {
  const trimmed = value.trim();
  if (!trimmed) return null;
  if (!/^\d+$/.test(trimmed)) return undefined;
  const parsed = Number(trimmed);
  return Number.isSafeInteger(parsed) && parsed > 0 && parsed <= 2_147_483_647 ? parsed : undefined;
}

function useParentLookup(parentId: string | null | undefined, allTasks: Task[], owner: ProjectScope | null): ParentRef | null {
  const [fetched, setFetched] = useState<Map<string, { level: Level; title: string }>>(() => new Map());
  const levelMap = useMemo(() => {
    const map = new Map<string, Level>(allTasks.map((t) => [t.id, t.level]));
    for (const [id, info] of fetched) if (!map.has(id)) map.set(id, info.level);
    return map;
  }, [allTasks, fetched]);

  useEffect(() => {
    if (!parentId || !owner || levelMap.has(parentId) || fetched.has(parentId)) return;
    let cancelled = false;
    void commands.getTask(parentId, owner).then((res) => {
      if (!cancelled && res.status === "ok") {
        setFetched((prev) => new Map(prev).set(parentId, { level: res.data.level, title: res.data.title }));
      }
    }).catch(() => {});
    return () => { cancelled = true; };
  }, [owner, parentId, levelMap, fetched]);

  if (!parentId) return null;

  const known = allTasks.find((t) => t.id === parentId) ?? fetched.get(parentId);
  return known ? { id: parentId, title: known.title, level: known.level } : null;
}

function useTaskRealtimeRefetch(taskId: string | null, owner: ProjectScope | null, refetch: () => void) {
  const pendingRefetch = useRef<ReturnType<typeof setTimeout> | null>(null);
  const refetchRef = useRef(refetch);
  refetchRef.current = refetch;

  useEffect(() => {
    if (!taskId) return;
    const unlistenPromise = events.taskChangedEvent.listen((event: { payload: TaskChangedEvent }) => {
      if (!sameProjectScope(event.payload.scope, owner) || event.payload.task_id !== taskId) return;
      if (pendingRefetch.current) {
        clearTimeout(pendingRefetch.current);
        pendingRefetch.current = null;
      }
      const { change_type, archived, task } = event.payload;
      if (change_type !== "Deleted" && !archived && task) return;
      if (change_type === "Deleted") {
        refetchRef.current();
        return;
      }
      pendingRefetch.current = setTimeout(() => {
        refetchRef.current();
        pendingRefetch.current = null;
      }, DEBOUNCE_MS);
    });
    return () => {
      void unlistenPromise.then((unlisten) => { unlisten(); });
      if (pendingRefetch.current) clearTimeout(pendingRefetch.current);
    };
  }, [owner, taskId]);
}

function TaskBodySections({
  taskData,
  owner,
  target,
  allTasks,
  childrenTasks,
  childActiveRuns,
  dependentIds,
  artifacts,
  artifactsError,
  onOpenArtifact,
  onNewArtifact,
  onTaskSelect,
  onUpdateDescription,
  onChanged,
}: {
  taskData: Task;
  owner: ProjectScope;
  target: ProjectTarget;
  allTasks: readonly Task[];
  childrenTasks: Task[];
  childActiveRuns: ReadonlyMap<string, TaskRun>;
  dependentIds: string[];
  artifacts: Artifact[];
  artifactsError: string | null;
  onOpenArtifact: (id: string) => void;
  onNewArtifact: () => void;
  onTaskSelect?: ((taskId: string) => void) | undefined;
  onUpdateDescription: (value: string) => Promise<void>;
  onChanged: () => void;
}) {
  const [pickingRelation, setPickingRelation] = useState<RelationKind | null>(null);
  const codeRefs = taskData.refs ?? [];
  const childBreakdown = deriveHearthStateBreakdown(childrenTasks, childActiveRuns);
  const mixedChildStates = Object.values(childBreakdown).filter((count) => count > 0).length > 1;

  return (
    <>
      <div className="px-[var(--s-5)] pb-[var(--s-4)]" data-testid="spec-section-wrapper">
        <RecordSpec
          task={taskData}
          scope={owner}
          onDescriptionChange={onUpdateDescription}
          onSectionsChanged={onChanged}
          moreAddItems={[
            { key: "blocker", label: "Blocker", testId: "relation-add-blockedBy", onSelect: () => { setPickingRelation("blockedBy"); } },
            { key: "blocked-task", label: "Blocked task", testId: "relation-add-blocking", onSelect: () => { setPickingRelation("blocking"); } },
            { key: "artifact", label: "Artifact", testId: "add-artifact", separatorBefore: true, onSelect: onNewArtifact },
          ]}
        >
          <TaskRelationsEditor
            task={taskData}
            scope={owner}
            allTasks={allTasks}
            dependentIds={dependentIds}
            picking={pickingRelation}
            onPickingChange={setPickingRelation}
            onTaskSelect={onTaskSelect}
            onChanged={onChanged}
          />
        </RecordSpec>
      </div>

      {childrenTasks.length > 0 && (
        <SectionGroup className="accordion" label={<GroupLabel count={childrenTasks.length}>Children</GroupLabel>} defaultOpen testId="children-section" ariaLabel="Toggle Children section">
          {mixedChildStates && (
            <div className="pt-2" data-testid="task-detail-child-breakdown">
              <StateBreakdown {...childBreakdown} />
            </div>
          )}
          <div className="space-y-1 py-2">
            {childrenTasks.map((child) => (
              <button
                key={child.id}
                type="button"
                onClick={() => onTaskSelect?.(child.id)}
                className="flex w-full cursor-pointer items-center gap-2 rounded-[var(--radius-md)] px-2 py-1.5 text-left transition-colors hover:bg-[var(--color-bg-2)]"
                data-testid={`child-task-${child.id}`}
              >
                <IdentityBadge id={child.id} taskKey={child.key} kind="task" level={child.level} copyable={false} testId={`child-task-id-${child.id}`} />
                <span className="min-w-0 flex-1 truncate text-content text-[var(--color-fg-soft)]">{child.title}</span>
                <span className="flex-shrink-0"><TaskLocationText task={child} target={target} /></span>
              </button>
            ))}
          </div>
        </SectionGroup>
      )}

      {codeRefs.length > 0 && (
        <SectionGroup className="accordion" label={<GroupLabel count={codeRefs.length}>Code</GroupLabel>} testId="code-section" ariaLabel="Toggle Code section">
          <CodeRefsSummary codeRefs={codeRefs} projectRoot={taskData.worktree ?? null} />
        </SectionGroup>
      )}

      {(artifacts.length > 0 || artifactsError) && (
        <SectionGroup className="accordion" label={<GroupLabel count={artifacts.length}>Attachments</GroupLabel>} defaultOpen testId="attachments-section" ariaLabel="Toggle Attachments section">
          {artifactsError ? (
            <p role="alert" className="py-2 text-secondary text-[var(--color-err)]">{artifactsError}</p>
          ) : (
            <div className="space-y-1 py-2">
              {artifacts.map((artifact) => (
                <button
                  key={artifact.id}
                  type="button"
                  data-testid={`task-artifact-${artifact.id}`}
                  onClick={() => { onOpenArtifact(artifact.id); }}
                  className="flex w-full items-center gap-2 rounded-[var(--radius-md)] px-2 py-1.5 text-left hover:bg-[var(--color-bg-2)]"
                >
                  <span className="min-w-0 flex-1 truncate text-content text-[var(--color-fg-soft)]">
                    {artifact.logical_name ?? artifact.filename}
                  </span>
                  <span className="text-meta text-[var(--color-fg-mute)]">{artifact.metadata?.content_kind ?? "raw"}</span>
                </button>
              ))}
            </div>
          )}
        </SectionGroup>
      )}
    </>
  );
}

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
  const openArtifactSelection = useUIStore((s) => s.project.artifact);
  const openArtifact = useUIStore((s) => s.openArtifact);
  const openArtifactDraft = useUIStore((s) => s.openArtifactDraft);
  const { artifacts, isLoading: artifactsLoading, error: artifactsError } = useTaskArtifacts(taskId, target);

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
    if (isWorkflowRunRequested && activeRun && !isActiveRunStatus(activeRun.status)) setIsWorkflowRunRequested(false);
  }, [activeRun, isWorkflowRunRequested]);
  useEffect(() => {
    setIsWorkflowRunRequested(false);
    setMaxConcurrencyInput("");
  }, [taskId]);

  const waitingExecutionId =
    activeRun?.status === "waiting" ? activeRun.latest_step_execution_id : null;
  const { execution: waitingExecution } = useStepExecution(waitingExecutionId, owner);
  const waitingExecutions = useMemo(
    () => (waitingExecution ? [waitingExecution] : []),
    [waitingExecution]
  );
  const deleteState = useDeleteTask(taskData?.id, onClose ? { onDeleted: onClose, target } : { target });
  const children = useMemo(() => (taskId ? allTasks.filter((t) => t.parent_id === taskId) : []), [taskId, allTasks]);
  const { activeRunsByTaskId: childActiveRuns } = useActiveTaskRunsForTasks(children.map((c) => c.id), target);
  const dependentIds = useMemo(() => (taskId ? allTasks.filter((t) => t.dependency_ids?.includes(taskId)).map((t) => t.id) : []), [taskId, allTasks]);
  const parent = useParentLookup(taskData?.parent_id, allTasks, owner);
  useTaskRealtimeRefetch(taskId, owner, refetch);

  const saveTask = useCallback(async (edit: (options: ReturnType<typeof taskUpdateBase>) => void) => {
    if (!owner || !taskData) return;
    const options = taskUpdateBase(taskData);
    edit(options);
    const result = await commands.updateTask(owner, taskData.id, options);
    if (result.status === "error") throw new Error(result.error.message);
    refetch();
  }, [owner, taskData, refetch]);

  const saveTags = (next: string[]) => saveTask((options) => {
    const current = taskData?.tags ?? [];
    options.add_tags = next.filter((t) => !current.includes(t));
    options.remove_tags = current.filter((t) => !next.includes(t));
  });

  const saveParent = async (parentId: string | null) => {
    if (!owner || !taskData) return;
    await unwrapCommand(parentId ? commands.setParent(owner, taskData.id, parentId) : commands.removeParent(owner, taskData.id));
    refetch();
    void queryClient.invalidateQueries({ queryKey: queryKeys.tasks.lists(owner) });
  };

  const handleRunWorkflow = useCallback(async () => {
    if (!taskData) return;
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
      if (result.status === "error") { setWorkflowError(result.error.message); setIsWorkflowRunRequested(false); }
      else upsertTaskRunInQueryCache(result.data);
    } catch (err) {
      setIsWorkflowRunRequested(false);
      setWorkflowError(err instanceof Error ? err.message : "Failed to start workflow");
    } finally {
      setIsRunningWorkflow(false);
    }
  }, [maxConcurrencyInput, taskData]);

  const handleStopWorkflow = useCallback(async () => {
    if (!taskData) return;
    setIsStoppingWorkflow(true);
    setWorkflowError(null);
    try {
      const activeRunId = activeRun?.id || null;
      const result = await commands.stopRun({ task_run_id: activeRunId, task_id: activeRunId ? null : taskData.id });
      if (result.status === "error") setWorkflowError(result.error.message);
      else setIsWorkflowRunRequested(false);
    } catch (err) {
      setWorkflowError(err instanceof Error ? err.message : "Failed to stop workflow");
    } finally {
      setIsStoppingWorkflow(false);
    }
  }, [activeRun?.id, taskData]);

  if (!taskId || !owner) return null;

  const attachmentsState = artifactsError ? "error" : artifactsLoading ? "loading" : "loaded";
  const hasOpenAttachment =
    !closing &&
    !artifactsError &&
    openArtifactSelection != null &&
    sameProjectTarget(openArtifactSelection.target, target) &&
    (openArtifactSelection.kind === "draft"
      ? openArtifactSelection.taskId === taskId
      : artifacts.some((a) => a.id === openArtifactSelection.id));
  const humanInputGate = activeRun ? resolveHumanInputGate(activeRun, waitingExecutions) : null;
  const runControls = deriveRunControlsState(taskData?.run_controls ?? null, { hasWorkflow: Boolean(taskLocation.workflowId), activeRun });
  const runWorkflowDisabled = isRunningWorkflow || isWorkflowRunRequested || runControls.runDisabled;

  const content = (
    <div className="tasks-v2-detail-shell" data-attachments={attachmentsState}>
      <TaskDetailHeader
        taskData={taskData}
        taskLocation={taskLocation}
        crossProjectLabel={crossProjectLabel}
        onTitleSave={(title) => saveTask((options) => { options.title = title; })}
        runControls={runControls}
        isRunningWorkflow={isRunningWorkflow}
        isWorkflowRunRequested={isWorkflowRunRequested}
        isStoppingWorkflow={isStoppingWorkflow}
        onRunWorkflow={() => { void handleRunWorkflow(); }}
        onStopWorkflow={() => { void handleStopWorkflow(); }}
        onOpenDelete={deleteState.openDeleteDialog}
        onClose={onClose}
      />

      {taskData && <TaskDetailSummary task={taskData} target={target} scope={owner} />}

      {taskData && deleteState.isDeleteDialogOpen && (
        <DeleteConfirmation
          itemType="Task"
          itemName={taskData.title}
          isDeleting={deleteState.isDeleting}
          error={deleteState.deleteError}
          onConfirm={() => { void deleteState.confirmDelete(); }}
          onCancel={deleteState.closeDeleteDialog}
          testId="task-delete-confirmation"
        >
          {children.length > 0 && (
            <div className="rounded-[var(--radius-md)] border border-[var(--color-line)] bg-[var(--color-bg-3)] p-2.5">
              <p className="mb-2 text-secondary font-medium text-[var(--color-warn)]">
                This task has {children.length} child task{children.length !== 1 ? "s" : ""}
              </p>
              <SegmentedControl
                ariaLabel="What happens to child tasks"
                options={[
                  { value: "delete", label: "Delete all child tasks" },
                  { value: "keep", label: "Keep child tasks without parent" },
                ]}
                value={deleteState.cascade ? "delete" : "keep"}
                onChange={(v) => { deleteState.setCascade(v === "delete"); }}
                disabled={deleteState.isDeleting}
              />
            </div>
          )}
        </DeleteConfirmation>
      )}

      {workflowError && (
        <div className="mx-4 mt-2 rounded-[var(--radius-md)] border border-[color-mix(in_oklch,var(--color-err)_30%,transparent)] bg-[var(--color-err-wash)] px-3 py-2 text-secondary text-[var(--color-err)]" role="alert">
          {workflowError}
        </div>
      )}

      {isLoading && (
        <div className="flex flex-1 items-center justify-center">
          <div className="flex flex-col items-center gap-3">
            <Spinner className="h-8 w-8" />
            <p className="text-secondary text-[var(--color-fg-mute)]">Loading task...</p>
          </div>
        </div>
      )}

      {error && !isLoading && (
        <div className="flex flex-1 items-center justify-center p-4">
          <div className="text-center">
            <p className="mb-2 text-content font-medium text-[var(--color-fg)]">Failed to load task</p>
            <p className="rounded-[var(--radius-md)] border border-[color-mix(in_oklch,var(--color-err)_30%,transparent)] bg-[var(--color-err-wash)] px-3 py-2 font-mono text-secondary text-[var(--color-err)]">
              {error}
            </p>
          </div>
        </div>
      )}

      {taskData && !isLoading && !error && (
        <div className="t-detail-body flex-1 overflow-auto">
          <div className="px-[var(--s-5)] pb-[var(--s-4)]">
            <TaskPropertyRow
              values={{ level: taskData.level, priority: taskData.priority ?? null, parent, tags: taskData.tags ?? [] }}
              tasks={allTasks}
              selfId={taskData.id}
              onLevel={(level) => saveTask((options) => { options.level = level; })}
              onPriority={(priority: Priority | null) => saveTask((options) => { options.priority = priority; })}
              onParent={saveParent}
              onTags={saveTags}
              onOpenTask={onTaskSelect}
            />
            <TaskPlacementControl key={taskData.id} task={taskData} subtasks={children} allTasks={allTasks} />
          </div>

          {humanInputGate && (
            <>
              <ReviewGateBanner
                title={`"${taskData.title}" is waiting on your review`}
                description="Accept to advance the workflow, or reject with feedback to send it back for revision."
                acceptLabel="Accept"
                rejectLabel="Reject"
              />
              <div className="mx-4 mt-3">
                <HumanInputGate
                  context={humanInputGate}
                  stoppable={runControls.stoppable}
                  isStopping={isStoppingWorkflow || runControls.isStopping}
                  onStop={() => { void handleStopWorkflow(); }}
                />
              </div>
            </>
          )}

          <TaskBodySections
            taskData={taskData}
            owner={owner}
            target={target}
            allTasks={allTasks}
            childrenTasks={children}
            childActiveRuns={childActiveRuns}
            dependentIds={dependentIds}
            artifacts={artifacts}
            artifactsError={artifactsError}
            onOpenArtifact={(id) => { openArtifact(id, target); }}
            onNewArtifact={() => { openArtifactDraft(taskId, target); }}
            onTaskSelect={onTaskSelect}
            onUpdateDescription={(value) => saveTask((options) => { options.description = value || null; })}
            onChanged={refetch}
          />

          <TaskDetailDetailsSection
            taskData={taskData}
            activeRun={activeRun}
            showMaxConcurrencyInput={Boolean(taskLocation.workflowId && !runControls.hasActiveRun && !isWorkflowRunRequested)}
            maxConcurrencyInput={maxConcurrencyInput}
            onMaxConcurrencyChange={setMaxConcurrencyInput}
            runWorkflowDisabled={runWorkflowDisabled}
          />

          <RunsInChatButton taskId={taskData.id} scope={owner} />
        </div>
      )}
    </div>
  );

  return (
    <FloatingDetailPanel
      panelId={TASK_DETAIL_PANEL_ID}
      paneView={taskId}
      widthStorageKey="task-detail-panel-width"
      closing={closing}
      {...(onExitAnimationEnd ? { onExitAnimationEnd } : {})}
      {...(onClose ? { onClose } : {})}
      isOpen={!closing}
      shouldHandleEscape={() => onClose != null}
      className="tasks-v2"
      testId="task-detail-panel"
      aboveChat={hasOpenAttachment}
    >
      {target.kind === "project" ? <VtbEntityScopeProvider value={target}>{content}</VtbEntityScopeProvider> : content}
    </FloatingDetailPanel>
  );
}
