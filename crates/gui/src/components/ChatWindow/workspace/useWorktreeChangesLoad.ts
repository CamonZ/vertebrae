import { useEffect, useLayoutEffect, useRef, useState } from "react";
import { backgroundClient } from "../../../background/client";
import type {
  BackgroundOutputs,
  BackgroundTask,
} from "../../../background/types";
import {
  commands,
  type LocalLines,
  type LocalWork,
  type WorktreeChanges as Changes,
} from "../../../bindings";
import type { WorktreeSnapshot } from "../../thread/toolChange/diffComments";
import type { ChangesQuery } from "./changesQuery";

export type LoadState =
  | { status: "loading" }
  | {
      status: "error";
      message: string;
      /** Whether the failed load compared against the working copy. */
      workingTree: boolean;
    }
  | {
      status: "ready";
      data: Changes;
      wholeBranch: boolean;
      parsed: BackgroundOutputs["patch"];
      /** Local work the PR head lacks; null on other comparisons. */
      localWork: LocalWork | null;
      /** Per file, the shown lines the PR head lacks; null likewise. */
      localLines: LocalLines[] | null;
    };

/** A reload request; a background one keeps the current list visible. */
export interface ChangesRefresh {
  count: number;
  background: boolean;
}

async function loadQuery(worktreePath: string, query: ChangesQuery) {
  if (query.kind === "comparison") {
    const result = await commands.loadWorktreeChanges(
      worktreePath,
      query.request
    );
    return result.status === "ok"
      ? {
          ...result,
          data: { changes: result.data, localWork: null, localLines: null },
        }
      : result;
  }
  return commands.loadPrChanges(worktreePath, query.branch, query.pr);
}

/**
 * Loads and parses the query's changes, again on every `refresh`; a null
 * query (a PR view whose commits are not read yet) stays loading.
 * Requests made while a load runs coalesce into one more load, and a
 * background load returning the shown changes keeps the shown state.
 * `onChangesLoaded` gets the parsed snapshot whenever that state changes.
 */
export function useWorktreeChangesLoad(
  worktreePath: string,
  query: ChangesQuery | null,
  refresh: ChangesRefresh,
  onChangesLoaded?: (snapshot: WorktreeSnapshot) => void
) {
  // A PR's changes are against the merge base of its head and base.
  const wholeBranch = query?.kind !== "comparison" || query.request.merge_base;
  const [state, setState] = useState<LoadState>({ status: "loading" });
  const [generation, setGeneration] = useState(0);
  const [baseBranch, setBaseBranch] = useState<string | null>(null);

  const requestLoad = useRef<(() => void) | null>(null);
  const refreshRef = useRef(refresh);
  useLayoutEffect(() => {
    refreshRef.current = refresh;
  });

  useEffect(() => {
    let current = true;
    let running = false;
    let pending = false;
    let shownChanges: string | null = null;
    const controller = new AbortController();

    if (!query) {
      setState({ status: "loading" });
      return () => {
        current = false;
      };
    }
    const workingTree =
      query.kind === "comparison" &&
      query.request.target.kind === "working_tree";
    const load = async () => {
      pending = true;
      if (running) return;

      running = true;

      while (current && pending) {
        pending = false;
        if (!refreshRef.current.background) {
          shownChanges = null;
          setState({ status: "loading" });
        }

        try {
          const result = await loadQuery(worktreePath, query);
          if (!current) break;

          if (result.status === "error") {
            shownChanges = null;
            setState({
              status: "error",
              message: result.error.message,
              workingTree,
            });
          } else {
            const loaded = JSON.stringify(result.data);
            if (loaded === shownChanges) continue;

            const { changes, localWork, localLines } = result.data;
            const task: Extract<BackgroundTask, { kind: "patch" }> = {
              kind: "patch",
              patches: changes.files.map((file) =>
                file.marker ? "" : file.patch
              ),
              review: true,
            };

            const parsed =
              typeof Worker === "undefined"
                ? (
                    await import("../../thread/toolChange/preparePatches")
                  ).preparePatches(task)
                : await backgroundClient.run(task, controller.signal);
            if (!current) break;

            shownChanges = loaded;
            setBaseBranch(changes.base_branch);
            setState({
              status: "ready",
              data: changes,
              wholeBranch,
              parsed,
              localWork,
              localLines,
            });
            setGeneration((value) => value + 1);
          }
        } catch (error) {
          if (!current) break;

          shownChanges = null;
          setState({ status: "error", message: String(error), workingTree });
        }
      }

      running = false;
    };

    requestLoad.current = () => {
      void load();
    };

    return () => {
      current = false;
      controller.abort();
      requestLoad.current = null;
    };
  }, [worktreePath, wholeBranch, query]);

  useEffect(() => {
    requestLoad.current?.();
  }, [worktreePath, wholeBranch, query, refresh]);

  const onChangesLoadedRef = useRef(onChangesLoaded);
  useLayoutEffect(() => {
    onChangesLoadedRef.current = onChangesLoaded;
  });

  useEffect(() => {
    if (state.status !== "ready") return;

    onChangesLoadedRef.current?.({
      wholeBranch: state.wholeBranch,
      comparisonIdentity: JSON.stringify(state.data.comparison),
      comparison: state.data.comparison,
      files: state.parsed.flatMap((file) => file.reviewFiles),
    });
  }, [state]);

  return { state, generation, baseBranch };
}
