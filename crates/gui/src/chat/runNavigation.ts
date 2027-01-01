import type { RunChatPane } from "./chatWorkspace";

/** A run, and the execution of one of its steps when one is being inspected. */
export interface RunPlace {
  taskId: string;
  runId: string;
  visitId: string | null;
}

/** Where a reader is in a run's transcript, in terms that survive reloading it. */
export type ReadingPosition =
  | { kind: "tail" }
  /** `rowKey` names a message within the visit; null is the visit's heading. */
  | { kind: "row"; visitId: string; rowKey: string | null; offset: number };

/** A place the reader left, for Back. */
export interface RunStop {
  place: RunPlace;
  reading: ReadingPosition;
}

export interface RunNavigation {
  visitId: string | null;
  /** Oldest first. Back returns to the last one. */
  trail: readonly RunStop[];
  /** Whether the panel of runs and steps is open. */
  stepsOpen: boolean;
}

export const NO_NAVIGATION: RunNavigation = {
  visitId: null,
  trail: [],
  stepsOpen: false,
};

export const runNavigation = (pane: RunChatPane): RunNavigation =>
  pane.navigation ?? NO_NAVIGATION;

export function runPlace(pane: RunChatPane): RunPlace {
  return {
    taskId: pane.taskId,
    runId: pane.runId,
    visitId: runNavigation(pane).visitId,
  };
}

function showPlace(
  pane: RunChatPane,
  place: RunPlace,
  trail: RunNavigation["trail"],
  scrollRequest: RunChatPane["scrollRequest"]
): RunChatPane {
  return {
    ...pane,
    taskId: place.taskId,
    runId: place.runId,
    focusThreadId: null,
    scrollRequest: scrollRequest ?? null,
    navigation: { ...runNavigation(pane), visitId: place.visitId, trail },
  };
}

/** Shows `place` and remembers the one being left. */
export function goToPlace(
  pane: RunChatPane,
  place: RunPlace,
  reading: ReadingPosition,
  nonce: number
): RunChatPane {
  const stop: RunStop = { place: runPlace(pane), reading };

  return showPlace(
    pane,
    place,
    [...runNavigation(pane).trail, stop],
    place.visitId === null ? null : { threadId: place.visitId, nonce }
  );
}

/** Shows the place left last, where the reader left it. */
export function goBack(pane: RunChatPane, nonce: number): RunChatPane {
  const { trail } = runNavigation(pane);
  const stop = trail.at(-1);
  if (!stop) return pane;

  return showPlace(pane, stop.place, trail.slice(0, -1), {
    reading: stop.reading,
    nonce,
  });
}

/** The panel takes width from the transcript, so its text keeps its place. */
export function showSteps(
  pane: RunChatPane,
  stepsOpen: boolean,
  reading: ReadingPosition,
  nonce: number
): RunChatPane {
  return {
    ...pane,
    scrollRequest: { reading, nonce },
    navigation: { ...runNavigation(pane), stepsOpen },
  };
}
