import { Channel } from "@tauri-apps/api/core";
import { createContext, useEffect, useMemo, useRef, useState } from "react";
import {
  commands,
  type ComparisonScore,
  type ComparisonSnapshot,
  type WorktreeChange,
  type ScoreTarget,
} from "../../../bindings";

const EMPTY_SCORES: readonly ComparisonScore[] = [];
export const ComparisonScores = createContext(EMPTY_SCORES);

interface ScoringInput {
  /** The ticket whose score artifact is reused and replaced. */
  target?: ScoreTarget | null;
  root: string;
  directory: string | null;
  comparison: ComparisonSnapshot | null;
  files: readonly WorktreeChange[];
  activePath: string | null;
}

/**
 * Scores a comparison's files as they stream in: the backend cuts each
 * file into units (hunk prompts carry the target ticket's title) and reuses
 * the ticket's stored scores by key. The visible file goes first.
 */
export function useComparisonScores({
  root,
  directory,
  comparison,
  files,
  activePath,
  target = null,
}: ScoringInput) {
  const visible = useRef(activePath);
  useEffect(() => {
    visible.current = activePath;
  }, [activePath]);
  const request = useMemo(
    () =>
      directory && comparison ? { root, comparison, files, directory } : null,
    [root, comparison, files, directory]
  );
  const [batch, setBatch] = useState<{
    request: typeof request;
    scores: ComparisonScore[];
  } | null>(null);
  useEffect(() => {
    if (!request) return;
    let active = true;
    const channel = new Channel<ComparisonScore>();
    channel.onmessage = (score) => {
      if (active)
        setBatch((previous) => ({
          request,
          scores:
            previous?.request === request
              ? [...previous.scores, score]
              : [score],
        }));
    };
    const scored = request.files.filter((file) => !file.marker);
    const visibleFirst = [
      ...scored.filter((file) => file.path === visible.current),
      ...scored.filter((file) => file.path !== visible.current),
    ];
    const job = commands.startComparisonScoring(
      root,
      request.comparison,
      visibleFirst,
      channel,
      target
    );
    const report = (reason: unknown) =>
      console.error("[comparison_scoring]", reason);
    const id = job
      .then((result) => {
        if (result.status === "ok") return result.data;
        report(result.error);
        return null;
      })
      .catch((error: unknown) => {
        report(error);
        return null;
      });
    return () => {
      active = false;
      void id
        .then((jobId) =>
          jobId ? commands.stopComparisonScoring(jobId) : undefined
        )
        .catch(report);
    };
  }, [request, root, target]);
  return batch && batch.request === request ? batch.scores : EMPTY_SCORES;
}
