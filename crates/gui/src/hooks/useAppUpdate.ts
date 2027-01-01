import { useEffect } from "react";
import { useMutation, useQuery, useQueryClient } from "@tanstack/react-query";
import {
  isUnfinished,
  noticeUpdateRequest,
  restartForUpdate,
  updateRequest,
} from "../appUpdate";
import { commands, type OfferedUpdate, type UpdateStatus } from "../bindings";
import { unwrapCommand } from "../query";

/** Updates of this installation, which no project or account scopes. */
export const UPDATE_STATUS_KEY = ["appUpdate"] as const;

/** Nothing announces a change. The daemon answers from memory. */
const REFRESH_MS = 15_000;
const UNFINISHED_REFRESH_MS = 1_000;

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

export function useRestartForUpdate(status: UpdateStatus) {
  const queryClient = useQueryClient();
  const restart = useMutation({
    mutationFn: restartForUpdate,
    // A chat or workflow step may have started.
    onError: () =>
      queryClient.invalidateQueries({ queryKey: UPDATE_STATUS_KEY }),
  });
  const ready = updateRequest(status)?.kind === "restart";
  const forgetRefusal = restart.reset;

  // What kept the app from restarting before is over.
  useEffect(() => {
    if (ready) forgetRefusal();
  }, [ready, forgetRefusal]);
  return restart;
}

/** Notify the user once about each thing an update needs from them. */
export function useUpdateNotices(): void {
  const { data } = useUpdateStatus();
  const request = data ? updateRequest(data) : null;
  const kind = request?.kind;
  const version = request?.version;

  useEffect(() => {
    if (kind && version) noticeUpdateRequest({ kind, version });
  }, [kind, version]);
}
