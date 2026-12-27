import { useMemo } from "react";
import { create } from "zustand";
import type { WalkStep } from "./walkSteps";

/**
 * Where a walk's reviewed marks belong. A PR's are saved for the GitHub
 * user reading it, so they survive restarts and pushes; any other
 * comparison's last as long as the app runs.
 */
export interface ReviewScope {
  key: string;
  saved: boolean;
}

export function reviewScope(
  prUrl: string | null,
  viewer: string | null | undefined,
  comparisonKey: string
): ReviewScope {
  return prUrl && viewer
    ? { key: `pr:${prUrl}@${viewer}`, saved: true }
    : { key: `view:${comparisonKey}`, saved: false };
}

export const STORAGE_KEY = "vertebrae-hunk-walk-reviewed-v1";
/** Bounded: the PRs reviewed longest ago are dropped first. */
export const MAX_SAVED_SCOPES = 64;

type Marks = Readonly<Record<string, readonly string[]>>;

/** Saved marks by scope; anything unreadable is dropped. */
export function parseSavedMarks(raw: string | null): Marks {
  if (!raw) return {};
  try {
    const value: unknown = JSON.parse(raw);
    if (!value || typeof value !== "object" || Array.isArray(value)) return {};
    return Object.fromEntries(
      Object.entries(value).flatMap(([key, marks]) =>
        Array.isArray(marks) && marks.every((mark) => typeof mark === "string")
          ? [[key, marks as string[]]]
          : []
      )
    );
  } catch {
    return {};
  }
}

/** The marks the app starts with: those saved, by scope. */
export function savedState(): Pick<ReviewedStore, "marks" | "saved"> {
  let marks: Marks = {};
  try {
    marks = parseSavedMarks(localStorage.getItem(STORAGE_KEY));
  } catch {
    // Storage unavailable: nothing was saved.
  }
  return { marks, saved: new Set(Object.keys(marks)) };
}

function save(marks: Marks, saved: ReadonlySet<string>) {
  const entries = Object.entries(marks).filter(([key]) => saved.has(key));
  try {
    localStorage.setItem(
      STORAGE_KEY,
      JSON.stringify(Object.fromEntries(entries.slice(-MAX_SAVED_SCOPES)))
    );
  } catch (error) {
    console.warn("[hunk_walk] could not save reviewed marks", error);
  }
}

interface ReviewedStore {
  /** Fingerprints of the reviewed steps, by scope, oldest scope first. */
  marks: Marks;
  /** Scopes written to storage. */
  saved: ReadonlySet<string>;
  /**
   * Mark or unmark a step. The scope keeps only marks of `steps` (the
   * comparison's steps now), so a hunk changed by a push drops its mark.
   */
  setReviewed(
    scope: ReviewScope,
    steps: readonly WalkStep[],
    step: WalkStep,
    reviewed: boolean
  ): void;
}

export const useReviewedStore = create<ReviewedStore>((set, get) => {
  return {
    ...savedState(),
    setReviewed(scope, steps, step, reviewed) {
      const present = new Set(steps.map((each) => each.fingerprint));
      const kept = (get().marks[scope.key] ?? []).filter(
        (mark) => present.has(mark) && mark !== step.fingerprint
      );
      const next = reviewed ? [...kept, step.fingerprint] : kept;
      // Re-inserted last: the scope is now the most recently reviewed.
      const marks: Record<string, readonly string[]> = { ...get().marks };
      delete marks[scope.key];
      marks[scope.key] = next;
      const saved = scope.saved
        ? new Set([...get().saved, scope.key])
        : get().saved;
      set({ marks, saved });
      if (scope.saved) save(marks, saved);
    },
  };
});

const NO_MARKS: readonly string[] = [];
const NO_STEPS: readonly WalkStep[] = [];

/** A walk's reviewed steps, by step id, and the toggle. */
export interface ReviewedSteps {
  reviewed: ReadonlySet<string>;
  setReviewed: (step: WalkStep, reviewed: boolean) => void;
}

/** The steps holding a reviewed fingerprint, by step id. */
export function markedSteps(
  fingerprints: ReadonlySet<string>,
  steps: readonly WalkStep[]
): ReadonlySet<string> {
  return new Set(
    steps
      .filter((step) => fingerprints.has(step.fingerprint))
      .map((step) => step.id)
  );
}

/** The steps marked reviewed in a scope, and the toggle. */
export function useReviewedSteps(
  scope: ReviewScope,
  given: readonly WalkStep[] | null
): ReviewedSteps {
  const steps = given ?? NO_STEPS;
  const marks = useReviewedStore((store) => store.marks[scope.key] ?? NO_MARKS);
  const setReviewed = useReviewedStore((store) => store.setReviewed);
  const reviewed = useMemo(
    () => markedSteps(new Set(marks), steps),
    [marks, steps]
  );
  return {
    reviewed,
    setReviewed: (step: WalkStep, on: boolean) =>
      { setReviewed(scope, steps, step, on); },
  };
}
