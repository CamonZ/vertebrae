/**
 * RunChatPane — a durable TaskRun rendered read-only inside a chat pane.
 *
 * Data comes from bounded run log pages and renders as a single transcript
 * with inline execution markers. There is no composer and no ChatSession: a
 * waiting human_input gate shows its gate card instead.
 */

import { paneAttributes, paneEntry } from "../../../panes/paneAttributes";
import {
  memo,
  useCallback,
  useEffect,
  useId,
  useMemo,
  useState,
  type ReactNode,
} from "react";
import { commands, type TaskRun } from "../../../bindings";
import { useTask } from "../../../hooks";
import { useRunLocations } from "../../../hooks/useRunLocations";
import { paneConversation } from "../../../chat/conversation";
import { runNavigation } from "../../../chat/runNavigation";
import { useRunHistory } from "../../../hooks/useRunHistory";
import { useRunLogHistory } from "../../../hooks/useRunLogHistory";
import { useSelectedProjectScope, useConnectionGeneration } from "../../../stores/projectSelection";
import type { ProjectScope } from "../../../bindings";
import { resolveGateInChat } from "../../../hooks/useGateChat";
import { useChatStore, type RunChatPane } from "../../../stores/chatStore";
import { computeExecutionRollups, formatTokenCount } from "../../../utils";
import { formatDurationMs } from "../../../utils/formatDuration";
import { resolveHumanInputGate } from "../../../utils/humanInputGate";
import type { HumanInputGateContext } from "../../../utils/humanInputGate";
import { isActiveRunStatus, runStatusLabel } from "../../../utils/runState";
import { TaskWorkLink } from "../../Daemons/TaskWorkLink";
import { formatEntityId, IdentityBadge } from "../../shared/EntityId";
import { IdChip } from "../../shared/HearthPrimitives";
import { EventLog, RunConversation, runToThreads } from "../../thread";
import type { Thread as ThreadModel } from "../../thread/types";
import { PaneControls, SvgIcon, useWorkspaceActions, type HeaderAction } from "../ChatHeader";
import { HumanInputGate } from "./HumanInputGate";
import { RunArtifactsMenu } from "./RunArtifactsMenu";
import { StepArtifactsMenu } from "./StepArtifactsMenu";
import { RunScrollAnchor } from "./RunScrollAnchor";
import { usePaneFind } from "../usePaneFind";
import { ThreadFindContext } from "../../thread/find";
import { Icon } from "../../atoms/Icon";
import { ariaKeyShortcut, matchesExactChatShortcut, RUN_BACK_SHORTCUT, shortcutTooltip } from "../chatShortcuts";
import { RunSteps } from "./RunSteps";
import { findThread, markRepeatedSteps, visitTranscript } from "./runThreads";
import { visitNames } from "./visitNames";
import { useRunScroll } from "./useRunScroll";

export interface RunPaneWindowProps {
  pane: RunChatPane;
  focusPane: (paneId: string) => void;
  closeChatPanel: () => void;
  /** Registers this pane's find opener for ⌘F. */
  registerFind?: (paneId: string, openFind: (() => boolean) | null) => void;
}

const NO_VISITS: readonly string[] = [];

/**
 * The run's header dot, on the shared chat dot treatment: glow only while
 * the run is active, a flat err dot when it failed, muted otherwise. No dot
 * while the run is loading.
 */
function RunStatusDot({ run }: { run: TaskRun | null }) {
  if (!run) return null;
  const tone =
    run.status === "failed"
      ? "err"
      : isActiveRunStatus(run.status)
        ? "ok"
        : "mute";
  const label = `Run status: ${run.status}`;
  return (
    <span
      role="img"
      aria-label={label}
      title={label}
      className="chat-attention-dot"
      data-tone={tone}
      data-testid="run-pane-status-dot"
    />
  );
}

/** Steps without logs are only counted once the run's `total` is known. */
function stepCount(loaded: number, total: number | undefined, hasMore: boolean) {
  const count = total ?? loaded;
  const steps = `${String(count)} ${count === 1 ? "step" : "steps"}`;
  if (total === undefined) return hasMore ? `Loaded ${steps}` : `${steps} with logs`;
  return hasMore ? `Loaded ${String(loaded)} of ${steps}` : steps;
}

export const RunPaneWindow = memo(function RunPaneWindow(props: RunPaneWindowProps) {
  const selected = useSelectedProjectScope();
  const scope = props.pane.scope ?? selected;
  const generation = useConnectionGeneration();
  const key = JSON.stringify([generation, scope?.connection_id, scope?.project_id, props.pane.taskId, props.pane.runId]);
  return <RunContent key={key} {...props} scope={scope} />;
});

function RunContent({
  scope,
  pane,
  focusPane,
  closeChatPanel,
  registerFind,
}: RunPaneWindowProps & { scope: ProjectScope | null }) {
  const { taskId, runId, focusThreadId, scrollRequest } = pane;
  const { task } = useTask(taskId, pane.scope);
  const history = useRunLogHistory(taskId, runId, scope);
  const { run, stepExecutions, logsByExecutionId, logBucketsByExecutionId } = history;

  const { visitId, trail, stepsOpen } = runNavigation(pane);
  const conversation = useMemo(() => {
    const shown = focusThreadId ? null : paneConversation(pane, scope);
    return shown?.kind === "automated" ? shown : null;
  }, [focusThreadId, pane, scope]);
  const shownSteps = stepsOpen ? conversation : null;
  const runHistory = useRunHistory(visitId ? conversation : shownSteps);
  const visits = runHistory.status === "ready" ? runHistory.data.visits : null;
  const visitIds = useMemo(
    () => visits?.map(({ execution }) => execution.id) ?? NO_VISITS,
    [visits]
  );

  const isVisitGone = visitId !== null && visits !== null && !visitIds.includes(visitId);

  const names = useMemo(
    () => visits && visitNames(visits.map(({ execution }) => execution)),
    [visits]
  );

  const threads = useMemo<ThreadModel[]>(
    () =>
      run
        ? markRepeatedSteps(runToThreads({ taskRun: run, stepExecutions, logsByExecutionId }), stepExecutions, names)
        : [],
    [run, stepExecutions, logsByExecutionId, names]
  );
  const focused = useMemo(
    () => (focusThreadId ? findThread(threads, focusThreadId) : null),
    [threads, focusThreadId]
  );
  const shownThreads = useMemo(
    () => (focusThreadId ? (focused ? [focused] : []) : threads),
    [focusThreadId, focused, threads]
  );

  const locate = useRunLocations(scope?.connection_id ?? null);
  const location = run && locate(run);

  const rollups = useMemo(
    () => computeExecutionRollups(stepExecutions, logBucketsByExecutionId),
    [stepExecutions, logBucketsByExecutionId]
  );

  const humanInputGate = useMemo(() => {
    if (focusThreadId || !run || run.status !== "waiting") return null;
    return resolveHumanInputGate(run, history.gate ? [history.gate] : stepExecutions);
  }, [focusThreadId, run, stepExecutions, history.gate]);

  const stoppable = task?.run_controls?.stoppable === true;
  const [isStopping, setIsStopping] = useState(false);
  const stopRun = useCallback(async () => {
    setIsStopping(true);
    try {
      await commands.stopRun({ task_run_id: runId, task_id: null });
    } finally {
      setIsStopping(false);
    }
  }, [runId]);

  // Resolve opens the bound gate chat beside this run immediately, before kickoff completes.
  const resolveInChat = useCallback(
    async (context: HumanInputGateContext) => {
      const showBeside = (sessionId: string) => {
        useChatStore.getState().showSessionBesideRunPane(sessionId, pane);
      };
      const sessionId = await resolveGateInChat(context, { onSessionOpened: showBeside });
      if (sessionId) showBeside(sessionId);
    },
    [pane]
  );

  const openSubagent = useCallback(
    (thread: ThreadModel) => {
      useChatStore
        .getState()
        .openRunPane({
          taskId,
          runId,
          scope,
          focusThreadId: thread.id,
        });
    },
    [taskId, runId, scope]
  );

  // A focused subagent is part of a step, so it has no evidence of its own.
  const renderStepActions = useCallback(
    (executionId: string) =>
      scope && !focusThreadId && (
        <StepArtifactsMenu scope={scope} runId={runId} executionId={executionId} />
      ),
    [scope, runId, focusThreadId]
  );

  const [showTimestamps, setShowTimestamps] = useState(false);
  const [selectedEvt, setSelectedEvt] = useState<string | null>(null);
  const registerRef = useCallback((id: string, el: HTMLElement | null) => {
    if (el) el.setAttribute("data-thread-id", id);
  }, []);

  const { scrollRef, pinnedRef, onScroll, onWheel, reading } = useRunScroll({
    threads: shownThreads,
    visitIds,
    history,
    request: scrollRequest,
    onArrive: setSelectedEvt,
  });

  const find = usePaneFind(scrollRef);
  useEffect(() => {
    if (!registerFind) return;
    registerFind(pane.id, find.openFind);
    return () => { registerFind(pane.id, null); };
  }, [registerFind, pane.id, find.openFind]);

  const { goToRunPlace, goBackInRunPane, setRunStepsOpen } = useChatStore.getState();
  const canGoBack = trail.length > 0;
  const stepsId = useId();
  const openSteps = (opener: HTMLElement) => {
    // WebKit leaves a clicked button unfocused, and the panel takes focus from its opener.
    opener.focus();
    setRunStepsOpen(pane.id, true, reading());
  };
  const closeSteps = () => {
    setRunStepsOpen(pane.id, false, reading());
    scrollRef.current?.focus({ preventScroll: true });
  };

  const taskDisplayId = formatEntityId(taskId, { taskKey: task?.key });
  const title = focusThreadId
    ? `${focused?.label ?? "Subagent"} · ${task?.title ?? taskDisplayId}`
    : (task?.title ?? taskDisplayId);
  const error = history.failure;
  const workspaceActions = useWorkspaceActions();

  const leading: HeaderAction[] = [
    {
      key: "timestamps",
      title: showTimestamps ? "Hide timestamps" : "Show timestamps",
      ariaLabel: "Timestamps",
      onClick: () => { setShowTimestamps((shown) => !shown); },
      show: true,
      pressed: showTimestamps,
      testId: "run-pane-timestamps",
      icon: (
        <SvgIcon size="h-3.5 w-3.5">
          <circle cx="12" cy="12" r="8" strokeWidth={2} />
          <path strokeLinecap="round" strokeWidth={2} d="M12 8v4l2.5 2.5" />
        </SvgIcon>
      ),
    },
    ...workspaceActions,
  ];

  const mode = showTimestamps ? "timed" : "bare";
  let body: ReactNode;
  if (error && !run) {
    body = (
      <div
        data-testid="run-pane-error"
        className="m-4 rounded-[var(--radius-md)] border border-[var(--color-err)]/40 bg-[var(--color-err-wash)] p-4 text-content text-[var(--color-err)]"
      >
        Failed to load run: {error} <button type="button" onClick={history.retry}>Retry</button>
      </div>
    );
  } else if (!run && shownThreads.length === 0) {
    body = (
      <div
        data-testid="run-pane-loading"
        className="flex h-full items-center justify-center p-8 text-content text-[var(--color-fg-mute)]"
      >
        Loading run…
      </div>
    );
  } else if (shownThreads.length === 0) {
    body = (
      <div
        data-testid="run-pane-empty"
        className="p-8 text-center text-content text-[var(--color-fg-mute)]"
      >
        {focusThreadId
          ? "This subagent is no longer part of the run."
          : "No conversation yet for this run."}
      </div>
    );
  } else {
    body = (
      <ThreadFindContext.Provider value={find.findQuery}>
        <EventLog mode={mode}>
          <RunConversation
            runId={runId}
            executions={shownThreads}
            mode={mode}
            reveal="deep"
            selectedEvt={selectedEvt}
            onSelect={setSelectedEvt}
            registerRef={registerRef}
            renderStepActions={renderStepActions}
            onFocus={openSubagent}
          />
        </EventLog>
      </ThreadFindContext.Provider>
    );
  }

  return (
    <section
      className="hc-chat-pane"
      data-testid="chat-pane"
      data-pane-kind="run"
      aria-label={title}
      tabIndex={0}
      onMouseDownCapture={() => { focusPane(pane.id); }}
      onKeyDown={(event) => {
        if (canGoBack && matchesExactChatShortcut(event, RUN_BACK_SHORTCUT)) {
          event.preventDefault();
          goBackInRunPane(pane.id);
          return;
        }
        if (event.target !== event.currentTarget) return;
        if (event.key !== "Enter" && event.key !== " ") return;
        event.preventDefault();
        focusPane(pane.id);
      }}
    >
      <div
        className="flex h-full min-h-0 flex-col"
        data-testid="run-pane"
        data-run-id={runId}
        data-run-status={run?.status ?? ""}
      >
        <div className="hc-head">
          <div className="hc-head-top">
            {canGoBack && (
              <button
                type="button"
                className="hc-ctrl"
                aria-label="Back"
                aria-keyshortcuts={ariaKeyShortcut(RUN_BACK_SHORTCUT)}
                title={shortcutTooltip(RUN_BACK_SHORTCUT.label, RUN_BACK_SHORTCUT)}
                data-testid="run-pane-back"
                onClick={() => { goBackInRunPane(pane.id); }}
              >
                <Icon size="sm"><path d="M19 12H5m6-6-6 6 6 6" /></Icon>
              </button>
            )}
            <div className="hc-title">
              <span className="label" data-testid="run-pane-title">
                {title}
              </span>
              <IdChip
                id={taskId}
                taskKey={task?.key}
                kind="task"
                level={task?.level ?? null}
                className="hc-entity-id"
                testId="run-pane-task-id"
              />
              <RunStatusDot run={run} />
            </div>
            <PaneControls leading={leading} onClosePanel={closeChatPanel} />
          </div>
          <div
            className="flex flex-wrap items-center gap-x-2 gap-y-1 px-1 pt-1 font-mono text-meta text-[var(--color-fg-mute)]"
            data-testid="run-pane-meta"
          >
            <span className="font-sans">
              {run ? runStatusLabel(run.status) : "Run"}
            </span>
            <IdentityBadge
              id={runId}
              kind="task run"
              className="px-1 text-fg-soft"
              testId="run-pane-run-id"
            />
            {conversation && (
              <button
                type="button"
                className="run-meta-trigger"
                aria-expanded={stepsOpen}
                aria-controls={stepsId}
                data-testid="run-pane-steps"
                onClick={(event) => { if (stepsOpen) closeSteps(); else openSteps(event.currentTarget); }}
              >
                Runs and steps
                <Icon size="xs"><path d={stepsOpen ? "m6 15 6-6 6 6" : "m6 9 6 6 6-6"} /></Icon>
              </button>
            )}
            <span>{stepCount(rollups.totalAttempts, visits?.length, history.hasMore)}</span>
            {location && (
              <span className="font-sans" title={`Location ${location.id}`} data-testid="run-pane-location">
                on {location.label}
              </span>
            )}
            <TaskWorkLink locationId={run?.actual_location_id} projectId={scope?.project_id} taskId={taskId} reading={reading} />
            <RunArtifactsMenu runId={runId} scope={scope} />
            {rollups.totalWallTimeMs > 0 && (
              <span>{formatDurationMs(rollups.totalWallTimeMs)}</span>
            )}
            {rollups.totalTokens > 0 && (
              <span title={`${formatTokenCount(rollups.totalTokens)} tokens`}>
                <span data-testid="run-pane-tokens-raw">
                  {formatTokenCount(rollups.rawInputTokens)} raw
                </span>
                {" · "}
                <span data-testid="run-pane-tokens-cache">
                  {formatTokenCount(rollups.cacheReadTokens)} cache
                </span>
                {" · "}
                <span data-testid="run-pane-tokens-output">
                  {formatTokenCount(rollups.outputTokens)} out
                </span>
              </span>
            )}
            {rollups.totalCost > 0 && (
              <span>${rollups.totalCost.toFixed(2)}</span>
            )}
          </div>
        </div>
        {isVisitGone && (
          <p role="status" className="px-4 py-2 text-secondary text-[var(--color-warn)]">
            The step you were viewing is no longer part of this run.
          </p>
        )}
        {find.bar}
        <div className="run-steps-host" data-steps-open={shownSteps ? "" : undefined}>
          <div
            {...paneAttributes("chat-transcript", runId)}
            {...paneEntry}
            ref={scrollRef}
            className="min-h-0 flex-1 overflow-x-hidden overflow-y-auto p-4"
            data-testid="run-pane-scroll"
            onScroll={onScroll}
            onWheel={onWheel}
          >
            <RunScrollAnchor
              viewport={scrollRef}
              pinned={pinnedRef}
              threads={shownThreads}
              oldestLogId={history.oldestLogId}
            >
              {run && (error || history.hasMore) && (
                <div className="h-8 text-center text-content text-[var(--color-fg-mute)]">
                  {error && <span role="alert">{error} </span>}
                  <button type="button" disabled={history.busy} onClick={() => {
                    pinnedRef.current = false;
                    if (error) history.retry();
                    else history.older();
                  }}>
                    {error ? "Retry" : history.busy ? "Loading…" : "Load older logs"}
                  </button>
                </div>
              )}
              {history.oversized > 0 && (
                <div role="status">{history.oversized} oversized log entries omitted by the server.</div>
              )}
              {body}
            </RunScrollAnchor>
          </div>
          {shownSteps && (
            <RunSteps
              id={stepsId}
              conversation={shownSteps}
              history={runHistory}
              visitId={visitId}
              transcriptOf={(id) => visitTranscript(id, visitIds, threads, history.hasMore)}
              onGo={(place) => { goToRunPlace(pane.id, place, reading()); }}
              onClose={closeSteps}
            />
          )}
        </div>
        {humanInputGate && (
          <div {...paneAttributes("chat-composer", runId)} className="border-t border-[var(--color-line)] p-3">
            <HumanInputGate
              context={humanInputGate}
              stoppable={stoppable}
              isStopping={isStopping}
              onStop={() => void stopRun()}
              onResolve={resolveInChat}
            />
          </div>
        )}
      </div>
    </section>
  );
}
