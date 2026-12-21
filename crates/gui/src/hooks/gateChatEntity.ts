import type { AssociationEntity, ProjectScope, TaskRun } from "../bindings";
import { queryClient } from "../query/queryClient";
import { lookupChat, useChatStore } from "../stores/chatStore";
import { getConnectionGeneration, getSelectedProjectScope } from "../stores/projectSelection";
import { linkRunEntity, needsRunEntity, readRecord } from "../utils/chatAssociation/state";
import { taskDetailQueryOptions } from "./useTask";

function runScope(run: TaskRun): ProjectScope | null {
  const selected = getSelectedProjectScope();

  return selected && { connection_id: selected.connection_id, project_id: run.project_id };
}

export async function loadRunEntity(run: TaskRun, association: unknown): Promise<AssociationEntity | null> {
  if (!needsRunEntity(readRecord(association), run.task_id)) return null;

  try {
    const { id, title, level } = await queryClient.fetchQuery(taskDetailQueryOptions(runScope(run), run.task_id));
    return { id, title, level };
  } catch (error) {
    console.warn("[gate_chat] could not load the run's entity", { taskId: run.task_id, error });
    return null;
  }
}

export function linkGateChat(sessionId: string, run: TaskRun, entity: AssociationEntity | null): void {
  const record = readRecord(lookupChat(sessionId)?.association);
  const linked = linkRunEntity(record, run.task_id, entity);

  if (linked !== record) useChatStore.getState().setSessionAssociation(sessionId, linked);
}

export async function fillGateChatEntity(sessionId: string, run: TaskRun): Promise<void> {
  const generation = getConnectionGeneration();
  const session = lookupChat(sessionId);
  if (!session || !needsRunEntity(readRecord(session.association), run.task_id)) return;

  const entity = await loadRunEntity(run, session.association);
  const stillBound = lookupChat(sessionId)?.gate?.task_run_id === run.id;
  if (stillBound && generation === getConnectionGeneration()) linkGateChat(sessionId, run, entity);
}
