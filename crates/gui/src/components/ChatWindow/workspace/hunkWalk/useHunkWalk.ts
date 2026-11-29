import { useEffect, useMemo, useState } from "react";
import {
  commands,
  type LineSpan,
  type WorktreeChange,
} from "../../../../bindings";
import type { BackgroundOutputs } from "../../../../background/types";
import { canonicalPath } from "../../../thread/toolChange/diffLineMapper";
import { fnv1a64 } from "../../../../utils/fnv1a64";
import { useReviewedSteps, type ReviewScope } from "./reviewedSteps";
import {
  newFileHunk,
  newFileSource,
  stepAt,
  walkSteps,
  type WalkPlace,
  type WalkStep,
} from "./walkSteps";

/** A new file's text, to cut into blocks; `key` changes with the text. */
interface NewFile {
  path: string;
  source: string;
  key: string;
}

/** Each new file's last cut, by path: the text it was cut from and its blocks. */
type Cuts = ReadonlyMap<
  string,
  { key: string; blocks: readonly LineSpan[] | null }
>;

const NO_CUTS: Cuts = new Map();

/**
 * New files cut into code blocks (in Rust, at declarations). A file the
 * request fails for stays one step.
 */
function cutNewFiles(files: readonly NewFile[]) {
  return commands
    .splitCodeBlocks(files.map(({ path, source }) => ({ path, source })))
    .then((result) => {
      if (result.status === "error") throw new Error(result.error.message);
      return result.data;
    })
    .catch((error: unknown) => {
      console.error("[hunk_walk] could not cut new files", error);
      return files.map(() => null);
    });
}

/** The order the walk takes its steps in; source order unless another is given. */
export interface WalkOrder {
  key: string;
  label: string;
  arrange(steps: readonly WalkStep[]): readonly WalkStep[];
}

export const SOURCE_ORDER: WalkOrder = {
  key: "source",
  label: "Source order",
  arrange: (steps) => steps,
};

export interface HunkWalk {
  /** Null until new files are cut. */
  steps: readonly WalkStep[] | null;
  /** The current step's position in `steps`. */
  index: number;
  step: WalkStep | null;
  reviewed: ReadonlySet<string>;
  /** The step at a position (clamped to the walk). */
  go(index: number): void;
  goToStep(step: WalkStep): void;
  /** ⌥↑/⌥↓: the previous or next step. */
  move(direction: -1 | 1): void;
  /** ⌥⇧↑/⌥⇧↓: the previous or next file's first step (⌥⇧↑ first goes to the current file's). */
  moveFile(direction: -1 | 1): void;
  /** v: mark the step reviewed and go on, or unmark it. */
  toggleReviewed(): void;
  setReviewed(step: WalkStep, reviewed: boolean): void;
}

/**
 * A walk of a comparison hunk by hunk. The current step is wherever
 * Changes' place is (`place`, its jump target), so a jump made anywhere
 * (a reference, a GitHub thread, the file list) lands on the step holding
 * it, and leaving the walk keeps the step's place. Moving calls `goTo`
 * with the next step's place.
 */
export function useHunkWalk({
  files,
  parsed,
  place,
  goTo,
  scope,
  order = SOURCE_ORDER,
}: {
  files: readonly WorktreeChange[];
  parsed: BackgroundOutputs["patch"] | null;
  place: WalkPlace | null;
  goTo(place: WalkPlace): void;
  scope: ReviewScope;
  order?: WalkOrder;
}): HunkWalk {
  const patches = useMemo(
    () =>
      parsed?.map(
        (file, index) =>
          file.reviewFiles.find(
            (patch) => canonicalPath(patch) === files[index]?.path
          ) ?? file.reviewFiles[0]
      ) ?? null,
    [files, parsed]
  );
  const newFiles = useMemo(
    () =>
      patches &&
      files.flatMap((file, index): NewFile[] => {
        const hunk = file.marker ? null : newFileHunk(patches[index]);
        if (!hunk) return [];
        const source = newFileSource(hunk);
        return [{ path: file.path, source, key: fnv1a64(source) }];
      }),
    [files, patches]
  );
  // A refresh keeps showing a file's last cut while its new text is cut.
  const [cuts, setCuts] = useState<Cuts>(NO_CUTS);
  useEffect(() => {
    const stale = newFiles?.filter(
      (file) => cuts.get(file.path)?.key !== file.key
    );
    if (!newFiles || !stale?.length) return;
    let current = true;
    void cutNewFiles(stale).then((blocks) => {
      if (!current) return;
      const cut = new Map(
        stale.map((file, i) => [
          file.path,
          { key: file.key, blocks: blocks[i] },
        ])
      );
      setCuts(
        (previous) =>
          new Map(
            newFiles.flatMap((file) => {
              const entry = cut.get(file.path) ?? previous.get(file.path);
              return entry ? [[file.path, entry] as const] : [];
            })
          )
      );
    });
    return () => {
      current = false;
    };
  }, [newFiles, cuts]);

  const uncut = newFiles?.some((file) => !cuts.has(file.path)) ?? true;
  const steps = useMemo(() => {
    if (!patches || uncut) return null;
    return order.arrange(
      walkSteps(files, patches, (path) => cuts.get(path)?.blocks ?? null)
    );
  }, [files, patches, uncut, cuts, order]);

  const { reviewed, setReviewed } = useReviewedSteps(scope, steps ?? []);
  const index = steps?.length
    ? Math.max(0, place ? stepAt(steps, place) : 0)
    : 0;
  const step = steps?.[index] ?? null;

  const go = (to: number) => {
    if (!steps?.length) return;
    const target = steps[Math.min(Math.max(to, 0), steps.length - 1)];
    if (target !== step) goTo(target.anchor);
  };
  const fileStart = (from: number) => {
    let start = from;
    while (start > 0 && steps?.[start - 1]?.path === steps?.[from]?.path)
      start--;
    return start;
  };
  return {
    steps,
    index,
    step,
    reviewed,
    go,
    goToStep: (target) => goTo(target.anchor),
    move: (direction) => go(index + direction),
    moveFile: (direction) => {
      if (!steps) return;
      if (direction === -1) {
        const start = fileStart(index);
        go(start < index ? start : fileStart(Math.max(start - 1, 0)));
        return;
      }
      let next = index;
      while (next < steps.length && steps[next].path === step?.path) next++;
      if (next < steps.length) go(next);
    },
    toggleReviewed: () => {
      if (!step) return;
      const marking = !reviewed.has(step.id);
      setReviewed(step, marking);
      if (marking) go(index + 1);
    },
    setReviewed,
  };
}
