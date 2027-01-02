import { useMutation } from "@tanstack/react-query";
import {
  commands,
  type PlacementPolicy,
  type ProjectPlacement,
  type RepositoryChange,
  type RequirementsDraft,
  type RequirementsPreview,
  type RequirementsSaved,
} from "../bindings";
import { assertCurrentDaemonSnapshot } from "../daemons/errors";
import {
  useDaemonQuery,
  type DaemonReadResult,
} from "../daemons/useDaemonQuery";
import { queryClient, queryKeys, unwrapCommand } from "../query";

/** Sacrum does not announce what machines report. */
const REFRESH_MS = 15_000;

const requirementsKey = (connectionId: string) => [
  ...queryKeys.daemons.all(connectionId),
  "requirements",
];

/** What a project requires, what is enforced, and its declared repositories. */
export function useProjectPlacement(
  projectId: string
): DaemonReadResult<ProjectPlacement> {
  return useDaemonQuery({
    queryKey: (connectionId) => [
      ...requirementsKey(connectionId),
      "project",
      projectId,
    ],
    invoke: (captured) =>
      unwrapCommand(commands.getProjectPlacement(captured, projectId)),
    project: (snapshot) => snapshot.placement,
  });
}

const NO_ADDITIONS: PlacementPolicy = {
  repository_ids: [],
  requirements: [],
  resources: [],
};

/** What a ticket requires beyond its project. Null asks for no ticket. */
export function useTaskAdditions(
  taskId: string | null
): DaemonReadResult<PlacementPolicy> {
  return useDaemonQuery({
    queryKey: (connectionId) => [
      ...requirementsKey(connectionId),
      "task",
      taskId,
    ],
    enabled: taskId !== null,
    invoke: (captured) =>
      unwrapCommand(commands.getTaskPlacementPolicy(captured, taskId ?? "")),
    project: (snapshot) => snapshot.policy.additions ?? NO_ADDITIONS,
  });
}

/** Compares a draft with what is saved and with the machines' last reports. */
export function useRequirementsPreview(
  draft: RequirementsDraft
): DaemonReadResult<RequirementsPreview> {
  return useDaemonQuery({
    queryKey: (connectionId) => [
      ...requirementsKey(connectionId),
      "preview",
      draft,
    ],
    refetchInterval: (errorKind) =>
      errorKind === "invalid_input" ? false : REFRESH_MS,
    gcTime: 0,
    invoke: (captured) =>
      unwrapCommand(commands.previewRequirements(captured, draft)),
    project: (snapshot) => snapshot.preview,
  });
}

/** Stays pending until everything that depends on it has been read again. */
export function useSaveRequirements(connectionId: string) {
  return useMutation(
    {
      mutationFn: async (
        draft: RequirementsDraft
      ): Promise<RequirementsSaved> => {
        const answer = await unwrapCommand(
          commands.saveRequirements(connectionId, draft)
        );
        assertCurrentDaemonSnapshot(connectionId, answer.connection_id);
        return answer.saved;
      },
      onSettled: () =>
        Promise.all(
          [
            requirementsKey(connectionId),
            queryKeys.daemons.taskPlacements(connectionId),
            queryKeys.daemons.projectLocations(connectionId),
          ].map((queryKey) => queryClient.invalidateQueries({ queryKey }))
        ),
    },
    queryClient
  );
}

export function useChangeRepository(connectionId: string) {
  return useMutation(
    {
      mutationFn: async (change: RepositoryChange) => {
        const answer = await unwrapCommand(
          commands.changeProjectRepository(connectionId, change)
        );
        assertCurrentDaemonSnapshot(connectionId, answer.connection_id);
        return answer.repository;
      },
      onSettled: () =>
        queryClient.invalidateQueries({
          queryKey: requirementsKey(connectionId),
        }),
    },
    queryClient
  );
}
