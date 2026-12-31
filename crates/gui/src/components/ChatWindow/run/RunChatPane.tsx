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
  useLayoutEffect,
  useMemo,
  useRef,
  useState,
  type ReactNode,
} from "react";
import { commands, type TaskRun } from "../../../bindings";
import { useTask } from "../../../hooks";
import { useRunLocations } from "../../../hooks/useRunLocations";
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
import { RunScrollAnchor } from "./RunScrollAnchor";
import { usePaneFind } from "../usePaneFind";
import { ThreadFindContext } from "../../thread/find";
import { findThread, markRepeatedSteps } from "./runThreads";

export interface RunPaneWindowProps {
  pane: RunChatPane;
  focusPane: (paneId: string) => void;
  closeChatPanel: () => void;
  /** Registers this pane's find opener for ⌘F. */
  registerFind?: (paneId: string, openFind: (() => boolean) | null) => void;
}

/** Px from the bottom within which new output keeps the view pinned. */
const PIN_THRESHOLD = 48;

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

  const threads = useMemo<ThreadModel[]>(
    () =>
      run
        ? markRepeatedSteps(runToThreads({ taskRun: run, stepExecutions, logsByExecutionId }), stepExecutions)
        : [],
    [run, stepExecutions, logsByExecutionId]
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

  const [showTimestamps, setShowTimestamps] = useState(false);
  const [selectedEvt, setSelectedEvt] = useState<string | null>(null);
  const scrollRef = useRef<HTMLDivElement | null>(null);

  const find = usePaneFind(scrollRef);
  useEffect(() => {
    if (!registerFind) return;
    registerFind(pane.id, find.openFind);
    return () => { registerFind(pane.id, null); };
  }, [registerFind, pane.id, find.openFind]);

  const registerRef = useCallback((id: string, el: HTMLElement | null) => {
    if (el) el.setAttribute("data-thread-id", id);
  }, []);

  // Keep a live run pinned to its tail while the reader is at the bottom.
  const lastTop = useRef(0);
  const pinnedRef = useRef(true);
  useLayoutEffect(() => {
    const el = scrollRef.current;
    if (!el) return;
    const follow = () => {
      if (!pinnedRef.current) return;
      el.scrollTop = el.scrollHeight;
      lastTop.current = el.scrollTop;
    };
    follow();
    if (typeof ResizeObserver === "undefined") return;
    const observer = new ResizeObserver(follow);
    observer.observe(el);
    if (el.lastElementChild) observer.observe(el.lastElementChild);
    return () => { observer.disconnect(); };
  }, [shownThreads]);

  // Deep links can point outside the initial bounded page.
  const handledScrollNonce = useRef<number | null>(null);
  useEffect(() => {
    if (!scrollRequest || handledScrollNonce.current === scrollRequest.nonce)
      return;
    const el = scrollRef.current;
    const target = el?.querySelector<HTMLElement>(
      `[data-thread-id="${CSS.escape(scrollRequest.threadId)}"]`
    );
    if (!el) return;
    if (!target) {
      if (history.hasMore && !history.busy && !history.failure) history.older();
      return;
    }
    handledScrollNonce.current = scrollRequest.nonce;
    pinnedRef.current = false;
    setSelectedEvt(scrollRequest.threadId);
    el.scrollTop +=
      target.getBoundingClientRect().top - el.getBoundingClientRect().top - 16;
  }, [scrollRequest, shownThreads, history]);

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
            <span>
              {history.hasMore && "Loaded "}{rollups.totalAttempts}{" "}
              {rollups.totalAttempts === 1 ? "step" : "steps"}
            </span>
            {location && (
              <span className="font-sans" title={`Location ${location.id}`} data-testid="run-pane-location">
                on {location.label}
              </span>
            )}
            <TaskWorkLink locationId={run?.actual_location_id} projectId={scope?.project_id} taskId={taskId} />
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
        {find.bar}
        <div
          {...paneAttributes("chat-transcript", runId)}
          {...paneEntry}
          ref={scrollRef}
          className="min-h-0 flex-1 overflow-x-hidden overflow-y-auto p-4"
          data-testid="run-pane-scroll"
          onScroll={(event) => {
            const el = event.currentTarget;
            const upward = el.scrollTop < lastTop.current;
            lastTop.current = el.scrollTop;
            if (upward && el.scrollTop < 120 && history.hasMore && !history.busy && !error) history.older();
            pinnedRef.current =
              el.scrollHeight - el.scrollTop - el.clientHeight < PIN_THRESHOLD;
          }}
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
