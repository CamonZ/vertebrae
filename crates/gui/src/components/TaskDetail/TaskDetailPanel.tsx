import { useState, useEffect, useRef, useCallback, useMemo, type KeyboardEvent } from "react";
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
import { useRunTrace } from "../../hooks/useRunTrace";
import { useActiveTaskRun, useActiveTaskRunsForTasks } from "../../hooks/useTaskRuns";
import { useDeleteTask } from "../../hooks/useDeleteTask";
import { DeleteConfirmation } from "../DeleteConfirmation";
import { Spinner } from "../Spinner";
import { AcceptanceCriteria } from "./AcceptanceCriteria";
import { DependenciesSummary } from "./DependenciesSummary";
import { CodeRefsSummary } from "./CodeRefsSummary";
import { SpecSection } from "./SpecSection";
import { RunsInChatButton } from "./RunsInChatButton";
import { TaskDetailHeader, type EditableHeaderField } from "./TaskDetailHeader";
import { TaskDetailDetailsSection } from "./TaskDetailDetailsSection";
import { deriveRunControlsState, deriveHearthStateBreakdown, hasHearthStateBreakdown, isActiveRunStatus } from "../../utils/runState";
import { resolveHumanInputGate } from "../../utils/humanInputGate";
import { HumanInputGate } from "../ChatWindow/run/HumanInputGate";
import { IdentityBadge } from "../shared/EntityId";
import { Text } from "../atoms/Text";
import { FloatingDetailPanel, ReviewGateBanner } from "../panels";
import { SectionGroup } from "../molecules/SectionGroup";
import { SegmentedControl } from "../molecules/SegmentedControl";
import { StatusBadge } from "../molecules/StatusBadge";
import { StateBreakdown } from "../shared/HearthPrimitives";
import { taskLocationStepLabel, taskLocationWorkflowLabel } from "../../utils/taskLocation";
import { upsertTaskRunInQueryCache } from "../../query";

const DEBOUNCE_MS = 100;

interface TaskDetailPanelProps {
  taskId: string | null;
  target?: ProjectTarget;
  onClose?: () => void;
  onTaskSelect?: (taskId: string) => void;
  closing?: boolean;
  onExitAnimationEnd?: (event: { target: EventTarget; currentTarget: EventTarget }) => void;
}

const SectionLabel = ({ children }: { children: string }) => (
  <Text variant="eyebrow" color="tertiary">{children}</Text>
);

function TaskLocationBadge({ task, target }: { task: Task; target: ProjectTarget }) {
  const location = useTaskLocation(task, target);
  return (
    <StatusBadge state={{ kind: "workflow", workflow: taskLocationWorkflowLabel(location), step: taskLocationStepLabel(location) }} />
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

const applyFieldEdit = (task: Task, field: EditableHeaderField, val: string | null) => {
  const options = taskUpdateBase(task);
  if (field === "title") options.title = val ?? "";
  else if (field === "priority") options.priority = (val || null) as Priority | null;
  else options.level = val;
  return options;
};

function parseMaxConcurrency(value: string): number | null | undefined {
  const trimmed = value.trim();
  if (!trimmed) return null;
  if (!/^\d+$/.test(trimmed)) return undefined;
  const parsed = Number(trimmed);
  return Number.isSafeInteger(parsed) && parsed > 0 && parsed <= 2_147_483_647 ? parsed : undefined;
}

function useParentLookup(parentId: string | null | undefined, allTasks: Task[], owner: ProjectScope | null) {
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

  const parentTitle = parentId ? (allTasks.find((t) => t.id === parentId)?.title ?? fetched.get(parentId)?.title ?? null) : null;
  const getTaskLevel = useCallback((id: string) => levelMap.get(id) ?? null, [levelMap]);
  return { parentTitle, getTaskLevel };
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
  childrenTasks,
  childActiveRuns,
  dependentIds,
  artifacts,
  artifactsError,
  onOpenArtifact,
  onTaskSelect,
  getTaskLevel,
  onUpdateDescription,
}: {
  taskData: Task;
  owner: ProjectScope;
  target: ProjectTarget;
  childrenTasks: Task[];
  childActiveRuns: ReadonlyMap<string, TaskRun>;
  dependentIds: string[];
  artifacts: Artifact[];
  artifactsError: string | null;
  onOpenArtifact: (id: string) => void;
  onTaskSelect?: ((taskId: string) => void) | undefined;
  getTaskLevel: (id: string) => Level | null;
  onUpdateDescription: (value: string) => Promise<void>;
}) {
  const criteria = (taskData.sections ?? []).filter((s) => s.type === "testing_criterion");
  const codeRefs = taskData.refs ?? [];
  const depCount = (taskData.dependency_ids?.length ?? 0) + dependentIds.length + (taskData.parent_id ? 1 : 0);
  const childBreakdown = deriveHearthStateBreakdown(childrenTasks, childActiveRuns);

  return (
    <>
      <SectionGroup className="accordion" label={<SectionLabel>Spec</SectionLabel>} defaultOpen testId="spec-section-wrapper" ariaLabel="Toggle Spec section">
        <SpecSection description={taskData.description ?? null} sections={taskData.sections ?? []} onDescriptionChange={onUpdateDescription} />
      </SectionGroup>

      {criteria.length > 0 && (
        <SectionGroup className="accordion" label={<SectionLabel>Test criteria</SectionLabel>} defaultOpen testId="criteria-section" ariaLabel="Toggle Test Criteria section" count={criteria.length}>
          <AcceptanceCriteria scope={owner} criteria={criteria} taskId={taskData.id} />
        </SectionGroup>
      )}

      {childrenTasks.length > 0 && (
        <SectionGroup className="accordion" label={<SectionLabel>Children</SectionLabel>} defaultOpen testId="children-section" ariaLabel="Toggle Children section" count={childrenTasks.length}>
          {hasHearthStateBreakdown(childBreakdown) && (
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
                className="flex w-full cursor-pointer items-center gap-2 rounded-[var(--radius-sm)] px-2 py-1.5 text-left transition-colors hover:bg-[var(--color-bg-2)]"
                data-testid={`child-task-${child.id}`}
              >
                <IdentityBadge id={child.id} kind="task" level={child.level} copyable={false} testId={`child-task-id-${child.id}`} />
                <span className="min-w-0 flex-1 truncate text-content text-[var(--color-fg-soft)]">{child.title}</span>
                <span className="flex-shrink-0"><TaskLocationBadge task={child} target={target} /></span>
              </button>
            ))}
          </div>
        </SectionGroup>
      )}

      {depCount > 0 && (
        <SectionGroup className="accordion" label={<SectionLabel>Dependencies</SectionLabel>} testId="dependencies-section" ariaLabel="Toggle Dependencies section" count={depCount}>
          <DependenciesSummary
            parentId={taskData.parent_id ?? null}
            dependsOnIds={taskData.dependency_ids ?? []}
            dependentIds={dependentIds}
            onTaskSelect={onTaskSelect}
            getTaskLevel={getTaskLevel}
          />
        </SectionGroup>
      )}

      {codeRefs.length > 0 && (
        <SectionGroup className="accordion" label={<SectionLabel>Code</SectionLabel>} testId="code-section" ariaLabel="Toggle Code section" count={codeRefs.length}>
          <CodeRefsSummary codeRefs={codeRefs} projectRoot={taskData.worktree ?? null} />
        </SectionGroup>
      )}

      {(artifacts.length > 0 || artifactsError) && (
        <SectionGroup className="accordion" label={<SectionLabel>Attachments</SectionLabel>} defaultOpen testId="attachments-section" ariaLabel="Toggle Attachments section" count={artifacts.length}>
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
                  className="flex w-full items-center gap-2 rounded-[var(--radius-sm)] px-2 py-1.5 text-left hover:bg-[var(--color-bg-2)]"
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
  const { artifacts, isLoading: artifactsLoading, error: artifactsError } = useTaskArtifacts(taskId, target);

  const [editingField, setEditingField] = useState<EditableHeaderField | null>(null);
  const [editValues, setEditValues] = useState<{ title: string; priority: string | null; level: string }>({ title: "", priority: null, level: "task" });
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
    if (isWorkflowRunRequested && activeRun && !isActiveRunStatus(activeRun.status)) setIsWorkflowRunRequested(false);
  }, [activeRun, isWorkflowRunRequested]);
  useEffect(() => {
    setIsWorkflowRunRequested(false);
    setMaxConcurrencyInput("");
  }, [taskId]);

  const { stepExecutions } = useRunTrace(taskId, activeRun?.status === "waiting" ? activeRun.id : null, { includeExecutionLogs: false, scope: owner });
  const deleteState = useDeleteTask(taskData?.id, onClose ? { onDeleted: onClose, target } : { target });
  const children = useMemo(() => (taskId ? allTasks.filter((t) => t.parent_id === taskId) : []), [taskId, allTasks]);
  const { activeRunsByTaskId: childActiveRuns } = useActiveTaskRunsForTasks(children.map((c) => c.id), target);
  const dependentIds = useMemo(() => (taskId ? allTasks.filter((t) => t.dependency_ids?.includes(taskId)).map((t) => t.id) : []), [taskId, allTasks]);
  const { parentTitle, getTaskLevel } = useParentLookup(taskData?.parent_id, allTasks, owner);
  useTaskRealtimeRefetch(taskId, owner, refetch);

  const handleFieldClick = useCallback((field: EditableHeaderField) => {
    if (!taskData) return;
    const map = { title: taskData.title, priority: taskData.priority || "", level: taskData.level };
    setEditValues((prev) => ({ ...prev, [field]: map[field] }));
    setEditingField(field);
    setFieldError(null);
  }, [taskData]);

  const handleFieldChange = useCallback((field: EditableHeaderField, value: string) => {
    setEditValues((prev) => ({ ...prev, [field]: value }));
  }, []);

  const handleFieldSave = useCallback(async (field: EditableHeaderField, overrideValue?: string) => {
    if (!owner || !taskData) return;
    const nextVal = overrideValue ?? editValues[field];
    if (field === "title" && !(nextVal ?? "").trim()) {
      setFieldError("Title cannot be empty");
      return;
    }
    setIsSubmitting(true);
    setFieldError(null);
    try {
      const result = await commands.updateTask(owner, taskData.id, applyFieldEdit(taskData, field, nextVal));
      if (result.status === "error") setFieldError(result.error.message);
      else { setEditingField(null); refetch(); }
    } catch (err) {
      setFieldError(err instanceof Error ? err.message : "Failed to save field");
    } finally {
      setIsSubmitting(false);
    }
  }, [owner, taskData, editValues, refetch]);

  const handleKeyDown = useCallback((e: KeyboardEvent<HTMLInputElement | HTMLTextAreaElement | HTMLSelectElement>, field: EditableHeaderField) => {
    if (e.key === "Escape") { setEditingField(null); setFieldError(null); }
    else if (e.key === "Enter" && e.ctrlKey) void handleFieldSave(field);
  }, [handleFieldSave]);

  const onUpdateField = useCallback(async (field: "description" | "tags", value: string | string[]) => {
    if (!owner || !taskData) return;
    const options = taskUpdateBase(taskData);
    if (field === "description") options.description = (value as string) || null;
    else {
      const next = value as string[];
      const cur = taskData.tags ?? [];
      options.add_tags = next.filter((t) => !cur.includes(t));
      options.remove_tags = cur.filter((t) => !next.includes(t));
    }
    const result = await commands.updateTask(owner, taskData.id, options);
    if (result.status === "error") throw new Error(result.error.message);
    refetch();
  }, [owner, taskData, refetch]);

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
    artifacts.some((a) => a.id === openArtifactSelection.id);
  const humanInputGate = activeRun ? resolveHumanInputGate(activeRun, stepExecutions) : null;
  const runControls = deriveRunControlsState(taskData?.run_controls ?? null, { hasWorkflow: Boolean(taskLocation.workflowId), activeRun });
  const runWorkflowDisabled = isRunningWorkflow || isWorkflowRunRequested || runControls.runDisabled;

  const content = (
    <div className="tasks-v2-detail-shell" data-attachments={attachmentsState}>
      <TaskDetailHeader
        taskData={taskData}
        taskLocation={taskLocation}
        activeRun={activeRun}
        parentTitle={parentTitle}
        crossProjectLabel={crossProjectLabel}
        editingTitle={editingField === "title"}
        titleDraft={editValues.title}
        fieldError={fieldError}
        isSubmitting={isSubmitting}
        onStartEditTitle={() => { handleFieldClick("title"); }}
        onTitleChange={(v) => { handleFieldChange("title", v); }}
        onTitleKeyDown={(e) => { handleKeyDown(e, "title"); }}
        onTitleSave={() => { void handleFieldSave("title"); }}
        runControls={runControls}
        isRunningWorkflow={isRunningWorkflow}
        isWorkflowRunRequested={isWorkflowRunRequested}
        isStoppingWorkflow={isStoppingWorkflow}
        onRunWorkflow={() => { void handleRunWorkflow(); }}
        onStopWorkflow={() => { void handleStopWorkflow(); }}
        onOpenDelete={deleteState.openDeleteDialog}
        onClose={onClose}
        onTaskSelect={onTaskSelect}
      />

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
            childrenTasks={children}
            childActiveRuns={childActiveRuns}
            dependentIds={dependentIds}
            artifacts={artifacts}
            artifactsError={artifactsError}
            onOpenArtifact={(id) => { openArtifact(id, target); }}
            onTaskSelect={onTaskSelect}
            getTaskLevel={getTaskLevel}
            onUpdateDescription={(value) => onUpdateField("description", value)}
          />

          <TaskDetailDetailsSection
            taskData={taskData}
            activeRun={activeRun}
            showMaxConcurrencyInput={Boolean(taskLocation.workflowId && !runControls.hasActiveRun && !isWorkflowRunRequested)}
            maxConcurrencyInput={maxConcurrencyInput}
            onMaxConcurrencyChange={setMaxConcurrencyInput}
            runWorkflowDisabled={runWorkflowDisabled}
            editingField={editingField}
            editPriority={editValues.priority}
            editLevel={editValues.level}
            fieldError={fieldError}
            isSubmitting={isSubmitting}
            onStartEdit={handleFieldClick}
            onFieldChange={handleFieldChange}
            onFieldSave={(f, v) => { void handleFieldSave(f, v); }}
            onFieldKeyDown={handleKeyDown}
            onUpdateTags={(tags) => onUpdateField("tags", tags)}
          />

          <RunsInChatButton taskId={taskData.id} />
        </div>
      )}
    </div>
  );

  return (
    <FloatingDetailPanel
      panelId={TASK_DETAIL_PANEL_ID}
      widthStorageKey="task-detail-panel-width"
      closing={closing}
      {...(onExitAnimationEnd ? { onExitAnimationEnd } : {})}
      {...(onClose ? { onClose } : {})}
      isOpen={!closing}
      shouldHandleEscape={() => editingField === null && onClose != null}
      className="tasks-v2"
      testId="task-detail-panel"
      aboveChat={hasOpenAttachment}
    >
      {target.kind === "project" ? <VtbEntityScopeProvider value={target}>{content}</VtbEntityScopeProvider> : content}
    </FloatingDetailPanel>
  );
}
