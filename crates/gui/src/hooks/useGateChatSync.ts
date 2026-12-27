import { useEffect } from "react";
import { commands, events, type LocalChatGateBinding, type ProjectScope, type StepExecution, type TaskRun } from "../bindings";
import { getConnectionGeneration, getSelectedProjectScope } from "../stores/projectSelection";
import { lookupChat, useChatStore } from "../stores/chatStore";
import { deriveGateChatStatus, gateChatBinding, isSameGate } from "../utils/gateChat";
import { resolveHumanInputGate } from "../utils/humanInputGate";
import { fillGateChatEntity } from "./gateChatEntity";
import { refreshGateChat } from "./useGateChat";

const GATE_SYNC_DELAY_MS = 150;

// Reads of one run can overlap. Each change starts its own read, so the latest
// started one is current and an earlier one that answers after it is dropped.
let lastRead = 0;
const shownReads = new Map<string, number>();

function supersedes(runId: string, read: number): boolean {
  if (read < (shownReads.get(runId) ?? 0)) return false;
  shownReads.set(runId, read);
  return true;
}

function gateChatSessionIds(runId: string): string[] {
  return Object.values(useChatStore.getState().sessions)
    .filter((s) => s.gate?.task_run_id === runId)
    .map((s) => s.id);
}

function boundRunIds(): string[] {
  const runIds = new Set<string>();
  for (const s of Object.values(useChatStore.getState().sessions)) {
    if (s.gate) runIds.add(s.gate.task_run_id);
  }
  return [...runIds].sort();
}

function withProjectId(gate: LocalChatGateBinding, run: TaskRun): LocalChatGateBinding {
  const projectId = gate.project_id ?? run.project_id;
  return projectId && !gate.project_id ? { ...gate, project_id: projectId } : gate;
}

function resolveSessionGate(
  sessionId: string,
  run: TaskRun,
  executions: readonly StepExecution[]
) {
  const saved = lookupChat(sessionId)?.gate;
  if (!saved) return saved;
  if (saved.step_id) {
    const updated = withProjectId(saved, run);
    if (updated !== saved) useChatStore.getState().setGateChatBinding(sessionId, updated);
    return updated;
  }

  const execution = executions.find(
    (e) => e.task_run_id === saved.task_run_id && e.id === saved.execution_id && e.step_type === "human_input"
  );
  if (!execution?.step_id) return null;

  const gate = withProjectId(
    { ...saved, step_id: execution.step_id, step_name: execution.step_name },
    run
  );
  useChatStore.getState().setGateChatBinding(sessionId, gate);
  return gate;
}

function syncBoundSession(
  sessionId: string,
  run: TaskRun,
  executions: readonly StepExecution[],
  waitingGate: LocalChatGateBinding | null
): Promise<void> | null {
  const gate = resolveSessionGate(sessionId, run, executions);
  if (!gate) return null;

  const status = deriveGateChatStatus(gate, run, executions);
  useChatStore.getState().setGateChatStatus(sessionId, status);
  const shouldRefresh =
    waitingGate &&
    status?.waitingExecutionId === waitingGate.execution_id &&
    waitingGate.execution_id !== gate.execution_id &&
    isSameGate(waitingGate, gate);
  return shouldRefresh ? refreshGateChat(sessionId, waitingGate) : null;
}

async function readRun(runId: string, scope: ProjectScope | null) {
  const connection = getConnectionGeneration();
  const read = ++lastRead;
  const result = await commands.getTaskRunTrace(runId, scope).catch(() => null);
  if (result?.status !== "ok" || connection !== getConnectionGeneration()) return null;
  const run = result.data.task_runs?.find((c) => c.id === runId);
  return run && supersedes(runId, read) ? { run, executions: result.data.step_executions ?? [] } : null;
}

export async function syncGateChatsForRun(runId: string, scope = getSelectedProjectScope()): Promise<void> {
  if (gateChatSessionIds(runId).length === 0) return;
  const current = await readRun(runId, scope);
  if (!current) return;
  const { run, executions } = current;
  const waitingContext = resolveHumanInputGate(run, executions);
  const waitingGate = waitingContext ? gateChatBinding(waitingContext) : null;

  const refreshes = gateChatSessionIds(runId)
    .map((id) => syncBoundSession(id, run, executions, waitingGate))
    .filter((p): p is Promise<void> => p !== null);
  const links = gateChatSessionIds(runId).map((id) => fillGateChatEntity(id, run));
  await Promise.all([...refreshes, ...links]);
}

export function useGateChatSync() {
  useEffect(() => {
    const timers = new Map<string, ReturnType<typeof setTimeout>>();
    const schedule = (runId: string | null | undefined, scope = getSelectedProjectScope()) => {
      if (!runId || gateChatSessionIds(runId).length === 0) return;
      const pending = timers.get(runId);
      if (pending) clearTimeout(pending);
      timers.set(runId, setTimeout(() => {
        timers.delete(runId);
        void syncGateChatsForRun(runId, scope);
      }, GATE_SYNC_DELAY_MS));
    };

    let knownRuns = boundRunIds();
    for (const run of knownRuns) schedule(run);
    const unsubscribeStore = useChatStore.subscribe(() => {
      const runs = boundRunIds();
      if (runs.join("\n") === knownRuns.join("\n")) return;
      const added = runs.filter((id) => !knownRuns.includes(id));
      knownRuns = runs;
      for (const run of added) schedule(run);
    });
    const onEvent = ({ payload }: { payload: { scope: ProjectScope; task_run_id: string } }) => {
      if (payload.scope.connection_id === getSelectedProjectScope()?.connection_id) {
        schedule(payload.task_run_id, payload.scope);
      }
    };
    const unlistenRuns = events.taskRunChangedEvent.listen(onEvent);
    const unlistenExecutions = events.stepExecutionChangedEvent.listen(onEvent);

    return () => {
      unsubscribeStore();
      void unlistenRuns.then((u) => { u(); });
      void unlistenExecutions.then((u) => { u(); });
      for (const timer of timers.values()) clearTimeout(timer);
      timers.clear();
    };
  }, []);
}
