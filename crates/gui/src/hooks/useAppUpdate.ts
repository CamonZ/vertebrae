import { useEffect } from "react";
import {
  useMutation,
  useMutationState,
  useQuery,
  useQueryClient,
} from "@tanstack/react-query";
import {
  isUnfinished,
  offeredVersion,
  restartForUpdate,
  restartVersion,
  updateFailure,
} from "../appUpdate";
import { commands, type OfferedUpdate, type UpdateStatus } from "../bindings";
import { unwrapCommand } from "../query";
import { errorMessage } from "../query/commandResult";
import { noticeOnce } from "../utils/applicationNotice";

/** Updates of this installation, which no project or account scopes. */
export const UPDATE_STATUS_KEY = ["appUpdate"] as const;
const RESTART_KEY = ["appUpdate", "restart"] as const;

/** Nothing announces a change. The daemon answers from memory. */
const REFRESH_MS = 15_000;
const UNFINISHED_REFRESH_MS = 1_000;
const RESTART_RETRY_MS = 2_000;

/** What the daemon, which looks for releases and installs them, says. */
export function useUpdateStatus() {
  return useQuery({
    queryKey: UPDATE_STATUS_KEY,
    queryFn: () => unwrapCommand(commands.updateStatus()),
    refetchInterval: ({ state }) =>
      state.data && isUnfinished(state.data.progress)
        ? UNFINISHED_REFRESH_MS
        : REFRESH_MS,
  });
}

export function useUpdateActions() {
  const queryClient = useQueryClient();
  const showAnswer = async (status: UpdateStatus) => {
    // An older answer must not replace this one.
    await queryClient.cancelQueries({ queryKey: UPDATE_STATUS_KEY });
    queryClient.setQueryData(UPDATE_STATUS_KEY, status);
  };

  const check = useMutation({
    mutationFn: () => unwrapCommand(commands.checkForUpdate()),
    onSuccess: showAnswer,
  });
  const install = useMutation({
    mutationFn: ({ version, build }: OfferedUpdate) =>
      unwrapCommand(commands.installUpdate(version, build)),
    onSuccess: showAnswer,
    // Somebody else may have started the update.
    onError: () =>
      queryClient.invalidateQueries({ queryKey: UPDATE_STATUS_KEY }),
  });
  return { check, install };
}

/**
 * Restart this app as soon as the update left nothing else to do. It is tried
 * again until the user's work is saved.
 */
export function useRestartForUpdate(): void {
  const { data } = useUpdateStatus();
  const version = data ? restartVersion(data) : null;
  const { mutate, failureReason } = useMutation({
    mutationKey: RESTART_KEY,
    mutationFn: restartForUpdate,
    retry: true,
    retryDelay: RESTART_RETRY_MS,
    // The daemon is on this computer.
    networkMode: "always",
  });

  useEffect(() => {
    if (version) mutate();
  }, [version, mutate]);

  useEffect(() => {
    if (!version || !failureReason) return;
    noticeOnce(
      `app-update-restart-${version}`,
      `Vertebrae ${version} is installed, but the app cannot restart yet. ${errorMessage(failureReason)}`,
      "warning"
    );
  }, [version, failureReason]);
}

/** Why the app could not restart when it last tried. */
export function useRestartProblem(): Error | null {
  const problems = useMutationState({
    filters: { mutationKey: RESTART_KEY },
    select: (mutation) => mutation.state.failureReason,
  });
  return problems.at(-1) ?? null;
}

/** Notify the user once about a new version, and about a failed update. */
export function useUpdateNotices(): void {
  const { data } = useUpdateStatus();
  const offered = data ? offeredVersion(data) : null;
  const failure = data ? updateFailure(data) : null;

  useEffect(() => {
    if (!offered) return;
    noticeOnce(
      `app-update-install-${offered}`,
      `Vertebrae ${offered} is available. Install it in Settings > Updates.`,
      "info"
    );
  }, [offered]);

  useEffect(() => {
    if (failure) noticeOnce(`app-update-failure-${failure}`, failure, "warning");
  }, [failure]);
}
