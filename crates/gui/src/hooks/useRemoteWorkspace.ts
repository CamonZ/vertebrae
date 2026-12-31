import {
  commands,
  type WorkspaceReadOperation,
  type WorkspaceReadOutcome,
  type WorkspaceReadTarget,
} from "../bindings";
import {
  useDaemonQuery,
  type DaemonReadResult,
} from "../daemons/useDaemonQuery";
import { queryKeys, unwrapCommand } from "../query";

export interface RemoteWorkspaceRead {
  outcome: WorkspaceReadOutcome;
  readAt: string;
}

/**
 * A task's changes or conversations as the location that owns it has them.
 *
 * Nothing local stands in for the answer: a read that fails has no data, or
 * keeps what the same location answered before. Leaving cancels the read and
 * forgets the answer.
 */
export function useRemoteWorkspace(
  target: WorkspaceReadTarget,
  operation: WorkspaceReadOperation
): DaemonReadResult<RemoteWorkspaceRead> {
  return useDaemonQuery({
    queryKey: (connectionId) =>
      queryKeys.daemons.remoteWorkspace(connectionId, target, operation),
    gcTime: 0,
    invoke: (captured, { signal }) =>
      unwrapCommand(
        commands.readRemoteWorkspace(captured, target, operation, signal)
      ),
    project: ({ answer }) => ({
      outcome: answer.outcome,
      readAt: new Date().toISOString(),
    }),
  });
}
