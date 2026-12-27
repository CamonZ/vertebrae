import { createContext, useEffect, useMemo, useRef, useState } from "react";
import {
  commands,
  type ComparisonScore,
  type ComparisonSnapshot,
  type WorktreeChange,
  type ScoreTarget,
} from "../../../bindings";
import { subscribeLocalServerEvent } from "../../../localServerWs";
import { receiveScores, startScores, type ScoreStream } from "./scoreStream";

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
 * the ticket's stored scores by key. The visible file goes first. Scores
 * arriving within a frame apply together, and a rescore of the same
 * comparison keeps the previous scores until their replacements arrive.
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
      directory && comparison
        ? {
            root,
            comparison,
            files,
            target,
            scope: JSON.stringify([root, directory, comparison, target]),
          }
        : null,
    [root, directory, comparison, files, target]
  );

  const [stream, setStream] = useState<ScoreStream | null>(null);
  const current =
    request &&
    (stream?.job === request ? stream : startScores(stream, request));
  if (current !== stream) setStream(current);

  useEffect(() => {
    if (!request) return;

    let active = true;
    let frame: number | null = null;
    let arrived: ComparisonScore[] = [];

    const flush = () => {
      const batch = arrived;
      frame = null;
      arrived = [];
      setStream((previous) =>
        previous?.job === request ? receiveScores(previous, batch) : previous
      );
    };

    const jobId = crypto.randomUUID();
    const unlistenPromise = subscribeLocalServerEvent(
      "comparison-score",
      (event) => {
        if (!active) return;
        const payload = event.payload as
          | { jobId?: string; score?: ComparisonScore }
          | undefined;
        if (!payload || payload.jobId !== jobId || !payload.score) return;

        arrived.push(payload.score);
        frame ??= requestAnimationFrame(flush);
      }
    );

    const scored = request.files.filter((file) => !file.marker);
    const visibleFirst = [
      ...scored.filter((file) => file.path === visible.current),
      ...scored.filter((file) => file.path !== visible.current),
    ];
    const report = (reason: unknown) =>
      { console.error("[comparison_scoring]", reason); };
    const id = commands
      .startComparisonScoring(
        request.root,
        request.comparison,
        visibleFirst,
        request.target,
        jobId
      )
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
      if (frame !== null) cancelAnimationFrame(frame);
      void unlistenPromise
        .then((unlisten) => {
          unlisten();
        })
        .catch(report);
      void id
        .then((startedId) =>
          startedId ? commands.stopComparisonScoring(startedId) : undefined
        )
        .catch(report);
    };
  }, [request]);

  return current?.scores ?? EMPTY_SCORES;
}
