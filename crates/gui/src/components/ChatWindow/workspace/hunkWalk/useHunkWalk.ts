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
  stepAt,
  walkSteps,
  type WalkPlace,
  type WalkStep,
} from "./walkSteps";

/** A new file's patch, to cut into pieces; `key` changes with the patch. */
interface NewFile {
  path: string;
  patch: string;
  key: string;
}

/** Each new file's last cut, by path: the patch it was cut from and its pieces. */
type Cuts = ReadonlyMap<
  string,
  { key: string; pieces: readonly LineSpan[] | null }
>;

const NO_CUTS: Cuts = new Map();

/**
 * New files cut into pieces by the backend (at declarations). A file the
 * request fails for stays one step.
 */
function cutNewFiles(files: readonly NewFile[]) {
  return commands
    .walkPieces(files.map(({ path, patch }) => ({ path, patch })))
    .then((result) => {
      if (result.status === "error") throw new Error(result.error.message);
      return result.data;
    })
    .catch((error: unknown) => {
      console.error("[hunk_walk] could not cut new files", error);
      return files.map(() => null);
    });
}

/**
 * The order the walk takes its steps in, and the groups ⌥⇧↑/↓ move
 * between (a file in source order, a chapter in a story's). `steps` holds
 * every step once, each group's together.
 */
export interface WalkOrder {
  key: string;
  steps: readonly WalkStep[];
  groupOf(step: WalkStep): string;
}

/** File by file, top to bottom: the order the steps are cut in. */
export const sourceOrder = (steps: readonly WalkStep[]): WalkOrder => ({
  key: "source",
  steps,
  groupOf: (step) => step.path,
});

export interface HunkWalk {
  /** Null until new files are cut. In the walk's order. */
  steps: readonly WalkStep[] | null;
  /** The same steps in source order (the file list's queue). */
  source: readonly WalkStep[] | null;
  /** The current step's position in `steps`. */
  index: number;
  step: WalkStep | null;
  reviewed: ReadonlySet<string>;
  /** The step at a position (clamped to the walk). */
  go(index: number): void;
  goToStep(step: WalkStep): void;
  /** ⌥↑/⌥↓: the previous or next step. */
  move(direction: -1 | 1): void;
  /**
   * ⌥⇧↑/⌥⇧↓: the previous or next group's first step (⌥⇧↑ first goes to
   * the current group's).
   */
  moveGroup(direction: -1 | 1): void;
  /** v: mark the step reviewed and go on, or unmark it. */
  toggleReviewed(): void;
  setReviewed(step: WalkStep, reviewed: boolean): void;
}

/**
 * A comparison's walk steps in source order: modified files' hunks and new
 * files' code blocks. Null until new files are cut.
 */
export function useWalkSteps(
  files: readonly WorktreeChange[],
  parsed: BackgroundOutputs["patch"] | null
): readonly WalkStep[] | null {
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
      files.flatMap((file, index): NewFile[] =>
        !file.marker && newFileHunk(patches[index])
          ? [{ path: file.path, patch: file.patch, key: fnv1a64(file.patch) }]
          : []
      ),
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
    void cutNewFiles(stale).then((pieces) => {
      if (!current) return;
      const cut = new Map(
        stale.map((file, i) => [
          file.path,
          { key: file.key, pieces: pieces[i] ?? null },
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
  return useMemo(() => {
    if (!patches || uncut) return null;
    return walkSteps(files, patches, (path) => cuts.get(path)?.pieces ?? null);
  }, [files, patches, uncut, cuts]);
}

/**
 * A walk of a comparison hunk by hunk. The current step is wherever
 * Changes' place is (`place`, its jump target), so a jump made anywhere
 * (a reference, a GitHub thread, the file list) lands on the step holding
 * it. Moving calls `goTo` with the next step, for Changes to take its
 * place there. A place finds its step in source order, so changing the
 * order keeps the current step, and reviewed marks are the steps' own
 * whatever the order.
 */
export function useHunkWalk({
  steps: source,
  order: given = null,
  place,
  goTo,
  scope,
}: {
  steps: readonly WalkStep[] | null;
  /** Source order unless given. */
  order?: WalkOrder | null;
  place: WalkPlace | null;
  goTo(step: WalkStep): void;
  scope: ReviewScope;
}): HunkWalk {
  const order = useMemo(
    () => source && (given ?? sourceOrder(source)),
    [given, source]
  );
  const steps = order?.steps ?? null;
  const positions = useMemo(
    () => new Map(steps?.map((step, i) => [step.id, i])),
    [steps]
  );

  const { reviewed, setReviewed } = useReviewedSteps(scope, source ?? []);
  const atStep = source && place ? source[stepAt(source, place)] : undefined;
  const index = (atStep ? positions.get(atStep.id) : undefined) ?? 0;
  const step = steps?.[index] ?? null;

  const go = (to: number) => {
    if (!steps?.length) return;
    const target = steps.at(Math.min(Math.max(to, 0), steps.length - 1));
    if (target && target !== step) goTo(target);
  };
  const groupStart = (from: number) => {
    const initial = steps?.at(from);
    if (!order || !steps || !initial) return from;
    let start = from;
    const group = order.groupOf(initial);
    while (start > 0) {
      const prev = steps.at(start - 1);
      if (!prev || order.groupOf(prev) !== group) break;
      start--;
    }
    return start;
  };
  const nextGroupIndex = (from: number): number => {
    const currentStep = steps?.at(from);
    if (!order || !steps || !currentStep) return -1;
    const group = order.groupOf(currentStep);
    let next = from;
    while (next < steps.length) {
      const candidate = steps.at(next);
      if (!candidate || order.groupOf(candidate) !== group) break;
      next++;
    }
    return next < steps.length ? next : -1;
  };
  return {
    steps,
    source,
    index,
    step,
    reviewed,
    go,
    goToStep: goTo,
    move: (direction) => { go(index + direction); },
    moveGroup: (direction) => {
      if (!order || !steps?.length) return;
      if (direction === -1) {
        const start = groupStart(index);
        go(start < index ? start : groupStart(Math.max(start - 1, 0)));
        return;
      }
      const next = nextGroupIndex(index);
      if (next >= 0) go(next);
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
