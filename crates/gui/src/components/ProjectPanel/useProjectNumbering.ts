import { useState } from "react";
import { useMutation, useQuery } from "@tanstack/react-query";
import { commands } from "../../bindings";
import { errorMessage, invalidateProjectTasksAfterBackfill, unwrapCommand } from "../../query";
import { queryClient } from "../../query/queryClient";
import { queryKeys } from "../../query/queryKeys";
import { normalizePrefix } from "../AddProject/ticketPrefix";
import { prefixChange, shownPrefix } from "./numbering";

interface PrefixDraft {
  typed: string | null;
}

const UNTOUCHED: PrefixDraft = { typed: null };

export function useProjectNumbering({ project_id, slug }: { project_id: string; slug: string }) {
  const [draft, setDraft] = useState<PrefixDraft>(UNTOUCHED);
  const { typed } = draft;
  const [confirming, setConfirming] = useState(false);

  const queryKey = queryKeys.projectNumbering(project_id);
  const { data: numbering, error, refetch } = useQuery(
    { queryKey, queryFn: () => unwrapCommand(commands.getProjectNumbering(project_id)), staleTime: 0 },
    queryClient
  );

  const saving = useMutation(
    {
      mutationFn: (nextPrefix: string | null) =>
        unwrapCommand(commands.setProjectKeyPrefix(project_id, nextPrefix)),
      onSuccess: (_data, nextPrefix) => {
        setDraft(nextPrefix === null ? { typed: "" } : UNTOUCHED);
        void queryClient.invalidateQueries({ queryKey: queryKeys.backendProjects() });
        if (nextPrefix !== null) {
          void invalidateProjectTasksAfterBackfill(project_id);
        }
      },
      onSettled: () => queryClient.invalidateQueries({ queryKey }),
    },
    queryClient
  );

  const prefix = numbering ? shownPrefix(numbering, typed, slug) : "";
  const change = numbering ? prefixChange(numbering, prefix) : "none";

  const edit = (text: string) => {
    setDraft({ typed: normalizePrefix(text) });
    setConfirming(false);
    saving.reset();
  };

  const save = () => {
    setConfirming(false);
    saving.mutate(prefix === "" ? null : prefix);
  };

  const submit = () => {
    if (saving.isPending || confirming) return;

    if (change === "confirm") setConfirming(true);
    if (change === "save") save();
  };

  return {
    draft,
    numbering,
    prefix,
    change,
    confirming,
    edited: typed !== null && change !== "none",
    saving: saving.isPending,
    saved: saving.isSuccess,
    loadError: error ? errorMessage(error) : null,
    saveError: saving.error ? errorMessage(saving.error) : null,
    edit,
    submit,
    save,
    cancelConfirm: () => { setConfirming(false); },
    retry: () => { void refetch(); },
  };
}

export type ProjectNumberingForm = ReturnType<typeof useProjectNumbering>;
