import type { ComparisonScore, WorktreeChange } from "../../../bindings";

/** A scoring run: the comparison it scores (`scope`) and its files. */
export interface ScoreJob {
  scope: string;
  files: readonly WorktreeChange[];
}

/**
 * The scores shown for a job. Scores carried over from an earlier job of the
 * same scope stay until replaced; a `stale` path's carried scores describe
 * an older patch and go once the job sends its first score for that path.
 */
export interface ScoreStream {
  job: ScoreJob;
  scores: readonly ComparisonScore[];
  stale: ReadonlySet<string>;
}

const unitKey = (score: ComparisonScore) =>
  JSON.stringify([score.kind, score.path, score.line, score.end_line]);

const contents = (files: readonly WorktreeChange[]) =>
  new Map(
    files.map((file) => [
      file.path,
      JSON.stringify([file.old_path, file.marker, file.patch]),
    ])
  );

/** The stream a job starts from: the previous one's, when it scores the same comparison. */
export function startScores(
  previous: ScoreStream | null,
  job: ScoreJob
): ScoreStream {
  if (previous?.job.scope !== job.scope)
    return { job, scores: [], stale: new Set() };

  const before = contents(previous.job.files);
  const after = contents(job.files);
  const stale = [...after].filter(
    ([path, content]) =>
      previous.stale.has(path) || before.get(path) !== content
  );

  return {
    job,
    scores: previous.scores.filter((score) => after.has(score.path)),
    stale: new Set(stale.map(([path]) => path)),
  };
}

/** The stream with `arrived` merged in, each score replacing its unit's previous one. */
export function receiveScores(
  stream: ScoreStream,
  arrived: readonly ComparisonScore[]
): ScoreStream {
  const stale = new Set(stream.stale);
  const refreshed = new Set(
    arrived.map((score) => score.path).filter((path) => stale.delete(path))
  );

  const units = new Map(
    stream.scores
      .filter((score) => !refreshed.has(score.path))
      .map((score) => [unitKey(score), score])
  );
  for (const score of arrived) units.set(unitKey(score), score);

  return { ...stream, scores: [...units.values()], stale };
}
