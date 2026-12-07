import { Channel } from "@tauri-apps/api/core";
import { createContext, useEffect, useMemo, useRef, useState } from "react";
import {
  commands,
  type ComparisonScore,
  type ComparisonSnapshot,
  type WorktreeChange,
  type ScoreTarget,
} from "../../../bindings";
import type { WalkStep } from "./hunkWalk/walkSteps";

const EMPTY_SCORES: readonly ComparisonScore[] = [];
export const ComparisonScores = createContext(EMPTY_SCORES);

interface ScoringInput {
  target?: ScoreTarget | null;
  root: string;
  steps: readonly WalkStep[] | null;
  directory: string | null;
  comparison: ComparisonSnapshot | null;
  files: readonly WorktreeChange[];
  title: string;
  activePath: string | null;
}

export function useComparisonScores({
  root,
  steps,
  directory,
  comparison,
  files,
  title,
  activePath,
  target = null,
}: ScoringInput) {
  const visible = useRef(activePath);
  useEffect(() => {
    visible.current = activePath;
  }, [activePath]);
  const request = useMemo(
    () =>
      directory && comparison && steps
        ? { root, comparison, files, title, directory, steps }
        : null,
    [root, comparison, files, title, directory, steps]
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
    const byPath = new Map(
      request.files
        .filter((file) => !file.marker)
        .map((file) => [file.path, file])
    );
    const pieces = new Map<string, string[]>();
    for (const step of request.steps) {
      const patches = pieces.get(step.path) ?? [];
      if (step.piece) patches.push(step.change.patch);
      pieces.set(step.path, patches);
    }
    const paths = new Set([visible.current, ...pieces.keys()]);
    const ordered = Array.from(paths).flatMap((path) => {
      const file = path && byPath.get(path);
      return file
        ? [
            {
              path: file.path,
              old_path: file.old_path,
              patch: file.patch,
              pieces: pieces.get(file.path) ?? [],
            },
          ]
        : [];
    });
    const job = commands.startComparisonScoring(
      root,
      request.comparison,
      ordered,
      title,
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
  }, [request, root, title, target]);
  return batch && batch.request === request ? batch.scores : EMPTY_SCORES;
}
